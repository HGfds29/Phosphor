//! 菜单浮层提示：居中模态弹窗 + 右下角自动消失的小提示（Toast）。
//! 所有内容都画进主菜单的同一帧缓冲里，避免额外刷新造成闪烁。

use std::collections::VecDeque;
use std::io;

use crossterm::cursor::MoveTo;
use crossterm::queue;
use crossterm::style::Print;

use crate::color::{self, gradient_cycle, Palette, Rgb};
use crate::ui::{display_width, pad_right, scale, truncate_width, wrap_rows};

const MAX_TOASTS: usize = 3;
const TOAST_TTL: f32 = 4.5;
const TOAST_MIN_W: usize = 26;
const TOAST_MAX_W: usize = 72;
const TOAST_MAX_LINES: usize = 4;
const LOGIN_PROMPT_ROWS: usize = 3;
const CARD_BG: Rgb = Rgb::new(9, 11, 20);
const INK: Rgb = Rgb::new(240, 244, 252);
const DIM_INK: Rgb = Rgb::new(150, 156, 176);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NoticeKind {
    Info,
    Success,
    Warn,
    Error,
    Reward,
}

impl NoticeKind {
    pub(super) fn icon(self) -> &'static str {
        match self {
            NoticeKind::Info => "◆",
            NoticeKind::Success => "✓",
            NoticeKind::Warn => "▲",
            NoticeKind::Error => "✕",
            NoticeKind::Reward => "✦",
        }
    }

    fn tint(self, palette: &Palette) -> Rgb {
        match self {
            NoticeKind::Info => palette
                .stops
                .last()
                .copied()
                .unwrap_or(Rgb::new(210, 230, 255)),
            NoticeKind::Success => Rgb::new(110, 240, 170),
            NoticeKind::Warn => Rgb::new(255, 205, 110),
            NoticeKind::Error => Rgb::new(255, 105, 125),
            NoticeKind::Reward => Rgb::new(255, 224, 130),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Toast {
    pub title: String,
    pub message: String,
    pub kind: NoticeKind,
    pub created: f32,
    pub ttl: f32,
}

pub(super) struct ToastCenter {
    items: VecDeque<Toast>,
    /// 启动时未登录的右下角常驻提示（不自动消失，Y/N/P 处理）
    login_prompt: Option<LoginPrompt>,
}

#[derive(Clone, Debug)]
pub(super) struct LoginPrompt {
    /// None = 正在检测，Some(true) = 在线，Some(false) = 离线/未配置
    pub online: Option<bool>,
}

impl ToastCenter {
    pub(super) fn new() -> Self {
        Self {
            items: VecDeque::new(),
            login_prompt: None,
        }
    }

    pub(super) fn set_login_prompt(&mut self, online: Option<bool>) {
        self.login_prompt = Some(LoginPrompt { online });
    }

    pub(super) fn update_login_prompt_online(&mut self, online: Option<bool>) {
        if let Some(prompt) = self.login_prompt.as_mut() {
            prompt.online = online;
        }
    }

    pub(super) fn clear_login_prompt(&mut self) {
        self.login_prompt = None;
    }

    pub(super) fn has_login_prompt(&self) -> bool {
        self.login_prompt.is_some()
    }

    pub(super) fn push(
        &mut self,
        title: impl Into<String>,
        message: impl Into<String>,
        kind: NoticeKind,
        now: f32,
    ) {
        let clean = |s: String| s.replace(['\n', '\r'], " ");
        while self.items.len() >= MAX_TOASTS {
            self.items.pop_front();
        }
        self.items.push_back(Toast {
            title: clean(title.into()),
            message: clean(message.into()),
            kind,
            created: now,
            ttl: TOAST_TTL,
        });
    }

    pub(super) fn prune(&mut self, now: f32) {
        self.items
            .retain(|t| now - t.created < t.ttl && now >= t.created - 0.25);
    }

    pub(super) fn active(&self, now: f32) -> Vec<&Toast> {
        self.items
            .iter()
            .filter(|t| now - t.created >= 0.0 && now - t.created < t.ttl)
            .collect()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.items.len()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Popup {
    pub title: String,
    pub lines: Vec<String>,
    pub kind: NoticeKind,
    pub created: f32,
}

impl Popup {
    pub(super) fn new(
        title: impl Into<String>,
        lines: Vec<String>,
        kind: NoticeKind,
        now: f32,
    ) -> Self {
        Self {
            title: title.into(),
            lines,
            kind,
            created: now,
        }
    }
}

fn gradient_cells(len: usize, ch: char, stops: &[Rgb], phase: f32, bg: Rgb) -> String {
    if len == 0 {
        return String::new();
    }
    let denom = len.max(1) as f32;
    let mut out = String::with_capacity(len * 32);
    out.push_str(&format!("\x1b[48;2;{};{};{}m", bg.r, bg.g, bg.b));
    for x in 0..len {
        let c = gradient_cycle(stops, phase + x as f32 / denom * 0.65);
        out.push_str(&format!("\x1b[38;2;{};{};{}m{}", c.r, c.g, c.b, ch));
    }
    out.push_str("\x1b[0m");
    out
}

/// 右下角 Toast 的宽度：短文本收窄到最小宽度，长文本自动变宽，最多到终端可用宽度与 72 列
fn toast_width(toast: &Toast, cols: usize) -> usize {
    let max_w = cols.saturating_sub(8).min(TOAST_MAX_W).max(1);
    let min_w = TOAST_MIN_W.min(max_w);
    let title = format!(" {} {} ", toast.kind.icon(), toast.title);
    let want = display_width(&toast.message)
        .saturating_add(4)
        .max(display_width(&title).saturating_add(4))
        .max(min_w);
    want.clamp(min_w, max_w)
}

/// 按卡片可用宽度换行，最多 4 行；极端长文本在末行显示省略号
fn toast_lines(toast: &Toast, width: usize) -> Vec<String> {
    let msg_w = width.saturating_sub(4).max(1);
    wrap_rows(&toast.message, msg_w, TOAST_MAX_LINES)
}

#[allow(clippy::too_many_arguments)]
fn draw_toast(
    buf: &mut Vec<u8>,
    palette: &Palette,
    toast: &Toast,
    now: f32,
    x: usize,
    top: usize,
    w: usize,
    lines: &[String],
) -> io::Result<()> {
    let phase = now * 0.06;
    let edge = gradient_cycle(palette.stops, phase + 0.15);
    let tint = toast.kind.tint(palette);
    let height = lines.len() + 2;

    // 顶边：╭─ ✦ 标题 ─────╮
    let label = truncate_width(
        &format!(" {} {} ", toast.kind.icon(), toast.title),
        w.saturating_sub(4),
    );
    let label_w = display_width(&label);
    let fill = w.saturating_sub(3 + label_w);
    let mut top_line = String::new();
    top_line.push_str(&color::paint_on("╭", edge, CARD_BG));
    top_line.push_str(&color::paint_on("─", edge, CARD_BG));
    top_line.push_str(&color::paint_on(&label, tint, CARD_BG));
    top_line.push_str(&gradient_cells(fill, '─', palette.stops, phase + 0.22, CARD_BG));
    top_line.push_str(&color::paint_on("╮", edge, CARD_BG));
    queue!(buf, MoveTo(x as u16, top as u16), Print(top_line))?;

    // 内容：│ 消息（自动换行） ... │
    let inner = w.saturating_sub(2);
    for (i, msg) in lines.iter().enumerate() {
        let body = pad_right(&format!(" {msg} "), inner);
        let mut row = String::new();
        row.push_str(&color::paint_on("│", edge, CARD_BG));
        row.push_str(&color::paint_on(&body, INK, CARD_BG));
        row.push_str(&color::paint_on("│", edge, CARD_BG));
        queue!(
            buf,
            MoveTo(x as u16, (top + 1 + i) as u16),
            Print(row)
        )?;
    }

    // 底边同时是倒计时进度条：剩余时间越少，亮色 ━ 越短
    let age = (now - toast.created).max(0.0);
    let frac = (1.0 - age / toast.ttl.max(0.1)).clamp(0.0, 1.0);
    let filled = ((inner as f32) * frac).round() as usize;
    let rest = inner.saturating_sub(filled);
    let mut bottom = String::new();
    bottom.push_str(&color::paint_on("╰", edge, CARD_BG));
    if filled > 0 {
        bottom.push_str(&gradient_cells(
            filled,
            '━',
            palette.stops,
            phase + 0.3,
            CARD_BG,
        ));
    }
    if rest > 0 {
        bottom.push_str(&color::paint_on(
            &"─".repeat(rest),
            scale(edge, 0.38),
            CARD_BG,
        ));
    }
    bottom.push_str(&color::paint_on("╯", edge, CARD_BG));
    queue!(
        buf,
        MoveTo(x as u16, (top + height - 1) as u16),
        Print(bottom)
    )?;
    Ok(())
}

fn centered_footer(inner_w: usize, hint: &str) -> String {
    let hint = truncate_width(hint, inner_w.saturating_sub(2));
    let hint_w = display_width(&hint);
    let pad_space = inner_w.saturating_sub(2).saturating_sub(hint_w);
    let left = pad_space / 2;
    let right = pad_space - left;
    format!(" {}{}{} ", " ".repeat(left), hint, " ".repeat(right))
}

fn draw_popup(
    buf: &mut Vec<u8>,
    palette: &Palette,
    popup: &Popup,
    now: f32,
    cols: usize,
    rows: usize,
) -> io::Result<()> {
    let max_w = cols.saturating_sub(8).min(68);
    if max_w < 26 || rows < 10 {
        return Ok(());
    }
    let widest = popup
        .lines
        .iter()
        .map(|l| display_width(l))
        .max()
        .unwrap_or(0)
        .max(display_width(&popup.title) + 4);
    let w = (widest + 6).max(32).min(68).min(max_w);
    let content_w = w.saturating_sub(4);

    let mut content: Vec<String> = Vec::new();
    for line in &popup.lines {
        if line.trim().is_empty() {
            content.push(String::new());
        } else {
            content.extend(wrap_rows(line, content_w, 24));
        }
    }
    let max_lines = rows.saturating_sub(6).max(1);
    if content.len() > max_lines {
        content.truncate(max_lines);
        if let Some(last) = content.last_mut() {
            *last = format!("{}…", truncate_width(last, content_w.saturating_sub(1)));
        }
    }
    let h = content.len() + 4;
    let x = cols.saturating_sub(w) / 2;
    let y = rows.saturating_sub(h) / 2;
    let age = (now - popup.created).max(0.0);
    let phase = 0.18 + age * 0.08;
    let edge = gradient_cycle(palette.stops, phase + 0.2);
    let tint = popup.kind.tint(palette);

    // 顶边：╔═ ✦ 标题 ═══════╗
    let label = truncate_width(
        &format!(" {} {} ", popup.kind.icon(), popup.title),
        w.saturating_sub(5),
    );
    let label_w = display_width(&label);
    let fill = w.saturating_sub(3 + label_w);
    let mut top = String::new();
    top.push_str(&color::paint_on("╔", edge, CARD_BG));
    top.push_str(&color::paint_on("═", edge, CARD_BG));
    top.push_str(&color::paint_on(&label, tint, CARD_BG));
    top.push_str(&gradient_cells(fill, '═', palette.stops, phase + 0.3, CARD_BG));
    top.push_str(&color::paint_on("╗", edge, CARD_BG));
    queue!(buf, MoveTo(x as u16, y as u16), Print(top))?;

    // 正文
    for (i, line) in content.iter().enumerate() {
        let padded = pad_right(&truncate_width(line, content_w), content_w);
        let mut row = String::new();
        row.push_str(&color::paint_on("║", edge, CARD_BG));
        row.push_str(&color::paint_on(
            &format!(" {padded} "),
            INK,
            CARD_BG,
        ));
        row.push_str(&color::paint_on("║", edge, CARD_BG));
        queue!(
            buf,
            MoveTo(x as u16, y as u16 + 1 + i as u16),
            Print(row)
        )?;
    }

    // 分隔线
    let sep_y = y as u16 + 1 + content.len() as u16;
    let mut sep = String::new();
    sep.push_str(&color::paint_on("╟", edge, CARD_BG));
    sep.push_str(&gradient_cells(w.saturating_sub(2), '─', palette.stops, phase + 0.5, CARD_BG));
    sep.push_str(&color::paint_on("╢", edge, CARD_BG));
    queue!(buf, MoveTo(x as u16, sep_y), Print(sep))?;

    // 底部操作提示（宽度必须等于两竖边之间的 inner_w = w - 2）
    let footer_body = centered_footer(w.saturating_sub(2), "Enter / Esc 关闭");
    let mut footer = String::new();
    footer.push_str(&color::paint_on("║", edge, CARD_BG));
    footer.push_str(&color::paint_on(&footer_body, DIM_INK, CARD_BG));
    footer.push_str(&color::paint_on("║", edge, CARD_BG));
    queue!(
        buf,
        MoveTo(x as u16, sep_y + 1),
        Print(footer)
    )?;

    // 底边
    let mut bottom = String::new();
    bottom.push_str(&color::paint_on("╚", edge, CARD_BG));
    bottom.push_str(&gradient_cells(w.saturating_sub(2), '═', palette.stops, phase + 0.7, CARD_BG));
    bottom.push_str(&color::paint_on("╝", edge, CARD_BG));
    queue!(
        buf,
        MoveTo(x as u16, sep_y + 2),
        Print(bottom)
    )?;
    Ok(())
}

/// 右下角常驻登录提示卡：标题 + 登录收益说明 + 快捷键提示（不自动消失）
fn draw_login_prompt(
    buf: &mut Vec<u8>,
    palette: &Palette,
    prompt: &LoginPrompt,
    now: f32,
    x: usize,
    top: usize,
    w: usize,
) -> io::Result<()> {
    let phase = now * 0.06;
    let edge = gradient_cycle(palette.stops, phase + 0.15);
    let tint = Rgb::new(255, 224, 130);
    let inner = w.saturating_sub(2);

    let label = truncate_width(" ✦ 建议登录账号 ", w.saturating_sub(4));
    let label_w = display_width(&label);
    let fill = w.saturating_sub(3 + label_w);
    let mut top_line = String::new();
    top_line.push_str(&color::paint_on("╭", edge, CARD_BG));
    top_line.push_str(&color::paint_on("─", edge, CARD_BG));
    top_line.push_str(&color::paint_on(&label, tint, CARD_BG));
    top_line.push_str(&gradient_cells(fill, '─', palette.stops, phase + 0.22, CARD_BG));
    top_line.push_str(&color::paint_on("╮", edge, CARD_BG));
    queue!(buf, MoveTo(x as u16, top as u16), Print(top_line))?;

    let message = match prompt.online {
        Some(true) => "登录后可同步成就、查看排行榜、自动上报崩溃",
        Some(false) => "账号服务器离线，登录与云端功能暂不可用",
        None => "登录后可同步成就、查看排行榜、自动上报崩溃",
    };
    let msg = truncate_width(message, inner.saturating_sub(2));
    let body = pad_right(&format!(" {msg} "), inner);
    let mut row = String::new();
    row.push_str(&color::paint_on("│", edge, CARD_BG));
    row.push_str(&color::paint_on(&body, INK, CARD_BG));
    row.push_str(&color::paint_on("│", edge, CARD_BG));
    queue!(buf, MoveTo(x as u16, top as u16 + 1), Print(row))?;

    let hint = " Y 登录 · N 关闭 · P 永久不显示 ";
    let hint = truncate_width(hint, inner);
    let hint_w = display_width(&hint);
    let left = inner.saturating_sub(hint_w) / 2;
    let right = inner.saturating_sub(hint_w).saturating_sub(left);
    let mut bottom = String::new();
    bottom.push_str(&color::paint_on("╰", edge, CARD_BG));
    if left > 0 {
        bottom.push_str(&color::paint_on(&"─".repeat(left), edge, CARD_BG));
    }
    bottom.push_str(&color::paint_on(&hint, tint, CARD_BG));
    if right > 0 {
        bottom.push_str(&color::paint_on(&"─".repeat(right), edge, CARD_BG));
    }
    bottom.push_str(&color::paint_on("╯", edge, CARD_BG));
    queue!(buf, MoveTo(x as u16, top as u16 + 2), Print(bottom))?;
    Ok(())
}

/// 把右下角 Toast、常驻登录提示与居中弹窗画到当前帧缓冲的顶层（在 EndSynchronizedUpdate 之前调用）。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_overlays(
    buf: &mut Vec<u8>,
    cols: usize,
    rows: usize,
    footer_rule_y: usize,
    palette: &Palette,
    now: f32,
    toasts: &ToastCenter,
    popup: Option<&Popup>,
) -> io::Result<()> {
    let prompt_w = cols.saturating_sub(8).min(56);
    let active = toasts.active(now);
    let bottom_limit = footer_rule_y.saturating_sub(1);
    if cols >= 36 && footer_rule_y >= 8 {
        let mut max_bottom = bottom_limit;
        if toasts.login_prompt.is_some() {
            max_bottom = bottom_limit.saturating_sub(LOGIN_PROMPT_ROWS + 1);
        }
        for toast in active.iter().rev().take(MAX_TOASTS) {
            let w = toast_width(toast, cols);
            let lines = toast_lines(toast, w);
            let height = lines.len() + 2;
            // 保持顶部至少留出 1 行，不盖住终端最上边框
            if max_bottom < height {
                break;
            }
            let top = max_bottom + 1 - height;
            let x = cols.saturating_sub(4 + w);
            draw_toast(buf, palette, toast, now, x, top, w, &lines)?;
            if top < 2 {
                break;
            }
            // 卡片之间空 1 行
            max_bottom = top - 2;
        }
        if let Some(prompt) = toasts.login_prompt.as_ref() {
            let top = bottom_limit.saturating_sub(LOGIN_PROMPT_ROWS - 1);
            if bottom_limit >= 6 + LOGIN_PROMPT_ROWS - 1 && cols >= 36 {
                let x = cols.saturating_sub(4 + prompt_w);
                draw_login_prompt(buf, palette, prompt, now, x, top, prompt_w)?;
            }
        }
    }
    if let Some(popup) = popup {
        draw_popup(buf, palette, popup, now, cols, rows)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::PALETTES;

    #[test]
    fn toast_center_caps_stack_and_prunes_expired() {
        let mut center = ToastCenter::new();
        for i in 0..5 {
            center.push(
                format!("标题{i}"),
                format!("内容{i}"),
                NoticeKind::Info,
                i as f32 * 0.1,
            );
        }
        assert_eq!(center.len(), MAX_TOASTS);
        assert_eq!(center.active(0.45).len(), 3);
        center.prune(10.0);
        assert_eq!(center.len(), 0);
        assert!(center.active(10.0).is_empty());
    }

    #[test]
    fn long_toast_expands_and_wraps_without_losing_text() {
        let palette = &PALETTES[0];
        let long = format!("开头{}结尾", "超长提示".repeat(8));
        let mut toasts = ToastCenter::new();
        toasts.push("提示", long.clone(), NoticeKind::Info, 0.0);
        let toast = toasts.active(0.1)[0];
        // 60 列终端：卡片最多 52 列，内容 48 列，需要换 2 行
        let w = toast_width(toast, 60);
        assert_eq!(w, 52);
        let lines = toast_lines(toast, w);
        assert!(lines.len() > 1 && lines.len() <= TOAST_MAX_LINES);
        assert!(lines.iter().all(|l| display_width(l) <= w - 4));
        assert_eq!(lines.concat(), long);
        // 100 列终端：自动加宽到 72 列上限
        assert_eq!(toast_width(toast, 100), TOAST_MAX_W);

        let mut buf = Vec::new();
        draw_overlays(&mut buf, 60, 24, 21, palette, 0.2, &toasts, None).unwrap();
        let raw = String::from_utf8_lossy(&buf);
        let mut text = String::new();
        let mut chars = raw.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\x1b' && chars.peek() == Some(&'[') {
                chars.next();
                while let Some(c) = chars.next() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            } else {
                text.push(ch);
            }
        }
        assert!(text.contains("开头"));
        assert!(text.contains("结尾"));

        // 短文本仍收窄到最小宽度；中等长度文本会按内容变宽
        let mut short = ToastCenter::new();
        short.push("提示", "短文本", NoticeKind::Info, 0.0);
        let t = short.active(0.1)[0];
        assert_eq!(toast_width(t, 100), TOAST_MIN_W);
        let mut medium = ToastCenter::new();
        medium.push("提示", "A".repeat(40), NoticeKind::Info, 0.0);
        let t = medium.active(0.1)[0];
        assert_eq!(toast_width(t, 100), 44);
    }

    #[test]
    fn overlays_render_toast_and_popup_text() {
        let palette = &PALETTES[0];
        let mut toasts = ToastCenter::new();
        toasts.push("成就解锁", "模块探索者", NoticeKind::Reward, 0.0);
        let popup = Popup::new(
            "发现新版本 v0.3.0.0.0001",
            vec!["修复了一些问题".into(), "按 U 下载更新".into()],
            NoticeKind::Info,
            0.0,
        );
        let mut buf = Vec::new();
        draw_overlays(&mut buf, 100, 30, 27, palette, 0.4, &toasts, Some(&popup)).unwrap();
        let text = String::from_utf8_lossy(&buf);
        assert!(text.contains("成就解锁"));
        assert!(text.contains("模块探索者"));
        assert!(text.contains("发现新版本 v0.3.0.0.0001"));
        assert!(text.contains("按 U 下载更新"));
        assert!(text.contains("Enter / Esc 关闭"));
        // 弹窗边框与 Toast 边框都出现了
        assert!(text.contains('╔') && text.contains('╚'));
        assert!(text.contains('╭') && text.contains('╰'));
    }

    #[test]
    fn popup_footer_matches_frame_inner_width() {
        for w in [26usize, 32, 44, 68] {
            let body = centered_footer(w - 2, "Enter / Esc 关闭");
            assert_eq!(display_width(&body), w - 2, "footer width mismatch for box width {w}");
        }
    }

    #[test]
    fn login_prompt_renders_persistent_card_with_key_hints() {
        let palette = &PALETTES[0];
        let mut toasts = ToastCenter::new();
        toasts.set_login_prompt(Some(true));
        assert!(toasts.has_login_prompt());
        let mut buf = Vec::new();
        // 很久以后依然显示（不自动消失）
        draw_overlays(&mut buf, 100, 30, 27, palette, 999.0, &toasts, None).unwrap();
        let text = String::from_utf8_lossy(&buf);
        assert!(text.contains("建议登录账号"));
        assert!(text.contains("排行榜"));
        assert!(text.contains("Y 登录"));
        assert!(text.contains("N 关闭"));
        assert!(text.contains("P 永久不显示"));
        toasts.update_login_prompt_online(Some(false));
        let mut buf2 = Vec::new();
        draw_overlays(&mut buf2, 100, 30, 27, palette, 1.0, &toasts, None).unwrap();
        let text2 = String::from_utf8_lossy(&buf2);
        assert!(text2.contains("服务器离线"));
        toasts.clear_login_prompt();
        assert!(!toasts.has_login_prompt());
    }

    #[test]
    fn tiny_overlay_skips_gracefully() {
        let palette = &PALETTES[1];
        let toasts = ToastCenter::new();
        let popup = Popup::new("标题", vec!["内容".into()], NoticeKind::Info, 0.0);
        let mut buf = Vec::new();
        draw_overlays(&mut buf, 30, 8, 5, palette, 0.0, &toasts, Some(&popup)).unwrap();
        assert!(buf.is_empty());
    }
}