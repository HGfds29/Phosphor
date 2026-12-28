//! 多模块分屏画廊：2×2 赛博驾驶舱 / 左右双屏，同步绘制多个模块的实时画面。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::audio;
use crate::color::{gradient_cycle, Palette, Rgb};
use crate::ui::{
    draw_too_small, display_width, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::{braille_colored_lines, Canvas, BG};
use super::clock;
use super::sysmon::QuickMonitor;

const MIN_COLS: usize = 64;
const MIN_ROWS: usize = 20;
const WHITE: Rgb = Rgb::new(240, 248, 255);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Layout {
    Quad,
    Duo,
}

impl Layout {
    fn label(self) -> &'static str {
        match self {
            Layout::Quad => "2×2 赛博驾驶舱",
            Layout::Duo => "左右双屏 · 星环与线框",
        }
    }
}

struct SceneState {
    time: f32,
    layout: Layout,
    paused: bool,
    audio: f32,
    monitor: QuickMonitor,
    cpu: Vec<f32>,
    mem: Vec<f32>,
    disk: Vec<f32>,
    net: Vec<f32>,
    last_sample: Instant,
}

impl SceneState {
    fn new() -> Self {
        let mut monitor = QuickMonitor::new();
        let s = monitor.sample();
        let mut st = Self {
            time: 0.0,
            layout: Layout::Quad,
            paused: false,
            audio: 0.0,
            monitor,
            cpu: Vec::new(),
            mem: Vec::new(),
            disk: Vec::new(),
            net: Vec::new(),
            last_sample: Instant::now() - Duration::from_secs(1),
        };
        st.push_sample(s.cpu, s.mem_pct, s.disk_pct, s.net_down_bps + s.net_up_bps);
        st
    }

    fn push_sample(&mut self, cpu: f32, mem: f32, disk: f32, net_bps: f32) {
        let push = |v: &mut Vec<f32>, x: f32| {
            v.push(x.clamp(0.0, 1.0));
            if v.len() > 80 {
                v.remove(0);
            }
        };
        push(&mut self.cpu, cpu / 100.0);
        push(&mut self.mem, mem / 100.0);
        push(&mut self.disk, disk / 100.0);
        let net_norm = ((1.0 + net_bps.max(0.0)).log10() / 7.2).clamp(0.0, 1.0);
        push(&mut self.net, net_norm);
    }

    fn tick(&mut self, dt: f32, spectrum: Option<&audio::Spectrum>) {
        if self.paused {
            return;
        }
        self.time += dt;
        if let Some(sp) = spectrum {
            let snap = sp.snapshot();
            let target = (snap.rms * 3.0 + snap.bars.iter().sum::<f32>() / 4.0).clamp(0.0, 1.0);
            self.audio = self.audio * 0.86 + target * 0.14;
        }
        if self.last_sample.elapsed() >= Duration::from_millis(350) {
            let s = self.monitor.sample();
            self.push_sample(s.cpu, s.mem_pct, s.disk_pct, s.net_down_bps + s.net_up_bps);
            self.last_sample = Instant::now();
        }
    }

    fn latest(&self) -> (f32, f32, f32, f32) {
        (
            self.cpu.last().copied().unwrap_or(0.0) * 100.0,
            self.mem.last().copied().unwrap_or(0.0) * 100.0,
            self.disk.last().copied().unwrap_or(0.0) * 100.0,
            self.net.last().copied().unwrap_or(0.0),
        )
    }
}

// ===== 各面板绘制 =====

