//! 数字雨模块：Matrix 风格多配色字符雨，速度与密度可实时调节。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, Palette, Rgb};
use crate::ui::{
    display_width, draw_too_small, fg, gradient_rule_plain, put_at, queue_clear_screen,
    scale, terminal_cols_rows, truncate_width,
};

const BG: Rgb = Rgb::new(2, 6, 5);
const WHITE: Rgb = Rgb::new(236, 255, 242);
const MIN_COLS: usize = 36;
const MIN_ROWS: usize = 14;

/// 半角片假名 + 数字 + 符号，全部是单列宽字符
const GLYPHS: &[char] = &[
    'ｱ', 'ｲ', 'ｳ', 'ｴ', 'ｵ', 'ｶ', 'ｷ', 'ｸ', 'ｹ', 'ｺ', 'ｻ', 'ｼ', 'ｽ', 'ｾ', 'ｿ', 'ﾀ', 'ﾁ', 'ﾂ',
    'ﾃ', 'ﾄ', 'ﾅ', 'ﾆ', 'ﾇ', 'ﾈ', 'ﾉ', 'ﾊ', 'ﾋ', 'ﾌ', 'ﾍ', 'ﾎ', 'ﾏ', 'ﾐ', 'ﾑ', 'ﾒ', 'ﾓ', 'ﾔ',
    'ﾕ', 'ﾖ', 'ﾗ', 'ﾘ', 'ﾙ', 'ﾚ', 'ﾛ', 'ﾜ', 'ﾝ', '0', '1', '2', '3', '4', '5', '6', '7', '8',
    '9', 'Z', 'X', 'C', 'V', 'N', 'M', 'A', 'S', 'D', 'F', 'G', 'H', 'J', 'K', 'L', 'Q', 'W',
    'E', 'R', 'T', 'Y', 'U', 'I', 'O', 'P', ':', '.', '=', '+', '*', '-', '<', '>', '/', '\\',
    '|', '#', '$', '%',
];

struct Anim {
    clock: f32,
    paused: bool,
    /// 速度倍率 0.25 ~ 3.0
    speed: f32,
    /// 活跃列比例 0.15 ~ 1.0
    density: f32,
}

struct Drop {
    running: bool,
    /// 雨滴头部所在行（内容区行号，可为负）
    head: f32,
    /// 基础下落速度（行/秒）
    speed: f32,
    /// 拖尾长度（行）
    len: f32,
    seed: u32,
    /// 该列渐变相位，让不同列呈现不同配色
    hue: f32,
}

fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

fn column_threshold(col: usize) -> f32 {
    hash01((col as u32).wrapping_mul(2654435761).wrapping_add(17))
}

impl Drop {
    fn new(col: usize, rows: usize) -> Self {
        let seed = hash01(col as u32 * 97 + 31);
        let mut d = Self {
            running: true,
            head: 0.0,
            speed: 6.0,
            len: 8.0,
            seed: (seed * 1_000_003.0) as u32 + col as u32 * 7919,
            hue: hash01(col as u32 * 131 + 7),
        };
        d.respawn(col, rows, true);
        // 初始时把雨滴散布在屏幕各处，避免开场一整排同步下落
        let scatter = hash01(col as u32 * 53 + 11);
        d.head += scatter * rows as f32;
        d
    }

    fn respawn(&mut self, col: usize, rows: usize, from_top: bool) {
        let h1 = hash01(self.seed ^ (col as u32).wrapping_mul(2654435761));
        let h2 = hash01(self.seed.wrapping_add(101) ^ col as u32 * 40503);
        let h3 = hash01(self.seed.wrapping_add(233));
        self.speed = 5.0 + h1 * 15.0;
        self.len = 5.0 + h2 * (rows as f32 * 0.42).max(5.0);
        self.hue = h3;
        self.head = if from_top {
            -self.len * (0.25 + hash01(self.seed.wrapping_add(7)) * 0.85)
        } else {
            -self.len
        };
    }

    fn tick(&mut self, col: usize, dt: f32, speed_mul: f32, rows: usize, density: f32) {
        let target = column_threshold(col) < density;
        if !target {
            self.running = false;
            return;
        }
        if !self.running {
            self.running = true;
            self.respawn(col, rows, true);
        }
        self.head += self.speed * speed_mul * dt;
        if self.head - self.len > rows as f32 {
            self.seed = self.seed.wrapping_add(1);
            self.respawn(col, rows, true);
        }
    }
}

