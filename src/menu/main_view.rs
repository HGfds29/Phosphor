use std::io::{self, Write};

use crossterm::cursor::MoveTo;
use crossterm::style::Print;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use crossterm::queue;

use crate::audio::{AudioSnapshot, EQ_BARS};
use crate::color::{self, Palette, Rgb};
use crate::lyrics_view::draw_lyrics;
use crate::playback::LyricState;
use crate::plugins::{MenuCategory, Registry};
use crate::smtc::NowPlaying;
use crate::ui::{display_width, draw_too_small, pad_right, queue_clear_screen, scale, truncate_width};

use super::notify::{Popup, ToastCenter, draw_overlays};
use super::state::Row;
use super::widgets::{
    ambient_row, bar_line, bars_plain, draw_side_rails, marquee_window, paint_bar, panel_rule,
};

/// 菜单可视窗口的起始行：选中项下方预留 LOOKAHEAD 行，提前滚动提示后面还有内容
const MENU_LOOKAHEAD: usize = 2;

pub(super) fn menu_window_start(selected: usize, total: usize, capacity: usize) -> usize {
    if capacity == 0 || total == 0 {
        return 0;
    }
    let lookahead = MENU_LOOKAHEAD.min(capacity.saturating_sub(1));
    let max_first = total.saturating_sub(capacity);
    selected
        .saturating_add(lookahead + 1)
        .saturating_sub(capacity)
        .min(max_first)
        .min(selected)
}