pub(crate) fn draw_eye(canvas: &mut Canvas, palette: &Palette, t: f32, audio: f32) {
    let (pw, ph) = (canvas.w as f32, canvas.h as f32);
    let cx = pw * 0.5;
    let cy = ph * 0.5;
    let scale = (pw.min(ph) * 0.47).max(4.0);
    let pupil = 0.24 + audio * 0.10;
    for y in 0..canvas.h {
        for x in 0..canvas.w {
            let dx = (x as f32 - cx) / scale;
            let dy = (y as f32 - cy) / scale;
            let r = (dx * dx + dy * dy).sqrt();
            if r > 1.0 {
                continue;
            }
            let phi = dy.atan2(dx) - t * 0.45;
            let c = (8.0 * phi / 2.0).cos().abs();
            let petal = 0.16 + 0.80 * c.powf(0.75) - 0.16 * c.powi(18);
            if r < pupil {
                // 瞳孔内部保持暗，只留一圈冷光边缘
                continue;
            }
            if r < petal && r < 0.96 {
                let col = gradient_cycle(palette.stops, (phi / (std::f32::consts::TAU) + 0.5) * 0.6 + r * 0.35 + t * 0.03);
                let ray = ((phi * 12.0).sin() * 0.5 + 0.5) * 0.55 + 0.45;
                let ring = (r * 26.0).sin().abs() * 0.25 + 0.75;
                canvas.add_px(x as i32, y as i32, col, (ray * ring * (0.95 - r * 0.35)).clamp(0.0, 1.0));
            } else if (r - pupil).abs() < 0.035 {
                let glow = gradient_cycle(palette.stops, 0.55 + t * 0.04);
                canvas.add_px(x as i32, y as i32, Rgb::mix(glow, WHITE, 0.45), 0.95);
            } else if r < 0.99 && ((dx * 0.9 + dy * 0.9) * 10.0 + t).sin().abs() > 0.88 {
                canvas.add_px(x as i32, y as i32, gradient_cycle(palette.stops, 0.25), 0.18);
            }
        }
    }
}

fn draw_chart_line(
    canvas: &mut Canvas,
    series: &[f32],
    color: Rgb,
    alpha: f32,
    scale_y: f32,
) {
    let pw = canvas.w;
    let ph = canvas.h;
    if pw < 2 || ph < 3 || series.is_empty() {
        return;
    }
    let base = (ph - 3) as f32;
    let usable = (ph as f32 * 0.72).max(4.0);
    let n = series.len();
    let x_at = |i: usize| -> f32 {
        let count = n.max(2);
        i as f32 / (count - 1) as f32 * (pw as f32 - 1.0)
    };
    let y_at = |v: f32| -> f32 { (base - v * scale_y * usable).clamp(1.0, base) };
    // 底线与网格
    canvas.line(0.0, base, pw as f32 - 1.0, base, color, 0.25);
    for g in 1..=2 {
        let gy = base - usable * g as f32 / 2.0 * scale_y;
        if gy > 0.0 {
            canvas.line(0.0, gy, pw as f32 - 1.0, gy, color, 0.10);
        }
    }
    let offset = 80usize.saturating_sub(n);
    let mut prev: Option<(f32, f32)> = None;
    for (j, &v) in series.iter().enumerate() {
        let i = offset + j;
        let x = x_at(i);
        let y = y_at(v);
        if let Some((px, py)) = prev {
            canvas.line(px, py, x, y, color, alpha);
        }
        prev = Some((x, y));
    }
    if let Some((lx, ly)) = prev {
        canvas.glow(lx, ly, Rgb::mix(color, WHITE, 0.45), alpha);
    }
}

fn draw_sysmon(canvas: &mut Canvas, palette: &Palette, st: &SceneState) {
    let accent = palette.stops[palette.stops.len() / 2];
    let mid = palette.stops[palette.stops.len() / 3];
    let dim = Rgb::mix(palette.stops[0], BG, 0.2);
    draw_chart_line(canvas, &st.cpu, accent, 0.9, 1.0);
    draw_chart_line(canvas, &st.mem, mid, 0.75, 1.0);
    draw_chart_line(canvas, &st.disk, dim, 0.55, 1.0);
    draw_chart_line(canvas, &st.net, WHITE, 0.65, 1.0);
}

