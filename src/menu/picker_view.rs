use std::io::{self, Write};

use crossterm::cursor::MoveTo;
use crossterm::style::Print;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use crossterm::queue;

use crate::color::{self, Palette, Rgb};
use crate::ui::{display_width, draw_too_small, pad_right, queue_clear_screen, truncate_width};

use super::state::{PickerItem, picker_items};
use super::widgets::{bar_line, draw_side_rails, paint_bar, panel_rule, picker_plain_row};

/// 配色方案选择器：独立全屏面板，↑↓ 选择、Enter 应用、Esc 返回
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_palette_picker(
    out: &mut impl Write,
    palette: &'static Palette,
    selected: usize,
    last_cover: Option<&'static Palette>,
    follow_cover: bool,
    time: f32,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    const MIN_COLS: usize = 44;
    const MIN_ROWS: usize = 16;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols_u = cols as u16;
    let rows_u = tty_rows as u16;
    let accent = *palette.stops.last().unwrap_or(&Rgb::new(255, 255, 255));
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(120, 122, 136);
    let phase_border = -time * 0.06;
    let phase_bar = time * 0.14;
    let pulse = 0.94 + 0.06 * (time * 2.4).sin();
    let inner_x = 2u16;
    let inner_w = cols.saturating_sub(6);
    let bar_w = inner_w.min(84).max(1);
    let footer_rule_y = rows_u.saturating_sub(3).max(4);
    let option_count = picker_items().len();
    let selected = selected.min(option_count - 1);
    let items = picker_items();
    let selected_stops: &[Rgb] = match items.get(selected) {
        Some(PickerItem::FollowCover) => last_cover.unwrap_or(palette).stops,
        Some(PickerItem::Palette { palette: p, .. }) => p.stops,
        Some(PickerItem::NewCustom) | None => palette.stops,
    };

    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    queue!(buf, BeginSynchronizedUpdate)?;
    if force_clear {
        queue_clear_screen(&mut buf)?;
    }

    // ===== 外框 =====
    let corner = color::gradient_cycle(palette.stops, phase_border);
    let sweep = (time * 0.18).rem_euclid(1.24) - 0.12;
    queue!(
        buf,
        MoveTo(0, 0),
        Print(color::paint("╔", corner)),
        Print(color::gradient_rule_sweep(
            cols - 2,
            '═',
            palette.stops,
            phase_border,
            sweep
        )),
        Print(color::paint("╗", corner))
    )?;
    queue!(
        buf,
        MoveTo(0, rows_u - 1),
        Print(color::paint("╚", corner)),
        Print(color::gradient_rule_sweep(
            cols - 2,
            '═',
            palette.stops,
            phase_border,
            1.0 - sweep
        )),
        Print(color::paint("╝", corner))
    )?;
    for y in 1..rows_u - 1 {
        let c = color::gradient_cycle(palette.stops, y as f32 / rows_u as f32 + phase_border);
        queue!(
            buf,
            MoveTo(0, y),
            Print(color::paint("║", c)),
            MoveTo(cols_u - 1, y),
            Print(color::paint("║", c))
        )?;
    }
    draw_side_rails(&mut buf, rows_u, cols, palette.stops, time, 0.0)?;
    queue!(buf, MoveTo(3, 0), Print(color::paint(" 配色方案 ", accent)))?;
    let ver = " PHOSPHOR ";
    let ver_x = cols_u.saturating_sub(ver.chars().count() as u16 + 2);
    queue!(buf, MoveTo(ver_x, 0), Print(color::paint(ver, mid)))?;

    let sub = pad_right(
        &truncate_width(
            "选择配色方案：Enter 应用，N 新建自定义配色，Esc 返回；可保存为默认配色",
            inner_w,
        ),
        inner_w,
    );
    queue!(buf, MoveTo(inner_x, 1), Print(color::paint(&sub, dim)))?;
    let items = picker_items();
    let list_label = format!("配色列表 {}/{}", selected + 1, items.len());
    queue!(
        buf,
        MoveTo(0, 2),
        Print(panel_rule(cols, Some(&list_label), palette.stops, -phase_border))
    )?;

    // ===== 选项列表：跟随封面 / 内置配色 / 自定义配色 / 新建配色工坊 =====
    let mut y = 3u16;
    let available = footer_rule_y.saturating_sub(3) as usize;
    let max_rows = if items.len() + 2 <= available {
        items.len()
    } else {
        available.max(1)
    };
    let scroll = if items.len() > max_rows {
        selected
            .saturating_sub(max_rows / 2)
            .min(items.len() - max_rows)
    } else {
        0
    };
    for idx in scroll..(scroll + max_rows).min(items.len()) {
        if y >= footer_rule_y {
            break;
        }
        let item = &items[idx];
        let (label, desc, right, opt_stops): (&str, &str, &str, &[Rgb]) = match item {
            PickerItem::FollowCover => (
                "跟随封面",
                "播放时按封面出现最多的颜色自动生成",
                if follow_cover { "当前" } else { "自动" },
                last_cover.unwrap_or(palette).stops,
            ),
            PickerItem::Palette {
                palette: p,
                custom_index,
            } => {
                let is_custom = custom_index.is_some();
                let right = if !follow_cover && palette.name == p.name {
                    "当前"
                } else if is_custom {
                    "自定义"
                } else {
                    "内置"
                };
                (
                    p.name,
                    if is_custom {
                        "自定义渐变 · E 编辑 · D 删除"
                    } else {
                        "内置渐变配色"
                    },
                    right,
                    p.stops,
                )
            }
            PickerItem::NewCustom => (
                "＋ 新建自定义配色",
                "打开配色工坊，亲手调一套渐变",
                "工坊",
                palette.stops,
            ),
        };
        let prefix = if idx == selected { " ❯ " } else { "   " };
        let left = format!("{prefix}{label}  {desc}");
        let line = bar_line(&left, right, bar_w);
        queue!(buf, MoveTo(inner_x, y))?;
        if idx == selected {
            queue!(
                buf,
                Print(paint_bar(
                    &line,
                    bar_w,
                    opt_stops,
                    phase_bar,
                    pulse,
                    time,
                    0.0
                ))
            )?;
        } else {
            queue!(
                buf,
                Print(picker_plain_row(
                    prefix,
                    label,
                    desc,
                    right,
                    opt_stops,
                    bar_w,
                    phase_bar,
                    dim,
                ))
            )?;
        }
        y += 1;
    }

    // 当前高亮选项的渐变预览条
    if y < footer_rule_y {
        let label = " 预览 ";
        let lw = display_width(label);
        let rule_w = bar_w.saturating_sub(lw);
        let mut line = color::paint(label, dim);
        if rule_w > 0 {
            line.push_str(&color::gradient_rule(rule_w, '━', selected_stops, phase_bar));
        }
        queue!(buf, MoveTo(inner_x, y), Print(line))?;
        y += 1;
    }
    let blank = " ".repeat(inner_w);
    while y < footer_rule_y {
        queue!(buf, MoveTo(inner_x, y), Print(&blank))?;
        y += 1;
    }

    queue!(
        buf,
        MoveTo(0, footer_rule_y),
        Print(panel_rule(cols, None, palette.stops, -phase_border))
    )?;

    // ===== 底栏提示 + 当前配色 =====
    let fy = footer_rule_y + 1;
    let hint = " ↑↓ 选择   Enter 应用   N 新建   D 删除   Esc 返回";
    let sw_w = palette.stops.len() * 2 + palette.stops.len().saturating_sub(1);
    let right_plain = format!("当前 {} ", palette.name);
    let right_w = display_width(&right_plain) + sw_w;
    let hint_w = display_width(hint);
    if hint_w + 1 + right_w <= inner_w {
        queue!(buf, MoveTo(inner_x, fy), Print(color::paint(hint, dim)))?;
        let gap = inner_w - hint_w - right_w;
        queue!(
            buf,
            Print(" ".repeat(gap)),
            Print(color::paint(
                &right_plain,
                color::gradient_cycle(palette.stops, phase_bar + 0.1)
            ))
        )?;
        for (i, c) in palette.stops.iter().enumerate() {
            if i > 0 {
                queue!(buf, Print(" "))?;
            }
            queue!(buf, Print(color::paint_on("  ", Rgb::new(8, 10, 14), *c)))?;
        }
    } else {
        let line = pad_right(&truncate_width(hint, inner_w), inner_w);
        queue!(buf, MoveTo(inner_x, fy), Print(color::paint(&line, dim)))?;
    }

    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}
