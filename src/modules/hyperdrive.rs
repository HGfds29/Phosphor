//! 曲速星环：音频驱动的 3D 深空可视化模块。
//!
//! 三种模式：
//! - 曲速隧道：管状霓虹星环 + 透视星流拖尾 + 64 段声纹环，低音越强曲速越快；
//! - 螺旋星云：三旋臂星系粒子云，频谱驱动径向波动与旋转；
//! - 声纹曼陀罗：8 重镜像花瓣状声纹 + 扩散脉冲环。
//!
//! 画面用 Braille 点阵（每格 2×4 像素）绘制，颜色来自当前配色与实时音频。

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

use super::braille::{render_braille, Canvas, BG};

const WHITE: Rgb = Rgb::new(244, 248, 255);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Warp,
    Nebula,
    Mandala,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Warp => "曲速隧道",
            Mode::Nebula => "螺旋星云",
            Mode::Mandala => "声纹曼陀罗",
        }
    }

    fn next(self) -> Self {
        match self {
            Mode::Warp => Mode::Nebula,
            Mode::Nebula => Mode::Mandala,
            Mode::Mandala => Mode::Warp,
        }
    }
}

struct Anim {
    mode: Mode,
    travel: f32,
    spin: f32,
    clock: f32,
    paused: bool,
}

