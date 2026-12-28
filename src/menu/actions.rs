use std::io::{self, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, MoveTo};
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::style::{Print, ResetColor};
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use crossterm::queue;

use crate::audio;
use crate::color::Palette;
use crate::github;
use crate::plugins::{Action, BuiltinModule, Registry};
use crate::server::{self, Account};
use crate::ui::{queue_clear_screen, terminal_cols_rows};

use super::notify::{NoticeKind, ToastCenter};
use super::state::{
    LoginDialog, read_crash_log, spawn_crash_report, spawn_leaderboard, spawn_update_check,
};

/// 执行菜单项/插件热键对应的动作；Builtin/Text 占满屏幕运行，Command 临时退出菜单执行
pub(super) fn execute_action(
    action: &Action,
    out: &mut impl Write,
    palette: &Palette,
    registry: &Registry,
    spectrum: &audio::Spectrum,
    status: &mut String,
) -> io::Result<()> {
    match action {
        Action::Builtin(BuiltinModule::MusicSpectrum) => {
            status.clear();
            crate::modules::music_spectrum::run(out, palette, spectrum)?;
        }
        Action::Builtin(BuiltinModule::Render3d) => {
            status.clear();
            crate::modules::render3d::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::FallingSand) => {
            status.clear();
            crate::modules::falling_sand::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::Hyperdrive) => {
            status.clear();
            crate::modules::hyperdrive::run(out, palette, spectrum)?;
        }
        Action::Builtin(BuiltinModule::CyberEye) => {
            status.clear();
            crate::modules::cyber_eye::run(out, palette, spectrum)?;
        }
        Action::Builtin(BuiltinModule::SysMonitor) => {
            status.clear();
            crate::modules::sysmon::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::MatrixRain) => {
            status.clear();
            crate::modules::matrix_rain::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::Clock) => {
            status.clear();
            crate::modules::clock::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::Wireframe) => {
            status.clear();
            crate::modules::wireframe::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::CodeStream) => {
            status.clear();
            crate::modules::code_stream::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::NeonCity) => {
            status.clear();
            crate::modules::neon_city::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::Lenia) => {
            status.clear();
            crate::modules::lenia::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::ImageArt) => {
            status.clear();
            crate::modules::image_art::run(out, palette)?;
        }
        Action::Builtin(BuiltinModule::SplitView) => {
            status.clear();
            crate::modules::split_view::run(out, palette, spectrum)?;
        }
        Action::Builtin(BuiltinModule::Screensaver) => {
            status.clear();
            crate::modules::screensaver::run(out, palette, spectrum)?;
        }
        Action::Text { title, content } => {
            status.clear();
            crate::modules::text_viewer::run(out, palette, title, content)?;
        }
        Action::Command { command } => {
            *status = crate::plugins::exec::run_command(out, palette, command)?;
        }
        Action::Url { url } => {
            *status = match crate::plugins::exec::open_url(url) {
                Ok(()) => format!("已在默认浏览器打开：{url}"),
                Err(e) => format!("打开链接失败：{e}"),
            };
        }
        Action::PalettePicker => {
            *status = "在主菜单按 C 打开配色方案".to_string();
        }
        Action::Dll { plugin, action } => {
            *status = registry.invoke_dll(*plugin, action);
        }
        Action::DllModule { plugin, action } => {
            *status = run_dll_module(out, palette, registry, *plugin, action)?;
        }
        Action::ServerLogin => {
            *status = "请在主菜单选择「账号登录」".to_string();
        }
        Action::ServerLogout => {
            *status = "请在主菜单选择「退出登录」".to_string();
        }
        Action::CheckUpdate => {
            *status = "请在主菜单选择「检查更新」".to_string();
        }
        Action::PluginCenter => {
            *status = "请在主菜单选择「插件中心」".to_string();
        }
        Action::Achievements => {
            status.clear();
            let view = crate::achievements::Achievements::load();
            crate::modules::text_viewer::run(
                out,
                palette,
                "成就与彩蛋",
                &view.render_page(),
            )?;
        }
        Action::Leaderboard => {
            *status = "请在主菜单选择「成就排行榜」".to_string();
        }
        Action::CrashReport => {
            *status = "请在主菜单选择「崩溃上报」".to_string();
        }
    }
    Ok(())
}

