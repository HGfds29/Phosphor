use std::io::{self, Write};

use crossterm::cursor::MoveTo;
use crossterm::style::Print;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use crossterm::queue;

use crate::color::{self, Palette, Rgb};
use crate::ui::{draw_too_small, pad_right, queue_clear_screen, truncate_width};

use super::state::PaletteEditor;
use super::widgets::{bar_line, draw_side_rails, paint_bar, panel_rule};

/// 配色工坊：新建 / 编辑自定义渐变配色
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_palette_editor(
    out: &mut impl Write,
    editor: &PaletteEditor,
    palette: &'static Palette,
    time: f32,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    const MIN_COLS: usize = 60;
    const MIN_ROWS: usize = 17;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols_u = cols as u16;
    let rows_u = tty_rows as u16;
    let accent = *palette.stops.last().unwrap_or(&Rgb::new(255, 255, 255));
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(120, 122, 136);
    let error_color = Rgb::new(255, 95, 95);
    let phase_border = -time * 0.06;
    let phase_bar = time * 0.14;
    let pulse = 0.94 + 0.06 * (time * 2.4).sin();
    let inner_x = 2u16;
    let inner_w = cols.saturating_sub(6);
    let bar_w = inner_w.min(84).max(1);
    let footer_rule_y = rows_u.saturating_sub(3).max(4);
    let stops = editor.current_stops();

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
    let title = if editor.edit_index.is_some() {
        " 配色工坊 · 编辑自定义配色 "
    } else {
        " 配色工坊 · 新建自定义配色 "
    };
    queue!(buf, MoveTo(3, 0), Print(color::paint(title, accent)))?;
    let ver = " PHOSPHOR ";
    let ver_x = cols_u.saturating_sub(ver.chars().count() as u16 + 2);
    queue!(buf, MoveTo(ver_x, 0), Print(color::paint(ver, mid)))?;

    let sub_text = if editor.edit_index.is_some() {
        "改完名称或色标后保存，立即应用并写回 Config/palettes.json"
    } else {
        "给配色起个名字，调三个色标，保存后立即应用并写入 Config/palettes.json"
    };
    let sub = pad_right(&truncate_width(sub_text, inner_w), inner_w);
    queue!(buf, MoveTo(inner_x, 1), Print(color::paint(&sub, dim)))?;

    let mut y = 2u16;
    if y < footer_rule_y {
        queue!(
            buf,
            MoveTo(0, y),
            Print(panel_rule(cols, Some("配色名称"), palette.stops, -phase_border))
        )?;
        y += 1;
    }

    // ===== 名称行 =====
    if y < footer_rule_y {
        let cursor = if editor.row == 0 { "▏" } else { "" };
        let shown = if editor.name.is_empty() {
            "（输入中英文、数字、空格、-、_、·）".to_string()
        } else {
            format!("{}{}", editor.name, cursor)
        };
        let right = format!("{}/{}", editor.name.chars().count(), PaletteEditor::MAX_NAME_CHARS);
        let line = bar_line(&format!("  {shown}"), &right, bar_w);
        queue!(buf, MoveTo(inner_x, y))?;
        if editor.row == 0 {
            queue!(
                buf,
                Print(paint_bar(
                    &line,
                    bar_w,
                    &stops,
                    phase_bar,
                    pulse,
                    time,
                    0.0
                ))
            )?;
        } else {
            queue!(
                buf,
                Print(color::paint(&line, if editor.name.is_empty() { dim } else { accent }))
            )?;
        }
        y += 1;
    }
    if y < footer_rule_y {
        let blank = " ".repeat(inner_w);
        queue!(buf, MoveTo(inner_x, y), Print(&blank))?;
        y += 1;
    }

    if y < footer_rule_y {
        queue!(
            buf,
            MoveTo(0, y),
            Print(panel_rule(cols, Some("三个渐变色标"), palette.stops, -phase_border))
        )?;
        y += 1;
    }
    // ===== 三个色标行 =====
    for i in 0..3 {
        if y >= footer_rule_y {
            break;
        }
        let s = editor.stops[i];
        let row = i + 1;
        let marker = |ch: usize, label: &str, value: u8| -> String {
            if editor.channel == ch {
                format!("▶{label} {value:3}")
            } else {
                format!(" {label} {value:3}")
            }
        };
        let left = format!(
            " 色标 {}   {}   {}   {}   {}",
            i + 1,
            marker(0, "R", s.r),
            marker(1, "G", s.g),
            marker(2, "B", s.b),
            editor.stop_hex(i)
        );
        let line = pad_right(&truncate_width(&left, bar_w), bar_w);
        queue!(buf, MoveTo(inner_x, y))?;
        if editor.row == row {
            queue!(
                buf,
                Print(paint_bar(
                    &line,
                    bar_w,
                    &stops,
                    phase_bar,
                    pulse,
                    time,
                    0.0
                ))
            )?;
        } else {
            // 未选中的色标用该色标自身的颜色显示，方便直接看出是什么颜色
            let text_color = Rgb::mix(s, Rgb::new(255, 255, 255), 0.25);
            queue!(buf, Print(color::paint(&line, text_color)))?;
        }
        y += 1;
    }

    // ===== 渐变预览 =====
    if y < footer_rule_y {
        let label = format!(" 三个色标实时渐变预览（当前正在调 {} 通道） ", editor.channel_label());
        queue!(
            buf,
            MoveTo(inner_x, y),
            Print(color::paint(&label, dim))
        )?;
        y += 1;
        if y < footer_rule_y {
            let rule_w = bar_w.saturating_sub(2);
            let line = format!(
                " {} ",
                color::gradient_rule(rule_w, '━', &stops, time * 0.08)
            );
            queue!(buf, MoveTo(inner_x, y), Print(line))?;
            y += 1;
        }
    }

    // ===== 保存行 =====
    if y < footer_rule_y {
        let save_line = pad_right(&truncate_width("  ◆ 保存并应用", bar_w), bar_w);
        queue!(buf, MoveTo(inner_x, y))?;
        if editor.row == PaletteEditor::SAVE_ROW {
            queue!(
                buf,
                Print(paint_bar(
                    &save_line,
                    bar_w,
                    &stops,
                    phase_bar,
                    pulse,
                    time,
                    0.0
                ))
            )?;
        } else {
            queue!(
                buf,
                Print(color::paint(
                    &save_line,
                    color::gradient_cycle(&stops, phase_bar + 0.15)
                ))
            )?;
        }
        y += 1;
    }

    // ===== 错误提示 =====
    if y < footer_rule_y && !editor.error.is_empty() {
        let msg = format!(" ! {}", editor.error);
        let line = pad_right(&truncate_width(&msg, inner_w), inner_w);
        queue!(buf, MoveTo(inner_x, y), Print(color::paint(&line, error_color)))?;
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
    let fy = footer_rule_y + 1;
    let hint = " ↑↓字段  ←→±1  Shift±16  Tab通道  Ctrl+S保存  Esc取消";
    let hint_line = pad_right(&truncate_width(hint, inner_w), inner_w);
    queue!(buf, MoveTo(inner_x, fy), Print(color::paint(&hint_line, dim)))?;

    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}