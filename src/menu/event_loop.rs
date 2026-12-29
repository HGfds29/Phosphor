use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::achievements::{Achievements, BadgeDef, Flag};
use crate::audio;
use crate::color::{self, Palette};
use crate::github::{self, UpdateInfo};
use crate::lyrics::{self, LyricTrack};
use crate::netease::{self, LocalTrackInfo};
use crate::netease_cdp::{self, CdpProgress};
use crate::playback::{
    fallback_clock_position, fmt_offset, initial_net_clock_ms, is_netease_app, track_title_matches,
    CdpTracker, LyricState, PlaybackClock,
};
use crate::plugins::{Action, BuiltinModule, Registry};
use crate::server::{self, Account, ServerConfig};
use crate::smtc::{self, NowPlaying};
use crate::ui::terminal_cols_rows;

use super::actions::{execute_action, handle_online_action};
use super::login_view::draw_login_screen;
use super::main_view::draw;
use super::notify::{NoticeKind, Popup, ToastCenter};
use super::palette_editor_view::draw_palette_editor;
use super::picker_view::draw_palette_picker;
use super::state::*;

fn builtin_module_id(m: BuiltinModule) -> &'static str {
    match m {
        BuiltinModule::MusicSpectrum => "music_spectrum",
        BuiltinModule::Render3d => "render3d",
        BuiltinModule::FallingSand => "falling_sand",
        BuiltinModule::Hyperdrive => "hyperdrive",
        BuiltinModule::CyberEye => "cyber_eye",
        BuiltinModule::SysMonitor => "sysmon",
        BuiltinModule::MatrixRain => "matrix_rain",
        BuiltinModule::Clock => "clock",
        BuiltinModule::Wireframe => "wireframe",
        BuiltinModule::CodeStream => "code_stream",
        BuiltinModule::NeonCity => "neon_city",
        BuiltinModule::Lenia => "lenia",
        BuiltinModule::ImageArt => "image_art",
        BuiltinModule::SplitView => "split_view",
        BuiltinModule::Screensaver => "screensaver",
    }
}

fn append_badges(
    status: &mut String,
    badges: Vec<&'static BadgeDef>,
    toasts: &mut ToastCenter,
    now: f32,
) {
    if badges.is_empty() {
        return;
    }
    let names = badges
        .iter()
        .map(|b| b.name)
        .collect::<Vec<_>>()
        .join("、");
    toasts.push(
        "成就解锁",
        format!("{names} · 可在「外观设置 → 成就徽章」查看"),
        NoticeKind::Reward,
        now,
    );
    if status.is_empty() {
        *status = format!("成就解锁：{names}");
    } else {
        status.push_str(&format!(" · 成就解锁：{names}"));
    }
}

/// 记录一次内置模块运行及对应彩蛋解锁
fn record_action_achievements(
    ach: &mut Achievements,
    action: &Action,
    status: &mut String,
    toasts: &mut ToastCenter,
    now: f32,
) {
    let Action::Builtin(m) = action else {
        return;
    };
    let mut newly = ach.record_module(builtin_module_id(*m));
    match m {
        BuiltinModule::Screensaver => newly.extend(ach.unlock_flag(Flag::Screensaver)),
        BuiltinModule::SplitView => newly.extend(ach.unlock_flag(Flag::SplitView)),
        _ => {}
    }
    append_badges(status, newly, toasts, now);
}