pub(crate) fn draw_warp(canvas: &mut Canvas, palette: &Palette, t: f32, audio: f32) {
    let (pw, ph) = (canvas.w as f32, canvas.h as f32);
    let cx = pw * 0.5;
    let cy = ph * 0.5;
    let fit = (pw.min(ph) * 0.47).max(4.0);
    let stops = palette.stops;
    // 中心声纹光核
    let core_r = 2.0 + audio * 4.0 + (t * 4.0).sin().abs() * 1.2;
    for k in 0..16 {
        let a = k as f32 / 16.0 * std::f32::consts::TAU + t * 0.4;
        canvas.glow(
            cx + a.cos() * core_r,
            cy + a.sin() * core_r,
            gradient_cycle(stops, k as f32 / 16.0 + t * 0.1),
            0.65,
        );
    }
    // 向外扩散的曲速环：外圈同样保持高亮
    let rings = 18usize;
    let phase = (t * 0.55) % 1.0;
    for i in 0..rings {
        let k = (i as f32 + phase) / rings as f32;
        let r = (0.08 + 0.88 * k.powf(1.55)) * fit;
        let col = gradient_cycle(stops, 0.15 + k * 0.85 + t * 0.04);
        let a = (0.22 + k * 0.72).min(0.95);
        let segments = 44usize;
        for seg in 0..segments {
            if (seg + i) % 5 == 0 {
                continue;
            }
            let a0 = seg as f32 / segments as f32 * std::f32::consts::TAU + t * (0.25 + k * 0.8);
            let a1 = (seg + 1) as f32 / segments as f32 * std::f32::consts::TAU + t * (0.25 + k * 0.8);
            let x0 = cx + a0.cos() * r;
            let y0 = cy + a0.sin() * r * 0.72;
            let x1 = cx + a1.cos() * r;
            let y1 = cy + a1.sin() * r * 0.72;
            canvas.line(x0, y0, x1, y1, col, a);
        }
        if i >= rings - 2 {
            // 最外两圈补上十字辉光，避免“外圈看不见”
            for q in 0..8 {
                let ang = q as f32 / 8.0 * std::f32::consts::TAU + t * 0.2;
                canvas.glow(cx + ang.cos() * r, cy + ang.sin() * r * 0.72, col, 0.55);
            }
        }
    }
    // 径向星流
    for s in 0..26u32 {
        let ang = s as f32 * 0.73 + 0.2;
        let sp = 0.35 + (s % 5) as f32 * 0.14;
        let k = (t * sp + s as f32 * 0.19) % 1.0;
        let r0 = 0.12 * fit + k * 0.75 * fit;
        let r1 = (r0 + 0.08 * fit).min(0.92 * fit);
        let col = gradient_cycle(stops, 0.3 + (s % 7) as f32 * 0.1);
        canvas.line(cx + ang.cos() * r0, cy + ang.sin() * r0 * 0.72, cx + ang.cos() * r1, cy + ang.sin() * r1 * 0.72, col, 0.28 + k * 0.4);
    }
}

fn ico_mesh() -> (Vec<(f32, f32, f32)>, Vec<(usize, usize)>) {
    let p = 1.618_034f32;
    let raw = [
        (0.0, 1.0, p),
        (0.0, -1.0, p),
        (0.0, 1.0, -p),
        (0.0, -1.0, -p),
        (1.0, p, 0.0),
        (-1.0, p, 0.0),
        (1.0, -p, 0.0),
        (-1.0, -p, 0.0),
        (p, 0.0, 1.0),
        (-p, 0.0, 1.0),
        (p, 0.0, -1.0),
        (-p, 0.0, -1.0),
    ];
    let norm = (1.0 + p * p).sqrt();
    let verts: Vec<(f32, f32, f32)> = raw
        .iter()
        .map(|&(x, y, z)| (x / norm, y / norm, z / norm))
        .collect();
    let mut edges = Vec::new();
    for i in 0..verts.len() {
        for j in i + 1..verts.len() {
            let d2 = (verts[i].0 - verts[j].0).powi(2)
                + (verts[i].1 - verts[j].1).powi(2)
                + (verts[i].2 - verts[j].2).powi(2);
            // 正二十面体边长约 1.051，相邻顶点距离平方约 1.106
            if (d2 - 1.1056).abs() < 0.08 {
                edges.push((i, j));
            }
        }
    }
    (verts, edges)
}

