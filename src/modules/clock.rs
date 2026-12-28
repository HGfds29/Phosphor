//! 终端时钟 / 日程：Braille 大字点阵时钟、日期、今日/本月/今年进度条与天气占位。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, Palette, Rgb};
use crate::ui::{
    display_width, draw_too_small, fg, gradient_rule_plain, put_at, queue_clear_screen, scale,
    terminal_cols_rows, truncate_width,
};

use super::braille::{render_braille, Canvas, BG};

const WHITE: Rgb = Rgb::new(244, 248, 255);
const MIN_COLS: usize = 50;
const MIN_ROWS: usize = 18;
const WEEKDAYS: [&str; 7] = [
    "星期日", "星期一", "星期二", "星期三", "星期四", "星期五", "星期六",
];

/// 5×7 点阵数字字体
const DIGITS: [[&str; 7]; 10] = [
    [" ### ", "#   #", "#   #", "#   #", "#   #", "#   #", " ### "],
    ["  #  ", " ##  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### "],
    [" ### ", "#   #", "    #", "   # ", "  #  ", " #   ", "#####"],
    [" ### ", "#   #", "    #", "  ## ", "    #", "#   #", " ### "],
    ["   # ", "  ## ", " # # ", "#  # ", "#####", "   # ", "   # "],
    ["#####", "#    ", "#### ", "    #", "    #", "#   #", " ### "],
    [" ### ", "#    ", "#    ", "#### ", "#   #", "#   #", " ### "],
    ["#####", "    #", "   # ", "  #  ", " #   ", " #   ", " #   "],
    [" ### ", "#   #", "#   #", " ### ", "#   #", "#   #", " ### "],
    [" ### ", "#   #", "#   #", " ####", "    #", "    #", " ### "],
];

const COLON: [&str; 7] = ["   ", "   ", " # ", "   ", " # ", "   ", "   "];

#[derive(Clone, Copy, Debug)]
struct DateTime {
    year: i32,
    month: u32,
    day: u32,
    /// 0 = 星期日
    weekday: u32,
    hour: u32,
    minute: u32,
    second: u32,
    ms: u32,
}

#[cfg(windows)]
fn local_now() -> DateTime {
    #[repr(C)]
    struct SystemTimeWin {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLocalTime(out: *mut SystemTimeWin);
    }
    let mut st = SystemTimeWin {
        year: 0,
        month: 0,
        day_of_week: 0,
        day: 0,
        hour: 0,
        minute: 0,
        second: 0,
        milliseconds: 0,
    };
    unsafe {
        GetLocalTime(&mut st);
    }
    DateTime {
        year: st.year as i32,
        month: st.month as u32,
        day: st.day as u32,
        weekday: st.day_of_week as u32,
        hour: st.hour as u32,
        minute: st.minute as u32,
        second: st.second as u32,
        ms: st.milliseconds as u32,
    }
}

#[cfg(not(windows))]
fn local_now() -> DateTime {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs() as i64;
    let ms = dur.subsec_millis();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let weekday = (days + 4).rem_euclid(7);
    DateTime {
        year: year as i32,
        month: m as u32,
        day: d as u32,
        weekday: weekday as u32,
        hour: (rem / 3600) as u32,
        minute: (rem % 3600 / 60) as u32,
        second: (rem % 60) as u32,
        ms,
    }
}

pub(crate) fn local_month_day() -> (u32, u32) {
    let now = local_now();
    (now.month, now.day)
}

pub(crate) fn local_time_hms() -> (u32, u32, u32) {
    let now = local_now();
    (now.hour, now.minute, now.second)
}

