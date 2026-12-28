//! 共享 Braille 点阵画布：每格 2×4 像素，支持加法混色与辉光线条渲染。

use crate::color::Rgb;

/// 模块统一的深空底色
pub(crate) const BG: Rgb = Rgb::new(4, 6, 14);

/// Braille 点阵里 2×4 的每个点对应的位（列优先，标准 Unicode 盲文编码）
const BRAILLE_BITS: [[u32; 2]; 4] = [
    [0x01, 0x08],
    [0x02, 0x10],
    [0x04, 0x20],
    [0x40, 0x80],
];

/// 加法混合的 Braille 画布：每个点保存叠加后的 RGB
pub(crate) struct Canvas {
    pub(crate) w: usize,
    pub(crate) h: usize,
    pub(crate) px: Vec<Rgb>,
}

impl Canvas {
    pub(crate) fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            px: vec![Rgb::new(0, 0, 0); w * h],
        }
    }

    pub(crate) fn add_px(&mut self, x: i32, y: i32, c: Rgb, alpha: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        let p = &mut self.px[y as usize * self.w + x as usize];
        p.r = (p.r as f32 + c.r as f32 * a).min(255.0) as u8;
        p.g = (p.g as f32 + c.g as f32 * a).min(255.0) as u8;
        p.b = (p.b as f32 + c.b as f32 * a).min(255.0) as u8;
    }

    /// 画一个带十字辉光的光点
    pub(crate) fn glow(&mut self, x: f32, y: f32, c: Rgb, alpha: f32) {
        let xi = x.round() as i32;
        let yi = y.round() as i32;
        self.add_px(xi, yi, c, alpha);
        let halo = alpha * 0.34;
        self.add_px(xi - 1, yi, c, halo);
        self.add_px(xi + 1, yi, c, halo);
        self.add_px(xi, yi - 1, c, halo);
        self.add_px(xi, yi + 1, c, halo * 0.6);
    }

    /// 用 DDA 画线
    pub(crate) fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb, alpha: f32) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
        let steps = steps.min(700);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            self.add_px(
                (x0 + dx * t).round() as i32,
                (y0 + dy * t).round() as i32,
                c,
                alpha,
            );
        }
    }
}

/// 把 2×4 点阵画布合成为 Braille 字符（每格一个平均前景色）
pub(crate) fn render_braille(px: &[Rgb], pw: usize, ph: usize) -> Vec<(char, Rgb)> {
    let cells_w = pw / 2;
    let cells_h = ph / 4;
    let mut out = Vec::with_capacity(cells_w * cells_h);
    for cy in 0..cells_h {
        for cx in 0..cells_w {
            let mut mask = 0u32;
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut count = 0u32;
            for (dy, row) in BRAILLE_BITS.iter().enumerate() {
                let py = cy * 4 + dy;
                for (dx, bit) in row.iter().enumerate() {
                    let c = px[py * pw + cx * 2 + dx];
                    if c.r as u32 + c.g as u32 + c.b as u32 >= 30 {
                        mask |= *bit;
                        r += c.r as u32;
                        g += c.g as u32;
                        b += c.b as u32;
                        count += 1;
                    }
                }
            }
            if mask == 0 || count == 0 {
                out.push((' ', BG));
            } else {
                let ch = char::from_u32(0x2800 + mask).unwrap_or(' ');
                out.push((
                    ch,
                    Rgb::new((r / count) as u8, (g / count) as u8, (b / count) as u8),
                ));
            }
        }
    }
    out
}

/// 把 Braille 画布按终端行输出为带 ANSI 前景色的字符串（每行宽 pw/2）
pub(crate) fn braille_colored_lines(px: &[Rgb], pw: usize, ph: usize) -> Vec<String> {
    let cells = render_braille(px, pw, ph);
    let cells_w = pw / 2;
    let cells_h = ph / 4;
    let mut lines = Vec::with_capacity(cells_h);
    for cy in 0..cells_h {
        let mut line = String::with_capacity(cells_w * 8);
        let mut last: Option<Rgb> = None;
        for cx in 0..cells_w {
            let (ch, col) = cells[cy * cells_w + cx];
            if last != Some(col) {
                line.push_str(&format!("\x1b[38;2;{};{};{}m", col.r, col.g, col.b));
                last = Some(col);
            }
            line.push(ch);
        }
        line.push_str("\x1b[0m");
        lines.push(line);
    }
    lines
}