pub(crate) fn draw_wireframe(canvas: &mut Canvas, palette: &Palette, t: f32) {
    let (pw, ph) = (canvas.w as f32, canvas.h as f32);
    let cx = pw * 0.5;
    let cy = ph * 0.5;
    let fit = (pw.min(ph) * 0.38).max(4.0);
    let (verts, edges) = ico_mesh();
    let ay = t * 0.7;
    let ax = t * 0.43 + 0.4;
    let (sy, cyy) = ay.sin_cos();
    let (sx, cxx) = ax.sin_cos();
    let mut pts = Vec::with_capacity(verts.len());
    let mut depth = Vec::with_capacity(verts.len());
    for &(x, y, z) in &verts {
        let x1 = x * cyy + z * sy;
        let z1 = -x * sy + z * cyy;
        let y1 = y * cxx - z1 * sx;
        let z2 = y * sx + z1 * cxx;
        let persp = 2.9 / (2.9 + z2);
        pts.push((cx + x1 * fit * persp, cy + y1 * fit * persp));
        depth.push(z2);
    }
    for &(a, b) in &edges {
        let d = ((depth[a] + depth[b]) * 0.5 + 1.2) / 2.4;
        let col = gradient_cycle(palette.stops, d.clamp(0.0, 1.0) * 0.8 + t * 0.04);
        let alpha = (0.45 + (1.0 - d.clamp(0.0, 1.0)) * 0.5).min(0.95);
        canvas.line(pts[a].0, pts[a].1, pts[b].0, pts[b].1, col, alpha);
    }
    for (i, &(x, y)) in pts.iter().enumerate() {
        canvas.glow(x, y, gradient_cycle(palette.stops, i as f32 / 12.0 + t * 0.05), 0.55);
    }
}

const SEG_DIGITS: [[u8; 7]; 10] = [
    [1, 1, 1, 1, 1, 1, 0],
    [0, 1, 1, 0, 0, 0, 0],
    [1, 1, 0, 1, 1, 0, 1],
    [1, 1, 1, 1, 0, 0, 1],
    [0, 1, 1, 0, 0, 1, 1],
    [1, 0, 1, 1, 0, 1, 1],
    [1, 0, 1, 1, 1, 1, 1],
    [1, 1, 1, 0, 0, 0, 0],
    [1, 1, 1, 1, 1, 1, 1],
    [1, 1, 1, 1, 0, 1, 1],
];

fn draw_seg_digit(canvas: &mut Canvas, x: i32, y: i32, w: i32, h: i32, digit: usize, color: Rgb) {
    let s = &SEG_DIGITS[digit.min(9)];
    let mid = y + h / 2;
    let inset = 1;
    let seg = |c: &mut Canvas, x0: i32, y0: i32, x1: i32, y1: i32| {
        for off in -1..=1 {
            c.line(
                (x0 + off).clamp(0, c.w as i32 - 1) as f32,
                y0 as f32,
                (x1 + off).clamp(0, c.w as i32 - 1) as f32,
                y1 as f32,
                color,
                0.9,
            );
        }
    };
    // a 上 / b 右上 / c 右下 / d 下 / e 左下 / f 左上 / g 中
    if s[0] == 1 {
        seg(canvas, x + inset, y, x + w - inset, y);
    }
    if s[1] == 1 {
        seg(canvas, x + w, y + inset, x + w, mid - 1);
    }
    if s[2] == 1 {
        seg(canvas, x + w, mid + 1, x + w, y + h - inset);
    }
    if s[3] == 1 {
        seg(canvas, x + inset, y + h, x + w - inset, y + h);
    }
    if s[4] == 1 {
        seg(canvas, x, mid + 1, x, y + h - inset);
    }
    if s[5] == 1 {
        seg(canvas, x, y + inset, x, mid - 1);
    }
    if s[6] == 1 {
        seg(canvas, x + inset, mid, x + w - inset, mid);
    }
    canvas.glow((x + w / 2) as f32, mid as f32, color, 0.22);
}