pub(super) fn draw(
    out: &mut impl Write,
    banner: &str,
    palette: &Palette,
    cats: &[MenuCategory],
    registry: &Registry,
    rows: &[Row],
    expanded: &[bool],
    selected: usize,
    status: &str,
    now_playing: Option<&NowPlaying>,
    np_time: f32,
    lyric_state: &LyricState,
    lyric_pos_ms: u64,
    track_duration_ms: u64,
    audio_snapshot: &AudioSnapshot,
    time: f32,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
    update_ready: bool,
    toasts: &ToastCenter,
    popup: Option<&Popup>,
) -> io::Result<()> {
    const MIN_COLS: usize = 44;
    const MIN_ROWS: usize = 16;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(24);
    let tty_rows = tty_rows.max(12);
    let cols_u = cols as u16;
    let rows_u = tty_rows as u16;

    let accent = *palette.stops.last().unwrap_or(&Rgb::new(255, 255, 255));
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(120, 122, 136);
    let bar_fg = Rgb::new(8, 10, 14);
    let ink = Rgb::new(242, 246, 255);

    // 横幅与边框上的渐变随时间流动
    let phase = time * 0.10;
    let phase_border = -time * 0.06;
    // 真实音频能量（0.0~1.0）：驱动选中条呼吸、边框流光、背景星点闪烁
    let energy = ((audio_snapshot.bars.iter().sum::<f32>() / EQ_BARS as f32) * 0.85
        + audio_snapshot.rms * 0.35)
        .clamp(0.0, 1.0);

    // 内容区与菜单列宽：菜单列右端与可见横幅的右端对齐
    let inner_x = 2u16;
    let inner_w = cols.saturating_sub(6);
    let banner_w = banner
        .lines()
        .map(|l| display_width(l.trim_end()))
        .max()
        .unwrap_or(48);
    let bar_w = inner_w.min(banner_w.max(32));

    // 整帧先在内存里拼好，最后一次性写出
    let mut buf: Vec<u8> = Vec::with_capacity(16384);
    queue!(buf, BeginSynchronizedUpdate)?;
    if force_clear {
        queue_clear_screen(&mut buf)?;
    }

    // ===== 外框：渐变边框 + 沿顶边/底边来回扫过的流光 =====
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
    // 两侧留白里的能量轨道：上下流动的微光粒子（右侧反向），随音频变亮
    draw_side_rails(&mut buf, rows_u, cols, palette.stops, time, energy)?;

    // 顶边上的标题与版本号
    let title_text = format!(
        " {} ",
        truncate_width(registry.title(), cols.saturating_sub(15).max(1))
    );
    queue!(buf, MoveTo(3, 0), Print(color::paint(&title_text, accent)))?;
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_x = cols_u.saturating_sub(ver.chars().count() as u16 + 2);
    queue!(buf, MoveTo(ver_x, 0), Print(color::paint(&ver, mid)))?;

    // ===== 横幅 =====
    // 逐行定位输出，不能用 \r\n 换行（会回到第 0 列把左边框盖掉）。
    // 终端宽度放不下整幅 ASCII 横幅时改用单行标题，绝不能硬画导致越界自动换行。
    let mut y = 2u16;
    // 高度不够时也用单行标题，避免 5 行 ASCII 横幅把菜单空间挤到没有
    let show_ascii = inner_w >= banner_w && tty_rows >= 20;
    let banner_h: u16 = if show_ascii {
        let painted = color::paint_banner_shimmer(banner, palette.stops, phase, time);
        for (i, line) in painted.lines().enumerate() {
            queue!(buf, MoveTo(inner_x, y + i as u16), Print(line))?;
        }
        banner.trim_matches('\n').lines().count() as u16
    } else {
        let compact = truncate_width("PHOSPHOR", inner_w);
        queue!(
            buf,
            MoveTo(inner_x, y),
            Print(color::paint_text_gradient(&compact, palette.stops, phase))
        )?;
        1
    };
    y += banner_h;

    // ===== 歌词面板（横幅右侧空位，三行：上一句 / 当前句 / 下一句） =====
    if show_ascii {
        let lyric_x = inner_x + banner_w as u16 + 3;
        let lyric_right = inner_x + inner_w as u16;
        let lyric_w = lyric_right.saturating_sub(lyric_x) as usize;
        // 没歌时也调用（Idle 只负责清空歌词区域，避免残留上一首的歌词）
        if registry.show_lyrics() && lyric_w >= 16 {
            draw_lyrics(
                &mut buf,
                palette,
                phase,
                lyric_x,
                2,
                lyric_w,
                banner_h as usize,
                lyric_state,
                lyric_pos_ms,
                track_duration_ms,
                dim,
                mid,
            )?;
        } else if lyric_w > 0 {
            // 插件关闭歌词或终端太窄：清空横幅右侧区域，避免残留旧画面
            let blank = " ".repeat(lyric_w);
            for i in 0..banner_h {
                queue!(buf, MoveTo(lyric_x, 2 + i), Print(&blank))?;
            }
        }
    }

    // 标语行：左侧标语流动渐变；右侧「正在播放」区域固定保留频谱条，
    // 歌名/歌手太长时只在该区域内横向滚动（marquee），不会再被挤没
    let tagline_text = format!("  ◆ {}", registry.tagline());
    let tagline = truncate_width(&tagline_text, inner_w);
    let tagline_w = display_width(&tagline);
    queue!(
        buf,
        MoveTo(inner_x, y),
        Print(color::paint_text_gradient(
            &tagline,
            palette.stops,
            phase + 0.35
        ))
    )?;

    let budget = inner_w.saturating_sub(tagline_w + 2);
    if budget > 0 {
        let (info, gradient_text) = match now_playing {
            Some(np) => (np.display_text(), true),
            None => ("♪ 暂无播放".to_string(), false),
        };
        // 固定段：16 条真实音频频谱 + 暂停/停止状态图标（不参与截断）
        let bars = bars_plain(&audio_snapshot.bars);
        let glyph = now_playing.and_then(|np| np.state_glyph());
        let fixed_plain = match glyph {
            Some(g) => format!("{bars} {g}"),
            None => bars,
        };
        let fixed_w = display_width(&fixed_plain);

        if budget >= fixed_w + 12 {
            // 常态：滚动文本区 + 2 列间隔 + 固定频谱段
            let text_w = budget - fixed_w - 2;
            let window = marquee_window(&info, text_w, np_time);
            let window_styled = if gradient_text {
                color::paint_text_gradient(&window, palette.stops, phase + 0.55)
            } else {
                color::paint(&window, dim)
            };
            let text_x = inner_x + tagline_w as u16 + 2;
            let fixed_x = text_x + text_w as u16 + 2;
            let fixed_styled =
                color::paint_text_gradient(&fixed_plain, palette.stops, phase + 0.25);
            queue!(
                buf,
                MoveTo(text_x, y),
                Print(window_styled),
                MoveTo(fixed_x, y),
                Print(fixed_styled)
            )?;
        } else {
            // 终端很窄时优先保证频谱条完整可见
            let show = truncate_width(&fixed_plain, budget);
            let sw = display_width(&show);
            let fx = inner_x + inner_w.saturating_sub(sw) as u16;
            queue!(
                buf,
                MoveTo(fx, y),
                Print(color::paint_text_gradient(&show, palette.stops, phase + 0.25))
            )?;
        }
    }
    y += 2;

    // 带标题的面板分隔线
    let menu_title = format!(" {} ", registry.menu_title());
    queue!(
        buf,
        MoveTo(0, y),
        Print(panel_rule(
            cols,
            Some(&menu_title),
            palette.stops,
            phase_border
        ))
    )?;
    y += 2;

    // ===== 菜单 =====
    // 选中行是整条渐变呼吸色块；未选中行右侧信息与色块右端对齐
    let pulse = (0.82 + 0.10 * (time * 3.4).sin().abs() + 0.08 * energy).clamp(0.78, 1.0);
    let footer_rule_y = rows_u.saturating_sub(3);

    // 行数超过可见高度时提前滚动：选中项下方保留少量行，让用户知道下面还有内容
    let menu_top = y;
    let menu_capacity = footer_rule_y.saturating_sub(menu_top) as usize;
    let first_row = menu_window_start(selected, rows.len(), menu_capacity);

    for (idx, row) in rows.iter().enumerate().skip(first_row) {
        if y >= footer_rule_y {
            break;
        }
        let is_sel = idx == selected;

        // 先铺空格覆盖这一行，避免展开/收起后残留旧字符
        queue!(
            buf,
            MoveTo(inner_x, y),
            Print(" ".repeat(inner_w))
        )?;

        match *row {
            Row::Category(ci) => {
                let cat = &cats[ci];
                // 收起显示下箭头（可展开），展开显示上箭头（可收起）
                let arrow = if expanded[ci] { "▲" } else { "▼" };
                let num = format!("{:02}", ci + 1);
                let count = format!("{} 个模块", cat.items.len());
                let name_w = display_width(&cat.name);
                let left_w = 8 + name_w;
                let right_w = display_width(&count);

                if is_sel {
                    let left = format!(" ❯ {arrow} {num} {}", cat.name);
                    let line = bar_line(&left, &count, bar_w);
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print(paint_bar(
                            &line,
                            bar_w,
                            palette.stops,
                            phase,
                            pulse,
                            time,
                            energy
                        ))
                    )?;
                } else if left_w > bar_w {
                    let plain = truncate_width(&format!("   {arrow} {num} {}", cat.name), bar_w);
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print(color::paint(&plain, dim))
                    )?;
                } else {
                    let arrow_col = color::gradient_cycle(palette.stops, phase + 0.3);
                    let name_col =
                        color::gradient_cycle(palette.stops, phase + 0.12 + ci as f32 * 0.13);
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print("   "),
                        Print(color::paint(arrow, arrow_col)),
                        Print(" "),
                        Print(color::paint(&num, dim)),
                        Print(" "),
                        Print(color::paint(&cat.name, name_col))
                    )?;
                    if left_w + right_w + 2 <= bar_w {
                        let gap = bar_w - left_w - right_w;
                        queue!(
                            buf,
                            Print(" ".repeat(gap)),
                            Print(color::paint(&count, dim))
                        )?;
                    }
                }
            }
            Row::Item(ci, ii) => {
                let items = &cats[ci].items;
                let item = &items[ii];
                let tree = if ii + 1 == items.len() { "╰─" } else { "├─" };
                let name_pad = pad_right(&item.name, 10);
                let desc_w = display_width(&item.desc);
                let left_w = 11 + display_width(&name_pad) + desc_w;
                let badge = item.action.badge();

                if is_sel {
                    let left = format!(" ❯   {tree} {name_pad} · {}", item.desc);
                    let line = bar_line(&left, badge, bar_w);
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print(paint_bar(
                            &line,
                            bar_w,
                            palette.stops,
                            phase,
                            pulse,
                            time,
                            energy
                        ))
                    )?;
                } else if left_w > bar_w {
                    let plain =
                        truncate_width(&format!("     {tree} {name_pad} · {}", item.desc), bar_w);
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print(color::paint(&plain, dim))
                    )?;
                } else {
                    let name_col =
                        color::gradient_cycle(palette.stops, phase + 0.16 + ci as f32 * 0.13);
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print("     "),
                        Print(color::paint(tree, dim)),
                        Print(" "),
                        Print(color::paint(&name_pad, name_col)),
                        Print(color::paint(" · ", dim)),
                        Print(color::paint(&item.desc, dim))
                    )?;
                    let badge_w = display_width(badge);
                    if left_w + badge_w + 2 <= bar_w {
                        let gap = bar_w - left_w - badge_w;
                        let chip_bg = color::gradient_cycle(palette.stops, phase * 1.3 + 0.28);
                        queue!(
                            buf,
                            Print(" ".repeat(gap)),
                            Print(color::paint_on(badge, bar_fg, chip_bg))
                        )?;
                    }
                }
            }
            Row::Quit => {
                let left_w = 9usize;
                let right = "Q / Esc";
                let right_w = display_width(right);
                if is_sel {
                    let line = bar_line(" ❯ ✕ 退出", right, bar_w);
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print(paint_bar(
                            &line,
                            bar_w,
                            palette.stops,
                            phase,
                            pulse,
                            time,
                            energy
                        ))
                    )?;
                } else {
                    queue!(
                        buf,
                        MoveTo(inner_x, y),
                        Print("   "),
                        Print(color::paint("✕", dim)),
                        Print(color::paint(" 退出", dim))
                    )?;
                    if left_w + right_w + 2 <= bar_w {
                        let gap = bar_w - left_w - right_w;
                        queue!(
                            buf,
                            Print(" ".repeat(gap)),
                            Print(color::paint(right, dim))
                        )?;
                    }
                }
            }
        }
        y += 1;
    }

    // ===== 底部状态栏 =====
    // 菜单与底栏之间的空白区域铺上动态星尘背景：微光星点缓慢左移、闪烁，
