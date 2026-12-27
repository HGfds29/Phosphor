//! 主菜单横幅右侧的三行歌词面板：上一句 / 当前句（卡拉 OK 进度填充）/ 下一句。

use std::io;

use crossterm::cursor::MoveTo;
use crossterm::queue;
use crossterm::style::Print;

use crate::color::{self, Palette, Rgb};
use crate::playback::LyricState;
use crate::ui::{
    center_plain_row, center_styled_row, char_width, display_width, scale, truncate_width,
    wrap_rows,
};

/// 横幅右侧的歌词面板：上一句 / 当前句（卡拉 OK 式进度填充）/ 下一句。
/// 在横幅高度（5 行）内自适应换行：当前句最多占 3 行，上下句各保底 1 行、最多 2 行，
/// 超长歌词不再被直接截掉，而是折行显示。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_lyrics(
    buf: &mut Vec<u8>,
    palette: &Palette,
    phase: f32,
    x: u16,
    y: u16,
    width: usize,
    height: usize,
    state: &LyricState,
    pos_ms: u64,
    duration_ms: u64,
    dim: Rgb,
    mid: Rgb,
) -> io::Result<()> {
    if width == 0 {
        return Ok(());
    }
    let height = height.max(3);
    // 每行都拼成恰好 width 列的完整字符串，直接覆盖整行；
    // 不再先铺空格再写字，避免刷新时出现空白帧闪烁。
    let mut rows: Vec<String> = vec![" ".repeat(width); height];

    match state {
        LyricState::Idle => {}
        LyricState::Loading => {
            let plain = truncate_width("♪ 歌词加载中…", width);
            let color = Rgb::mix(dim, mid, 0.75);
            rows[height / 2] = center_plain_row(&plain, color, width);
        }
        LyricState::Failed => {
            let plain = truncate_width("♪ 暂无歌词", width);
            rows[height / 2] = center_plain_row(&plain, Rgb::mix(dim, mid, 0.35), width);
        }
        LyricState::Ready(track) => {
            let view = track.view(pos_ms, duration_ms);

            let cur_plain = match view.current {
                Some(cur) => format!("♪ {cur}"),
                None => "♪ ···".to_string(),
            };
            let cur_rows = wrap_rows(&cur_plain, width, 3);

            // 上下句各自最多 2 行；先各保底 1 行，剩余行数再按需给上下句加行
            let prev_need = view
                .prev
                .map(|t| wrap_rows(t, width, 2).len())
                .unwrap_or(0);
            let next_need = view
                .next
                .map(|t| wrap_rows(t, width, 2).len())
                .unwrap_or(0);
            let mut prev_allow = if prev_need > 0 { 1 } else { 0 };
            let mut next_allow = if next_need > 0 { 1 } else { 0 };
            let mut extra = height.saturating_sub(cur_rows.len() + prev_allow + next_allow);
            let add_prev = prev_need.saturating_sub(prev_allow).min(extra);
            prev_allow += add_prev;
            extra -= add_prev;
            let add_next = next_need.saturating_sub(next_allow).min(extra);
            next_allow += add_next;

            let prev_rows = match view.prev {
                Some(t) if prev_allow > 0 => wrap_rows(t, width, prev_allow),
                _ => Vec::new(),
            };
            let next_rows = match view.next {
                Some(t) if next_allow > 0 => wrap_rows(t, width, next_allow),
                _ => Vec::new(),
            };

            let total = prev_rows.len() + cur_rows.len() + next_rows.len();
            let mut row_y = height.saturating_sub(total) / 2;

            // 上面：上一句
            for line in &prev_rows {
                if row_y < height {
                    rows[row_y] = center_plain_row(line, scale(dim, 0.8), width);
                    row_y += 1;
                }
            }
            // 中间：当前句；已唱部分流动亮色，未唱部分暗色，换行后进度跨行连续
            if view.current.is_some() {
                let styled = paint_karaoke_rows(&cur_rows, view.progress, palette, phase, dim, mid);
                for (plain, style) in cur_rows.iter().zip(styled.iter()) {
                    if row_y < height {
                        rows[row_y] = center_styled_row(plain, style, width);
                        row_y += 1;
                    }
                }
            } else {
                // 纯音乐 / 前奏没有当前句时用静态暗色，避免整块歌词区域闪动
                let intro = Rgb::mix(dim, mid, 0.55);
                for plain in &cur_rows {
                    if row_y < height {
                        rows[row_y] = center_plain_row(plain, intro, width);
                        row_y += 1;
                    }
                }
            }
            // 下面：下一句
            for line in &next_rows {
                if row_y < height {
                    rows[row_y] = center_plain_row(line, dim, width);
                    row_y += 1;
                }
            }
        }
    }

    for (i, row) in rows.iter().enumerate() {
        queue!(buf, MoveTo(x, y + i as u16), Print(row))?;
    }
    Ok(())
}

/// 卡拉 OK 式当前歌词（支持多行）：按进度比例把前面的字染成流动亮色（已唱），后面保持暗色（未唱）
fn paint_karaoke_rows(
    rows: &[String],
    progress: f32,
    palette: &Palette,
    phase: f32,
    dim: Rgb,
    mid: Rgb,
) -> Vec<String> {
    let total_w: usize = rows.iter().map(|r| display_width(r)).sum::<usize>().max(1);
    let sung_cols = total_w as f32 * progress.clamp(0.0, 1.0);
    let unsung = Rgb::mix(dim, mid, 0.35);
    let white = Rgb::new(255, 255, 255);
    let mut out_rows = Vec::with_capacity(rows.len());
    let mut global_col = 0usize;

    for row in rows {
        let mut out = String::with_capacity(row.len() * 4);
        let mut current: Option<Rgb> = None;
        for ch in row.chars() {
            let cw = char_width(ch);
            let color = if (global_col as f32) < sung_cols {
                let g = color::gradient_cycle(
                    palette.stops,
                    global_col as f32 / total_w as f32 * 0.6 + phase,
                );
                Rgb::mix(g, white, 0.18)
            } else {
                unsung
            };
            if current != Some(color) {
                out.push_str(&format!("\x1b[38;2;{};{};{}m", color.r, color.g, color.b));
                current = Some(color);
            }
            out.push(ch);
            global_col += cw;
        }
        out.push_str("\x1b[0m");
        out_rows.push(out);
    }
    out_rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color;
    use crate::lyrics::LyricTrack;

    #[test]
    fn draw_lyrics_survives_long_lines_and_narrow_panel() {
        let lrc = "[00:00.00]Vem perereca 来吧 来吧…\n\
[00:07.25]Vai novinha,não se intimida,vem joga com pressão 去吧老妹儿别害臊 跟着节奏可劲儿造\n\
[00:14.64]Joga a rabeta,rabeta pra lá,joga a rabeta,rabeta no chão 甩起来 胯骨轴子甩起来\n\
[00:25.74]Joga a rabeta,rabeta pra lá,joga a rabeta,rabeta no chão 甩起来 胯骨轴子甩起来\n";
        let track = LyricTrack::from_lrc(lrc);
        let palette = &color::PALETTES[0];
        for width in [16usize, 24, 44, 80] {
            let mut buf = Vec::new();
            draw_lyrics(
                &mut buf,
                palette,
                0.3,
                2,
                2,
                width,
                5,
                &LyricState::Ready(track.clone()),
                20_000,
                96_923,
                Rgb::new(120, 122, 136),
                palette.stops[1],
            )
            .unwrap();
            assert!(!buf.is_empty());
        }
    }
}
