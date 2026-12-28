//! 终端音乐频谱可视化模块。
//!
//! 使用 WASAPI loopback 采集到的真实音频（64 个细对数频段），全屏绘制流动渐变频谱柱、
//! 自由下落的峰值标记，并支持柱状 / 镜像两种布局。菜单按 Enter 进入，Q / Esc 返回菜单。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::audio::{self, AudioSnapshot, FINE_BANDS};
use crate::color::{self, Palette, Rgb};
use crate::smtc::{self, NowPlaying, PlaybackState};
use crate::ui::{
    display_width, draw_too_small, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

/// 模块画面的深色底
const BG: Rgb = Rgb::new(6, 8, 14);
/// 峰值标记每秒下落的高度（0~1 电平）
const PEAK_FALL_PER_SEC: f32 = 0.55;

/// 半格顶部的 7 级部分填充字符（1/8 ~ 7/8 格）
const PARTIAL_CHARS: [char; 7] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇'];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Bars,
    Mirror,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Bars => "霓虹",
            Mode::Mirror => "星河",
        }
    }

    fn toggled(self) -> Self {
        match self {
            Mode::Bars => Mode::Mirror,
            Mode::Mirror => Mode::Bars,
        }
    }
}

/// 运行音乐频谱模块（阻塞直到用户返回菜单）
pub fn run(
    out: &mut impl Write,
    palette: &Palette,
    spectrum: &audio::Spectrum,
) -> io::Result<()> {
    let smtc = smtc::Poller::start();
    let mut now_playing: Option<NowPlaying> = None;
    let mut peaks = [0.0f32; FINE_BANDS];
    let mut mode = Mode::Bars;
    let mut last = Instant::now();
    let started = Instant::now();
    let mut viewport = terminal_cols_rows()?;
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        while let Some(update) = smtc.poll() {
            now_playing = update;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        let snap = spectrum.snapshot();
        update_peaks(&mut peaks, &snap.fine, dt);
        draw(
            out,
            palette,
            &snap,
            &peaks,
            now_playing.as_ref(),
            mode,
            started.elapsed().as_secs_f32(),
            viewport.0,
            viewport.1,
            force_clear,
        )?;
        force_clear = false;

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
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
                        KeyCode::Tab
                        | KeyCode::Char(' ')
                        | KeyCode::Char('m')
                        | KeyCode::Char('M') => mode = mode.toggled(),
                        KeyCode::Char('1') => mode = Mode::Bars,
                        KeyCode::Char('2') => mode = Mode::Mirror,
                        _ => {}
                    },
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }
}

fn update_peaks(peaks: &mut [f32; FINE_BANDS], levels: &[f32; FINE_BANDS], dt: f32) {
    let fall = PEAK_FALL_PER_SEC * dt.clamp(0.0, 0.2);
    for i in 0..FINE_BANDS {
        let l = levels[i].clamp(0.0, 1.0);
        if l >= peaks[i] {
            peaks[i] = l;
        } else {
            peaks[i] = (peaks[i] - fall).max(l);
        }
    }
}

/// 在 64 段细频谱上按 t ∈ [0,1] 线性插值
fn sample_band(data: &[f32; FINE_BANDS], t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0) * (FINE_BANDS - 1) as f32;
    let i = x.floor() as usize;
    let j = (i + 1).min(FINE_BANDS - 1);
    let f = x - i as f32;
    data[i] * (1.0 - f) + data[j] * f
}

/// 第 index 根柱子对应的频谱采样位置：柱状是左低右高，镜像则中央低频、两侧高频
fn bar_t(index: usize, count: usize, mode: Mode) -> f32 {
    if count <= 1 {
        return 0.0;
    }
    match mode {
        Mode::Bars => index as f32 / (count - 1) as f32,
        Mode::Mirror => {
            let center = (count - 1) as f32 / 2.0;
            if center <= 0.0 {
                0.0
            } else {
                (index as f32 - center).abs() / center
            }
        }
    }
}