// 音量越大闪得越亮；整行覆盖写出，同时清掉展开/收起后的残留旧字符。
    while y < footer_rule_y {
        queue!(
            buf,
            MoveTo(inner_x, y),
            Print(ambient_row(inner_w, y as usize, time, palette.stops, energy))
        )?;
        y += 1;
    }

    // 即使菜单行刚好占满到分隔线，底栏也必须照常画出来
    queue!(
        buf,
        MoveTo(0, footer_rule_y),
        Print(panel_rule(cols, None, palette.stops, -phase_border))
    )?;

    let fy = footer_rule_y + 1;
    let chip_bg = scale(mid, 0.34);

    let (left, left_w) = if status.is_empty() {
        let mut hints: Vec<(&str, &str)> = vec![
            ("↑↓", "移动"),
            ("Enter", "展开 / 进入"),
            ("←", "收起"),
            ("C", "配色"),
        ];
        hints.push(("?", "帮助"));
        if update_ready {
            hints.push(("U", "下载更新"));
        }
        hints.push(("Q", "退出"));
        let mut s = String::new();
        let mut w = 0usize;
        for (i, (key, label)) in hints.iter().enumerate() {
            if i > 0 {
                s.push_str("  ");
                w += 2;
            }
            let chip = format!(" {key} ");
            let cw = display_width(&chip);
            s.push_str(&color::paint_on(&chip, ink, chip_bg));
            w += cw;
            s.push(' ');
            w += 1;
            s.push_str(&color::paint(label, dim));
            w += display_width(label);
        }
        if w > inner_w {
            // 窄窗口放不下带色块的完整提示：退回紧凑纯文本并裁到可见宽度（优先保住退出提示）
            let plain = truncate_width(" ↑↓ 移动  Enter 进入  C 配色  Q 退出", inner_w);
            let pw = display_width(&plain);
            (color::paint(&plain, dim), pw)
        } else {
            (s, w)
        }
    } else {
        let msg = truncate_width(&format!(" ◆ {status}"), inner_w);
        let w = display_width(&msg);
        (color::paint(&msg, accent), w)
    };

    // 右侧：配色名 + 色板色块
    let sw_w = palette.stops.len() * 2 + palette.stops.len().saturating_sub(1);
    let right_w = 5 + display_width(palette.name) + 1 + sw_w;
    let show_right = left_w + 1 + right_w <= inner_w;

    queue!(buf, MoveTo(inner_x, fy), Print(&left))?;
    if show_right {
        let gap = inner_w - left_w - right_w;
        let mut right = String::new();
        right.push_str(&color::paint("配色 ", dim));
        right.push_str(&color::paint(
            palette.name,
            color::gradient_cycle(palette.stops, phase + 0.1),
        ));
        right.push(' ');
        for (i, c) in palette.stops.iter().enumerate() {
            if i > 0 {
                right.push(' ');
            }
            right.push_str(&color::paint_on("  ", bar_fg, *c));
        }
        queue!(buf, Print(" ".repeat(gap)), Print(right))?;
    }

    draw_overlays(
        &mut buf,
        cols,
        tty_rows,
        footer_rule_y as usize,
        palette,
        time,
        toasts,
        popup,
    )?;

    queue!(buf, EndSynchronizedUpdate)?;

    // 一帧一次性写出并 flush
    out.write_all(&buf)?;
    out.flush()
}