fn draw_clock(canvas: &mut Canvas, palette: &Palette, t: f32) {
    let (h, m, s) = clock::local_time_hms();
    let text = format!("{h:02}{m:02}{s:02}");
    let (pw, ph) = (canvas.w as i32, canvas.h as i32);
    if pw < 40 || ph < 14 {
        return;
    }
    let colon_w = 5;
    let digit_w = ((pw - 6 * colon_w - 8) / 6).clamp(5, 16);
    let digit_h = ((ph as f32 * 0.52) as i32).clamp(9, 30);
    let gap = 2;
    let total_w = digit_w * 6 + gap * 5 + 3;
    let ox = (pw - total_w) / 2;
    let oy = ((ph - digit_h) as f32 * 0.28).max(1.0) as i32;
    let accent = palette.stops[palette.stops.len() / 2];
    let mut x = ox;
    for (i, ch) in text.chars().enumerate() {
        let d = ch.to_digit(10).unwrap_or(0) as usize;
        let col = gradient_cycle(palette.stops, 0.35 + i as f32 * 0.08 + t * 0.03);
        draw_seg_digit(canvas, x, oy, digit_w, digit_h, d, col);
        x += digit_w + gap;
        if i == 1 || i == 3 {
            let blink = if (t * 2.0).sin() > -0.55 { 0.95 } else { 0.25 };
            for off in 0..2 {
                canvas.glow((x + off) as f32, (oy + digit_h / 3) as f32, accent, blink);
                canvas.glow((x + off) as f32, (oy + digit_h * 2 / 3) as f32, accent, blink);
            }
            x += 3;
        }
    }
    // 今日进度条
    let day_secs = (h * 3600 + m * 60 + s) as f32;
    let frac = (day_secs / 86400.0).clamp(0.0, 1.0);
    let bar_x0 = 5.0;
    let bar_x1 = pw as f32 - 6.0;
    let bar_y = (ph - 3) as f32;
    if bar_x1 > bar_x0 + 4.0 {
        canvas.line(bar_x0, bar_y, bar_x1, bar_y, Rgb::mix(palette.stops[0], BG, 0.35), 0.55);
        let head = bar_x0 + (bar_x1 - bar_x0) * frac;
        canvas.line(bar_x0, bar_y, head, bar_y, accent, 0.95);
        canvas.glow(head, bar_y, Rgb::mix(accent, WHITE, 0.5), 0.9);
    }
}

fn draw_clock_panel(canvas: &mut Canvas, palette: &Palette, t: f32) {
    draw_clock(canvas, palette, t);
}

fn draw_matrix_pane(
    buf: &mut Vec<u8>,
    x: usize,
    y: usize,
    iw: usize,
    ih: usize,
    palette: &Palette,
    t: f32,
) {
    if iw == 0 || ih == 0 {
        return;
    }
    const GLYPHS: &[char] = &[
        '0', '1', '7', 'ｱ', 'ｲ', 'ｳ', 'ｴ', 'ｵ', 'ｶ', 'ｷ', 'ｸ', 'ｹ', 'ｺ', 'ｻ', 'ｼ', 'ｽ', 'ｾ', 'ｿ', 'ﾀ', 'ﾂ',
        'ﾃ', 'ﾅ', 'ﾆ', 'ﾇ', 'ﾈ', 'ﾊ', 'ﾋ', 'ﾎ', 'ﾏ', 'ﾐ', 'ﾑ', 'ﾒ', 'ﾓ', 'ﾔ', 'ﾕ', 'ﾖ', 'ﾗ', 'ﾘ', 'ﾙ', 'ﾚ',
        'ﾛ', 'ﾜ', 'ﾝ', ':', '=', '*', '+', '-',
    ];
    let accent = palette.stops[palette.stops.len() / 2];
    let bright = palette.stops[palette.stops.len() - 1];
    for row in 0..ih {
        let mut line = String::with_capacity(iw * 20);
        for col in 0..iw {
            let h = (col as u32).wrapping_mul(2654435761) ^ 0x9E37_79B9;
            let speed = 2.0 + (h % 100) as f32 / 100.0 * 4.5;
            let span = (ih as f32 + 8.0).max(1.0);
            let head = (t * speed + (h % 97) as f32 * 0.55) % span - 4.0;
            let d = head - row as f32;
            if d >= 0.0 && d < 7.0 {
                let idx = ((col as u32 * 31 + row as u32 * 17 + (t * speed) as u32) % GLYPHS.len() as u32) as usize;
                let ch = GLYPHS[idx];
                let col_rgb = if d < 0.7 {
                    Rgb::mix(bright, WHITE, 0.65)
                } else {
                    Rgb::mix(accent, BG, (d / 7.0 * 0.72).clamp(0.0, 0.72))
                };
                line.push_str(&format!("\x1b[38;2;{};{};{}m{}", col_rgb.r, col_rgb.g, col_rgb.b, ch));
            } else {
                line.push(' ');
            }
        }
        line.push_str("\x1b[0m");
        put_at(buf, x, y + row, &line);
    }
}

