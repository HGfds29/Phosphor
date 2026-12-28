//! 代码瀑布 / 二进制流：给终端加“黑客工作台”氛围的双模式滚动数据流。
//!
//! - 代码瀑布：全屏代码字符拖尾，按符号/数字/字母做语法色，带扫描线与命令行光标；
//! - 二进制流：0/1 数据流按列下落，亮白头部与十六进制进度提示。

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

const BG: Rgb = Rgb::new(3, 6, 10);
const WHITE: Rgb = Rgb::new(240, 250, 255);
const MIN_COLS: usize = 40;
const MIN_ROWS: usize = 14;

const CODE_GLYPHS: &[char] = &[
    '{', '}', '[', ']', '(', ')', '<', '>', '=', '+', '-', '*', '/', '\\', ';', ':', ',', '.', '_',
    '#', '$', '&', '|', '!', '?', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c',
    'd', 'e', 'f', 'i', 'n', 't', 'r', 'u', 's', 'v', 'x', 'y', 'z', 'A', 'B', 'C', 'D', 'E', 'F',
    'R', 'S', 'T', 'V', 'X', 'Y', 'Z', 'm', 'o', 'p', 'l', 'g', 'h', 'j', 'k', 'q', 'w', 'p', '@',
    '%', '^', '~',
];

const BIN_GLYPHS: &[char] = &['0', '1'];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Code,
    Binary,
}

impl Mode {
    fn label(self) -> &'static str {
        match self {
            Mode::Code => "代码瀑布",
            Mode::Binary => "二进制流",
        }
    }

    fn next(self) -> Self {
        match self {
            Mode::Code => Mode::Binary,
            Mode::Binary => Mode::Code,
        }
    }
}

struct Anim {
    mode: Mode,
    clock: f32,
    paused: bool,
    /// 速度倍率 0.5 ~ 3.0
    speed: f32,
}

struct Stream {
    running: bool,
    head: f32,
    speed: f32,
    len: f32,
    seed: u32,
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

impl Stream {
    fn new(col: usize, rows: usize, dense: bool) -> Self {
        let h = hash01(col as u32 * 193 + 41);
        let mut s = Self {
            running: true,
            head: 0.0,
            speed: 8.0,
            len: 10.0,
            seed: (h * 1_000_003.0) as u32 + col as u32 * 6151,
            hue: hash01(col as u32 * 293 + 3),
        };
        s.respawn(col, rows, dense);
        s.head += hash01(col as u32 * 71 + 29) * rows as f32;
        s
    }

    fn respawn(&mut self, col: usize, rows: usize, dense: bool) {
        let h1 = hash01(self.seed ^ (col as u32).wrapping_mul(2654435761));
        let h2 = hash01(self.seed.wrapping_add(57) ^ col as u32 * 40503);
        self.speed = if dense {
            4.0 + h1 * 12.0
        } else {
            7.0 + h1 * 16.0
        };
        let span = if dense { 0.42 } else { 0.55 };
        self.len = 7.0 + h2 * (rows as f32 * span).max(7.0);
        self.hue = hash01(self.seed.wrapping_add(211));
        self.head = -self.len * (0.25 + hash01(self.seed.wrapping_add(5)) * 0.8);
    }