/// 运行曲速星环模块（阻塞直到用户返回菜单）
pub fn run(
    out: &mut impl Write,
    palette: &Palette,
    spectrum: &audio::Spectrum,
) -> io::Result<()> {
    let smtc = smtc::Poller::start();
    let mut now_playing: Option<NowPlaying> = None;
    let mut anim = Anim {
        mode: Mode::Warp,
        travel: 0.0,
        spin: 0.0,
        clock: 0.0,
        paused: false,
    };
    let mut last = Instant::now();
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
        if !anim.paused {
            let bass = avg_band(&snap.fine, 0, 8);
            let energy = avg_all(&snap.fine);
            anim.clock += dt;
            anim.travel += dt * (0.24 + bass * 1.45 + energy * 0.35);
            anim.spin += dt * (0.28 + bass * 0.55);
        }
        draw_frame(
            out,
            palette,
            &snap,
            now_playing.as_ref(),
            &anim,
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
                        KeyCode::Tab | KeyCode::Char('m') | KeyCode::Char('M') => {
                            anim.mode = anim.mode.next();
                        }
                        KeyCode::Char(' ') => anim.paused = !anim.paused,
                        KeyCode::Char('1') => anim.mode = Mode::Warp,
                        KeyCode::Char('2') => anim.mode = Mode::Nebula,
                        KeyCode::Char('3') => anim.mode = Mode::Mandala,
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

fn avg_band(data: &[f32; FINE_BANDS], from: usize, to: usize) -> f32 {
    let to = to.min(FINE_BANDS);
    if from >= to {
        return 0.0;
    }
    data[from..to].iter().sum::<f32>() / (to - from) as f32
}

fn avg_all(data: &[f32; FINE_BANDS]) -> f32 {
    data.iter().sum::<f32>() / FINE_BANDS as f32
}

/// 在 64 段细频谱上按 t ∈ [0,1] 线性插值
fn sample_band(data: &[f32; FINE_BANDS], t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0) * (FINE_BANDS - 1) as f32;
    let i = x.floor() as usize;
    let j = (i + 1).min(FINE_BANDS - 1);
    let f = x - i as f32;
    data[i] * (1.0 - f) + data[j] * f
}

/// 稳定整数哈希 → [0,1)
fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

#[allow(clippy::too_many_arguments)]
fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    snap: &AudioSnapshot,
    now_playing: Option<&NowPlaying>,
    anim: &Anim,
    cols: usize,
    tty_rows: usize,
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

    let accent = *palette.stops.last().unwrap_or(&WHITE);
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);
    let phase_border = -anim.clock * 0.06;

    let content_top = 3usize;
    let content_bottom = rows.saturating_sub(4);
    let content_rows = content_bottom.saturating_sub(content_top) + 1;
    let energy_row = rows.saturating_sub(3);
    let footer_row = rows.saturating_sub(2);

    let w = inner_w;
    let pw = w * 2;
    let ph = content_rows * 4;
    let mut canvas = Canvas::new(pw, ph);
    match anim.mode {
        Mode::Warp => draw_warp(&mut canvas, palette, snap, anim),
        Mode::Nebula => draw_nebula(&mut canvas, palette, snap, anim),
        Mode::Mandala => draw_mandala(&mut canvas, palette, snap, anim),
    }

    let mut buf: Vec<u8> = Vec::with_capacity(65536);
    queue!(buf, BeginSynchronizedUpdate)?;
    if force_clear {
        queue_clear_screen(&mut buf)?;
    }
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
        &gradient_rule_plain(cols.saturating_sub(2), '═', palette.stops, phase_border),
    );
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));
    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(
        &mut buf,
        1,
        rows - 1,
        &gradient_rule_plain(cols.saturating_sub(2), '═', palette.stops, phase_border),
    );
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));
    for y in 1..rows - 1 {
        let c = color::gradient_cycle(palette.stops, y as f32 / rows as f32 + phase_border);
        put_at(&mut buf, 0, y, &format!("{}║", fg(c)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(c)));
    }

    // 标题 / 版本
    let title = " PHOSPHOR // 曲速星环 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    // 正在播放信息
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
    } else if anim.paused {
        ("‖ 已暂停".to_string(), mid)
    } else {
        match now_playing.map(|np| np.state) {
            Some(PlaybackState::Paused) => ("‖ 暂停".to_string(), mid),
            _ => ("● LIVE".to_string(), accent),
        }
    };
    let status_w = display_width(&status_text);
    let left_info = format!("◈ {} · 音频驱动", anim.mode.label());
    let track_max = inner_w.saturating_sub(status_w + display_width(&left_info) + 8).max(1);
    let track_shown = truncate_width(&track_text, track_max);
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), track_shown));
    if 2 + display_width(&track_shown) + 2 + display_width(&left_info) < cols.saturating_sub(status_w + 2) {
        put_at(
            &mut buf,
            2 + display_width(&track_shown) + 2,
            1,
            &format!("{}{}", fg(accent), left_info),
        );
    }
    if status_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - status_w,
            1,
            &format!("{}{}", fg(status_color), status_text),
        );
    }
    let sep_color = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), "─".repeat(inner_w)));

    // Braille 内容
    let cells = render_braille(&canvas.px, pw, ph);
    for r in 0..content_rows {
        let mut line = String::with_capacity(w * 6);
        let mut cur_fg: Option<Rgb> = None;
        for x in 0..w {
            let (ch, c) = cells[r * w + x];
            if ch != ' ' && cur_fg != Some(c) {
                line.push_str(&fg(c));
                cur_fg = Some(c);
            }
            line.push(ch);
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // 能量条
    let bass = avg_band(&snap.fine, 0, 8);
    let energy = avg_all(&snap.fine);
    let meter_cells = 14usize;
    let bass_n = ((bass * 1.6).clamp(0.0, 1.0) * meter_cells as f32).round() as usize;
    let energy_n = ((energy * 2.2).clamp(0.0, 1.0) * meter_cells as f32).round() as usize;
    let bass_bar = format!(
        "{}{}",
        "▮".repeat(bass_n),
        "▯".repeat(meter_cells.saturating_sub(bass_n))
    );
    let energy_bar = format!(
        "{}{}",
        "▮".repeat(energy_n),
        "▯".repeat(meter_cells.saturating_sub(energy_n))
    );
    let meter = format!(
        " 低音 {}  {:>3.0}%   能量 {}  {:>3.0}% ",
        bass_bar,
        (bass * 100.0).clamp(0.0, 999.0),
        energy_bar,
        (energy * 100.0).clamp(0.0, 999.0)
    );
    let meter_shown = truncate_width(&meter, inner_w.saturating_sub(2));
    // 用渐变给能量条做逐字符着色
    let mut styled_meter = String::new();
    let mut cur: Option<Rgb> = None;
    for (i, ch) in meter_shown.chars().enumerate() {
        let c = color::gradient_cycle(palette.stops, i as f32 / 70.0 + anim.clock * 0.04);
        if cur != Some(c) {
            styled_meter.push_str(&fg(c));
            cur = Some(c);
        }
        styled_meter.push(ch);
    }
    put_at(&mut buf, 2, energy_row, &styled_meter);

    // 底部提示
    let hint = format!(
        " Q / Esc 返回菜单    Tab 切换：{}    空格 {}    1 曲速  2 星云  3 曼陀罗",
        anim.mode.label(),
        if anim.paused { "继续" } else { "暂停" }
    );
    let hint_shown = truncate_width(&hint, inner_w.saturating_sub(2));
    let hint_w = display_width(&hint_shown);
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(dim), hint_shown));
    let brand = format!(" {} · Braille 点阵引擎 ", palette.name);
    let brand_w = display_width(&brand);
    if 2 + hint_w + 2 + brand_w <= cols.saturating_sub(2) {
        put_at(
            &mut buf,
            cols - 2 - brand_w,
            footer_row,
            &format!("{}{}", fg(mid), brand),
        );
    }

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