/// 电平映射成 1/8 格精度的柱高（单位：八分之一行），带轻微感知曲线；底噪直接归零
fn level_to_units(level: f32, total_units: usize) -> usize {
    let v = level.clamp(0.0, 1.0);
    if total_units == 0 || v < 0.012 {
        return 0;
    }
    let curved = v.powf(0.86);
    ((curved * total_units as f32).round() as usize).clamp(0, total_units)
}

/// 简单整数哈希 → [0,1)，用于生成稳定的星屑粒子位置
fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}


#[allow(clippy::too_many_arguments)]
fn draw(
    out: &mut impl Write,
    palette: &Palette,
    snap: &AudioSnapshot,
    peaks: &[f32; FINE_BANDS],
    now_playing: Option<&NowPlaying>,
    mode: Mode,
    time: f32,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    draw_sized(
        out,
        cols,
        tty_rows,
        palette,
        snap,
        peaks,
        now_playing,
        mode,
        time,
        force_clear,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_sized(
    out: &mut impl Write,
    cols: usize,
    tty_rows: usize,
    palette: &Palette,
    snap: &AudioSnapshot,
    peaks: &[f32; FINE_BANDS],
    now_playing: Option<&NowPlaying>,
    mode: Mode,
    time: f32,
    force_clear: bool,
) -> io::Result<()> {
    const MIN_COLS: usize = 40;
    const MIN_ROWS: usize = 18;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(40);
    let rows = tty_rows.max(18);
    let inner_w = cols.saturating_sub(2);

    let accent = *palette.stops.last().unwrap_or(&Rgb::new(255, 255, 255));
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);
    let white = Rgb::new(242, 247, 255);

    let bar_top = 3usize;
    let baseline = rows.saturating_sub(5);
    let bar_rows = baseline.saturating_sub(bar_top) + 1;
    let reflect_row = baseline + 1;
    let style_row = rows.saturating_sub(3);
    let footer_row = rows.saturating_sub(2);
    let phase_border = -time * 0.06;

    let mut buf: Vec<u8> = Vec::with_capacity(32768);
    queue!(buf, BeginSynchronizedUpdate)?;
    if force_clear {
        queue_clear_screen(&mut buf)?;
    }

    // ===== 深色底铺满整屏，之后前景色变化不会影响背景 =====
    write!(buf, "\x1b[48;2;{};{};{}m", BG.r, BG.g, BG.b)?;
    let blank = " ".repeat(cols);
    for y in 0..rows {
        put_at(&mut buf, 0, y, &blank);
    }

    // ===== 渐变外框 =====
    let corner = color::gradient_cycle(palette.stops, phase_border);
    put_at(&mut buf, 0, 0, &format!("{}╔", fg(corner)));
    put_at(
        &mut buf,
        1,
        0,
        &gradient_rule_plain(
            cols.saturating_sub(2),
            '═',
            palette.stops,
            phase_border,
        ),
    );
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));

    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(
        &mut buf,
        1,
        rows - 1,
        &gradient_rule_plain(
            cols.saturating_sub(2),
            '═',
            palette.stops,
            phase_border,
        ),
    );
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));

    for y in 1..rows - 1 {
        let c = color::gradient_cycle(palette.stops, y as f32 / rows as f32 + phase_border);
        put_at(&mut buf, 0, y, &format!("{}║", fg(c)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(c)));
    }

    // 顶边标题 / 版本号
    let title = " PHOSPHOR // 音乐频谱 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    // ===== 正在播放信息行 =====
    let track_text = match now_playing {
        Some(np) if !np.title.is_empty() => {
            let mut s = format!("♪ {}", np.title);
            if !np.artist.is_empty() && np.artist != np.title {
                s.push_str(&format!(" - {}", np.artist));
            }
            s
        }
        _ => "♪ 没有正在播放的媒体".to_string(),
    };
    let (status_text, status_color) = if !snap.capturing {
        ("○ 正在连接音频设备".to_string(), dim)
    } else {
        match now_playing.map(|np| np.state) {
            Some(PlaybackState::Paused) => ("‖ 暂停".to_string(), mid),
            _ => ("● LIVE".to_string(), accent),
        }
    };
    let status_w = display_width(&status_text);
    let track_max = inner_w.saturating_sub(status_w + 4).max(1);
    let track_shown = truncate_width(&track_text, track_max);
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(white), track_shown));
    if status_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - status_w,
            1,
            &format!("{}{}", fg(status_color), status_text),
        );
    }

    // 分隔线
    let sep_color = Rgb::mix(mid, dim, 0.45);
    let sep = "─".repeat(inner_w);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), sep));

    // ===== 音频能量：低频脉冲用于配色流动与星屑速度 =====
    let bass = snap.fine[..8.min(FINE_BANDS)].iter().sum::<f32>() / 8.0;
    let energy = snap.fine.iter().sum::<f32>() / FINE_BANDS as f32;

    // ===== 频谱柱：1/8 格精度 + 斜向流动彩虹渐变 + 地面反光 =====
    let max_bars = ((inner_w + 1) / 2).max(1);
    let bar_count = max_bars.min(96);
    let used_w = bar_count * 2 - 1;
    let x_start = 1 + inner_w.saturating_sub(used_w) / 2;
    let total_units = bar_rows * 8;
    let mut units = vec![0usize; bar_count];
    let mut peak_rows: Vec<Option<usize>> = vec![None; bar_count];
    for b in 0..bar_count {
        let t = bar_t(b, bar_count, mode);
        units[b] = level_to_units(sample_band(&snap.fine, t), total_units);
        let pu = level_to_units(sample_band(peaks, t), total_units);
        if pu > units[b] && pu > 0 {
            let from_bottom = (pu - 1) / 8;
            let row = baseline.saturating_sub(from_bottom);
            if row >= bar_top {
                peak_rows[b] = Some(row);
            }
        }
    }
    let peak_color = Rgb::mix(accent, Rgb::new(255, 255, 255), 0.78);
    let flow_phase = time * 0.055;
    let denom_bars = bar_count.saturating_sub(1).max(1) as f32;

    for y in bar_top..=baseline {
        let from_bottom = baseline - y;
        let t_y = (from_bottom + 1) as f32 / (bar_rows + 1) as f32;
        let mut line = String::with_capacity(bar_count * 2 + bar_count * 16);
        let mut cur: Option<Rgb> = None;
        for b in 0..bar_count {
            let u = units[b];
            let full = u / 8;
            let rem = u % 8;
            let (ch, kind) = if from_bottom < full {
                ('█', 1u8)
            } else if from_bottom == full && rem > 0 {
                (PARTIAL_CHARS[rem - 1], 1u8)
            } else if peak_rows[b] == Some(y) {
                ('▀', 2u8)
            } else {
                (' ', 0u8)
            };
            if kind != 0 {
                let color = if kind == 2 {
                    peak_color
                } else {
                    let t_x = b as f32 / denom_bars;
                    let bass_shift = (bass * 0.14).min(0.10);
                    color::gradient_cycle(
                        palette.stops,
                        t_x * 0.42 + t_y * 0.36 + flow_phase + bass_shift,
                    )
                };
                if cur != Some(color) {
                    line.push_str(&fg(color));
                    cur = Some(color);
                }
                line.push(ch);
            } else {
                line.push(' ');
            }
            if b + 1 < bar_count {
                line.push(' ');
            }
        }
        put_at(&mut buf, x_start, y, &line);
    }

    // 地面反光：在基线下方一行画半透明倒影
    let mut reflect = String::with_capacity(bar_count * 2 + bar_count * 12);
    let mut cur_reflect: Option<Rgb> = None;
    for b in 0..bar_count {
        if units[b] >= 5 {
            let t_x = b as f32 / denom_bars;
            let base = color::gradient_cycle(palette.stops, t_x * 0.42 + 0.06 + flow_phase);
            let c = Rgb::mix(base, BG, 0.58);
            if cur_reflect != Some(c) {
                reflect.push_str(&fg(c));
                cur_reflect = Some(c);
            }
            reflect.push('░');
        } else {
            reflect.push(' ');
        }
        if b + 1 < bar_count {
            reflect.push(' ');
        }
    }
    put_at(&mut buf, x_start, reflect_row, &reflect);

    // 星屑粒子：缓慢上浮并随音乐能量变亮
    if bar_rows > 2 {
        let particle_count = (inner_w / 3).clamp(12, 70);
        let energy_gain = (0.35 + energy * 0.95 * (0.85 + bass * 0.45)).clamp(0.25, 1.25);
        for i in 0..particle_count {
            let h1 = hash01(i as u32 * 7 + 1);
            let h2 = hash01(i as u32 * 13 + 5);
            let h3 = hash01(i as u32 * 29 + 9);
            let px = 1 + (h1 * inner_w as f32) as usize % inner_w;
            let speed = 0.012 + h3 * 0.035 * (1.0 + bass * 1.5);
            let yfrac = (h2 - time * speed).rem_euclid(1.0);
            let py = bar_top + (yfrac * bar_rows.saturating_sub(1) as f32) as usize;
            if py > baseline {
                continue;
            }
            // 柱子或峰值标记占住的格子不画星屑
            let mut occupied = false;
            if px >= x_start && px < x_start + used_w {
                let off = px - x_start;
                if off % 2 == 0 {
                    let b = off / 2;
                    if b < bar_count {
                        let from_bottom = baseline.saturating_sub(py) as isize;
                        if from_bottom >= 0 && units[b] as isize > from_bottom * 8 {
                            occupied = true;
                        }
                        if peak_rows[b] == Some(py) {
                            occupied = true;
                        }
                    }
                }
            }
            if occupied {
                continue;
            }
            let twinkle = 0.55
                + 0.45 * ((time * (1.1 + h3 * 1.8) + h1 * 9.0).sin() * 0.5 + 0.5);
            let raw = color::gradient_cycle(palette.stops, h1 * 0.6 + time * 0.07);
            let c = Rgb::mix(
                BG,
                raw,
                (0.22 + twinkle * 0.68 * energy_gain).min(0.95),
            );
            let ch = match i % 5 {
                0 => '✦',
                1 => '·',
                2 => '✧',
                3 => '*',
                _ => '·',
            };
            put_at(&mut buf, px, py, &format!("{}{}", fg(c), ch));
        }
    }

    // 全场安静时给一句提示
    let silent = snap.fine.iter().all(|&v| v <= 0.02) && peaks.iter().all(|&p| p <= 0.05);
    if silent && bar_rows > 4 {
        let msg = if snap.capturing {
            "等待音乐响起…"
        } else {
            "正在连接音频设备…"
        };
        let w = display_width(msg);
        if w + 4 < inner_w {
            let x = 1 + (inner_w - w) / 2;
            let y = bar_top + bar_rows / 2;
            let pulse = 0.55 + 0.25 * (time * 2.2).sin();
            let c = Rgb::mix(dim, white, pulse);
            put_at(&mut buf, x, y, &format!("{}{}", fg(c), msg));
        }
    }

    // ===== 风格名（替换原本的专业频率刻度） =====
    let style_plain = format!(" ✦ {} ✦ ", mode.label());
    let style_w = display_width(&style_plain);
    if style_w + 4 <= inner_w {
        let sx = 1 + (inner_w - style_w) / 2;
        let styled = color::paint_text_gradient(&style_plain, palette.stops, time * 0.12 + 0.2);
        put_at(&mut buf, sx, style_row, &styled);
    }

    // ===== 底部操作提示 =====
    let left = format!(
        " Q / Esc 返回菜单    Tab 切换风格：{}    1 霓虹  2 星河",
        mode.label()
    );
    let left_shown = truncate_width(&left, inner_w.saturating_sub(2));
    let left_w = display_width(&left_shown);
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(dim), left_shown));
    let right = format!(" {} · 实时 FFT ", palette.name);
    let right_w = display_width(&right);
    if 2 + left_w + 2 + right_w <= cols.saturating_sub(2) {
        put_at(
            &mut buf,
            cols - 2 - right_w,
            footer_row,
            &format!("{}{}", fg(mid), right),
        );
    }

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_mode_is_symmetric() {
        for i in 0..11 {
            let t = bar_t(i, 11, Mode::Mirror);
            let mirror = bar_t(10 - i, 11, Mode::Mirror);
            assert!((t - mirror).abs() < 1e-6);
        }
        assert_eq!(bar_t(5, 11, Mode::Mirror), 0.0);
        assert!((bar_t(10, 11, Mode::Mirror) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn bars_mode_maps_left_to_right() {
        assert_eq!(bar_t(0, 5, Mode::Bars), 0.0);
        assert!((bar_t(4, 5, Mode::Bars) - 1.0).abs() < 1e-6);
        assert!((bar_t(2, 5, Mode::Bars) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn sample_band_interpolates_linearly() {
        let mut data = [0.0f32; FINE_BANDS];
        data[0] = 0.0;
        data[1] = 1.0;
        let mid = sample_band(&data, 1.0 / (FINE_BANDS - 1) as f32 * 0.5);
        assert!((mid - 0.5).abs() < 1e-5);
        assert_eq!(sample_band(&data, 1.0), data[FINE_BANDS - 1]);
    }

    #[test]
    fn peaks_hold_then_fall_toward_level() {
        let mut peaks = [0.0f32; FINE_BANDS];
        let levels = [0.8f32; FINE_BANDS];
        update_peaks(&mut peaks, &levels, 0.033);
        assert!((peaks[0] - 0.8).abs() < 1e-6);
        let quiet = [0.1f32; FINE_BANDS];
        update_peaks(&mut peaks, &quiet, 0.1);
        assert!(peaks[0] < 0.8);
        assert!(peaks[0] > 0.1);
        for _ in 0..100 {
            update_peaks(&mut peaks, &quiet, 0.1);
        }
        assert!((peaks[0] - 0.1).abs() < 1e-5);
    }

    #[test]
    fn level_to_units_handles_edges() {
        assert_eq!(level_to_units(0.0, 160), 0);
        assert_eq!(level_to_units(0.005, 160), 0);
        assert_eq!(level_to_units(1.0, 160), 160);
        assert_eq!(level_to_units(1.5, 160), 160);
        assert_eq!(level_to_units(0.5, 0), 0);
        assert!(level_to_units(0.5, 160) > 0);
    }

    #[test]
    fn hash01_stays_in_unit_range() {
        for i in 0..1000 {
            let v = hash01(i);
            assert!((0.0..1.0).contains(&v), "hash01({i}) = {v}");
        }
    }

    fn dummy_snapshot() -> AudioSnapshot {
        let mut snap = AudioSnapshot::default();
        snap.capturing = true;
        for (i, v) in snap.fine.iter_mut().enumerate() {
            *v = 0.2 + 0.75 * ((i as f32 * 0.37).sin().abs());
        }
        snap
    }

    #[test]
    fn renders_both_modes_without_panicking() {
        let palette = &color::PALETTES[0];
        let snap = dummy_snapshot();
        let peaks = snap.fine;
        for mode in [Mode::Bars, Mode::Mirror] {
            for (w, h) in [(40, 18), (100, 30), (180, 48), (10, 5)] {
                let mut out = Vec::new();
                draw_sized(&mut out, w, h, palette, &snap, &peaks, None, mode, 1.5, false).unwrap();
                let text = String::from_utf8_lossy(&out);
                if w >= 40 && h >= 18 {
                    assert!(text.contains("PHOSPHOR // 音乐频谱"));
                    assert!(text.contains("█"));
                } else {
                    assert!(text.contains("窗口太小"));
                }
                assert!(text.contains("\x1b[?2026h"));
                assert!(text.contains("\x1b[?2026l"));
                assert!(text.ends_with("\x1b[0m") || text.contains("\x1b[0m"));
            }
        }
    }

    #[test]
    fn renders_waiting_message_when_silent_and_when_disconnected() {
        let palette = &color::PALETTES[1];
        let peaks = [0.0f32; FINE_BANDS];
        let mut silent = AudioSnapshot::default();
        silent.capturing = true;
        let mut out = Vec::new();
        draw_sized(&mut out, 100, 30, palette, &silent, &peaks, None, Mode::Bars, 0.0, false).unwrap();
        assert!(String::from_utf8_lossy(&out).contains("等待音乐响起"));

        let offline = AudioSnapshot::default();
        let mut out = Vec::new();
        draw_sized(&mut out, 100, 30, palette, &offline, &peaks, None, Mode::Bars, 0.0, false).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("正在连接音频设备"));
    }
}