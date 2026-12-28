//! 插件文本阅读器：全屏显示插件提供的文本，支持方向键/PgUp/PgDn 滚动。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, Palette, Rgb};
use crate::ui::{
    bg, display_width, draw_too_small, fg, gradient_rule_plain, pad_right, put_at,
    queue_clear_screen, terminal_cols_rows, truncate_width, wrap_rows,
};

const BG: Rgb = Rgb::new(6, 8, 14);

/// 运行文本阅读模块（阻塞直到用户按 Q / Esc 返回菜单）
pub(crate) fn run(
    out: &mut impl Write,
    palette: &Palette,
    title: &str,
    content: &str,
) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut force_clear = true;
    let mut lines = build_lines(content, content_width(viewport.0));
    let started = Instant::now();
    let mut scroll = 0usize;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            let width_changed = actual.0 != viewport.0;
            viewport = actual;
            force_clear = true;
            if width_changed {
                let old_fraction = if lines.is_empty() {
                    0.0
                } else {
                    scroll as f32 / lines.len() as f32
                };
                lines = build_lines(content, content_width(viewport.0));
                scroll = (old_fraction * lines.len() as f32).round() as usize;
            }
        }
        let page = content_rows_for(viewport.1);
        let max_scroll = lines.len().saturating_sub(page);
        scroll = scroll.min(max_scroll);
        draw(
            out,
            palette,
            title,
            &lines,
            scroll,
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
                            let width_changed = next.0 != viewport.0;
                            viewport = next;
                            force_clear = true;
                            if width_changed {
                                let old_fraction = if lines.is_empty() {
                                    0.0
                                } else {
                                    scroll as f32 / lines.len() as f32
                                };
                                lines = build_lines(content, content_width(viewport.0));
                                scroll = (old_fraction * lines.len() as f32).round() as usize;
                            }
                        }
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
                        KeyCode::Up | KeyCode::Char('k') => {
                            scroll = scroll.saturating_sub(1);
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            let page = content_rows_for(viewport.1);
                            let max_scroll = lines.len().saturating_sub(page);
                            scroll = (scroll + 1).min(max_scroll);
                        }
                        KeyCode::PageUp | KeyCode::Char('b') => {
                            let page = content_rows_for(viewport.1);
                            scroll = scroll.saturating_sub(page.max(1));
                        }
                        KeyCode::PageDown | KeyCode::Char(' ') | KeyCode::Char('f') => {
                            let page = content_rows_for(viewport.1);
                            let max_scroll = lines.len().saturating_sub(page);
                            scroll = (scroll + page.max(1)).min(max_scroll);
                        }
                        KeyCode::Home => scroll = 0,
                        KeyCode::End => {
                            let page = content_rows_for(viewport.1);
                            scroll = lines.len().saturating_sub(page);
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

fn content_width(cols: usize) -> usize {
    cols.max(36).saturating_sub(4)
}

fn content_rows_for(rows: usize) -> usize {
    // 与 draw 里的内容区高度一致：总行数 - 顶底边框 - 顶栏/底栏/分隔线
    rows.max(10).saturating_sub(6)
}

/// 把插件文本按行拆开，长行按终端宽度折行；保留空行和缩进
fn build_lines(content: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut lines = Vec::new();
    for raw in content.replace('\t', "    ").split('\n') {
        let raw = raw.trim_end_matches('\r');
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let wrapped = wrap_rows(raw, width, usize::MAX);
        if wrapped.is_empty() {
            lines.push(String::new());
        } else {
            lines.extend(wrapped);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn draw(
    out: &mut impl Write,
    palette: &Palette,
    title: &str,
    lines: &[String],
    scroll: usize,
    time: f32,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    const MIN_COLS: usize = 36;
    const MIN_ROWS: usize = 10;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(36);
    let rows = tty_rows.max(10);
    let inner_w = cols.saturating_sub(2);
    let content_top = 2usize;
    let footer_rule_y = rows.saturating_sub(3);
    let content_rows = footer_rule_y.saturating_sub(content_top + 1);

    let accent = *palette
        .stops
        .last()
        .unwrap_or(&Rgb::new(255, 255, 255));
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(118, 124, 142);
    let white = Rgb::new(238, 243, 255);
    let phase = -time * 0.06;

    let mut buf: Vec<u8> = Vec::with_capacity(16384);
    queue!(buf, BeginSynchronizedUpdate)?;
    if force_clear {
        queue_clear_screen(&mut buf)?;
    }

    write!(buf, "{}", bg(BG))?;
    let blank = " ".repeat(cols);
    for y in 0..rows {
        put_at(&mut buf, 0, y, &blank);
    }

    // 渐变外框
    let corner = color::gradient_cycle(palette.stops, phase);
    put_at(&mut buf, 0, 0, &format!("{}╔", fg(corner)));
    put_at(
        &mut buf,
        1,
        0,
        &gradient_rule_plain(cols.saturating_sub(2), '═', palette.stops, phase),
    );
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));
    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(
        &mut buf,
        1,
        rows - 1,
        &gradient_rule_plain(cols.saturating_sub(2), '═', palette.stops, phase),
    );
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));
    for y in 1..rows - 1 {
        let c = color::gradient_cycle(palette.stops, y as f32 / rows as f32 + phase);
        put_at(&mut buf, 0, y, &format!("{}║", fg(c)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(c)));
    }

    let max_title = cols.saturating_sub(20).max(4);
    let title_line = format!(" PHOSPHOR // {} ", truncate_width(title, max_title));
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title_line));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_x = cols.saturating_sub(display_width(&ver) + 2);
    if ver_x > 3 + display_width(&title_line) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    // 顶部提示
    let total = lines.len();
    let start = scroll + 1;
    let end = (scroll + content_rows).min(total);
    let info = if total == 0 {
        " 0 / 0 ".to_string()
    } else {
        format!(" {start}-{end} / {total} 行 ")
    };
    let hint = " 插件文本 · Q / Esc 返回 ";
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(dim), hint));
    let info_x = cols.saturating_sub(display_width(&info) + 2);
    if info_x > 2 + display_width(hint) {
        put_at(&mut buf, info_x, 1, &format!("{}{}", fg(mid), info));
    }

    // 内容区：每行补齐到内宽，覆盖上一帧残留
    for i in 0..content_rows {
        let y = content_top + 1 + i;
        let text = lines
            .get(scroll + i)
            .map(|s| truncate_width(s, inner_w.saturating_sub(2)))
            .unwrap_or_default();
        let padded = pad_right(&text, inner_w.saturating_sub(2));
        let shown = format!(" {padded} ");
        put_at(&mut buf, 1, y, &format!("{}{}", fg(white), shown));
    }

    // 底栏
    let edge = color::gradient_cycle(palette.stops, phase);
    let rule = format!(
        "{}╟{}╢",
        fg(edge),
        gradient_rule_plain(inner_w, '─', palette.stops, phase + 0.2)
    );
    put_at(&mut buf, 0, footer_rule_y, &rule);
    let foot = " ↑↓ / PgUp PgDn 滚动  ·  Home / End 首尾  ·  Q / Esc 返回 ";
    let foot = truncate_width(foot, inner_w.saturating_sub(2));
    put_at(
        &mut buf,
        1,
        footer_rule_y + 1,
        &format!("{}{}", fg(dim), pad_right(&foot, inner_w)),
    );

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_lines_keeps_blank_lines_and_wraps_long_lines() {
        // build_lines 的最小折行宽度是 8
        let lines = build_lines("标题\n\n一二三四五六七八九十", 8);
        assert_eq!(lines[0], "标题");
        assert_eq!(lines[1], "");
        assert!(lines.len() > 3);
        assert!(lines.iter().skip(2).all(|l| display_width(l) <= 8));
    }
}