/// 处理内置的在线动作（账号登录、退出登录、GitHub 检查更新）；返回 true 表示已处理，调用方不必再执行 execute_action。
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_online_action(
    action: &Action,
    account: &mut Option<Account>,
    login_dialog: &mut Option<LoginDialog>,
    checking_update: &mut bool,
    check_tx: &mpsc::Sender<Result<github::UpdateCheck, github::GitHubError>>,
    ach: &crate::achievements::Achievements,
    leaderboard_tx: &mpsc::Sender<Result<String, String>>,
    crash_tx: &mpsc::Sender<Result<u64, String>>,
    leaderboard_busy: &mut bool,
    crash_busy: &mut bool,
    status: &mut String,
    toasts: &mut ToastCenter,
    now: f32,
) -> bool {
    match action {
        Action::ServerLogin => {
            let prefill = account.as_ref().map(|a| a.username.clone());
            *login_dialog = Some(LoginDialog::new(prefill.as_deref()));
            status.clear();
            true
        }
        Action::ServerLogout => {
            if let Some(acct) = account.take() {
                server::clear_account();
                *status = "已退出登录".to_string();
                toasts.push("退出登录", "已安全退出当前账号", NoticeKind::Info, now);
                // 通知服务器吊销令牌，失败也不影响本机退出
                let _ = std::thread::Builder::new()
                    .name("phosphor-logout".into())
                    .spawn(move || {
                        let _ = server::logout(&acct);
                    });
            } else {
                *status = "当前没有登录账号".to_string();
            }
            true
        }
        Action::CheckUpdate => {
            // 更新走 GitHub Releases，不需要登录 Phosphor 服务器
            if *checking_update {
                *status = "正在从 GitHub 检查更新…".to_string();
            } else if spawn_update_check(check_tx) {
                *checking_update = true;
                *status = "正在从 GitHub 检查更新…".to_string();
            } else {
                *status = "无法启动更新检查线程".to_string();
            }
            true
        }
        Action::Leaderboard => {
            let Some(acct) = account.as_ref() else {
                *status = "请先登录账号后再查看成就排行榜".to_string();
                toasts.push(
                    "需要登录账号",
                    "成就排行榜需要登录账号，可按 Y 快速登录",
                    NoticeKind::Warn,
                    now,
                );
                return true;
            };
            if *leaderboard_busy {
                *status = "正在同步成就并获取排行榜…".to_string();
            } else if spawn_leaderboard(acct, &ach.stats, leaderboard_tx) {
                *leaderboard_busy = true;
                *status = "正在同步成就并获取排行榜…".to_string();
            } else {
                *status = "无法启动排行榜线程".to_string();
            }
            true
        }
        Action::CrashReport => {
            let Some(acct) = account.as_ref() else {
                *status = "请先登录账号后再使用崩溃上报".to_string();
                toasts.push(
                    "需要登录账号",
                    "崩溃上报需要登录账号，可按 Y 快速登录",
                    NoticeKind::Warn,
                    now,
                );
                return true;
            };
            if *crash_busy {
                *status = "正在上报崩溃日志…".to_string();
            } else if let Some((message, body)) = read_crash_log(40_000) {
                if spawn_crash_report(acct, message, body, crash_tx) {
                    *crash_busy = true;
                    *status = "正在上报崩溃日志…".to_string();
                } else {
                    *status = "无法启动崩溃上报线程".to_string();
                }
            } else {
                *status = "暂无本地崩溃日志；登录状态下崩溃会自动上报".to_string();
                toasts.push(
                    "崩溃上报",
                    "暂无本地崩溃日志（登录状态下崩溃会自动上报）",
                    NoticeKind::Info,
                    now,
                );
            }
            true
        }
        _ => false,
    }
}

/// 运行 DLL 自定义模块：插件每帧返回完整 ANSI 画面，宿主负责同步刷新、清屏时机和事件转发。
/// 返回的字符串是结束后要显示在菜单底栏的提示（正常退出为空）。
pub(super) fn run_dll_module(
    out: &mut impl Write,
    palette: &Palette,
    registry: &Registry,
    plugin: usize,
    action_id: &str,
) -> io::Result<String> {
    let result = run_dll_module_inner(out, palette, registry, plugin, action_id);
    registry.close_dll_module(plugin, action_id);
    let _ = queue!(out, Hide);
    result
}