fn konami_step(step: &mut usize, code: KeyCode) -> bool {
    const SEQ: [KeyCode; 10] = [
        KeyCode::Up,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Char('b'),
        KeyCode::Char('a'),
    ];
    let norm = |c: KeyCode| match c {
        KeyCode::Char(ch) => KeyCode::Char(ch.to_ascii_lowercase()),
        other => other,
    };
    let c = norm(code);
    if c == SEQ[*step] {
        *step += 1;
        if *step == SEQ.len() {
            *step = 0;
            return true;
        }
    } else {
        *step = if c == SEQ[0] { 1 } else { 0 };
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn handle_plugin_center(
    out: &mut impl Write,
    palette: &'static Palette,
    registry: &mut Registry,
    expanded: &mut Vec<bool>,
    selected: &mut usize,
    status: &mut String,
) -> io::Result<()> {
    // 临时释放当前注册表，卸载已加载 DLL，避免 Windows 文件占用导致无法安装/卸载
    let old = std::mem::replace(registry, Registry::empty());
    drop(old);
    let result = crate::modules::plugin_center::run(out, palette);
    // 无论成功与否都重新加载，让刚安装/卸载的插件立即生效
    *registry = Registry::load();
    *expanded = vec![false; registry.categories.len()];
    *selected = 0;
    let changed = result?;
    *status = if changed {
        "插件已更新，菜单已重新加载".to_string()
    } else {
        registry
            .errors
            .first()
            .map(|e| format!("插件中心已返回，有配置错误：{e}"))
            .unwrap_or_else(|| "已返回主菜单".to_string())
    };
    Ok(())
}

pub(super) fn event_loop(
    out: &mut impl Write,
    banner: &str,
    palette: &'static Palette,
    mut registry: Registry,
) -> io::Result<()> {
    let start = Instant::now();
    // 当前生效配色：可在主菜单里手动切换，也会在「跟随封面」模式下随网易云封面自动变化
    let mut palette = palette;
    let mut follow_cover = crate::config::palette_preference().is_none();
    let mut last_cover_palette: Option<&'static Palette> = None;
    let mut cover_requested_key = String::new();
    let (cover_tx, cover_rx) = mpsc::channel::<(String, Option<&'static Palette>)>();
    let mut picker: Option<PickerState> = None;
    let mut palette_editor: Option<PaletteEditor> = None;
    // 当前终端尺寸与「需要整屏清空重绘」标记：窗口缩放/最大化后旧画面会重排，
    // 下一帧必须先 Clear 再画，否则没写到的单元格会残留错位字符。
    let mut viewport = terminal_cols_rows()?;
    let mut force_clear = true;
    let mut expanded = vec![false; registry.categories.len()];
    let mut selected = 0usize;
    let (today_month, today_day) = crate::modules::clock::local_month_day();
    let seasonal_active = color::seasonal_palette_for(today_month, today_day)
        .filter(|sp| sp.name == palette.name)
        .map(|sp| sp.name);
    let mut status = if !registry.errors.is_empty() {
        format!(
            "有 {} 处插件配置错误，详见 Config/plugins/errors.log",
            registry.errors.len()
        )
    } else if let Some(name) = seasonal_active {
        format!("今日限定配色「{name}」已自动启用 · 按 C 可切换")
    } else {
        String::new()
    };
    let mut ach = Achievements::load();
    let mut toasts = ToastCenter::new();
    let mut popup: Option<Popup> = if registry.errors.is_empty() {
        None
    } else {
        let mut lines: Vec<String> = registry
            .errors
            .iter()
            .take(8)
            .map(|e| format!("· {e}"))
            .collect();
        if registry.errors.len() > 8 {
            lines.push(format!("… 还有 {} 条，详见 Config/plugins/errors.log", registry.errors.len() - 8));
        }
        Some(Popup::new(
            "插件配置错误",
            lines,
            NoticeKind::Error,
            0.0,
        ))
    };
    if let Some(name) = seasonal_active {
        toasts.push(
            "今日限定配色",
            format!("「{name}」已自动启用 · 按 C 可切换"),
            NoticeKind::Info,
            0.0,
        );
    }
    let mut last_input = Instant::now();
    let mut konami_pos = 0usize;

    // SMTC 后台轮询当前系统播放的媒体，主循环只非阻塞地取最新快照
    let smtc = smtc::Poller::start();
    let mut now_playing: Option<NowPlaying> = None;
    // 换歌时重置横向滚动动画的计时
    let mut np_key = String::new();
    let mut np_since = Instant::now();
    // 换歌稳定判定：SMTC 在切歌瞬间可能来回抖两下，同一新 key 连续出现两次才正式切歌
    let mut pending_key: Option<(String, u32)> = None;
    // 歌词后台拉取：换歌时起线程，结果带歌曲 key 回来，只接受当前这首歌的结果
    // 结果附带网易云本地库查到的精确歌曲信息（歌曲 ID / 时长 / 开播时间戳）
    let (lyric_tx, lyric_rx) =
        mpsc::channel::<(String, Option<LyricTrack>, Option<LocalTrackInfo>)>();
    // 网易云本地库监听：同一首歌重播/循环时 SMTC 的 key 不变，靠 historyTracks.playtime
    // 的变化发现「重新开始播放」，重置兜底时钟，否则进度留在末尾导致歌词不动
    let (track_tx, track_rx) = mpsc::channel::<(String, LocalTrackInfo)>();
    let watch_gen = Arc::new(AtomicU64::new(0));
    let mut lyric_key = String::new();
    let mut lyric_state = LyricState::Idle;
    // SMTC 不提供的时长（网易云为 0）用本地库补上；手动歌词偏移（[ / ] 调 ±0.5s）
    let mut track_duration_ms: u64 = 0;
    let mut lyric_offset_ms: i64 = 0;
    // 播放进度兜底时钟（SMTC 时间轴恒为 0 的播放器用）
    let mut clock = PlaybackClock::new();
    let mut last_state = smtc::PlaybackState::Stopped;
    // WASAPI loopback 真实音频采集 + FFT 频谱，菜单右侧的迷你均衡器由它驱动
    let spectrum = audio::Spectrum::start();
    // 网易云真实进度来源：通过 CEF 调试端口读取内嵌页面进度滑块（暂停/拖动/换歌都能同步）
    let cdp = netease_cdp::ProgressPoller::start();
    let mut cdp_sample: Option<CdpProgress> = None;
    let mut cdp_tracker = CdpTracker::new();

    // 独立服务器：账号会话、登录/注册对话框、更新检查与下载
    let server_cfg: ServerConfig = server::load_config();
    let mut account: Option<Account> = server::load_account(&server_cfg);
    let mut login_dialog: Option<LoginDialog> = None;
    let mut login_seq: u64 = 0;
    let (auth_tx, auth_rx) = mpsc::channel::<AuthOutcome>();
    let (download_tx, download_rx) = mpsc::channel::<DownloadOutcome>();
    let (check_tx, check_rx) = mpsc::channel::<Result<github::UpdateCheck, github::GitHubError>>();
    let (health_tx, health_rx) = mpsc::channel::<ServerHealthOutcome>();
    let (sync_tx, sync_rx) = mpsc::channel::<Result<server::AchievementSync, String>>();
    let (leaderboard_tx, leaderboard_rx) = mpsc::channel::<Result<String, String>>();
    let (crash_tx, crash_rx) = mpsc::channel::<Result<u64, String>>();
    let (online_menu_tx, online_menu_rx) =
        mpsc::channel::<crate::online_menu::OnlineMenuEvent>();
    let _ = crate::online_menu::spawn_refresh_loop(&online_menu_tx);
    let mut checking_update = false;
    let mut downloading_version: Option<String> = None;
    let mut pending_update: Option<UpdateInfo> = None;
    let mut leaderboard_busy = false;
    let mut crash_busy = false;
    let mut server_online: Option<bool> = None;

    // 启动登录提示：未登录且没有永久禁用时，右下角常驻显示
    if account.is_none() && !crate::config::login_prompt_disabled() {
        toasts.set_login_prompt(None);
    }
    // 每次启动都访问账号服务器，检测在线状态
    let _ = spawn_health_check(&server_cfg, &health_tx);
    if let Some(acct) = account.as_ref() {
        let _ = spawn_sync_achievements(acct, &ach.stats, &sync_tx);
    }

    loop {
        // 尺寸变化后强制清屏重绘（不依赖 Resize 事件一定先到，兜底也能发现变化）
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        if expanded.len() != registry.categories.len() {
            expanded.resize(registry.categories.len(), false);
        }
        let rows = visible_rows(&registry.categories, &expanded);
        if selected >= rows.len() {
            selected = rows.len().saturating_sub(1);
        }
        let draw_time = start.elapsed().as_secs_f32();
        toasts.prune(draw_time);
        if let Some(update) = smtc.poll() {
            let new_key = update
                .as_ref()
                .map(|np| format!("{}\u{1}{}\u{1}{}", np.title, np.artist, np.album));
            let mut accept = true;
            if let (Some(key), Some(_)) = (&new_key, &update) {
                if *key != np_key && !np_key.is_empty() {
                    let hits = match &mut pending_key {
                        Some((k, n)) if k == key => {
                            *n += 1;
                            *n
                        }
                        _ => {
                            pending_key = Some((key.clone(), 1));
                            1
                        }
                    };
                    accept = hits >= 2;
                    if accept {
                        pending_key = None;
                    }
                } else {
                    pending_key = None;
                }
            } else {
                pending_key = None;
            }
            if !accept {
                // 切歌抖动中的临时快照：保持当前歌曲/歌词状态，等下一次确认
            } else {
                match (&new_key, &update) {
                (Some(key), Some(np)) => {
                    let playing = np.state == smtc::PlaybackState::Playing;
                    if *key != np_key {
                        np_key.clone_from(key);
                        np_since = Instant::now();
                        lyric_key.clone_from(key);
                        lyric_state = LyricState::Loading;
                        track_duration_ms = np.duration_ms;
                        lyric_offset_ms = 0;
                        clock.reset(key, playing);
                        // 换歌时先丢弃旧歌的 CDP 进度样本，等进度轮询线程拿到新歌样本
                        cdp_sample = None;
                        cdp_tracker.reset();
                        cover_requested_key.clear();
                        let generation = watch_gen.fetch_add(1, Ordering::SeqCst) + 1;
                        let (title, artist, album, app) = (
                            np.title.clone(),
                            np.artist.clone(),
                            np.album.clone(),
                            np.app.clone(),
                        );
                        let is_cloudmusic = is_netease_app(&app, cdp.is_available());
                        let tx = lyric_tx.clone();
                        let req_key = key.clone();
                        let _ = std::thread::Builder::new()
                            .name("phosphor-lyrics".to_string())
                            .spawn(move || {
                                // 网易云：先读本地库拿到精确 ID / 时长 / 开播时间，再按 ID 拉歌词
                                let info = if is_cloudmusic {
                                    netease::lookup(&title, &artist)
                                } else {
                                    None
                                };
                                let track = lyrics::fetch_with_id(
                                    &title,
                                    &artist,
                                    &album,
                                    info.as_ref().map(|i| i.id),
                                );
                                let _ = tx.send((req_key, track, info));
                            });
                        if is_cloudmusic {
                            // 每 0.8s 看一眼播放历史：同一首歌重新播放时 playtime / id 会变，
                            // 通知主循环把兜底时钟拉回开头（换歌后旧监听自动退出）
                            let watch_tx = track_tx.clone();
                            let watch_title = np.title.clone();
                            let watch_artist = np.artist.clone();
                            let watch_key = key.clone();
                            let watch_gen_ref = Arc::clone(&watch_gen);
                            let _ = std::thread::Builder::new()
                                .name("phosphor-netease-watch".to_string())
                                .spawn(move || {
                                    let mut last: Option<LocalTrackInfo> = None;
                                    loop {
                                        if watch_gen_ref.load(Ordering::SeqCst) != generation {
                                            break;
                                        }
                                        if let Some(info) =
                                            netease::lookup(&watch_title, &watch_artist)
                                        {
                                            match &last {
                                                None => last = Some(info),
                                                Some(prev) => {
                                                    if info.id != prev.id
                                                        || info.started_unix_ms
                                                            > prev.started_unix_ms
                                                    {
                                                        last = Some(info.clone());
                                                        if watch_tx
                                                            .send((watch_key.clone(), info))
                                                            .is_err()
                                                        {
                                                            break;
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        std::thread::sleep(Duration::from_millis(800));
                                    }
                                });
                        }
                    } else {
                        let uses_smtc_timeline = np.position_ms > 0 || np.duration_ms > 0;
                        if np.state != last_state {
                            let at_end = track_duration_ms > 0
                                && clock.position_ms() >= track_duration_ms;
                            if playing
                                && !uses_smtc_timeline
                                && (last_state == smtc::PlaybackState::Stopped || at_end)
                            {
                                // 放完/暂停在末尾后重新播放：时钟回绕到开头，避免歌词卡在末句
                                clock.reset(key, true);
                                lyric_offset_ms = 0;
                            } else {
                                clock.set_playing(playing);
                            }
                        }
                        if np.duration_ms > 0 {
                            track_duration_ms = np.duration_ms;
                        }
                        if uses_smtc_timeline {
                            clock.sync_to(np.current_position_ms(), playing);
                        }
                    }
                    last_state = np.state;
                }
                _ => {
                    if !np_key.is_empty() {
                        np_key.clear();
                        np_since = Instant::now();
                    }
                    lyric_key.clear();
                    lyric_state = LyricState::Idle;
                    track_duration_ms = 0;
                    lyric_offset_ms = 0;
                    clock.clear();
                    cdp_sample = None;
                    cdp_tracker.reset();
                    cover_requested_key.clear();
                    last_state = smtc::PlaybackState::Stopped;
                }
                }
                now_playing = update;
            }
        }
        while let Ok((key, track, info)) = lyric_rx.try_recv() {
            if key == lyric_key {
                lyric_state = match track {
                    Some(t) => LyricState::Ready(t),
                    None => LyricState::Failed,
                };
                if let Some(info) = info {
                    if info.duration_ms > 0 {
                        track_duration_ms = info.duration_ms;
                    }
                    // 用网易云记录的「本首歌开始时间」校准兜底时钟：
                    // 正在播放时能跳到中途位置；暂停很久/循环超过时长时避免卡在末尾
                    let now_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as i64)
                        .unwrap_or(0);
                    let playing = now_playing
                        .as_ref()
                        .map(|np| np.state == smtc::PlaybackState::Playing)
                        .unwrap_or(false);
                    let elapsed = initial_net_clock_ms(
                        now_ms,
                        info.started_unix_ms,
                        track_duration_ms,
                        playing,
                    );
                    clock.sync_to(elapsed, playing);
                }
            }
        }
        // 网易云重新播放同一首歌：SMTC key 没变，但本地库 playtime 变了，重置兜底时钟
        while let Ok((key, info)) = track_rx.try_recv() {
            if key == lyric_key {
                if info.duration_ms > 0 {
                    track_duration_ms = info.duration_ms;
                }
                let now_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0);
                let playing = now_playing
                    .as_ref()
                    .map(|np| np.state == smtc::PlaybackState::Playing)
                    .unwrap_or(false);
                let elapsed = initial_net_clock_ms(
                    now_ms,
                    info.started_unix_ms,
                    track_duration_ms,
                    playing,
                );
                clock.reset(&key, playing);
                clock.sync_to(elapsed, playing);
                lyric_offset_ms = 0;
            }
        }
        // 网易云 CDP 进度样本：轮询线程非阻塞送进来
        if let Some(sample) = cdp.poll() {
            cdp_sample = sample;
        }
        let audio_snapshot = spectrum.snapshot();
        let np_time = np_since.elapsed().as_secs_f32();
        let smtc_playing = now_playing
            .as_ref()
            .map(|np| np.state == smtc::PlaybackState::Playing)
            .unwrap_or(false);
        // 网易云：CDP 样本要和当前 SMTC 曲目对得上才采用（防止换歌瞬间旧样本套到新歌上）。
        // 不再依赖 SMTC 的 app 字段：新版网易云上报的 app 是 Microsoft.AutoGenerated.{GUID}，
        // 用标题匹配即可确认是同一首歌。
        let cdp_match = cdp_sample.as_ref().filter(|s| {
            s.duration_ms > 0
                && now_playing
                    .as_ref()
                    .map(|np| track_title_matches(&np.title, &s.title))
                    .unwrap_or(false)
        });
        let playing_now = cdp_match.map(|s| s.playing).unwrap_or(smtc_playing);
        if let Some(sample) = cdp_match {
            track_duration_ms = sample.duration_ms;
        }
        // 歌词进度：网易云优先用 CEF 页面进度滑块的真实进度（暂停/拖动/循环都能同步）；
        // 其它播放器用 SMTC 时间轴；都拿不到时才退回兜底时钟，再叠加手动偏移
        let cdp_pos_ms = cdp_match.map(|s| cdp_tracker.update(s));
        let raw_pos_ms = match cdp_pos_ms {
            Some(pos) => pos,
            None => match now_playing.as_ref() {
                Some(np) if np.duration_ms > 0 || np.position_ms > 0 => {
                    np.current_position_ms()
                }
                Some(_) => fallback_clock_position(
                    clock.position_ms(),
                    track_duration_ms,
                    playing_now,
                ),
                None => 0,
            },
        };
        let lyric_pos_ms = ((raw_pos_ms.min(i64::MAX as u64) as i64) as i128 + lyric_offset_ms as i128)
            .max(0)
            .min(u64::MAX as i128) as u64;

        // 专辑封面取色：当前歌曲第一次拿到封面 URL/主题色时起后台线程下载封面、统计主色，
        // 换歌后只接受当前歌曲 key 的结果；手动选定配色时不再自动覆盖。
        if let Some(sample) = cdp_match {
            let has_theme = sample.cover_url.is_some() || !sample.theme_colors.is_empty();
            if has_theme && !np_key.is_empty() && cover_requested_key != np_key {
                cover_requested_key.clone_from(&np_key);
                let key = np_key.clone();
                let url = sample.cover_url.clone();
                let theme = sample.theme_colors.clone();
                let tx = cover_tx.clone();
                let _ = std::thread::Builder::new()
                    .name("phosphor-cover".to_string())
                    .spawn(move || {
                        let palette = crate::cover::fetch_palette(url.as_deref(), &theme);
                        let _ = tx.send((key, palette));
                    });
            }
        }
        while let Ok((key, pal)) = cover_rx.try_recv() {
            if key == np_key {
                if let Some(p) = pal {
                    last_cover_palette = Some(p);
                    if follow_cover {
                        palette = p;
                    }
                }
            }
        }

        // ===== 服务器：登录/注册结果、更新检查结果、更新下载结果 =====
        while let Ok(outcome) = auth_rx.try_recv() {
            let matches = login_dialog
                .as_ref()
                .map(|d| d.seq == outcome.seq && d.pending)
                .unwrap_or(false);
            if !matches {
                continue;
            }
            let dialog = login_dialog.take().unwrap();
            match outcome.result {
                Ok(acct) => {
                    let name = acct.username.clone();
                    let saved = server::save_account(&acct).map_err(|e| e.message);
                    let _ = spawn_sync_achievements(&acct, &ach.stats, &sync_tx);
                    toasts.clear_login_prompt();
                    account = Some(acct);
                    force_clear = true;
                    status = match saved {
                        Ok(()) => format!("登录成功：{name}"),
                        Err(e) => format!("登录成功：{name}，但保存登录状态失败：{e}"),
                    };
                    toasts.push(
                        "登录成功",
                        format!("欢迎回来，{name}"),
                        NoticeKind::Success,
                        start.elapsed().as_secs_f32(),
                    );
                }
                Err(msg) => {
                    let mut dialog = dialog;
                    dialog.pending = false;
                    dialog.message = format!("失败：{msg}");
                    login_dialog = Some(dialog);
                    status.clear();
                }
            }
        }
        while let Ok(res) = check_rx.try_recv() {
            checking_update = false;
            match res {
                Ok(check) => {
                    if check.update_available {
                        if let Some(info) = check.latest {
                            let note = info.notes.lines().next().unwrap_or("").trim();
                            let note: String = if note.chars().count() > 24 {
                                format!("{}…", note.chars().take(24).collect::<String>())
                            } else {
                                note.to_string()
                            };
                            let note_part = if note.is_empty() {
                                String::new()
                            } else {
                                format!(" · {note}")
                            };
                            status = format!(
                                "发现新版本 v{}（{} 字节，GitHub Releases）{} · 按 U 下载更新",
                                info.version, info.size, note_part
                            );
                            let mut lines: Vec<String> = info
                                .notes
                                .lines()
                                .map(str::trim)
                                .filter(|l| !l.is_empty())
                                .take(6)
                                .map(str::to_string)
                                .collect();
                            if lines.is_empty() {
                                lines.push("GitHub 上发布了新的 Phosphor 版本".to_string());
                            }
                            lines.push(format!(
                                "文件：{}  ·  {:.1} MB",
                                info.asset_name,
                                info.size as f64 / (1024.0 * 1024.0)
                            ));
                            lines.push("关闭本提示后按 U 下载更新".to_string());
                            popup = Some(Popup::new(
                                format!("发现新版本 v{}", info.version),
                                lines,
                                NoticeKind::Warn,
                                start.elapsed().as_secs_f32(),
                            ));
                            pending_update = Some(info);
                        }
                    } else {
                        pending_update = None;
                        status = format!(
                            "当前已是最新版本 v{}（来自 GitHub Releases）",
                            check.current
                        );
                        toasts.push(
                            "检查更新",
                            format!("当前已是最新版本 v{}", check.current),
                            NoticeKind::Success,
                            start.elapsed().as_secs_f32(),
                        );
                    }
                }
                Err(e) => {
                    status = format!("检查更新失败：{}", e.message);
                    toasts.push(
                        "检查更新失败",
                        e.message,
                        NoticeKind::Error,
                        start.elapsed().as_secs_f32(),
                    );
                }
            }
        }
        while let Ok(out) = download_rx.try_recv() {
            let saved_version = downloading_version.take();
            match out.result {
                Ok(path) => {
                    status = format!(
                        "更新已下载：{}（关闭 Phosphor 后替换 exe 即可）",
                        path.display()
                    );
                    let msg = match saved_version {
                        Some(v) => format!("v{v} 已保存到 Config/updates，替换 exe 生效"),
                        None => "已保存到 Config/updates，替换 exe 生效".to_string(),
                    };
                    toasts.push(
                        "更新已下载",
                        msg,
                        NoticeKind::Success,
                        start.elapsed().as_secs_f32(),
                    );
                }
                Err(e) => {
                    status = format!("下载更新失败：{e}");
                    popup = Some(Popup::new(
                        "更新下载失败",
                        vec![e.clone(), "关闭本提示后按 U 重试".to_string()],
                        NoticeKind::Error,
                        start.elapsed().as_secs_f32(),
                    ));
                }
            }
        }
        while let Ok(outcome) = health_rx.try_recv() {
            let now = start.elapsed().as_secs_f32();
            match outcome {
                ServerHealthOutcome::Unconfigured => {
                    server_online = Some(false);
                    toasts.update_login_prompt_online(Some(false));
                    toasts.push(
                        "账号服务器",
                        "尚未配置服务器地址，登录与云端功能不可用",
                        NoticeKind::Warn,
                        now,
                    );
                    if status.is_empty() {
                        status = "账号服务器未配置 · 可在 Config/server.json 设置".to_string();
                    }
                }
                ServerHealthOutcome::Online(info) => {
                    server_online = Some(true);
                    toasts.update_login_prompt_online(Some(true));
                    toasts.push(
                        "账号服务器在线",
                        format!(
                            "{} v{} · 登录 / 排行榜 / 崩溃上报可用",
                            info.name, info.version
                        ),
                        NoticeKind::Success,
                        now,
                    );
                }
                ServerHealthOutcome::Offline(msg) => {
                    server_online = Some(false);
                    toasts.update_login_prompt_online(Some(false));
                    toasts.push("账号服务器离线", msg, NoticeKind::Warn, now);
                    if status.is_empty() {
                        status = "账号服务器离线 · 云端功能暂不可用".to_string();
                    }
                }
            }
        }
        while let Ok(res) = sync_rx.try_recv() {
            let now = start.elapsed().as_secs_f32();
            match res {
                Ok(s) => toasts.push(
                    "成就已同步",
                    format!(
                        "{} 分 · 排名 #{} / {} 位玩家",
                        s.score, s.rank, s.total_players
                    ),
                    NoticeKind::Success,
                    now,
                ),
                Err(e) => {
                    if server_online != Some(false) {
                        toasts.push("成就同步失败", e, NoticeKind::Error, now);
                    }
                }
            }
        }
        while let Ok(res) = leaderboard_rx.try_recv() {
            leaderboard_busy = false;
            let now = start.elapsed().as_secs_f32();
            match res {
                Ok(page) => {
                    status = "成就排行榜已加载".to_string();
                    crate::modules::text_viewer::run(out, palette, "成就排行榜", &page)?;
                    force_clear = true;
                    last_input = Instant::now();
                }
                Err(e) => {
                    status = format!("获取排行榜失败：{e}");
                    toasts.push("获取排行榜失败", e, NoticeKind::Error, now);
                }
            }
        }
        while let Ok(event) = online_menu_rx.try_recv() {
            let now = start.elapsed().as_secs_f32();
            match event {
                crate::online_menu::OnlineMenuEvent::Data(data) => {
                    crate::online_menu::apply_to_registry(&mut registry, &data);
                    if expanded.len() != registry.categories.len() {
                        expanded.resize(registry.categories.len(), false);
                    }
                    let rows_len = visible_rows(&registry.categories, &expanded).len();
                    if selected >= rows_len {
                        selected = rows_len.saturating_sub(1);
                    }
                    status = "在线服务菜单已从服务器更新".to_string();
                    toasts.push(
                        "在线服务已更新",
                        format!("已同步服务器配置 · {} 个入口", data.items.len()),
                        NoticeKind::Success,
                        now,
                    );
                    force_clear = true;
                    last_input = Instant::now();
                }
                crate::online_menu::OnlineMenuEvent::Notice(notice) => {
                    toasts.push("在线服务菜单", notice, NoticeKind::Warn, now);
                }
            }
        }
        while let Ok(res) = crash_rx.try_recv() {
            crash_busy = false;
            let now = start.elapsed().as_secs_f32();
            match res {
                Ok(id) => {
                    status = format!("崩溃日志已上报（编号 #{id}）");
                    toasts.push(
                        "崩溃上报成功",
                        format!("已上传到账号服务器 · 编号 #{id}"),
                        NoticeKind::Success,
                        now,
                    );
                }
                Err(e) => {
                    status = format!("崩溃上报失败：{e}");
                    toasts.push("崩溃上报失败", e, NoticeKind::Error, now);
                }
            }
        }

        // ===== 闲置 1 分钟自动进入屏保轮播（任意键返回） =====
        if login_dialog.is_none()
            && picker.is_none()
            && palette_editor.is_none()
            && popup.is_none()
            && !toasts.has_login_prompt()
            && last_input.elapsed() >= Duration::from_secs(60)
        {
            status.clear();
            let mut newly = ach.record_module("screensaver");
            newly.extend(ach.unlock_flag(Flag::Screensaver));
            append_badges(
                &mut status,
                newly,
                &mut toasts,
                start.elapsed().as_secs_f32(),
            );
            crate::modules::screensaver::run(out, palette, &spectrum)?;
            last_input = Instant::now();
            force_clear = true;
            if status.is_empty() {
                status = "已退出屏保".to_string();
            } else {
                status.push_str(" · 已退出屏保");
            }
            continue;
        }

        if let Some(dialog) = login_dialog.as_ref() {
            draw_login_screen(
                out,
                palette,
                &server_cfg.url,
                dialog,
                draw_time,
                viewport.0,
                viewport.1,
                force_clear,
            )?;
        } else if let Some(editor) = palette_editor.as_ref() {
            draw_palette_editor(
                out,
                editor,
                palette,
                draw_time,
                viewport.0,
                viewport.1,
                force_clear,
            )?;
        } else if let Some(state) = picker {
            draw_palette_picker(
                out,
                palette,
                state.selected,
                last_cover_palette,
                follow_cover,
                draw_time,
                viewport.0,
                viewport.1,
                force_clear,
            )?;
        } else {
            draw(
                out,
                banner,
                palette,
                &registry.categories,
                &registry,
                &rows,
                &expanded,
                selected,
                &status,
                now_playing.as_ref(),
                np_time,
                &lyric_state,
                lyric_pos_ms,
                track_duration_ms,
                &audio_snapshot,
                draw_time,
                viewport.0,
                viewport.1,
                force_clear,
                pending_update.is_some(),
                &toasts,
                popup.as_ref(),
            )?;
        }
        force_clear = false;

        // 约 30fps 重绘动画；有事件就把当前积压的事件一起处理完（拖动改窗口时会连发很多 Resize）
        if event::poll(Duration::from_millis(33))? {
            loop {
                match event::read()? {
                    Event::Resize(c, r) => {
                        let next = ((c as usize).max(1), (r as usize).max(1));
                        if next != viewport {
                            viewport = next;
                            force_clear = true;
                        }
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        last_input = Instant::now();
                        if let Some(active) = popup.take() {
                            if matches!(
                                key.code,
                                KeyCode::Enter
                                    | KeyCode::Esc
                                    | KeyCode::Char(' ')
                                    | KeyCode::Char('q')
                                    | KeyCode::Char('Q')
                            ) {
                                force_clear = true;
                            } else {
                                popup = Some(active);
                            }
                        } else {
                        // 启动登录提示：Y 进登录、N 关闭、P 永久不再显示
                        if login_dialog.is_none()
                            && picker.is_none()
                            && palette_editor.is_none()
                            && toasts.has_login_prompt() {
                            if let KeyCode::Char(c) = key.code {
                                match c.to_ascii_lowercase() {
                                    'y' => {
                                        toasts.clear_login_prompt();
                                        let prefill = account.as_ref().map(|a| a.username.clone());
                                        login_dialog = Some(LoginDialog::new(prefill.as_deref()));
                                        status = "请登录账号（登录后可查看排行榜、上报崩溃）".to_string();
                                        force_clear = true;
                                        continue;
                                    }
                                    'n' => {
                                        toasts.clear_login_prompt();
                                        status = "已关闭启动登录提示（本次运行不再显示）".to_string();
                                        force_clear = true;
                                        continue;
                                    }
                                    'p' => {
                                        toasts.clear_login_prompt();
                                        status = match crate::config::set_login_prompt_disabled(true) {
                                            Ok(()) => "已永久关闭启动登录提示".to_string(),
                                            Err(e) => format!("保存登录提示设置失败：{e}"),
                                        };
                                        let now = start.elapsed().as_secs_f32();
                                        toasts.push("登录提示", status.clone(), NoticeKind::Info, now);
                                        force_clear = true;
                                        continue;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        if login_dialog.is_none()
                            && picker.is_none()
                            && palette_editor.is_none()
                            && konami_step(&mut konami_pos, key.code)
                        {
                            follow_cover = false;
                            palette = &color::HIDDEN_PALETTE;
                            status = "隐藏主题已解锁：彩虹过载".to_string();
                            let now = start.elapsed().as_secs_f32();
                            let newly = ach.unlock_flag(Flag::Konami);
                            append_badges(&mut status, newly, &mut toasts, now);
                            popup = Some(Popup::new(
                                "隐藏彩蛋解锁",
                                vec![
                                    "隐藏配色「隐藏·彩虹过载」已启用".to_string(),
                                ],
                                NoticeKind::Reward,
                                now,
                            ));
                            force_clear = true;
                        }
                        if let Some(mut dialog) = login_dialog.take() {
                            match key.code {
                                KeyCode::Esc => {
                                    login_dialog = None;
                                    force_clear = true;
                                    status = "已取消登录".to_string();
                                }
                                KeyCode::Tab | KeyCode::Up | KeyCode::Down => {
                                    dialog.focus = match dialog.focus {
                                        LoginFocus::Username => LoginFocus::Password,
                                        LoginFocus::Password => LoginFocus::Username,
                                    };
                                    login_dialog = Some(dialog);
                                }
                                KeyCode::F(2) => {
                                    if !dialog.pending {
                                        dialog.mode = dialog.mode.toggle();
                                        dialog.message.clear();
                                    }
                                    login_dialog = Some(dialog);
                                }
                                KeyCode::Backspace => {
                                    if !dialog.pending {
                                        match dialog.focus {
                                            LoginFocus::Username => {
                                                dialog.username.pop();
                                            }
                                            LoginFocus::Password => {
                                                dialog.password.pop();
                                            }
                                        }
                                        dialog.message.clear();
                                    }
                                    login_dialog = Some(dialog);
                                }
                                KeyCode::Char(c)
                                    if !dialog.pending
                                        && !key.modifiers.contains(KeyModifiers::CONTROL)
                                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                                {
                                    match dialog.focus {
                                        LoginFocus::Username => {
                                            if dialog.username.chars().count() < 24
                                                && (c.is_ascii_alphanumeric()
                                                    || c == '_'
                                                    || c == '-')
                                            {
                                                dialog.username.push(c);
                                                dialog.message.clear();
                                            }
                                        }
                                        LoginFocus::Password => {
                                            if dialog.password.chars().count() < 128
                                                && !c.is_control()
                                            {
                                                dialog.password.push(c);
                                                dialog.message.clear();
                                            }
                                        }
                                    }
                                    login_dialog = Some(dialog);
                                }
                                KeyCode::Enter => {
                                    if dialog.pending {
                                        login_dialog = Some(dialog);
                                    } else {
                                        let username = dialog.username.trim().to_string();
                                        let password = dialog.password.clone();
                                        if username.is_empty() {
                                            dialog.message = "请输入用户名".into();
                                        } else if username.len() < 3 {
                                            dialog.message =
                                                "用户名至少 3 个字符（字母、数字、_、-）".into();
                                        } else if password.len() < 6 {
                                            dialog.message = "密码至少 6 个字符".into();
                                        } else {
                                            login_seq = login_seq.wrapping_add(1);
                                            dialog.seq = login_seq;
                                            dialog.pending = true;
                                            dialog.message = "正在连接服务器…".into();
                                            let cfg = server_cfg.clone();
                                            let mode = dialog.mode;
                                            let tx = auth_tx.clone();
                                            let seq = login_seq;
                                            let spawn = std::thread::Builder::new()
                                                .name("phosphor-auth".into())
                                                .spawn(move || {
                                                    let result = match mode {
                                                        AuthMode::Login => {
                                                            server::login(&cfg, &username, &password)
                                                        }
                                                        AuthMode::Register => server::register(
                                                            &cfg, &username, &password,
                                                        ),
                                                    }
                                                    .map_err(|e| e.message);
                                                    let _ = tx.send(AuthOutcome { seq, result });
                                                });
                                            if spawn.is_err() {
                                                dialog.pending = false;
                                                dialog.message = "无法启动登录线程".into();
                                            }
                                        }
                                        login_dialog = Some(dialog);
                                    }
                                }
                                _ => login_dialog = Some(dialog),
                            }
                        } else if let Some(mut editor) = palette_editor.take() {
                            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                            let mut keep = true;
                            let mut try_save = false;
                            match key.code {
                                KeyCode::Esc => {
                                    keep = false;
                                    status = "已取消自定义配色".to_string();
                                }
                                KeyCode::Char('s') | KeyCode::Char('S') if ctrl => {
                                    try_save = true;
                                }
                                KeyCode::Up => editor.move_row(-1),
                                KeyCode::Down => editor.move_row(1),
                                KeyCode::Tab => editor.cycle_channel(1),
                                KeyCode::BackTab => editor.cycle_channel(-1),
                                KeyCode::Left => {
                                    editor.adjust_channel(if shift { -16 } else { -1 });
                                }
                                KeyCode::Right => {
                                    editor.adjust_channel(if shift { 16 } else { 1 });
                                }
                                KeyCode::Enter => {
                                    if editor.row == PaletteEditor::SAVE_ROW {
                                        try_save = true;
                                    } else if editor.row == 0 {
                                        editor.row = 1;
                                    } else if editor.row < 3 {
                                        editor.row += 1;
                                    } else {
                                        editor.row = PaletteEditor::SAVE_ROW;
                                    }
                                }
                                KeyCode::Backspace => editor.backspace_name(),
                                KeyCode::Char(ch) if !ctrl => {
                                    if editor.row == 0 {
                                        editor.push_name_char(ch);
                                    } else if (1..=3).contains(&editor.row) {
                                        match ch {
                                            'r' | 'R' => editor.channel = 0,
                                            'g' | 'G' => editor.channel = 1,
                                            'b' | 'B' => editor.channel = 2,
                                            '+' | '=' => {
                                                editor.adjust_channel(if shift { 16 } else { 1 })
                                            }
                                            '-' | '_' => {
                                                editor.adjust_channel(if shift { -16 } else { -1 })
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                _ => {}
                            }
                            if try_save {
                                let result = match editor.edit_index {
                                    Some(idx) => color::update_custom_palette(
                                        idx,
                                        &editor.name,
                                        editor.current_stops(),
                                    ),
                                    None => color::create_custom_palette(
                                        &editor.name,
                                        editor.current_stops(),
                                    ),
                                };
                                match result {
                                    Ok(p) => {
                                        follow_cover = false;
                                        palette = p;
                                        let pref = crate::config::set_palette_preference(p.name);
                                        status = match pref {
                                            Ok(()) => format!("当前配色：{}", p.name),
                                            Err(e) => format!("当前配色：{}（保存默认配色失败：{e}）", p.name),
                                        };
                                        let now = start.elapsed().as_secs_f32();
                                        toasts.push(
                                            "配色工坊",
                                            format!("已保存并应用：{}", p.name),
                                            NoticeKind::Reward,
                                            now,
                                        );
                                        picker = None;
                                        keep = false;
                                    }
                                    Err(err) => {
                                        editor.error = err;
                                    }
                                }
                            }
                            if keep {
                                palette_editor = Some(editor);
                            } else {
                                force_clear = true;
                            }
                        } else if let Some(mut state) = picker {
                            let items = picker_items();
                            let count = items.len();
                            if state.selected >= count {
                                state.selected = count.saturating_sub(1);
                            }
                            let selected_item = items
                                .get(state.selected)
                                .copied()
                                .unwrap_or(PickerItem::NewCustom);
                            let open_new_editor = |state: PickerState,
                                                   seed: &'static Palette,
                                                   palette_editor: &mut Option<PaletteEditor>| {
                                let stops = PaletteEditor::sample_three_stops(seed.stops);
                                *palette_editor = Some(PaletteEditor::new(
                                    None,
                                    color::next_custom_palette_name(),
                                    stops,
                                ));
                                Some(state)
                            };
                            match key.code {
                                KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('k') => {
                                    state.selected = if state.selected == 0 {
                                        count - 1
                                    } else {
                                        state.selected - 1
                                    };
                                    picker = Some(state);
                                }
                                KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('j') => {
                                    state.selected = (state.selected + 1) % count;
                                    picker = Some(state);
                                }
                                KeyCode::Char('n') | KeyCode::Char('N') => {
                                    let seed = match selected_item {
                                        PickerItem::Palette { palette: p, .. } => p,
                                        _ => palette,
                                    };
                                    picker = open_new_editor(state, seed, &mut palette_editor);
                                    force_clear = true;
                                }
                                KeyCode::Char('e') | KeyCode::Char('E') => {
                                    if let PickerItem::Palette {
                                        palette: p,
                                        custom_index: Some(idx),
                                    } = selected_item
                                    {
                                        let stops = PaletteEditor::sample_three_stops(p.stops);
                                        palette_editor = Some(PaletteEditor::new(
                                            Some(idx),
                                            p.name.to_string(),
                                            stops,
                                        ));
                                        picker = Some(state);
                                        force_clear = true;
                                    } else {
                                        picker = Some(state);
                                    }
                                }
                                KeyCode::Char('d') | KeyCode::Char('D') => {
                                    if let PickerItem::Palette {
                                        palette: p,
                                        custom_index: Some(idx),
                                    } = selected_item
                                    {
                                        match color::delete_custom_palette(idx) {
                                            Ok(()) => {
                                                let was_current =
                                                    !follow_cover && palette.name == p.name;
                                                if was_current {
                                                    palette = &color::PALETTES[0];
                                                    let _ = crate::config::set_palette_preference(
                                                        palette.name,
                                                    );
                                                    status = format!("当前配色：{}", palette.name);
                                                }
                                                let new_count = picker_items().len();
                                                state.selected =
                                                    state.selected.min(new_count.saturating_sub(1));
                                                let now = start.elapsed().as_secs_f32();
                                                toasts.push(
                                                    "自定义配色",
                                                    format!("已删除：{}", p.name),
                                                    NoticeKind::Info,
                                                    now,
                                                );
                                                picker = Some(state);
                                                force_clear = true;
                                            }
                                            Err(e) => {
                                                let now = start.elapsed().as_secs_f32();
                                                toasts.push(
                                                    "删除失败",
                                                    e,
                                                    NoticeKind::Error,
                                                    now,
                                                );
                                                picker = Some(state);
                                            }
                                        }
                                    } else {
                                        picker = Some(state);
                                    }
                                }
                                KeyCode::Enter | KeyCode::Char(' ') => match selected_item {
                                    PickerItem::NewCustom => {
                                        picker = open_new_editor(
                                            state,
                                            palette,
                                            &mut palette_editor,
                                        );
                                        force_clear = true;
                                    }
                                    PickerItem::FollowCover => {
                                        follow_cover = true;
                                        if let Some(p) = last_cover_palette {
                                            palette = p;
                                            status = format!("配色：跟随封面（{}）", palette.name);
                                        } else {
                                            status = "配色：跟随封面，播放歌曲时自动取封面主色"
                                                .to_string();
                                        }
                                        let _ = crate::config::set_palette_preference("random");
                                        picker = None;
                                        toasts.push(
                                            "配色已切换",
                                            status.clone(),
                                            NoticeKind::Info,
                                            start.elapsed().as_secs_f32(),
                                        );
                                        force_clear = true;
                                    }
                                    PickerItem::Palette {
                                        palette: chosen,
                                        custom_index: _,
                                    } => {
                                        follow_cover = false;
                                        palette = chosen;
                                        status = match crate::config::set_palette_preference(
                                            chosen.name,
                                        ) {
                                            Ok(()) => format!("当前配色：{}", chosen.name),
                                            Err(e) => format!(
                                                "当前配色：{}（保存默认配色失败：{e}）",
                                                chosen.name
                                            ),
                                        };
                                        picker = None;
                                        toasts.push(
                                            "配色已切换",
                                            status.clone(),
                                            NoticeKind::Info,
                                            start.elapsed().as_secs_f32(),
                                        );
                                        force_clear = true;
                                    }
                                },
                                KeyCode::Esc
                                | KeyCode::Char('q')
                                | KeyCode::Char('Q')
                                | KeyCode::Char('c')
                                | KeyCode::Char('C')
                                | KeyCode::Left
                                | KeyCode::Char('h') => {
                                    picker = None;
                                    force_clear = true;
                                    status.clear();
                                }
                                _ => picker = Some(state),
                            }
                        } else if matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
                            // 主菜单里按 C 随时调出配色选择器
                            picker = Some(PickerState {
                                selected: current_picker_index(follow_cover, palette),
                            });
                            status.clear();
                            force_clear = true;
                        } else if let Some(action) =
                            registry.hotkey_for(&key.code).map(|h| h.action.clone())
                        {
                            status.clear();
                            if matches!(action, Action::PalettePicker) {
                                picker = Some(PickerState {
                                    selected: current_picker_index(follow_cover, palette),
                                });
                            } else if matches!(action, Action::PluginCenter) {
                                handle_plugin_center(
                                    out,
                                    palette,
                                    &mut registry,
                                    &mut expanded,
                                    &mut selected,
                                    &mut status,
                                )?;
                            } else if !handle_online_action(
                                &action,
                                &mut account,
                                &mut login_dialog,
                                &mut checking_update,
                                &check_tx,
                                &ach,
                                &leaderboard_tx,
                                &crash_tx,
                                &mut leaderboard_busy,
                                &mut crash_busy,
                                &mut status,
                                &mut toasts,
                                start.elapsed().as_secs_f32(),
                            ) {
                                execute_action(&action, out, palette, &registry, &spectrum, &mut status)?;
                                record_action_achievements(
                                    &mut ach,
                                    &action,
                                    &mut status,
                                    &mut toasts,
                                    start.elapsed().as_secs_f32(),
                                );
                                last_input = Instant::now();
                            }
                            force_clear = true;
                        } else {
                            match key.code {
                                KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('k') => {
                                    selected = if selected == 0 {
                                        rows.len() - 1
                                    } else {
                                        selected - 1
                                    };
                                    status.clear();
                                }
                                KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('j') => {
                                    selected = (selected + 1) % rows.len();
                                    status.clear();
                                }
                                KeyCode::Enter
                                | KeyCode::Char(' ')
                                | KeyCode::Right
                                | KeyCode::Char('l') => match rows[selected] {
                                    Row::Category(ci) => {
                                        expanded[ci] = !expanded[ci];
                                        status.clear();
                                    }
                                    Row::Item(ci, ii) => {
                                        let action = registry.categories[ci].items[ii].action.clone();
                                        status.clear();
                                        if matches!(action, Action::PalettePicker) {
                                            picker = Some(PickerState {
                                                selected: current_picker_index(
                                                    follow_cover, palette,
                                                ),
                                            });
                                        } else if matches!(action, Action::PluginCenter) {
                                            handle_plugin_center(
                                                out,
                                                palette,
                                                &mut registry,
                                                &mut expanded,
                                                &mut selected,
                                                &mut status,
                                            )?;
                                        } else if !handle_online_action(
                                            &action,
                                            &mut account,
                                            &mut login_dialog,
                                            &mut checking_update,
                                            &check_tx,
                                            &ach,
                                            &leaderboard_tx,
                                            &crash_tx,
                                            &mut leaderboard_busy,
                                            &mut crash_busy,
                                            &mut status,
                                            &mut toasts,
                                            start.elapsed().as_secs_f32(),
                                        ) {
                                            execute_action(
                                                &action,
                                                out,
                                                palette,
                                                &registry,
                                                &spectrum,
                                                &mut status,
                                            )?;
                                            record_action_achievements(
                                                &mut ach,
                                                &action,
                                                &mut status,
                                                &mut toasts,
                                                start.elapsed().as_secs_f32(),
                                            );
                                            last_input = Instant::now();
                                        }
                                        force_clear = true;
                                    }
                                    Row::Quit => return Ok(()),
                                },
                                KeyCode::Left | KeyCode::Char('h') => {
                                    match rows[selected] {
                                        Row::Category(ci) => {
                                            expanded[ci] = false;
                                        }
                                        Row::Item(ci, _) => {
                                            expanded[ci] = false;
                                            if let Some(pos) = rows.iter().position(|r| {
                                                matches!(r, Row::Category(c) if *c == ci)
                                            }) {
                                                selected = pos;
                                            }
                                        }
                                        Row::Quit => {}
                                    }
                                    status.clear();
                                }
                                // 歌词对不上时手动微调：按 0.5 秒步进提前/延后，反斜杠重置
                                KeyCode::Char('[') => {
                                    lyric_offset_ms -= 500;
                                    status = format!(
                                        "歌词偏移 {}  （[ 提前 / ] 延后 / \\ 重置）",
                                        fmt_offset(lyric_offset_ms)
                                    );
                                }
                                KeyCode::Char(']') => {
                                    lyric_offset_ms += 500;
                                    status = format!(
                                        "歌词偏移 {}  （[ 提前 / ] 延后 / \\ 重置）",
                                        fmt_offset(lyric_offset_ms)
                                    );
                                }
                                KeyCode::Char('\\') => {
                                    lyric_offset_ms = 0;
                                    status = "歌词偏移已重置".to_string();
                                }
                                KeyCode::Char('?') => {
                                    let mut lines = vec![
                                        "↑ ↓ / W S    移动选择".to_string(),
                                        "Enter / →    展开分类 / 打开模块".to_string(),
                                        "← / Space    收起分类".to_string(),
                                        "C            切换配色 / 打开配色工坊".to_string(),
                                        "U            下载已发现的新版本".to_string(),
                                        "Y / N / P    启动登录提示：登录 / 关闭 / 永久不显示".to_string(),
                                        "Q / Esc      退出 Phosphor".to_string(),
                                        "无操作 60 秒自动进入闲置屏保".to_string(),
                                    ];
                                    if registry.hotkeys.is_empty() {
                                        lines.push("当前没有插件热键".to_string());
                                    } else {
                                        lines.push("插件热键：".to_string());
                                        for h in registry.hotkeys.iter().take(5) {
                                            lines.push(format!("  {}  {}", h.key, h.name));
                                        }
                                        if registry.hotkeys.len() > 5 {
                                            lines.push(format!(
                                                "  … 还有 {} 个热键",
                                                registry.hotkeys.len() - 5
                                            ));
                                        }
                                    }
                                    popup = Some(Popup::new(
                                        "快捷键与帮助",
                                        lines,
                                        NoticeKind::Info,
                                        start.elapsed().as_secs_f32(),
                                    ));
                                    status.clear();
                                    force_clear = true;
                                }
                                KeyCode::Char('u') | KeyCode::Char('U') => {
                                    if let Some(info) = pending_update.clone() {
                                        if downloading_version.is_some() {
                                            status = "更新正在下载中…".to_string();
                                        } else {
                                            downloading_version = Some(info.version.clone());
                                            status = format!(
                                                "正在从 GitHub 下载更新 v{}…",
                                                info.version
                                            );
                                            let tx = download_tx.clone();
                                            let dest = crate::config::config_dir()
                                                .map(|d| d.join("updates"))
                                                .unwrap_or_else(|| std::path::PathBuf::from("updates"));
                                            let spawn = std::thread::Builder::new()
                                                .name("phosphor-update-download".into())
                                                .spawn(move || {
                                                    let result = github::download_update(&info, &dest)
                                                        .map_err(|e| e.message);
                                                    let _ = tx.send(DownloadOutcome { result });
                                                });
                                            if spawn.is_err() {
                                                downloading_version = None;
                                                status = "无法启动下载线程".to_string();
                                            }
                                        }
                                    } else if checking_update {
                                        status = "正在从 GitHub 检查更新…".to_string();
                                    } else {
                                        status = "没有可用更新，请先检查更新".to_string();
                                    }
                                }
                                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                                    return Ok(());
                                }
                                _ => {}
                            }
                        }
                        }
                    }
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }
}