fn is_leap(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

/// 一年中的第几天（1 起）
fn day_of_year(year: i32, month: u32, day: u32) -> u32 {
    let mut total = 0;
    for m in 1..month {
        total += days_in_month(year, m);
    }
    total + day.clamp(1, 31)
}

fn day_fraction(now: &DateTime) -> f32 {
    let secs = now.hour as f32 * 3600.0
        + now.minute as f32 * 60.0
        + now.second as f32
        + now.ms as f32 / 1000.0;
    (secs / 86_400.0).clamp(0.0, 1.0)
}

fn month_fraction(now: &DateTime) -> f32 {
    let dim = days_in_month(now.year, now.month) as f32;
    (((now.day.saturating_sub(1)) as f32 + day_fraction(now)) / dim).clamp(0.0, 1.0)
}

fn year_fraction(now: &DateTime) -> f32 {
    let diy = if is_leap(now.year) { 366.0 } else { 365.0 };
    (((day_of_year(now.year, now.month, now.day).saturating_sub(1)) as f32 + day_fraction(now)) / diy)
        .clamp(0.0, 1.0)
}

struct Anim {
    clock: f32,
    show_seconds: bool,
}

fn time_string(now: &DateTime, show_seconds: bool) -> String {
    if show_seconds {
        format!("{:02}:{:02}:{:02}", now.hour, now.minute, now.second)
    } else {
        format!("{:02}:{:02}", now.hour, now.minute)
    }
}

/// 计算点阵文字宽度（数字 5，冒号 3，字间距 1）
fn font_width(text: &str) -> usize {
    let mut w = 0usize;
    for (i, ch) in text.chars().enumerate() {
        if i > 0 {
            w += 1;
        }
        w += if ch == ':' { 3 } else { 5 };
    }
    w
}

/// 运行终端时钟模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut anim = Anim {
        clock: 0.0,
        show_seconds: true,
    };
    let mut last = Instant::now();
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        anim.clock += dt;
        let now = local_now();
        draw_frame(
            out,
            palette,
            &now,
            &anim,
            viewport.0,
            viewport.1,
            force_clear,
        )?;
        force_clear = false;

        if event::poll(Duration::from_millis(50))? {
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
                        KeyCode::Char('s') | KeyCode::Char('S') => {
                            anim.show_seconds = !anim.show_seconds;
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

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    now: &DateTime,
    anim: &Anim,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(MIN_COLS);
    let rows = tty_rows.max(MIN_ROWS);
    let inner_w = cols.saturating_sub(2);
    let content_top = 3usize;
    let content_rows = rows.saturating_sub(6).max(1);
    let footer_row = rows.saturating_sub(2);

    let accent = *palette.stops.last().unwrap_or(&WHITE);
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);
    let phase_border = -anim.clock * 0.06;

    let mut buf: Vec<u8> = Vec::with_capacity(32768);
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

    let title = " PHOSPHOR // 终端时钟 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let left_info = "◈ CHRONO DECK · 大字点阵时钟 · 今日 / 本月 / 今年进度";
    put_at(
        &mut buf,
        2,
        1,
        &format!("{}{}", fg(WHITE), truncate_width(left_info, inner_w.saturating_sub(16))),
    );
    let live = "● LOCAL TIME";
    let live_w = display_width(live);
    if live_w + 2 < cols {
        put_at(&mut buf, cols - 2 - live_w, 1, &format!("{}{}", fg(accent), live));
    }
    let sep_color = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), "─".repeat(inner_w)));

    // ===== 大字点阵时钟 =====
    let avail_px_w = inner_w * 2;
    let mut text = time_string(now, anim.show_seconds);
    let mut dot_scale = ((avail_px_w.saturating_sub(6)) / font_width(&text)).max(1);
    if anim.show_seconds && dot_scale < 2 {
        // 太窄时退回只显示 HH:MM
        text = time_string(now, false);
        dot_scale = ((avail_px_w.saturating_sub(6)) / font_width(&text)).max(1);
    }
    // 高度限制：给日期、进度条、天气和提示预留空间
    let max_clock_cells = content_rows.saturating_sub(9).max(2);
    while dot_scale > 1 && (7 * dot_scale).div_ceil(4) > max_clock_cells {
        dot_scale -= 1;
    }
    let clock_w_px = font_width(&text) * dot_scale;
    let clock_h_px = 7 * dot_scale;
    let clock_cells_h = clock_h_px.div_ceil(4).max(1);
    let mut clock_canvas = Canvas::new(avail_px_w, clock_cells_h * 4);
    let start_x = (avail_px_w.saturating_sub(clock_w_px)) / 2;
    let mut cursor_x = start_x;
    let blink = now.ms < 500;
    for (ci, ch) in text.chars().enumerate() {
        if ci > 0 {
            cursor_x += dot_scale;
        }
        let (rows_font, glyph_w): (&[&str; 7], usize) = if ch == ':' {
            (&COLON, 3)
        } else {
            let d = ch.to_digit(10).unwrap_or(0) as usize;
            (&DIGITS[d.min(9)], 5)
        };
        for (gy, row) in rows_font.iter().enumerate() {
            for (gx, byte) in row.bytes().enumerate() {
                if byte != b'#' {
                    continue;
                }
                for sy in 0..dot_scale {
                    for sx in 0..dot_scale {
                        let px = cursor_x + gx * dot_scale + sx;
                        let py = gy * dot_scale + sy;
                        let col = color::gradient_cycle(
                            palette.stops,
                            px as f32 / avail_px_w as f32 * 0.72 + anim.clock * 0.03 + gy as f32 * 0.015,
                        );
                        let alpha = if ch == ':' && !blink {
                            0.28
                        } else {
                            0.94
                        };
                        clock_canvas.add_px(px as i32, py as i32, col, alpha);
                    }
                }
            }
        }
        cursor_x += glyph_w * dot_scale;
    }
    let cells = render_braille(&clock_canvas.px, avail_px_w, clock_canvas.h);
    let cell_cols = avail_px_w / 2;
    for r in 0..clock_cells_h {
        let mut line = String::with_capacity(inner_w * 6);
        let mut cur_fg: Option<Rgb> = None;
        for x in 0..cell_cols {
            let (ch, c) = cells[r * cell_cols + x];
            if ch != ' ' && cur_fg != Some(c) {
                line.push_str(&fg(c));
                cur_fg = Some(c);
            }
            line.push(ch);
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // ===== 日期 =====
    let date_row = content_top + clock_cells_h + 1;
    let date_text = format!(
        "{} 年 {:02} 月 {:02} 日   ·   {}",
        now.year, now.month, now.day, WEEKDAYS[(now.weekday as usize) % 7]
    );
    let date_w = display_width(&date_text);
    let date_x = 1 + inner_w.saturating_sub(date_w) / 2;
    put_at(
        &mut buf,
        date_x,
        date_row,
        &format!("{}{}", fg(WHITE), date_text),
    );

    // ===== 今日 / 本月 / 今年进度条 =====
    let bar_cells = inner_w.saturating_sub(28).clamp(10, 34);
    let block_w = 6 + bar_cells + 8;
    let block_x = 1 + inner_w.saturating_sub(block_w) / 2;
    let bars = [
        ("今日", day_fraction(now)),
        ("本月", month_fraction(now)),
        ("今年", year_fraction(now)),
    ];
    for (i, (label, frac)) in bars.iter().enumerate() {
        let row = date_row + 1 + i;
        if row >= rows.saturating_sub(3) {
            break;
        }
        let filled_f = frac * bar_cells as f32;
        let full = filled_f.floor() as usize;
        let mut styled = String::new();
        styled.push_str(&fg(dim));
        styled.push_str(&format!("{}  ", label));
        for c in 0..bar_cells {
            if c < full {
                let col = color::gradient_cycle(
                    palette.stops,
                    c as f32 / bar_cells as f32 + anim.clock * 0.04,
                );
                styled.push_str(&fg(col));
                styled.push('█');
            } else {
                styled.push_str(&fg(scale(mid, 0.22)));
                styled.push('░');
            }
        }
        styled.push_str(&fg(WHITE));
        styled.push_str(&format!("  {:>5.1}%", frac * 100.0));
        put_at(&mut buf, block_x, row, &styled);
    }

    // ===== 天气占位 =====
    let weather_row = (date_row + 5).min(rows.saturating_sub(4));
    let weather = "☁ 天气占位   --°C   --   ·   未接入天气源";
    let weather_w = display_width(weather);
    let weather_x = 1 + inner_w.saturating_sub(weather_w) / 2;
    put_at(
        &mut buf,
        weather_x,
        weather_row,
        &format!("{}{}", fg(scale(mid, 0.72)), weather),
    );

    // ===== 底部提示 =====
    let hint = format!(
        " Q / Esc 返回菜单    S 切换秒数（当前 {}）    大字点阵 · 本地时间",
        if anim.show_seconds { "HH:MM:SS" } else { "HH:MM" }
    );
    let hint_shown = truncate_width(&hint, inner_w.saturating_sub(2));
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(dim), hint_shown));
    let brand = format!(" {} · Braille 点阵引擎 ", palette.name);
    let brand_w = display_width(&brand);
    if 2 + display_width(&hint_shown) + 2 + brand_w <= cols.saturating_sub(2) {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dt() -> DateTime {
        DateTime {
            year: 2026,
            month: 12,
            day: 28,
            weekday: 1,
            hour: 12,
            minute: 0,
            second: 0,
            ms: 0,
        }
    }

    #[test]
    fn calendar_math_is_correct() {
        assert!(is_leap(2024));
        assert!(!is_leap(2026));
        assert!(is_leap(2000));
        assert!(!is_leap(1900));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(day_of_year(2026, 1, 1), 1);
        assert_eq!(day_of_year(2026, 12, 31), 365);
        assert_eq!(day_of_year(2024, 12, 31), 366);
        let now = sample_dt();
        assert!((day_fraction(&now) - 0.5).abs() < 1e-4);
        // 12 月 28 日 12:00：本月 27.5 / 31 天
        assert!((month_fraction(&now) - 27.5 / 31.0).abs() < 1e-3);
        assert!((year_fraction(&now) - (361.5 / 365.0)).abs() < 1e-3);
    }

    #[test]
    fn time_string_respects_seconds_toggle() {
        let now = sample_dt();
        assert_eq!(time_string(&now, true), "12:00:00");
        assert_eq!(time_string(&now, false), "12:00");
        assert_eq!(font_width("12:00:00"), 6 * 5 + 2 * 3 + 7);
        assert_eq!(font_width("12:00"), 4 * 5 + 3 + 4);
    }

    #[test]
    fn draw_frame_renders_clock_and_respects_min_size() {
        let now = sample_dt();
        let anim = Anim {
            clock: 1.0,
            show_seconds: true,
        };
        let mut out = Vec::new();
        draw_frame(&mut out, &color::PALETTES[0], &now, &anim, 100, 30, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("终端时钟"));
        assert!(text.contains("CHRONO DECK"));
        // 大写数字点阵输出是 Braille 字符（U+2800 起）
        assert!(text.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)));
        assert!(text.contains("今日"));
        assert!(text.contains("本月"));
        assert!(text.contains("今年"));
        assert!(text.contains("天气占位"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, &color::PALETTES[0], &now, &anim, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}