fn draw_pane_box(
    buf: &mut Vec<u8>,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    palette: &Palette,
    phase: f32,
    title: &str,
) -> Option<(usize, usize, usize, usize)> {
    if w < 8 || h < 4 {
        return None;
    }
    let accent = palette.stops[palette.stops.len() / 2];
    let corner = gradient_cycle(palette.stops, phase + y as f32 * 0.02);
    put_at(buf, x, y, &format!("{}╔", fg(corner)));
    put_at(buf, x + 1, y, &gradient_rule_plain(w - 2, '═', palette.stops, phase + y as f32 * 0.02));
    put_at(buf, x + w - 1, y, &format!("{}╗", fg(corner)));
    put_at(buf, x, y + h - 1, &format!("{}╚", fg(corner)));
    put_at(buf, x + 1, y + h - 1, &gradient_rule_plain(w - 2, '═', palette.stops, phase + 0.3));
    put_at(buf, x + w - 1, y + h - 1, &format!("{}╝", fg(corner)));
    for row in 1..h - 1 {
        let c = gradient_cycle(palette.stops, row as f32 / h as f32 + phase);
        put_at(buf, x, y + row, &format!("{}║", fg(c)));
        put_at(buf, x + w - 1, y + row, &format!("{}║", fg(c)));
    }
    let t_plain = truncate_width(title, w.saturating_sub(6));
    let padded = format!(" {} ", t_plain);
    put_at(buf, x + 2, y, &format!("{}{}", fg(accent), padded));
    Some((x + 1, y + 1, w - 2, h - 2))
}