/// 模式一：曲速隧道
fn draw_warp(canvas: &mut Canvas, palette: &Palette, snap: &AudioSnapshot, anim: &Anim) {
    let pw = canvas.w as f32;
    let ph = canvas.h as f32;
    let cx = pw * 0.5;
    let cy = ph * 0.5;
    // 以内容区短边的一半作为最大可见半径，保证隧道环完整留在画布内
    let fit = (pw.min(ph) * 0.5 - 2.0).max(6.0);
    let bass = avg_band(&snap.fine, 0, 8);
    let energy = avg_all(&snap.fine);

    // 背景深空尘埃：稳定的暗星点
    for i in 0..90u32 {
        let x = hash01(i.wrapping_mul(2654435761) + 7) * pw;
        let y = hash01(i.wrapping_mul(40503) + 19) * ph;
        let twinkle = 0.16 + 0.14 * (anim.clock * 1.4 + i as f32).sin();
        canvas.add_px(
            x as i32,
            y as i32,
            color::gradient_cycle(palette.stops, hash01(i + 501)),
            twinkle.max(0.0),
        );
    }

    // 隧道环：从深处飞向镜头。t=1 是隧道深处（小环），t=0 贴近镜头（大环），
    // 半径按屏幕适配缩放，音频只做幅度很小的呼吸，不会把环推出画布。
    let rings = 22usize;
    let segments = 64usize;
    for ring in 0..rings {
        let t = ((ring as f32 / rings as f32) - anim.travel * 0.55).rem_euclid(1.0);
        let depth = (1.0 - t).powf(1.9);
        let band = sample_band(&snap.fine, ring as f32 / rings as f32);
        let audio_mod = 1.0 + band * 0.15 + bass * 0.06;
        let r = (fit * (0.14 + 0.74 * depth) * audio_mod).min(fit * 0.98);
        // 贴近镜头时淡出，避免环在边缘突然消失
        let edge_fade = (t * 7.0).clamp(0.0, 1.0);
        let alpha = ((0.26 + 0.58 * depth + 0.12 * band) * edge_fade).min(0.95);
        if alpha <= 0.01 {
            continue;
        }
        let mut prev: Option<(f32, f32)> = None;
        for seg in 0..=segments {
            let theta = seg as f32 / segments as f32 * std::f32::consts::TAU
                + anim.spin * 0.12
                + ring as f32 * 0.05;
            let wobble = 1.0 + 0.04 * (theta * 3.0 + anim.clock * 1.3 + ring as f32).sin();
            let x = cx + theta.cos() * r * wobble;
            let y = cy + theta.sin() * r * wobble;
            if let Some((px, py)) = prev {
                let col = color::gradient_cycle(
                    palette.stops,
                    seg as f32 / segments as f32 * 0.72 + ring as f32 * 0.06 + anim.clock * 0.05,
                );
                canvas.line(px, py, x, y, col, alpha);
            }
            prev = Some((x, y));
        }
    }

    // 曲速星流：沿隧道壁旋转飞出的粒子拖尾
    let stars = 280u32;
    for i in 0..stars {
        let s0 = hash01(i.wrapping_mul(97).wrapping_add(13));
        let s1 = hash01(i.wrapping_mul(193).wrapping_add(71));
        let s2 = hash01(i.wrapping_mul(389).wrapping_add(29));
        let speed_factor = 0.40 + s1 * 0.35;
        let t = (s0 - anim.travel * speed_factor).rem_euclid(1.0);
        // depth=0 在隧道深处，depth=1 飞到镜头前
        let depth = (1.0 - t).powf(1.6);
        let trail_t = (t + 0.055 + energy * 0.03).min(1.0);
        let prev_depth = (1.0 - trail_t).powf(1.6);
        let wall = 0.20 + s2 * 0.80;
        let bass_mod = 1.0 + bass * 0.08;
        let radius = (fit * wall * (0.16 + 0.82 * depth) * bass_mod).min(fit * 0.99);
        let prev_radius = (fit * wall * (0.16 + 0.82 * prev_depth) * bass_mod).min(fit * 0.99);
        let twist = anim.spin * 0.25 + i as f32 * 0.011;
        let angle = s1 * std::f32::consts::TAU + twist;
        let col = color::gradient_cycle(palette.stops, s2 * 0.8 + anim.clock * 0.025);
        let x = cx + angle.cos() * radius;
        let y = cy + angle.sin() * radius;
        let px = cx + angle.cos() * prev_radius;
        let py = cy + angle.sin() * prev_radius;
        canvas.line(px, py, x, y, col, 0.18 + depth * 0.62);
        if depth > 0.15 {
            canvas.glow(x, y, col, depth.max(0.15));
            if depth > 0.72 {
                canvas.glow(x, y, WHITE, (depth - 0.72) * 1.1);
            }
        }
    }

    // 中心声纹环：64 个频段首尾相接成锯齿光环（半径同样按屏幕适配）
    let voice_base = fit * (0.26 + bass * 0.04);
    let voice_gain = fit * 0.44;
    let segs = FINE_BANDS;
    let mut prev: Option<(f32, f32)> = None;
    for seg in 0..=segs {
        let k = seg % segs;
        let theta = k as f32 / segs as f32 * std::f32::consts::TAU + anim.spin * 0.35;
        let lvl = snap.fine[k].clamp(0.0, 1.0);
        let r = voice_base + lvl * voice_gain;
        let x = cx + theta.cos() * r;
        let y = cy + theta.sin() * r;
        if let Some((px, py)) = prev {
            let col = color::gradient_cycle(palette.stops, k as f32 / segs as f32 + anim.clock * 0.12);
            canvas.line(px, py, x, y, col, 0.85);
        }
        prev = Some((x, y));
    }

    // 核心脉冲光
    let core = 2.0 + bass * 10.0;
    for k in 0..18u32 {
        let a = k as f32 / 18.0 * std::f32::consts::TAU + anim.spin * 1.4;
        let r = core * (0.8 + 0.35 * hash01(k + 900));
        canvas.glow(
            cx + a.cos() * r,
            cy + a.sin() * r * 0.75,
            palette.stops.last().copied().unwrap_or(WHITE),
            0.9,
        );
    }
    canvas.glow(cx, cy, WHITE, (0.55 + bass * 0.6).min(1.0));
}

