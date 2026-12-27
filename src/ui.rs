//! 终端绘制公共工具：显示宽度、文本裁剪/折行、ANSI 颜色与光标定位。
//! 菜单和各个内置/插件模块共用这里的函数，避免每个模块各写一份。

use std::io::{self, Write as _};

use crossterm::cursor::MoveTo;
use crossterm::queue;
use crossterm::style::{Print, ResetColor};
use crossterm::terminal::{
    self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate,
};

use crate::color::{self, Palette, Rgb};

/// 单个字符的终端显示宽度（CJK 等宽字符按 2 列算）
pub(crate) fn char_width(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 => 2,
        _ => 1,
    }
}

pub(crate) fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

pub(crate) fn truncate_width(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut w = 0usize;
    for ch in s.chars() {
        let cw = char_width(ch);
        if w + cw > max {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out
}

pub(crate) fn pad_right(s: &str, width: usize) -> String {
    let w = display_width(s);
    if w >= width {
        s.to_string()
    } else {
        format!("{}{}", s, " ".repeat(width - w))
    }
}

/// 按终端显示列宽把文本折成最多 `max_rows` 行（不拆宽字符，行首不保留空格）；超出时末行加省略号
pub(crate) fn wrap_rows(text: &str, width: usize, max_rows: usize) -> Vec<String> {
    if width == 0 || max_rows == 0 {
        return Vec::new();
    }
    let mut rows: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut truncated = false;

    for ch in text.chars() {
        let cw = char_width(ch);
        if cur_w + cw > width && !cur.is_empty() {
            if rows.len() + 1 >= max_rows {
                truncated = true;
                break;
            }
            rows.push(std::mem::take(&mut cur));
            cur_w = 0;
            if ch == ' ' {
                continue;
            }
        }
        cur.push(ch);
        cur_w += cw;
    }
    if truncated {
        let t = truncate_width(&cur, width.saturating_sub(1));
        rows.push(format!("{t}…"));
    } else if !cur.is_empty() || rows.is_empty() {
        rows.push(cur);
    }
    rows
}

/// 把纯色文本居中并补满 width 列，返回可直接整行输出的字符串
pub(crate) fn center_plain_row(text: &str, color: Rgb, width: usize) -> String {
    let t = truncate_width(text, width);
    let styled = color::paint(&t, color);
    center_styled_row(&t, &styled, width)
}

/// 把已经着好色、宽度与 `plain` 显示宽度一致的文本居中并补满 width 列
pub(crate) fn center_styled_row(plain: &str, styled: &str, width: usize) -> String {
    let tw = display_width(plain);
    let left = width.saturating_sub(tw) / 2;
    let right = width.saturating_sub(tw + left);
    let mut out = String::with_capacity(styled.len() + left + right);
    for _ in 0..left {
        out.push(' ');
    }
    out.push_str(styled);
    for _ in 0..right {
        out.push(' ');
    }
    out
}

/// 24 位前景色转义序列（不重置背景色）
pub(crate) fn fg(c: Rgb) -> String {
    format!("\x1b[38;2;{};{};{}m", c.r, c.g, c.b)
}

/// 24 位背景色转义序列（不重置前景色）
pub(crate) fn bg(c: Rgb) -> String {
    format!("\x1b[48;2;{};{};{}m", c.r, c.g, c.b)
}

/// 绝对定位输出（参数为 0 起始的列 / 行）
pub(crate) fn put_at(buf: &mut Vec<u8>, x: usize, y: usize, text: &str) {
    let _ = write!(buf, "\x1b[{};{}H{}", y + 1, x + 1, text);
}

/// 不重置颜色的渐变横线，避免把深色底也重置掉
pub(crate) fn gradient_rule_plain(len: usize, ch: char, stops: &[Rgb], phase: f32) -> String {
    let mut out = String::with_capacity(len * 22);
    let mut current: Option<Rgb> = None;
    let denom = len.max(1) as f32;
    for x in 0..len {
        let c = color::gradient_cycle(stops, x as f32 / denom + phase);
        if current != Some(c) {
            out.push_str(&fg(c));
            current = Some(c);
        }
        out.push(ch);
    }
    out
}

/// 按比例调暗/调亮颜色
pub(crate) fn scale(c: Rgb, f: f32) -> Rgb {
    let f = f.clamp(0.0, 1.0);
    Rgb::new(
        (c.r as f32 * f) as u8,
        (c.g as f32 * f) as u8,
        (c.b as f32 * f) as u8,
    )
}

/// 感知亮度（0.0 ~ 1.0），用来决定文字用深色还是浅色
pub(crate) fn luma(c: Rgb) -> f32 {
    (0.299 * c.r as f32 + 0.587 * c.g as f32 + 0.114 * c.b as f32) / 255.0
}

/// 读取终端真实尺寸（列、行，至少 1×1）。
/// 不向上钳制最小值：窗口比布局最小尺寸还小时由调用方显示“窗口太小”，
/// 避免按更大的假定尺寸画到屏幕外导致自动换行/滚屏。
pub(crate) fn terminal_cols_rows() -> io::Result<(usize, usize)> {
    let (cols, rows) = terminal::size()?;
    Ok(((cols as usize).max(1), (rows as usize).max(1)))
}

/// 在帧缓冲里重置颜色并清屏（用于窗口尺寸变化后的整帧重绘）。
/// Windows Terminal 调整窗口大小会重排旧画面，不先清屏会留下错位字符。
pub(crate) fn queue_clear_screen(buf: &mut Vec<u8>) -> io::Result<()> {
    queue!(
        buf,
        ResetColor,
        MoveTo(0, 0),
        Clear(ClearType::All),
        MoveTo(0, 0)
    )?;
    Ok(())
}

/// 窗口小于模块最低要求时，只画一行适应窗口的提示，绝不越界。
pub(crate) fn draw_too_small(
    out: &mut impl io::Write,
    cols: usize,
    rows: usize,
    palette: &Palette,
    min_cols: usize,
    min_rows: usize,
) -> io::Result<()> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let mut buf: Vec<u8> = Vec::with_capacity(256);
    queue!(buf, BeginSynchronizedUpdate)?;
    queue_clear_screen(&mut buf)?;
    let msg = format!("窗口太小，请放大到至少 {min_cols}×{min_rows}（当前 {cols}×{rows}）");
    let text = truncate_width(&msg, cols);
    let accent = *palette.stops.last().unwrap_or(&Rgb::new(255, 255, 255));
    let y = rows.saturating_sub(1) / 2;
    queue!(
        buf,
        MoveTo(0, y as u16),
        Print(color::paint(&text, accent)),
        ResetColor,
        EndSynchronizedUpdate
    )?;
    out.write_all(&buf)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_rows_wraps_long_lyrics_without_breaking_wide_chars() {
        let text = "♪ Joga a rabeta,rabeta pra lá,joga a rabeta,rabeta no chão 甩起来 胯骨轴子甩起来";
        let rows = wrap_rows(text, 20, 3);
        assert!(rows.len() > 1 && rows.len() <= 3);
        for r in &rows {
            assert!(display_width(r) <= 20);
        }
        let joined: String = rows.concat();
        assert!(joined.contains("Joga"));
    }

    #[test]
    fn wrap_rows_truncates_with_ellipsis_at_max_rows() {
        let text = "一二三四五六七八九十";
        let rows = wrap_rows(text, 4, 2);
        assert_eq!(rows.len(), 2);
        assert!(rows[1].ends_with('…'));
        assert!(rows.iter().all(|r| display_width(r) <= 4));
    }
}