    fn tick(&mut self, col: usize, dt: f32, speed_mul: f32, rows: usize, mode: Mode) {
        let dense = mode == Mode::Code;
        let active_hash = hash01((col as u32).wrapping_mul(2246822519).wrapping_add(13));
        let active = if dense {
            active_hash < 0.82
        } else {
            active_hash < 0.68
        };
        if !active {
            self.running = false;
            return;
        }
        if !self.running {
            self.running = true;
            self.respawn(col, rows, dense);
        }
        self.head += self.speed * speed_mul * dt;
        if self.head - self.len > rows as f32 {
            self.seed = self.seed.wrapping_add(1);
            self.respawn(col, rows, dense);
        }
    }
}

fn glyph_at(stream: &Stream, row: usize, mode: Mode, tick: u64) -> char {
    let h = hash01(
        stream.seed
            ^ (row as u32).wrapping_mul(2654435761)
            ^ (tick as u32).wrapping_mul(131),
    );
    match mode {
        Mode::Binary => BIN_GLYPHS[(h * BIN_GLYPHS.len() as f32) as usize % BIN_GLYPHS.len()],
        Mode::Code => {
            // 偶尔用两连字符拼出类似代码语句的感觉：优先大写关键字字母
            let pool: &[char] = if h > 0.86 {
                &['f', 'n', 'l', 'e', 't', 'i', 'm', 'u', 'p', 'v', 'r', 's', 'c', 'o', 'd']
            } else {
                CODE_GLYPHS
            };
            pool[(hash01(h.to_bits() ^ 0x9e37_79b9) * pool.len() as f32) as usize % pool.len()]
        }
    }
}

/// 运行代码瀑布 / 二进制流模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut anim = Anim {
        mode: Mode::Code,
        clock: 0.0,
        paused: false,
        speed: 1.0,
    };
    let mut streams = init_streams(viewport.0.saturating_sub(2).max(1), viewport.1, anim.mode);
    let mut last = Instant::now();
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
            streams = init_streams(viewport.0.saturating_sub(2).max(1), viewport.1, anim.mode);
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        let rows = viewport.1;
        if !anim.paused && rows >= MIN_ROWS {
            anim.clock += dt;
            let content_rows = rows.saturating_sub(6).max(1);
            for (col, s) in streams.iter_mut().enumerate() {
                s.tick(col, dt, anim.speed, content_rows, anim.mode);
            }
        }
        draw_frame(
            out,
            palette,
            &anim,
            &streams,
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
                            streams =
                                init_streams(viewport.0.saturating_sub(2).max(1), viewport.1, anim.mode);
                        }
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
                        KeyCode::Tab | KeyCode::Char('m') | KeyCode::Char('M') => {
                            anim.mode = anim.mode.next();
                            streams = init_streams(
                                viewport.0.saturating_sub(2).max(1),
                                viewport.1,
                                anim.mode,
                            );
                        }
                        KeyCode::Char('1') => {
                            if anim.mode != Mode::Code {
                                anim.mode = Mode::Code;
                                streams = init_streams(
                                    viewport.0.saturating_sub(2).max(1),
                                    viewport.1,
                                    anim.mode,
                                );
                            }
                        }
                        KeyCode::Char('2') => {
                            if anim.mode != Mode::Binary {
                                anim.mode = Mode::Binary;
                                streams = init_streams(
                                    viewport.0.saturating_sub(2).max(1),
                                    viewport.1,
                                    anim.mode,
                                );
                            }
                        }
                        KeyCode::Char(' ') => anim.paused = !anim.paused,
                        KeyCode::Up | KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('w')
                        | KeyCode::Char('W') => {
                            anim.speed = (anim.speed + 0.25).min(3.0);
                        }
                        KeyCode::Down | KeyCode::Char('-') | KeyCode::Char('s')
                        | KeyCode::Char('S') => {
                            anim.speed = (anim.speed - 0.25).max(0.5);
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

fn init_streams(cols: usize, rows: usize, mode: Mode) -> Vec<Stream> {
    let content_rows = rows.max(MIN_ROWS).saturating_sub(6).max(1);
    (0..cols.max(1))
        .map(|col| {
            let mut s = Stream::new(col, content_rows, mode == Mode::Code);
            s.running = match mode {
                Mode::Code => {
                    hash01((col as u32).wrapping_mul(2246822519).wrapping_add(13)) < 0.82
                }
                Mode::Binary => {
                    hash01((col as u32).wrapping_mul(2246822519).wrapping_add(13)) < 0.68
                }
            };
            s
        })
        .collect()
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    anim: &Anim,
    streams: &[Stream],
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
    let title = " PHOSPHOR // 代码瀑布 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    // 信息行
    let left_info = format!(
        "◈ {} · 速度 {:.2}x · 工作台模式 {}",
        match anim.mode {
            Mode::Code => "CODE WATERFALL",
            Mode::Binary => "BINARY STREAM",
        },
        anim.speed,
        if anim.mode == Mode::Code { "1/2" } else { "2/2" }
    );
    put_at(
        &mut buf,
        2,
        1,
        &format!("{}{}", fg(WHITE), truncate_width(&left_info, inner_w.saturating_sub(18))),
    );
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

    // ===== 内容：代码瀑布 / 二进制流 =====
    let tick = (anim.clock * 8.0) as u64;
    let scan_row = if anim.mode == Mode::Code {
        let t = (anim.clock * 0.22).rem_euclid(1.0);
        Some((t * content_rows as f32) as usize)
    } else {
        None
    };
    for r in 0..content_rows {
        let on_scan = scan_row == Some(r);
        let mut line = String::with_capacity(inner_w * 8);
        let mut cur_fg: Option<Rgb> = None;
        for x in 0..inner_w {
            let (ch, col, alpha) = match streams.get(x) {
                Some(stream) if stream.running => {
                    let d = stream.head - r as f32;
                    if d >= -0.5 && d <= stream.len {
                        let d = d.max(0.0);
                        let tail_t = (1.0 - d / stream.len.max(1.0)).clamp(0.0, 1.0);
                        let ch = if d < 1.2 {
                            glyph_at(stream, r, anim.mode, tick + 2)
                        } else {
                            glyph_at(stream, r, anim.mode, tick + (r as u64 / 2))
                        };
                        let hue = stream.hue + r as f32 * 0.01 + anim.clock * 0.03;
                        let base = color::gradient_cycle(palette.stops, hue);
                        let col = if d < 1.2 {
                            WHITE
                        } else {
                            Rgb::mix(WHITE, base, (d / 4.5).min(0.75))
                        };
                        // 代码模式：标点/数字做高亮分类色
                        let col = if anim.mode == Mode::Code && d >= 1.2 {
                            if ch.is_ascii_digit() {
                                Rgb::mix(col, accent, 0.55)
                            } else if !ch.is_ascii_alphanumeric() {
                                Rgb::mix(col, WHITE, 0.35)
                            } else {
                                col
                            }
                        } else {
                            col
                        };
                        let bright = if d < 1.2 {
                            1.0
                        } else {
                            (0.13 + tail_t.powf(1.5) * 0.87).clamp(0.0, 1.0)
                        };
                        (ch, col, bright)
                    } else {
                        (' ', BG, 0.0)
                    }
                }
                Some(_) => (' ', BG, 0.0),
                None => (' ', BG, 0.0),
            };
            let col = if on_scan && ch != ' ' {
                // 扫描线让当前行整体泛白提亮
                Rgb::mix(scale(col, alpha), WHITE, 0.42)
            } else if ch != ' ' {
                scale(col, alpha)
            } else {
                col
            };
            if ch != ' ' && cur_fg != Some(col) {
                line.push_str(&fg(col));
                cur_fg = Some(col);
            }
            line.push(ch);
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // ===== 伪终端提示行：黑客工作台氛围 =====
    let prompt = if anim.mode == Mode::Code {
        format!("root@phosphor:~/workspace$ cargo watch -x run {}", if (anim.clock * 2.0) as u32 % 2 == 0 { "█" } else { " " })
    } else {
        let addr = (anim.clock * 16.0) as u32 & 0xffff;
        format!("root@phosphor:~/bin$ xxd --stream | head -n 0x{addr:04X} {}", if (anim.clock * 2.0) as u32 % 2 == 0 { "█" } else { " " })
    };
    let prompt_shown = truncate_width(&prompt, inner_w.saturating_sub(2));
    put_at(&mut buf, 2, meter_row, &format!("{}{}", fg(accent), prompt_shown));

    let hint = format!(
        " Q / Esc 返回菜单    Tab 切换：{}    1 代码瀑布  2 二进制流    空格 {}    ↑↓ 速度",
        anim.mode.label(),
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
    fn streams_tick_in_both_modes() {
        for mode in [Mode::Code, Mode::Binary] {
            let mut streams = init_streams(50, 24, mode);
            for _ in 0..300 {
                for (col, s) in streams.iter_mut().enumerate() {
                    s.tick(col, 0.033, 1.0, 18, mode);
                }
            }
            assert!(streams.iter().any(|s| s.running && s.head >= 0.0));
            let gl = glyph_at(&streams[0], 3, mode, 9);
            if mode == Mode::Binary {
                assert!(gl == '0' || gl == '1');
            }
        }
    }

    #[test]
    fn draw_frame_renders_both_modes_and_respects_min_size() {
        let mut out = Vec::new();
        let anim = Anim {
            mode: Mode::Code,
            clock: 2.0,
            paused: false,
            speed: 1.0,
        };
        let streams = init_streams(78, 24, Mode::Code);
        draw_frame(&mut out, &color::PALETTES[0], &anim, &streams, 80, 24, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("代码瀑布"));
        assert!(text.contains("CODE WATERFALL"));

        let bin_anim = Anim {
            mode: Mode::Binary,
            ..anim
        };
        let streams = init_streams(78, 24, Mode::Binary);
        let mut out_bin = Vec::new();
        draw_frame(&mut out_bin, &color::PALETTES[0], &bin_anim, &streams, 80, 24, true).unwrap();
        let text_bin = String::from_utf8_lossy(&out_bin);
        assert!(text_bin.contains("BINARY STREAM"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, &color::PALETTES[0], &anim, &streams, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}