/// 模式二：螺旋星云
fn draw_nebula(canvas: &mut Canvas, palette: &Palette, snap: &AudioSnapshot, anim: &Anim) {
    let pw = canvas.w as f32;
    let ph = canvas.h as f32;
    let cx = pw * 0.5;
    let cy = ph * 0.5;
    let focal = ph * 1.12;
    let bass = avg_band(&snap.fine, 0, 8);
    let energy = avg_all(&snap.fine);
    let tilt = 1.06f32;
    let (sin_t, cos_t) = tilt.sin_cos();

    // 远处背景星尘
    for i in 0..70u32 {
        let x = hash01(i.wrapping_mul(131) + 3) * pw;
        let y = hash01(i.wrapping_mul(911) + 17) * ph;
        let a = 0.10 + 0.12 * (anim.clock * 1.1 + i as f32).sin().max(0.0);
        canvas.add_px(
            x as i32,
            y as i32,
            color::gradient_cycle(palette.stops, hash01(i + 77)),
            a,
        );
    }

    // 三旋臂星系
    let particles = 760u32;
    for i in 0..particles {
        let rnd = hash01(i.wrapping_mul(747796405).wrapping_add(2891336453));
        let jitter = hash01(i.wrapping_mul(2246822519).wrapping_add(7));
        let arm = (i % 3) as f32 * (std::f32::consts::TAU / 3.0);
        let radius = 0.10 + rnd.powf(0.72) * 2.45;
        let band = sample_band(&snap.fine, (radius / 2.55).clamp(0.0, 1.0));
        let rr = radius * (1.0 + bass * 0.10) + band * 0.16;
        let angle = arm + radius * 2.55 + anim.spin * (0.45 + 0.28 / (0.5 + radius))
            + (jitter - 0.5) * 0.55;
        let x0 = angle.cos() * rr;
        let z0 = angle.sin() * rr;
        let y0 = (jitter - 0.5) * (0.10 + radius * 0.16) + band * 0.08 * (jitter - 0.5);

        let yv = y0 * cos_t - z0 * sin_t;
        let zv = y0 * sin_t + z0 * cos_t;
        let zc = zv + 3.6;
        if zc < 0.25 {
            continue;
        }
        let sx = cx + x0 * focal / zc;
        let sy = cy - yv * focal / zc;
        if sx < -4.0 || sx > pw + 4.0 || sy < -4.0 || sy > ph + 4.0 {
            continue;
        }
        let depth = (1.0 - (zc - 1.0) / 4.5).clamp(0.0, 1.0);
        let hot = (1.0 - radius / 2.55).clamp(0.0, 1.0);
        let base = color::gradient_cycle(
            palette.stops,
            0.12 + hot * 0.55 + jitter * 0.10 + anim.clock * 0.018,
        );
        let col = Rgb::mix(base, WHITE, hot * 0.55 + band * 0.18);
        let alpha = (0.26 + depth * 0.58 + band * 0.25).clamp(0.0, 0.95);
        canvas.glow(sx, sy, col, alpha * 0.72);
        if rnd > 0.82 || band > 0.55 {
            canvas.add_px(sx.round() as i32, sy.round() as i32, WHITE, alpha * 0.30);
        }
    }

    // 星系核心：脉冲光团
    let core_r = 2.0 + bass * 9.0;
    for k in 0..26u32 {
        let a = k as f32 / 26.0 * std::f32::consts::TAU + anim.spin * 1.1;
        let r = core_r * (0.45 + 0.55 * hash01(k + 300));
        canvas.glow(
            cx + a.cos() * r,
            cy + a.sin() * r * cos_t.abs(),
            palette.stops.last().copied().unwrap_or(WHITE),
            0.80,
        );
    }
    canvas.glow(cx, cy, WHITE, (0.7 + bass * 0.55 + energy * 0.2).min(1.0));
}

