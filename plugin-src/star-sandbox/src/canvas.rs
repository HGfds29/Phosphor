//! Braille 点阵画布与 ANSI 全屏帧序列化。
//!
//! 宿主只在进入模块和窗口缩放时清屏，平时直接在 (0,0) Print 本帧字符串。
//! 因此每行必须显式定位 `\x1b[y;xH`，且最后一行不超过 `cols - 1` 列，避免触发终端自动换行滚动。

use std::fmt::Write as _;

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy, Default)]
pub struct Cell {
    pub bits: u8,
    pub color: Rgb,
}

pub struct BrailleCanvas {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Cell>,
}

impl BrailleCanvas {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols * rows],
        }
    }

    #[inline]
    pub fn width_px(&self) -> i32 {
        (self.cols * 2) as i32
    }

    #[inline]
    pub fn height_px(&self) -> i32 {
        (self.rows * 4) as i32
    }

    /// 在 Braille 子像素坐标 (x, y) 处叠加一个亮点（加法混色并截断到 255，形成自然辉光）。
    pub fn dot_add(&mut self, x: i32, y: i32, color: Rgb, gain: f32) {
        if x < 0 || y < 0 || x >= self.width_px() || y >= self.height_px() {
            return;
        }
        const BIT_TABLE: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
        let cx = (x as usize) / 2;
        let cy = (y as usize) / 4;
        let bit = BIT_TABLE[(x % 2) as usize][(y % 4) as usize];
        let idx = cy * self.cols + cx;
        let cell = &mut self.cells[idx];
        let was_empty = cell.bits == 0;
        cell.bits |= bit;
        if was_empty {
            // 空格新点：直接写入增益后的颜色
            cell.color = scale_rgb(color, gain);
        } else {
            // 已有点：叠加混色
            cell.color = (
                (cell.color.0 as f32 + color.0 as f32 * gain).min(255.0) as u8,
                (cell.color.1 as f32 + color.1 as f32 * gain).min(255.0) as u8,
                (cell.color.2 as f32 + color.2 as f32 * gain).min(255.0) as u8,
            );
        }
    }

    pub fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgb, gain: f32) {
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let (mut x, mut y) = (x0, y0);
        loop {
            self.dot_add(x, y, color, gain);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// 生成内部画布区域（带左右竖边框）的 ANSI 文本。
    /// 屏幕行号从 `start_screen_row`（0 起）开始，左边框位于第 2 列（1 起）。
    pub fn push_ansi(&self, out: &mut String, start_screen_row: usize) {
        let border_rgb = (90, 110, 140);
        for r in 0..self.rows {
            let screen_row = start_screen_row + r + 1; // ANSI 行号 1 起
            let _ = write!(out, "\x1b[{screen_row};2H");
            let _ = write!(
                out,
                "\x1b[38;2;{};{};{}m│",
                border_rgb.0, border_rgb.1, border_rgb.2
            );
            let mut cur: Option<Rgb> = None;
            for c in 0..self.cols {
                let cell = self.cells[r * self.cols + c];
                if cell.bits == 0 {
                    if cur.is_some() {
                        out.push_str("\x1b[0m");
                        cur = None;
                    }
                    out.push(' ');
                } else {
                    if cur != Some(cell.color) {
                        let _ = write!(
                            out,
                            "\x1b[38;2;{};{};{}m",
                            cell.color.0, cell.color.1, cell.color.2
                        );
                        cur = Some(cell.color);
                    }
                    let ch = char::from_u32(0x2800 + u32::from(cell.bits)).unwrap_or(' ');
                    out.push(ch);
                }
            }
            if cur.is_some() {
                out.push_str("\x1b[0m");
            }
            let _ = write!(
                out,
                "\x1b[38;2;{};{};{}m│\x1b[0m",
                border_rgb.0, border_rgb.1, border_rgb.2
            );
        }
    }
}

pub fn clamp_u8(v: f32) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

pub fn scale_rgb(c: Rgb, s: f32) -> Rgb {
    (clamp_u8(c.0 as f32 * s), clamp_u8(c.1 as f32 * s), clamp_u8(c.2 as f32 * s))
}

pub fn mix_rgb(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    (
        clamp_u8(a.0 as f32 * (1.0 - t) + b.0 as f32 * t),
        clamp_u8(a.1 as f32 * (1.0 - t) + b.1 as f32 * t),
        clamp_u8(a.2 as f32 * (1.0 - t) + b.2 as f32 * t),
    )
}

/// 保证颜色不过暗（与主程序封面取色原则一致）：暗部提亮到可用亮度。
pub fn brighten(c: Rgb, min_max: f32) -> Rgb {
    let max = c.0.max(c.1).max(c.2) as f32;
    if max < 1.0 {
        return (min_max as u8, min_max as u8, min_max as u8);
    }
    if max >= min_max {
        c
    } else {
        scale_rgb(c, min_max / max)
    }
}

/// 从调色板渐变色标中取色（t 取 0..1，可循环）。
pub fn sample_stops(stops: &[Rgb], t: f32) -> Rgb {
    if stops.is_empty() {
        return (120, 240, 255);
    }
    if stops.len() == 1 {
        return brighten(stops[0], 140.0);
    }
    let wrapped = t - t.floor();
    let pos = wrapped * stops.len() as f32;
    let i = (pos.floor() as usize).min(stops.len() - 1);
    let next = (i + 1) % stops.len();
    let frac = pos - i as f32;
    brighten(mix_rgb(stops[i], stops[next], frac), 150.0)
}

pub fn display_width(s: &str) -> usize {
    s.chars()
        .map(|ch| {
            let u = ch as u32;
            let wide = matches!(
                u,
                0x1100..=0x115F
                    | 0x2E80..=0xA4CF
                    | 0xAC00..=0xD7A3
                    | 0xF900..=0xFAFF
                    | 0xFE30..=0xFE4F
                    | 0xFF01..=0xFF60
                    | 0xFFE0..=0xFFE6
                    | 0x20000..=0x3FFFD
            );
            if wide { 2 } else { 1 }
        })
        .sum()
}

/// 把一行纯文本裁剪并按显示宽度补空格到恰好 `width` 列。
pub fn fit_line(text: &str, width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = display_width(&ch.to_string());
        if used + w > width {
            break;
        }
        out.push(ch);
        used += w;
    }
    while used < width {
        out.push(' ');
        used += 1;
    }
    out
}

/// 输出一条整行着色的 HUD 文本行（显式定位 + 定宽填充，不触发自动换行）。
pub fn push_hud_line(out: &mut String, screen_row_1based: usize, text: &str, width: usize, color: Rgb) {
    let _ = write!(
        out,
        "\x1b[{screen_row_1based};1H\x1b[38;2;{};{};{}m{}\x1b[0m",
        color.0,
        color.1,
        color.2,
        fit_line(text, width)
    );
}