fn run_dll_module_inner(
    out: &mut impl Write,
    palette: &Palette,
    registry: &Registry,
    plugin: usize,
    action_id: &str,
) -> io::Result<String> {
    let start = Instant::now();
    let mut viewport = terminal_cols_rows()?;
    let mut force_clear = true;
    let mut status_msg = String::new();

    'frames: loop {
        // 窗口尺寸变化后同步给插件并清屏重绘；不每帧清屏，避免闪烁
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
            let ev = serde_json::json!({
                "type": "resize",
                "cols": viewport.0,
                "rows": viewport.1,
            })
            .to_string();
            if let Ok(code) = registry.event_dll_module(plugin, action_id, &ev) {
                if code != 0 {
                    break;
                }
            }
        }

        let ctx = module_context_json(
            registry,
            plugin,
            action_id,
            palette,
            viewport.0,
            viewport.1,
            start.elapsed().as_millis() as u64,
        )
        .to_string();
        let frame = match registry.render_dll_module(plugin, action_id, &ctx) {
            Ok(frame) => frame,
            Err(e) => {
                status_msg = e;
                break;
            }
        };

        // 与主菜单相同：整帧放进同步更新序列，首帧/缩放时先清屏，平时不清屏
        let mut buf = Vec::with_capacity(frame.len() + 96);
        queue!(buf, BeginSynchronizedUpdate)?;
        if force_clear {
            queue_clear_screen(&mut buf)?;
            force_clear = false;
        }
        queue!(
            buf,
            MoveTo(0, 0),
            Print(&frame),
            ResetColor,
            EndSynchronizedUpdate
        )?;
        out.write_all(&buf)?;
        out.flush()?;

        // 约 30fps；一次性处理积压事件。Esc 始终由宿主接管返回主菜单，其余键和缩放交给插件
        if event::poll(Duration::from_millis(33))? {
            let mut exit = false;
            loop {
                match event::read()? {
                    Event::Resize(c, r) => {
                        let next = ((c as usize).max(1), (r as usize).max(1));
                        if next != viewport {
                            viewport = next;
                            force_clear = true;
                            let ev = serde_json::json!({
                                "type": "resize",
                                "cols": viewport.0,
                                "rows": viewport.1,
                            })
                            .to_string();
                            if let Ok(code) = registry.event_dll_module(plugin, action_id, &ev) {
                                if code != 0 {
                                    exit = true;
                                    break;
                                }
                            }
                        }
                    }
                    Event::Key(key)
                        if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
                    {
                        if key.code == KeyCode::Esc {
                            exit = true;
                            break;
                        }
                        let ev = key_event_json(&key.code, key.modifiers).to_string();
                        if let Ok(code) = registry.event_dll_module(plugin, action_id, &ev) {
                            if code != 0 {
                                exit = true;
                                break;
                            }
                        }
                    }
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
            if exit {
                break 'frames;
            }
        }
    }
    Ok(status_msg)
}

/// 给 DLL 自定义模块的每帧上下文：终端尺寸、经过毫秒、当前配色和主题文案
pub(super) fn module_context_json(
    registry: &Registry,
    plugin: usize,
    action_id: &str,
    palette: &Palette,
    cols: usize,
    rows: usize,
    time_ms: u64,
) -> serde_json::Value {
    let stops: Vec<[u8; 3]> = palette.stops.iter().map(|c| [c.r, c.g, c.b]).collect();
    serde_json::json!({
        "type": "module_context",
        "action_id": action_id,
        "plugin": registry.dll_plugin_label(plugin),
        "version": crate::version::APP_VERSION,
        "cols": cols,
        "rows": rows,
        "time_ms": time_ms,
        "palette": {
            "name": palette.name,
            "stops": stops,
        },
        "theme": {
            "title": registry.title(),
            "tagline": registry.tagline(),
            "menu_title": registry.menu_title(),
            "welcome": registry.welcome(),
        },
    })
}

/// 把 crossterm 按键转换成发给 DLL 模块的统一 JSON 事件
pub(super) fn key_event_json(code: &KeyCode, mods: KeyModifiers) -> serde_json::Value {
    let key = match code {
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Up => "up".to_string(),
        KeyCode::Down => "down".to_string(),
        KeyCode::Left => "left".to_string(),
        KeyCode::Right => "right".to_string(),
        KeyCode::Enter => "enter".to_string(),
        KeyCode::Tab => "tab".to_string(),
        KeyCode::BackTab => "back_tab".to_string(),
        KeyCode::Backspace => "backspace".to_string(),
        KeyCode::Delete => "delete".to_string(),
        KeyCode::Insert => "insert".to_string(),
        KeyCode::Home => "home".to_string(),
        KeyCode::End => "end".to_string(),
        KeyCode::PageUp => "page_up".to_string(),
        KeyCode::PageDown => "page_down".to_string(),
        KeyCode::F(n) => format!("f{n}"),
        _ => "other".to_string(),
    };
    serde_json::json!({
        "type": "key",
        "key": key,
        "ctrl": mods.contains(KeyModifiers::CONTROL),
        "shift": mods.contains(KeyModifiers::SHIFT),
        "alt": mods.contains(KeyModifiers::ALT),
    })
}