fn glyph_at(drop: &Drop, row: usize, tick: u64) -> char {
    let h = hash01(
        drop.seed
            ^ (row as u32).wrapping_mul(2654435761)
            ^ (tick as u32).wrapping_mul(97),
    );
    let idx = (h * GLYPHS.len() as f32) as usize % GLYPHS.len();
    GLYPHS[idx]
}

/// 运行数字雨模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut anim = Anim {
        clock: 0.0,
        paused: false,
        speed: 1.0,
        density: 0.72,
    };
    let mut drops = init_drops(viewport.0.saturating_sub(2).max(1), viewport.1);
    let mut last = Instant::now();
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
            drops = init_drops(viewport.0.saturating_sub(2).max(1), viewport.1);
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        let rows = viewport.1;
        if !anim.paused && rows >= MIN_ROWS {
            anim.clock += dt;
            let content_rows = rows.saturating_sub(6).max(1);
            for (col, drop) in drops.iter_mut().enumerate() {
                drop.tick(col, dt, anim.speed, content_rows, anim.density);
            }
        }
        draw_frame(
            out,
            palette,
            &anim,
            &drops,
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
                            viewport = next;
                            force_clear = true;
                            drops = init_drops(viewport.0.saturating_sub(2).max(1), viewport.1);
                        }
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
                        KeyCode::Char(' ') => anim.paused = !anim.paused,
                        KeyCode::Up | KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('w')
                        | KeyCode::Char('W') => {
                            anim.speed = (anim.speed + 0.25).min(3.0);
                        }
                        KeyCode::Down | KeyCode::Char('-') | KeyCode::Char('s')
                        | KeyCode::Char('S') => {
                            anim.speed = (anim.speed - 0.25).max(0.25);
                        }
                        KeyCode::Right | KeyCode::Char('d') | KeyCode::Char('D') => {
                            anim.density = (anim.density + 0.05).min(1.0);
                        }
                        KeyCode::Left | KeyCode::Char('a') | KeyCode::Char('A') => {
                            anim.density = (anim.density - 0.05).max(0.15);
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

fn init_drops(cols: usize, _rows: usize) -> Vec<Drop> {
    let rows = _rows.max(MIN_ROWS);
    let content_rows = rows.saturating_sub(6).max(1);
    (0..cols.max(1))
        .map(|col| {
            let mut d = Drop::new(col, content_rows);
            d.running = column_threshold(col) < 0.72;
            d
        })
        .collect()
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    anim: &Anim,
    drops: &[Drop],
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
    let meter_row = rows.saturating_sub(3);
    let footer_row = rows.saturating_sub(2);

    let accent = *palette.stops.last().unwrap_or(&WHITE);
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);
    let phase_border = -anim.clock * 0.06;

    let mut buf: Vec<u8> = Vec::with_capacity(65536);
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

    // 标题 / 版本
    let title = " PHOSPHOR // 数字雨 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    // 信息行
    let active = drops.iter().filter(|d| d.running).count();
    let left_info = format!(
        "◈ MATRIX RAIN · 速度 {:.2}x · 密度 {:>3.0}% · 活跃列 {}",
        anim.speed,
        anim.density * 100.0,
        active
    );
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), truncate_width(&left_info, inner_w.saturating_sub(18))));
    let (status_text, status_color) = if anim.paused {
        ("‖ 已暂停".to_string(), mid)
    } else {
        ("● LIVE".to_string(), accent)
    };
    let status_w = display_width(&status_text);
    if status_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - status_w,
            1,
            &format!("{}{}", fg(status_color), status_text),
        );
    }
    let sep_color = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), "─".repeat(inner_w)));

    // ===== 内容：字符雨 =====
    let tick = (anim.clock * 7.0) as u64;
    for r in 0..content_rows {
        let mut line = String::with_capacity(inner_w * 8);
        let mut cur_fg: Option<Rgb> = None;
        for x in 0..inner_w {
            let (ch, col) = match drops.get(x) {
                Some(drop) if drop.running => {
                    let d = drop.head - r as f32;
                    if d >= -0.5 && d <= drop.len {
                        let d = d.max(0.0);
                        let tail_t = (1.0 - d / drop.len.max(1.0)).clamp(0.0, 1.0);
                        let hue = drop.hue + r as f32 * 0.012 + anim.clock * 0.035;
                        let base = color::gradient_cycle(palette.stops, hue);
                        let col = if d < 1.2 {
                            WHITE
                        } else {
                            Rgb::mix(WHITE, base, (d / 5.0).min(0.72))
                        };
                        let bright = if d < 1.2 {
                            1.0
                        } else {
                            (0.14 + tail_t.powf(1.55) * 0.86).clamp(0.0, 1.0)
                        };
                        let ch = if d < 1.2 {
                            glyph_at(drop, r, tick + 3)
                        } else {
                            glyph_at(drop, r, tick + (r as u64 / 3))
                        };
                        (ch, scale(col, bright))
                    } else {
                        (' ', BG)
                    }
                }
                Some(_) => (' ', BG),
                None => (' ', BG),
            };
            if ch != ' ' && cur_fg != Some(col) {
                line.push_str(&fg(col));
                cur_fg = Some(col);
            }
            line.push(ch);
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // ===== 状态条 =====
    let meter_w = 16usize;
    let speed_n = (((anim.speed - 0.25) / 2.75).clamp(0.0, 1.0) * meter_w as f32).round() as usize;
    let density_n = (anim.density.clamp(0.0, 1.0) * meter_w as f32).round() as usize;
    let meter_plain = format!(
        " 速度 {} {:>4.2}x   密度 {} {:>3.0}% ",
        format!("{}{}", "▮".repeat(speed_n), "▯".repeat(meter_w - speed_n)),
        anim.speed,
        format!("{}{}", "▮".repeat(density_n), "▯".repeat(meter_w - density_n)),
        anim.density * 100.0
    );
    let meter_shown = truncate_width(&meter_plain, inner_w.saturating_sub(2));
    let mut styled = String::new();
    let mut cur: Option<Rgb> = None;
    for (i, ch) in meter_shown.chars().enumerate() {
        let c = color::gradient_cycle(palette.stops, i as f32 / 64.0 + anim.clock * 0.04);
        if cur != Some(c) {
            styled.push_str(&fg(c));
            cur = Some(c);
        }
        styled.push(ch);
    }
    put_at(&mut buf, 2, meter_row, &styled);

    let hint = format!(
        " Q / Esc 返回菜单    空格 {}    ↑↓ 速度    ←→ 密度    数字雨 · Braille 点阵引擎",
        if anim.paused { "继续" } else { "暂停" }
    );
    let hint_shown = truncate_width(&hint, inner_w.saturating_sub(2));
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(dim), hint_shown));

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_tick_and_respawn_within_bounds() {
        let mut drops = init_drops(40, 30);
        for _ in 0..400 {
            for (col, d) in drops.iter_mut().enumerate() {
                d.tick(col, 0.033, 1.0, 24, 0.72);
                assert!(d.head - d.len <= 24.0 + d.speed, "drop should respawn");
                assert!(d.len >= 5.0);
            }
        }
        assert!(drops.iter().any(|d| d.running));
    }

    #[test]
    fn density_changes_active_columns() {
        let mut dense = init_drops(80, 30);
        let mut sparse = init_drops(80, 30);
        for (col, d) in dense.iter_mut().enumerate() {
            d.tick(col, 0.033, 1.0, 24, 1.0);
        }
        for (col, d) in sparse.iter_mut().enumerate() {
            d.tick(col, 0.033, 1.0, 24, 0.2);
        }
        let dense_n = dense.iter().filter(|d| d.running).count();
        let sparse_n = sparse.iter().filter(|d| d.running).count();
        assert!(dense_n > sparse_n);
    }

    #[test]
    fn draw_frame_renders_title_and_respects_min_size() {
        let mut out = Vec::new();
        let anim = Anim {
            clock: 1.2,
            paused: false,
            speed: 1.0,
            density: 0.72,
        };
        let drops = init_drops(78, 24);
        draw_frame(&mut out, &color::PALETTES[0], &anim, &drops, 80, 24, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("数字雨"));
        assert!(text.contains("MATRIX RAIN"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, &color::PALETTES[0], &anim, &drops, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}