fn render_braille_pane(
    buf: &mut Vec<u8>,
    ix: usize,
    iy: usize,
    iw: usize,
    ih: usize,
    canvas: &Canvas,
) {
    let lines = braille_colored_lines(&canvas.px, iw * 2, ih * 4);
    for (r, line) in lines.iter().enumerate() {
        if r >= ih {
            break;
        }
        put_at(buf, ix, iy + r, line);
    }
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    st: &SceneState,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(MIN_COLS);
    let rows = tty_rows.max(MIN_ROWS);
    let inner_w = cols - 2;
    let accent = palette.stops[palette.stops.len() / 2];
    let mid = palette.stops[palette.stops.len() / 3];
    let dim = Rgb::mix(palette.stops[0], BG, 0.35);
    let phase = -st.time * 0.05;
    let title = " PHOSPHOR // 多模块分屏画廊 ";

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
    let corner = gradient_cycle(palette.stops, phase);
    put_at(&mut buf, 0, 0, &format!("{}╔", fg(corner)));
    put_at(&mut buf, 1, 0, &gradient_rule_plain(cols - 2, '═', palette.stops, phase));
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));
    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(&mut buf, 1, rows - 1, &gradient_rule_plain(cols - 2, '═', palette.stops, phase));
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));
    for y in 1..rows - 1 {
        let col = gradient_cycle(palette.stops, y as f32 / rows as f32 + phase);
        put_at(&mut buf, 0, y, &format!("{}║", fg(col)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(col)));
    }
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let (h, m, s) = clock::local_time_hms();
    let info_left = format!(
        "{} · {:02}:{:02}:{:02} · 布局 Tab 切换",
        st.layout.label(),
        h,
        m,
        s
    );
    let right = if st.paused { "‖ 已暂停" } else { "● 多屏实时" };
    let right_w = display_width(right);
    let left_shown = truncate_width(&info_left, inner_w.saturating_sub(right_w + 4).max(1));
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), left_shown));
    if right_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - right_w,
            1,
            &format!("{}{}", fg(if st.paused { dim } else { accent }), right),
        );
    }
    let sep = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep), "─".repeat(inner_w)));

    let area_x = 1usize;
    let area_y = 3usize;
    let area_w = inner_w;
    let area_h = rows.saturating_sub(6);
    let (cpu, mem, disk, net_norm) = st.latest();

    match st.layout {
        Layout::Quad => {
            let left_w = (area_w.saturating_sub(1)) / 2;
            let right_w = area_w.saturating_sub(1).saturating_sub(left_w);
            let top_h = (area_h.saturating_sub(1)) / 2;
            let bottom_h = area_h.saturating_sub(1).saturating_sub(top_h);
            let rx = area_x + left_w + 1;
            let by = area_y + top_h + 1;

            // 1. 赛博之眼
            if let Some((ix, iy, iw, ih)) = draw_pane_box(
                &mut buf,
                area_x,
                area_y,
                left_w,
                top_h,
                palette,
                phase,
                "赛博之眼",
            ) {
                let mut c = Canvas::new(iw * 2, ih * 4);
                draw_eye(&mut c, palette, st.time, st.audio);
                render_braille_pane(&mut buf, ix, iy, iw, ih, &c);
            }
            // 2. 系统监视器
            if let Some((ix, iy, iw, ih)) = draw_pane_box(
                &mut buf,
                rx,
                area_y,
                right_w,
                top_h,
                palette,
                phase + 0.15,
                &format!("系统监视器 · CPU {cpu:.0}% 内存 {mem:.0}%"),
            ) {
                let mut c = Canvas::new(iw * 2, ih * 4);
                draw_sysmon(&mut c, palette, st);
                render_braille_pane(&mut buf, ix, iy, iw, ih, &c);
            }
            // 3. 数字雨
            if let Some((ix, iy, iw, ih)) = draw_pane_box(
                &mut buf,
                area_x,
                by,
                left_w,
                bottom_h,
                palette,
                phase + 0.3,
                "数字雨 · Matrix",
            ) {
                draw_matrix_pane(&mut buf, ix, iy, iw, ih, palette, st.time);
            }
            // 4. 终端时钟
            if let Some((ix, iy, iw, ih)) = draw_pane_box(
                &mut buf,
                rx,
                by,
                right_w,
                bottom_h,
                palette,
                phase + 0.45,
                &format!("终端时钟 · 磁盘 {disk:.0}% 网络 {:.0}%", net_norm * 100.0),
            ) {
                let mut c = Canvas::new(iw * 2, ih * 4);
                draw_clock_panel(&mut c, palette, st.time);
                render_braille_pane(&mut buf, ix, iy, iw, ih, &c);
            }
        }
        Layout::Duo => {
            let left_w = (area_w.saturating_sub(1)) / 2;
            let right_w = area_w.saturating_sub(1).saturating_sub(left_w);
            let rx = area_x + left_w + 1;
            if let Some((ix, iy, iw, ih)) = draw_pane_box(
                &mut buf,
                area_x,
                area_y,
                left_w,
                area_h,
                palette,
                phase,
                "曲速星环 · WARP",
            ) {
                let mut c = Canvas::new(iw * 2, ih * 4);
                draw_warp(&mut c, palette, st.time, st.audio);
                render_braille_pane(&mut buf, ix, iy, iw, ih, &c);
            }
            if let Some((ix, iy, iw, ih)) = draw_pane_box(
                &mut buf,
                rx,
                area_y,
                right_w,
                area_h,
                palette,
                phase + 0.2,
                "3D 线框 · ICOSAHEDRON",
            ) {
                let mut c = Canvas::new(iw * 2, ih * 4);
                draw_wireframe(&mut c, palette, st.time);
                render_braille_pane(&mut buf, ix, iy, iw, ih, &c);
            }
        }
    }

    let hint = " Tab 切换分屏布局   空格 暂停   R 清空曲线   Q/Esc 返回";
    put_at(
        &mut buf,
        2,
        rows - 2,
        &format!("{}{}", fg(dim), truncate_width(hint, inner_w.saturating_sub(2))),
    );
    put_at(
        &mut buf,
        2,
        rows - 3,
        &format!(
            "{}{}",
            fg(accent),
            truncate_width(
                " 真正同时运行的多个模块：不用切来切去，一个屏幕全都要",
                inner_w.saturating_sub(2)
            )
        ),
    );

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

