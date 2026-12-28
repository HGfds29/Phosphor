use std::io;

use crossterm::cursor::MoveTo;
use crossterm::style::Print;
use crossterm::queue;

use crate::audio::EQ_BARS;
use crate::color::{self, Rgb};
use crate::ui::{char_width, display_width, luma, pad_right, scale, truncate_width};

/// 4 格迷你均衡器：把真实音频电平（0.0~1.0）映射成 8 级方块字符
pub(super) fn bars_plain(bars: &[f32; EQ_BARS]) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    bars.iter()
        .map(|v| {
            let idx = (v.clamp(0.0, 1.0) * 7.999) as usize;
            LEVELS[idx.min(LEVELS.len() - 1)]
        })
        .collect()
}

/// 横向滚动：文字不超过宽度就原样右补空格；超长则在「文字 + 4 空格 + 文字」上循环取窗口。
/// 开头先停留 1.2 秒再以每秒 10 列的速度滚动（按终端显示列计算，兼容中英文混排）。
pub(super) fn marquee_window(text: &str, width: usize, time: f32) -> String {
    if width == 0 {
        return String::new();
    }
    let w = display_width(text);
    if w <= width {
        return pad_right(text, width);
    }
    const HOLD: f32 = 1.2;
    const SPEED: f32 = 10.0; // 列/秒
    const GAP: &str = "    ";
    let cycle = w + display_width(GAP);
    let t = (time - HOLD).max(0.0);
    let offset = ((t * SPEED) as usize) % cycle;
    let combined = format!("{text}{GAP}{text}");
    slice_width(&combined, offset, width)
}

/// 按终端显示列截取：从 `start` 列开始取 `width` 列，宽字符被切到时用空格占位，结果宽度恰好为 width
pub(super) fn slice_width(s: &str, start: usize, width: usize) -> String {
    let mut out = String::new();
    let mut col = 0usize;
    let mut out_w = 0usize;
    for ch in s.chars() {
        let cw = char_width(ch);
        let ch_start = col;
        col += cw;
        if col <= start {
            continue;
        }
        if ch_start < start {
            // 窗口起点落在宽字符中间：补空格占位
            let missing = start - ch_start;
            if out_w + missing <= width {
                out.push_str(&" ".repeat(missing));
                out_w += missing;
            }
            continue;
        }
        if out_w + cw > width {
            break;
        }
        out.push(ch);
        out_w += cw;
        if out_w >= width {
            break;
        }
    }
    if out_w < width {
        out.push_str(&" ".repeat(width - out_w));
    }
    out
}

/// 配色列表里未选中的行：名称按该配色自身渐变着色，说明文字用暗色
#[allow(clippy::too_many_arguments)]
pub(super) fn picker_plain_row(
    prefix: &str,
    label: &str,
    desc: &str,
    right: &str,
    stops: &[Rgb],
    width: usize,
    phase: f32,
    dim: Rgb,
) -> String {
    let left_plain = format!("{prefix}{label}  {desc}");
    let plain = bar_line(&left_plain, right, width);
    let label_start = display_width(prefix);
    let label_end = label_start + display_width(label);
    let right_w = display_width(right);
    let plain_w = display_width(&plain);
    let right_start = if !right.is_empty() && plain_w >= right_w && plain.ends_with(right) {
        plain_w - right_w
    } else {
        usize::MAX
    };
    let mut out = String::with_capacity(plain.len() * 20);
    let mut col = 0usize;
    for ch in plain.chars() {
        let cw = char_width(ch);
        let color = if col >= label_start && col < label_end {
            color::gradient_cycle(stops, col as f32 / width.max(1) as f32 + phase * 0.35)
        } else if col >= right_start {
            color::gradient_cycle(stops, phase + 0.3)
        } else {
            dim
        };
        let mut tmp = [0u8; 4];
        out.push_str(&color::paint(ch.encode_utf8(&mut tmp), color));
        col += cw;
    }
    out
}

/// 贯穿整行的面板分隔线，可在中间嵌入标题（如 ╟── 模块导航 ──╢）
pub(super) fn panel_rule(cols: usize, label: Option<&str>, stops: &[Rgb], phase: f32) -> String {
    let inner = cols.saturating_sub(2);
    let edge = color::gradient_cycle(stops, phase);
    let mut s = String::new();
    s.push_str(&color::paint("╟", edge));
    match label {
        Some(l) if display_width(l) + 6 <= inner => {
            let lead = 2usize;
            let tail = inner - lead - display_width(l);
            s.push_str(&color::gradient_rule(lead, '─', stops, phase));
            s.push_str(&color::paint(
                l,
                color::gradient_cycle(stops, phase + 0.25),
            ));
            s.push_str(&color::gradient_rule(tail, '─', stops, phase + 0.55));
        }
        _ => s.push_str(&color::gradient_rule(inner, '─', stops, phase)),
    }
    s.push_str(&color::paint("╢", edge));
    s
}

/// 把左侧内容和右侧信息在固定宽度内两端对齐：中间用空格填满
pub(super) fn bar_line(left: &str, right: &str, width: usize) -> String {
    let lw = display_width(left);
    let rw = display_width(right);
    if lw + rw + 2 <= width {
        format!("{}{}{}", left, " ".repeat(width - lw - rw), right)
    } else if lw <= width {
        pad_right(left, width)
    } else {
        pad_right(&truncate_width(left, width), width)
    }
}

