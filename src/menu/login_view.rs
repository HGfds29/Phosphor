use std::io::{self, Write};

use crossterm::cursor::MoveTo;
use crossterm::style::Print;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use crossterm::queue;

use crate::color::{self, Palette, Rgb};
use crate::ui::{draw_too_small, pad_right, queue_clear_screen, truncate_width};

use super::state::{AuthMode, LoginDialog, LoginFocus};
use super::widgets::{draw_side_rails, panel_rule};

/// 账号登录 / 注册全屏界面：用户名、密码输入框 + 服务器地址 + 状态提示
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_login_screen(
    out: &mut impl Write,
    palette: &'static Palette,
    server_url: &str,
    dialog: &LoginDialog,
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
    let phase_text = time * 0.10;
    let inner_x = 2u16;
    let inner_w = cols.saturating_sub(6);
    let bar_w = inner_w.min(64).max(36);
    let footer_rule_y = rows_u.saturating_sub(3).max(12);

    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    queue!(buf, BeginSynchronizedUpdate)?;
    if force_clear {
        queue_clear_screen(&mut buf)?;
    }

    // ===== 外框（与主菜单一致的渐变边框 + 流光 + 两侧能量轨道） =====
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
    queue!(buf, MoveTo(3, 0), Print(color::paint(" 账号中心 ", accent)))?;
    let ver = " PHOSPHOR ID ";
    let ver_x = cols_u.saturating_sub(ver.chars().count() as u16 + 2);
    queue!(buf, MoveTo(ver_x, 0), Print(color::paint(ver, mid)))?;

    // 标题
    let heading = truncate_width("PHOSPHOR ID", inner_w);
    queue!(
        buf,
        MoveTo(inner_x, 2),
        Print(color::paint_text_gradient(
            &heading,
            palette.stops,
            phase_text
        ))
    )?;

    // 模式行
    let mode_line = match dialog.mode {
        AuthMode::Login => "  模式： [ 登录 ]   注册    （F2 切换登录 / 注册）",
        AuthMode::Register => "  模式：   登录   [ 注册 ]    （F2 切换登录 / 注册）",
    };
    let mode_plain = pad_right(&truncate_width(mode_line, inner_w), inner_w);
    queue!(
        buf,
        MoveTo(inner_x, 4),
        Print(color::paint(
            &mode_plain,
            color::gradient_cycle(palette.stops, phase_text + 0.2)
        ))
    )?;

    // 输入框
    let box_w = bar_w.saturating_sub(16).clamp(12, 42);
    let field_line = |label: &str, value: &str, focused: bool| -> String {
        let cursor = if focused { "▌" } else { "" };
        let shown = format!("{value}{cursor}");
        let inside = pad_right(&truncate_width(&shown, box_w), box_w);
        let plain = format!("  {}  [ {} ]", pad_right(label, 6), inside);
        let plain = pad_right(&truncate_width(&plain, inner_w), inner_w);
        if focused {
            color::paint(&plain, accent)
        } else {
            color::paint(&plain, dim)
        }
    };
    let user_line = field_line("用户名", &dialog.username, dialog.focus == LoginFocus::Username);
    let masked = "•".repeat(dialog.password.chars().count());
    let pass_line = field_line("密码", &masked, dialog.focus == LoginFocus::Password);
    queue!(buf, MoveTo(inner_x, 6), Print(user_line))?;
    queue!(buf, MoveTo(inner_x, 7), Print(pass_line))?;

    // 服务器地址只显示是否已配置，不在界面上暴露实际地址
    let server_status = if server_url.trim().is_empty() {
        "未配置 · 设置 PHOSPHOR_SERVER_URL 或 Config/server.json"
    } else {
        "已配置"
    };
    let server_plain = pad_right(
        &truncate_width(&format!("  服务器  {server_status}"), inner_w),
        inner_w,
    );
    queue!(
        buf,
        MoveTo(inner_x, 9),
        Print(color::paint(&server_plain, dim))
    )?;

    // 状态 / 错误提示
    let message = if dialog.pending {
        const SPIN: [char; 4] = ['◐', '◓', '◑', '◒'];
        let spin = SPIN[(time * 8.0) as usize % SPIN.len()];
        format!(" {spin} {}", dialog.message)
    } else if dialog.message.is_empty() {
        String::new()
    } else {
        format!(" ◆ {}", dialog.message)
    };
    if !message.is_empty() {
        let msg_plain = pad_right(&truncate_width(&message, inner_w), inner_w);
        let msg_color = if dialog.message.starts_with("失败：") || dialog.message.starts_with("请输入") {
            Rgb::new(255, 130, 130)
        } else {
            accent
        };
        queue!(buf, MoveTo(inner_x, 11), Print(color::paint(&msg_plain, msg_color)))?;
    }

    // 底栏分隔线与操作提示
    queue!(
        buf,
        MoveTo(0, footer_rule_y),
        Print(panel_rule(cols, None, palette.stops, -phase_border))
    )?;
    let hint = if dialog.pending {
        " 正在提交…   请稍候，或按 Esc 取消"
    } else {
        " Tab / ↑↓ 切换输入框   F2 登录/注册   Enter 提交   Esc 取消"
    };
    let hint_plain = pad_right(&truncate_width(hint, inner_w), inner_w);
    queue!(
        buf,
        MoveTo(inner_x, footer_rule_y + 1),
        Print(color::paint(&hint_plain, dim))
    )?;

    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}