/// 运行多模块分屏画廊（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette, spectrum: &audio::Spectrum) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut st = SceneState::new();
    let mut last = Instant::now();
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.1);
        last = Instant::now();
        st.tick(dt, Some(spectrum));
        draw_frame(out, palette, &st, viewport.0, viewport.1, force_clear)?;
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
                        KeyCode::Tab | KeyCode::Char('1') | KeyCode::Char('2') => {
                            st.layout = match (st.layout, key.code) {
                                (_, KeyCode::Char('1')) => Layout::Quad,
                                (_, KeyCode::Char('2')) => Layout::Duo,
                                (Layout::Quad, _) => Layout::Duo,
                                (Layout::Duo, _) => Layout::Quad,
                            };
                        }
                        KeyCode::Char(' ') => st.paused = !st.paused,
                        KeyCode::Char('r') | KeyCode::Char('R') => {
                            st.cpu.clear();
                            st.mem.clear();
                            st.disk.clear();
                            st.net.clear();
                            st.last_sample = Instant::now() - Duration::from_secs(1);
                        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::PALETTES;

    #[test]
    fn icosahedron_has_12_vertices_and_30_edges() {
        let (v, e) = ico_mesh();
        assert_eq!(v.len(), 12);
        assert_eq!(e.len(), 30);
    }

    #[test]
    fn tick_samples_and_pauses() {
        let mut st = SceneState::new();
        assert!(!st.cpu.is_empty());
        st.tick(0.1, None);
        let t0 = st.time;
        assert!(t0 > 0.0);
        st.paused = true;
        st.tick(0.1, None);
        assert_eq!(st.time, t0);
        st.paused = false;
        st.tick(0.1, None);
        assert!(st.time > t0);
    }

    #[test]
    fn scene_renderers_light_up_pixels() {
        let pal = &PALETTES[1];
        let mut c = Canvas::new(100, 40);
        draw_eye(&mut c, pal, 0.5, 0.6);
        let lit = c.px.iter().filter(|p| p.r as u32 + p.g as u32 + p.b as u32 >= 30).count();
        assert!(lit > 30, "eye lit={lit}");

        let mut c2 = Canvas::new(120, 60);
        draw_warp(&mut c2, pal, 1.2, 0.4);
        let lit2 = c2.px.iter().filter(|p| p.r as u32 + p.g as u32 + p.b as u32 >= 30).count();
        assert!(lit2 > 200, "warp lit={lit2}");

        let mut c3 = Canvas::new(100, 40);
        draw_wireframe(&mut c3, pal, 1.0);
        let lit3 = c3.px.iter().filter(|p| p.r as u32 + p.g as u32 + p.b as u32 >= 30).count();
        assert!(lit3 > 60, "wire lit={lit3}");

        let mut c4 = Canvas::new(140, 40);
        draw_clock(&mut c4, pal, 0.8);
        let lit4 = c4.px.iter().filter(|p| p.r as u32 + p.g as u32 + p.b as u32 >= 30).count();
        assert!(lit4 > 100, "clock lit={lit4}");
    }

    #[test]
    fn draw_frame_renders_layouts_and_tiny_window() {
        let pal = &PALETTES[4];
        let mut st = SceneState::new();
        let mut out = Vec::new();
        draw_frame(&mut out, pal, &st, 100, 30, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("PHOSPHOR // 多模块分屏画廊"));
        assert!(text.contains("2×2 赛博驾驶舱"));
        assert!(text.contains("赛博之眼"));
        assert!(text.contains("系统监视器"));
        assert!(text.contains("数字雨"));
        assert!(text.contains("终端时钟"));

        st.layout = Layout::Duo;
        let mut out2 = Vec::new();
        draw_frame(&mut out2, pal, &st, 100, 30, true).unwrap();
        let text2 = String::from_utf8_lossy(&out2);
        assert!(text2.contains("左右双屏"));
        assert!(text2.contains("曲速星环"));
        assert!(text2.contains("3D 线框"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, pal, &st, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}