/// 渐变高亮选中条：背景横向流动渐变 + 呼吸亮度 + 一道斜向扫光，文字按背景明暗自动选深色/浅色
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_bar(
    text: &str,
    width: usize,
    stops: &[Rgb],
    phase: f32,
    pulse: f32,
    time: f32,
    energy: f32,
) -> String {
    let ink_dark = Rgb::new(8, 10, 14);
    let ink_light = Rgb::new(248, 250, 255);
    let white = Rgb::new(255, 255, 255);
    let w = width.max(1) as f32;
    let sweep = (time * 0.46).rem_euclid(1.26) - 0.13;
    let mut out = String::with_capacity(width * 32);
    let mut col = 0usize;

    let shade = |col: usize| -> (Rgb, Rgb) {
        let t = col as f32 / w;
        let base = color::gradient_cycle(stops, t * 0.8 + phase * 0.7);
        // 一道窄高光带沿选中条扫过；音频能量越高整体越亮一点
        let d = (t - sweep) / 0.075;
        let glint = (-d * d).exp() * 0.42 + energy * 0.07;
        let lit = Rgb::mix(base, white, glint.clamp(0.0, 0.62));
        let bg = scale(lit, pulse);
        let fg = if luma(lit) > 0.58 {
            ink_dark
        } else {
            ink_light
        };
        (bg, fg)
    };

    for ch in text.chars() {
        let cw = char_width(ch);
        if col + cw > width {
            break;
        }
        let (bg, fg) = shade(col);
        out.push_str(&format!(
            "\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m{}",
            fg.r, fg.g, fg.b, bg.r, bg.g, bg.b, ch
        ));
        col += cw;
    }
    while col < width {
        let (bg, _) = shade(col);
        out.push_str(&format!("\x1b[48;2;{};{};{}m ", bg.r, bg.g, bg.b));
        col += 1;
    }
    out.push_str("\x1b[0m");
    out
}

/// 轻量确定性哈希 → [0,1)，用于星尘/火花位置与闪烁相位，无需额外随机数依赖
pub(super) fn hash01(x: usize, y: usize, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(0x9E37_79B1)
        ^ (y as u32).wrapping_mul(0x85EB_CA77)
        ^ seed;
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    (h & 0xFFFF) as f32 / 65535.0
}

/// 菜单下方空白区的动态星尘背景：一行恰好 width 列，星点稀疏、缓慢向左漂移并呼吸闪烁，
/// 音频能量越高整体越亮。只填充菜单结束后的空白行，不会盖住菜单文字。
pub(super) fn ambient_row(width: usize, y: usize, time: f32, stops: &[Rgb], energy: f32) -> String {
    if width == 0 {
        return String::new();
    }
    let drift = (time * 1.4) as usize;
    let deep = Rgb::new(16, 18, 28);
    let mut out = String::with_capacity(width + 64);
    let mut current: Option<Rgb> = None;
    for x in 0..width {
        let sx = (x + drift) % width;
        let h = hash01(sx, y, 0xA53C_9E17);
        if h < 0.030 {
            let tw = ((time * 1.7 + h * 53.0).sin() * 0.5 + 0.5).powf(2.0);
            let bright = (0.20 + 0.55 * tw + 0.20 * energy).clamp(0.0, 1.0);
            let base = color::gradient_cycle(
                stops,
                (sx as f32 * 0.024 + y as f32 * 0.063 + time * 0.04).rem_euclid(1.0),
            );
            let color = Rgb::mix(deep, base, bright);
            let ch = if h < 0.004 {
                if tw > 0.5 { '✦' } else { '✧' }
            } else if h < 0.011 {
                '·'
            } else if h < 0.019 {
                '+'
            } else {
                '·'
            };
            if current != Some(color) {
                out.push_str(&format!("\x1b[38;2;{};{};{}m", color.r, color.g, color.b));
                current = Some(color);
            }
            out.push(ch);
        } else {
            if current.is_some() {
                out.push_str("\x1b[0m");
                current = None;
            }
            out.push(' ');
        }
    }
    if current.is_some() {
        out.push_str("\x1b[0m");
    }
    out
}

/// 左右留白区里的能量轨道：细竖线渐变流动 + 上下往返的光点拖尾，右侧方向相反。
pub(super) fn draw_side_rails(
    buf: &mut Vec<u8>,
    rows: u16,
    cols: usize,
    stops: &[Rgb],
    time: f32,
    energy: f32,
) -> io::Result<()> {
    if cols < 8 || rows < 4 {
        return Ok(());
    }
    let h = (rows - 2).max(1) as f32;
    let white = Rgb::new(255, 255, 255);
    let left_pos = (time * 5.5).rem_euclid(h);
    let right_pos = (h - (time * 4.2 + 2.0).rem_euclid(h)).min(h - 1.0);
    for y in 1..rows - 1 {
        let dist = y as f32 - 1.0;
        let base = color::gradient_cycle(stops, y as f32 / rows as f32 - time * 0.08);
        for (x, head, reverse) in [(1u16, left_pos, false), ((cols - 2) as u16, right_pos, true)] {
            let gap = (dist - head).abs();
            let (ch, color) = if gap < 0.45 {
                (
                    '✦',
                    Rgb::mix(base, white, (0.72 + 0.16 * energy).min(0.92)),
                )
            } else if gap < 1.35 {
                ('•', Rgb::mix(base, white, 0.48 + 0.12 * energy))
            } else if gap < 2.35 {
                ('·', scale(base, 0.78 + 0.10 * energy))
            } else {
                // 稀疏的静态微光，让两侧轨道始终有流动感但不抢内容
                let spark = hash01(y as usize, if reverse { 7 } else { 3 }, 0x5F37_5A1D);
                if spark < 0.16 {
                    ('·', scale(base, 0.34))
                } else {
                    continue;
                }
            };
            queue!(buf, MoveTo(x, y), Print(color::paint(&ch.to_string(), color)))?;
        }
    }
    Ok(())
}