/// 模式三：声纹曼陀罗
fn draw_mandala(canvas: &mut Canvas, palette: &Palette, snap: &AudioSnapshot, anim: &Anim) {
    let pw = canvas.w as f32;
    let ph = canvas.h as f32;
    let cx = pw * 0.5;
    let cy = ph * 0.5;
    let max_r = pw.min(ph) * 0.46;
    let bass = avg_band(&snap.fine, 0, 8);

    // 扩散脉冲环
    for k in 0..5usize {
        let t = ((k as f32 / 5.0) + anim.clock * 0.16).rem_euclid(1.0);
        let r = max_r * (0.16 + t * 0.95);
        let alpha = (1.0 - t).powf(1.5) * 0.42;
        let segs = 72usize;
        let mut prev: Option<(f32, f32)> = None;
        for s in 0..=segs {
            let a = s as f32 / segs as f32 * std::f32::consts::TAU;
            let x = cx + a.cos() * r;
            let y = cy + a.sin() * r;
            if let Some((px, py)) = prev {
                canvas.line(
                    px,
                    py,
                    x,
                    y,
                    color::gradient_cycle(palette.stops, k as f32 * 0.17 + anim.clock * 0.05),
                    alpha,
                );
            }
            prev = Some((x, y));
        }
    }

    // 8 重镜像声纹花瓣：每层相位不同，形成旋转万花筒
    let folds = 8.0f32;
    let layers = 5usize;
    for layer in 0..layers {
        let phase = anim.spin * (0.35 + layer as f32 * 0.08)
            + layer as f32 * 0.31
            + if layer % 2 == 0 { 0.0 } else { std::f32::consts::FRAC_PI_2 };
        let base = 0.18 + layer as f32 * 0.13;
        let gain = 0.88 - layer as f32 * 0.09;
        let segs = 160usize;
        let mut prev: Option<(f32, f32)> = None;
        for s in 0..=segs {
            let theta = s as f32 / segs as f32 * std::f32::consts::TAU;
            // 三角波把圆周折成 8 瓣镜像
            let m = (theta / std::f32::consts::TAU * folds * 2.0 + phase * 0.25)
                .rem_euclid(2.0);
            let mirror = if m > 1.0 { 2.0 - m } else { m };
            let lvl = sample_band(&snap.fine, mirror) * gain;
            let ripple = 0.035 * (theta * (6.0 + layer as f32 * 2.0) + anim.clock * 1.7).sin();
            let r = base + lvl + ripple + bass * 0.10;
            let rr = r.clamp(0.05, 1.15) * max_r;
            let ang = theta + anim.spin * (if layer % 2 == 0 { 0.22 } else { -0.16 });
            let x = cx + ang.cos() * rr;
            let y = cy + ang.sin() * rr;
            if let Some((px, py)) = prev {
                let col = color::gradient_cycle(
                    palette.stops,
                    mirror * 0.55 + layer as f32 * 0.11 + anim.clock * 0.045,
                );
                let alpha = 0.42 + lvl * 0.55;
                canvas.line(px, py, x, y, col, alpha);
            }
            prev = Some((x, y));
        }
    }

    // 花瓣尖端光点
    for k in 0..48u32 {
        let theta = k as f32 / 48.0 * std::f32::consts::TAU;
        let m = (theta / std::f32::consts::TAU * folds * 2.0 + anim.spin * 0.1).rem_euclid(2.0);
        let mirror = if m > 1.0 { 2.0 - m } else { m };
        let lvl = sample_band(&snap.fine, mirror);
        if lvl > 0.38 {
            let r = (0.78 + lvl * 0.5).clamp(0.0, 1.15) * max_r;
            canvas.glow(
                cx + theta.cos() * r,
                cy + theta.sin() * r,
                palette.stops.last().copied().unwrap_or(WHITE),
                0.55 + lvl * 0.35,
            );
        }
    }
    canvas.glow(cx, cy, WHITE, (0.65 + bass * 0.55).min(1.0));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> &'static Palette {
        &color::PALETTES[0]
    }

    #[test]
    fn render_braille_handles_empty_and_single_dot() {
        let empty = render_braille(&vec![Rgb::new(0, 0, 0); 4 * 4], 4, 4);
        assert!(empty.iter().all(|&(ch, _)| ch == ' '));

        let mut px = vec![Rgb::new(0, 0, 0); 4 * 4];
        px[0] = Rgb::new(255, 0, 0);
        let cells = render_braille(&px, 4, 4);
        assert_eq!(cells[0].0, '\u{2801}');
        assert_eq!(cells[0].1, Rgb::new(255, 0, 0));
    }

    #[test]
    fn all_modes_draw_pixels_with_audio() {
        let mut snap = AudioSnapshot::default();
        snap.fine = [0.5; FINE_BANDS];
        snap.capturing = true;
        let mut anim = Anim {
            mode: Mode::Warp,
            travel: 1.2,
            spin: 0.7,
            clock: 2.4,
            paused: false,
        };
        for mode in [Mode::Warp, Mode::Nebula, Mode::Mandala] {
            anim.mode = mode;
            let mut canvas = Canvas::new(100, 48);
            match mode {
                Mode::Warp => draw_warp(&mut canvas, test_palette(), &snap, &anim),
                Mode::Nebula => draw_nebula(&mut canvas, test_palette(), &snap, &anim),
                Mode::Mandala => draw_mandala(&mut canvas, test_palette(), &snap, &anim),
            }
            let lit = canvas
                .px
                .iter()
                .filter(|c| c.r as u32 + c.g as u32 + c.b as u32 >= 30)
                .count();
            assert!(lit > 20, "{} should draw visible pixels, lit = {lit}", mode.label());
        }
    }

    #[test]
    fn warp_outer_rings_stay_visible_with_loud_music() {
        let mut snap = AudioSnapshot::default();
        snap.capturing = true;
        snap.fine = [0.9; FINE_BANDS];
        let anim = Anim {
            mode: Mode::Warp,
            travel: 0.7,
            spin: 1.3,
            clock: 3.0,
            paused: false,
        };
        let mut canvas = Canvas::new(240, 120);
        draw_warp(&mut canvas, test_palette(), &snap, &anim);
        let cx = canvas.w as f32 * 0.5;
        let cy = canvas.h as f32 * 0.5;
        let fit = canvas.w.min(canvas.h) as f32 * 0.5 - 2.0;
        let mut outer_lit = 0usize;
        for y in 0..canvas.h {
            for x in 0..canvas.w {
                let r = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / fit;
                if (0.55..=0.99).contains(&r) {
                    let p = canvas.px[y * canvas.w + x];
                    if p.r as u32 + p.g as u32 + p.b as u32 >= 30 {
                        outer_lit += 1;
                    }
                }
            }
        }
        assert!(
            outer_lit > 400,
            "outer rings should stay visible under loud audio, got {outer_lit}"
        );
    }

    #[test]
    fn draw_frame_survives_normal_and_tiny_windows() {
        let snap = AudioSnapshot::default();
        let anim = Anim {
            mode: Mode::Warp,
            travel: 0.0,
            spin: 0.0,
            clock: 0.0,
            paused: false,
        };
        let mut out = Vec::new();
        draw_frame(&mut out, test_palette(), &snap, None, &anim, 90, 26, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("曲速星环"));
        assert!(text.contains("曲速隧道"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, test_palette(), &snap, None, &anim, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}