//! Lenia 连续生命 / 粒子星云：两种模式共用一套全屏 Braille 画布，支持鼠标互动。
//!
//! - Lenia：连续元胞自动机，左键涂抹生命、右键擦除、按 Tab 切换模式
//! - 粒子星云：带流向场的粒子拖尾，按住左键吸引 / 右键推开

use std::f32::consts::PI;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::cursor::Show;
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, gradient_cycle, Palette, Rgb};
use crate::ui::{
    draw_too_small, display_width, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::{braille_colored_lines, Canvas, BG};

const MIN_COLS: usize = 44;
const MIN_ROWS: usize = 16;
const GW: usize = 72;
const GH: usize = 36;
const KERNEL_R: i32 = 4;
const WHITE: Rgb = Rgb::new(240, 248, 255);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Lenia,
    Nebula,
}

struct Lenia {
    state: Vec<f32>,
    next: Vec<f32>,
    kernel: Vec<(i32, i32, f32)>,
    generation: u64,
    seed: u32,
    alive: f32,
}

impl Lenia {
    fn new() -> Self {
        let mut kernel = Vec::new();
        let mut sum = 0.0;
        for dy in -KERNEL_R..=KERNEL_R {
            for dx in -KERNEL_R..=KERNEL_R {
                let d = ((dx * dx + dy * dy) as f32).sqrt() / KERNEL_R as f32;
                if d > 1.0 {
                    continue;
                }
                let w = (-((d - 0.5) / 0.16).powi(2) / 2.0).exp();
                if w > 0.0001 {
                    kernel.push((dx, dy, w));
                    sum += w;
                }
            }
        }
        for k in &mut kernel {
            k.2 /= sum;
        }
        let mut l = Self {
            state: vec![0.0; GW * GH],
            next: vec![0.0; GW * GH],
            kernel,
            generation: 0,
            seed: 1,
            alive: 0.0,
        };
        l.seed_pattern(0x1E11_A001);
        l
    }

    fn idx(x: usize, y: usize) -> usize {
        ((y % GH) * GW + (x % GW)) as usize
    }

    fn hash_u32(mut x: u32) -> u32 {
        x ^= x >> 16;
        x = x.wrapping_mul(0x7FEB_352D);
        x ^= x >> 15;
        x = x.wrapping_mul(0x846C_A68B);
        x ^= x >> 16;
        x
    }

    fn seed_pattern(&mut self, seed: u32) {
        self.seed = seed;
        self.generation = 0;
        let mut rng = seed.max(1);
        let mut next_rand = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };
        // 多个柔和的生命团 + 少量噪点，Lenia 会自己长成流动的发光生物
        for v in &mut self.state {
            *v = 0.0;
        }
        for _ in 0..6 {
            let cx = (next_rand() % GW as u32) as f32;
            let cy = (next_rand() % GH as u32) as f32;
            let r = 3.5 + (next_rand() % 100) as f32 / 100.0 * 4.0;
            let mut gx = 0i32;
            while gx < GW as i32 {
                for gy in 0..GH as i32 {
                    let mut ddx = (gx as f32 - cx).abs();
                    ddx = ddx.min(GW as f32 - ddx);
                    let mut ddy = (gy as f32 - cy).abs();
                    ddy = ddy.min(GH as f32 - ddy);
                    let d = (ddx * ddx + ddy * ddy).sqrt();
                    if d <= r {
                        let i = Self::idx(gx as usize, gy as usize);
                        let edge = (1.0 - d / r).clamp(0.0, 1.0);
                        self.state[i] = (self.state[i] + 0.35 + 0.4 * edge).min(1.0);
                    }
                }
                gx += 1;
            }
        }
        // 给一点不对称扰动，避免完全对称的死板圆斑
        for i in 0..self.state.len() {
            let n = (Self::hash_u32(i as u32 ^ seed) & 0xFFFF) as f32 / 65535.0;
            if n > 0.94 {
                self.state[i] = (self.state[i] + 0.15).min(1.0);
            }
        }
        self.alive = self.alive_ratio();
    }

    fn alive_ratio(&self) -> f32 {
        let alive = self.state.iter().filter(|&&v| v > 0.08).count();
        alive as f32 / self.state.len() as f32
    }

    fn reseed_random(&mut self) {
        let s = Self::hash_u32(self.seed.wrapping_add(0x9E37_79B9));
        self.seed_pattern(s | 1);
    }

    fn step(&mut self) {
        const DT: f32 = 0.12;
        const MU: f32 = 0.32;
        const SIGMA: f32 = 0.14;
        let mut total_alive = 0usize;
        for gy in 0..GH {
            for gx in 0..GW {
                let mut sum = 0.0f32;
                for &(dx, dy, w) in &self.kernel {
                    let nx = (gx as i32 + dx).rem_euclid(GW as i32) as usize;
                    let ny = (gy as i32 + dy).rem_euclid(GH as i32) as usize;
                    sum += self.state[ny * GW + nx] * w;
                }
                let d = (sum - MU) / SIGMA;
                let growth = 2.0 * (-d * d).exp() - 1.0;
                let v = (self.state[gy * GW + gx] + DT * growth).clamp(0.0, 1.0);
                self.next[gy * GW + gx] = v;
                if v > 0.08 {
                    total_alive += 1;
                }
            }
        }
        std::mem::swap(&mut self.state, &mut self.next);
        self.generation = self.generation.wrapping_add(1);
        self.alive = total_alive as f32 / (GW * GH) as f32;
        // 如果模拟意外灭绝，自动换一颗种子，画面不会空着
        if self.alive < 0.004 && self.generation > 12 {
            self.reseed_random();
        }
    }

    fn paint(&mut self, gx: usize, gy: usize, radius: usize, value: f32) {
        if gx >= GW || gy >= GH {
            return;
        }
        for dy in -(radius as i32)..=radius as i32 {
            for dx in -(radius as i32)..=radius as i32 {
                if dx * dx + dy * dy > (radius * radius) as i32 {
                    continue;
                }
                let nx = (gx as i32 + dx).rem_euclid(GW as i32) as usize;
                let ny = (gy as i32 + dy).rem_euclid(GH as i32) as usize;
                let v = &mut self.state[ny * GW + nx];
                if value > 0.5 {
                    *v = (*v + 0.6).min(1.0);
                } else {
                    *v = 0.0;
                }
            }
        }
        self.alive = self.alive_ratio();
    }

    fn render(&self, canvas: &mut Canvas, palette: &Palette, time: f32) {
        let pw = canvas.w;
        let ph = canvas.h;
        if pw == 0 || ph == 0 {
            return;
        }
        for py in 0..ph {
            let gy = (py * GH / ph).min(GH - 1);
            for px in 0..pw {
                let gx = (px * GW / pw).min(GW - 1);
                let v = self.state[gy * GW + gx];
                if v <= 0.035 {
                    continue;
                }
                let t = ((v - 0.05) / 0.95).clamp(0.0, 1.0);
                let col = gradient_cycle(palette.stops, 0.12 + t * 0.95 + time * 0.018);
                let bright = (0.18 + t * 0.95).clamp(0.0, 1.0);
                canvas.add_px(px as i32, py as i32, col, bright);
            }
        }
    }
}

struct Particle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    hue: f32,
}

struct Nebula {
    particles: Vec<Particle>,
    seed: u32,
    time: f32,
}

impl Nebula {
    fn new() -> Self {
        let mut n = Self {
            particles: Vec::new(),
            seed: 0xA5A5_1234,
            time: 0.0,
        };
        n.reset();
        n
    }

    fn reset(&mut self) {
        let mut rng = self.seed.max(1);
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };
        self.particles.clear();
        for i in 0..540 {
            let x = (next() % 10000) as f32 / 10000.0;
            let y = (next() % 10000) as f32 / 10000.0;
            let a = (next() % 10000) as f32 / 10000.0 * PI * 2.0;
            let s = 0.03 + (next() % 1000) as f32 / 1000.0 * 0.06;
            self.particles.push(Particle {
                x,
                y,
                vx: a.cos() * s,
                vy: a.sin() * s,
                hue: i as f32 / 540.0,
            });
        }
    }

    fn flow_at(t: f32, x: f32, y: f32) -> (f32, f32) {
        let a = (x * 9.0 + t * 0.35).sin() * 1.7
            + (y * 11.0 - t * 0.27).cos() * 1.3
            + ((x + y) * 17.0 + t * 0.12).sin() * 0.7
            + PI * 0.5;
        (a.cos(), a.sin())
    }

    fn tick(&mut self, dt: f32, mouse: Option<(f32, f32, f32)>) {
        self.time += dt;
        let dt = dt.clamp(0.0, 0.05);
        let t = self.time;
        for p in &mut self.particles {
            let (fx, fy) = Self::flow_at(t, p.x, p.y);
            let mut ax = fx * 0.55;
            let mut ay = fy * 0.55;
            if let Some((mx, my, strength)) = mouse {
                let dx = mx - p.x;
                let dy = my - p.y;
                let d2 = dx * dx + dy * dy + 0.002;
                if d2 < 0.09 {
                    let f = strength * 0.9 / d2.sqrt();
                    ax += dx / d2.sqrt() * f;
                    ay += dy / d2.sqrt() * f;
                }
            }
            p.vx += (ax - p.vx * 0.6) * dt * 2.4;
            p.vy += (ay - p.vy * 0.6) * dt * 2.4;
            let sp = (p.vx * p.vx + p.vy * p.vy).sqrt();
            if sp > 0.35 {
                p.vx *= 0.35 / sp;
                p.vy *= 0.35 / sp;
            }
            p.x += p.vx * dt;
            p.y += p.vy * dt;
            if p.x < 0.0 {
                p.x += 1.0;
            } else if p.x >= 1.0 {
                p.x -= 1.0;
            }
            if p.y < 0.0 {
                p.y += 1.0;
            } else if p.y >= 1.0 {
                p.y -= 1.0;
            }
        }
    }

    fn render(&self, canvas: &mut Canvas, palette: &Palette) {
        let pw = canvas.w as f32;
        let ph = canvas.h as f32;
        for p in &self.particles {
            let col = gradient_cycle(palette.stops, p.hue * 0.9 + self.time * 0.025);
            let head = Rgb::mix(col, WHITE, 0.35);
            let x = p.x * pw;
            let y = p.y * ph;
            let tail_len = 9.0 + (p.hue * 9.0).sin().abs() * 8.0;
            let vx = p.vx * pw * tail_len;
            let vy = p.vy * ph * tail_len;
            for s in 0..3 {
                let t0 = s as f32 / 3.0;
                let t1 = (s + 1) as f32 / 3.0;
                canvas.line(
                    x - vx * (1.0 - t0),
                    y - vy * (1.0 - t0),
                    x - vx * (1.0 - t1),
                    y - vy * (1.0 - t1),
                    col,
                    0.12 + s as f32 * 0.16,
                );
            }
            canvas.glow(x, y, head, 0.62);
        }
    }
}

struct Ui {
    mode: Mode,
    lenia: Lenia,
    nebula: Nebula,
    time: f32,
    paused: bool,
    mouse: Option<(f32, f32, f32)>,
    paint_down: Option<MouseButton>,
}

impl Ui {
    fn new() -> Self {
        Self {
            mode: Mode::Lenia,
            lenia: Lenia::new(),
            nebula: Nebula::new(),
            time: 0.0,
            paused: false,
            mouse: None,
            paint_down: None,
        }
    }

    fn toggle_mode(&mut self) {
        self.mode = match self.mode {
            Mode::Lenia => Mode::Nebula,
            Mode::Nebula => Mode::Lenia,
        };
    }

    fn reseed(&mut self) {
        match self.mode {
            Mode::Lenia => {
                let s = self.lenia.seed.wrapping_add(0x9E37_79B9);
                self.lenia.seed_pattern(s | 1);
            }
            Mode::Nebula => {
                self.nebula.seed = self.nebula.seed.wrapping_add(0x45D9_F3B);
                self.nebula.reset();
            }
        }
    }
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    ui: &Ui,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(MIN_COLS);
    let rows = tty_rows.max(MIN_ROWS);
    let inner_w = cols - 2;
    let content_top = 3usize;
    let content_rows = rows - 6;
    let accent = palette.stops[palette.stops.len() / 2];
    let mid = palette.stops[palette.stops.len() / 3];
    let dim = Rgb::mix(palette.stops[0], BG, 0.35);
    let phase = -ui.time * 0.05;
    let title = match ui.mode {
        Mode::Lenia => " PHOSPHOR // Lenia 连续生命 ",
        Mode::Nebula => " PHOSPHOR // 粒子星云 ",
    };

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

    let corner = color::gradient_cycle(palette.stops, phase);
    put_at(&mut buf, 0, 0, &format!("{}╔", fg(corner)));
    put_at(&mut buf, 1, 0, &gradient_rule_plain(cols - 2, '═', palette.stops, phase));
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));
    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(&mut buf, 1, rows - 1, &gradient_rule_plain(cols - 2, '═', palette.stops, phase));
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));
    for y in 1..rows - 1 {
        let col = gradient_cycle(palette.stops, y as f32 / rows as f32 + phase);
        put_at(&mut buf, 0, y, &format!("{}║", fg(col)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(col)));
    }

    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let info_left = match ui.mode {
        Mode::Lenia => format!(
            "LENIA · 第 {} 代 · 存活 {:.1}% · 左键涂抹 / 右键擦除",
            ui.lenia.generation,
            ui.lenia.alive * 100.0
        ),
        Mode::Nebula => format!(
            "NEBULA · {} 粒子 · 按住左键吸引 / 右键推开",
            ui.nebula.particles.len()
        ),
    };
    let right = if ui.paused {
        "‖ 已暂停".to_string()
    } else {
        "● 演化中".to_string()
    };
    let right_w = display_width(&right);
    let left_shown = truncate_width(&info_left, inner_w.saturating_sub(right_w + 4).max(1));
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), left_shown));
    if right_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - right_w,
            1,
            &format!("{}{}", fg(if ui.paused { dim } else { accent }), right),
        );
    }
    let sep_color = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), "─".repeat(inner_w)));

    let cw = inner_w;
    let ch = content_rows;
    let pw = cw * 2;
    let ph = ch * 4;
    let mut canvas = Canvas::new(pw, ph);
    match ui.mode {
        Mode::Lenia => ui.lenia.render(&mut canvas, palette, ui.time),
        Mode::Nebula => ui.nebula.render(&mut canvas, palette),
    }
    let lines = braille_colored_lines(&canvas.px, pw, ph);
    for (r, line) in lines.iter().enumerate() {
        put_at(&mut buf, 1, content_top + r, line);
    }

    let mode_hint = match ui.mode {
        Mode::Lenia => " Lenia 模式 ",
        Mode::Nebula => " 星云模式 ",
    };
    let controls = match ui.mode {
        Mode::Lenia => "Tab/M 切星云   空格 暂停   R 换种子   鼠标左键涂抹 / 右键擦除",
        Mode::Nebula => "Tab/M 切 Lenia   空格 暂停   R 重置粒子   鼠标左键吸引 / 右键推开",
    };
    let controls_shown = truncate_width(controls, inner_w.saturating_sub(display_width(mode_hint) + 3));
    put_at(
        &mut buf,
        2,
        rows - 3,
        &format!("{}{}{}{}", fg(accent), mode_hint, fg(dim), controls_shown),
    );
    let bottom = truncate_width(
        " 连续元胞自动机 / 流向场粒子 · PROBABLY ALIVE",
        inner_w.saturating_sub(2),
    );
    put_at(&mut buf, 2, rows - 2, &format!("{}{}", fg(dim), bottom));

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

fn screen_to_grid(col: u16, row: u16, cols: usize, rows: usize) -> Option<(usize, usize)> {
    let x = col as usize;
    let y = row as usize;
    if x < 1 || y < 3 || x >= cols.saturating_sub(1) {
        return None;
    }
    let inner_w = cols.saturating_sub(2).max(1);
    let content_rows = rows.saturating_sub(6).max(1);
    let yy = y - 3;
    if yy >= content_rows {
        return None;
    }
    let gx = ((x - 1) * GW / inner_w).min(GW - 1);
    let gy = (yy * GH / content_rows).min(GH - 1);
    Some((gx, gy))
}

fn screen_to_canvas(col: u16, row: u16, cols: usize, rows: usize) -> Option<(f32, f32)> {
    let x = col as usize;
    let y = row as usize;
    if x < 1 || y < 3 || x >= cols.saturating_sub(1) {
        return None;
    }
    let inner_w = cols.saturating_sub(2).max(1);
    let content_rows = rows.saturating_sub(6).max(1);
    let yy = y - 3;
    if yy >= content_rows {
        return None;
    }
    Some(((x - 1) as f32 / inner_w as f32, yy as f32 / content_rows as f32))
}

/// 运行 Lenia / 粒子星云模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let _ = execute!(out, EnableMouseCapture);
    let result = run_inner(out, palette);
    let _ = execute!(out, DisableMouseCapture);
    let _ = queue!(out, Show);
    result
}

fn run_inner(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut ui = Ui::new();
    let mut last = Instant::now();
    let mut acc = 0.0f32;
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.08);
        last = Instant::now();
        ui.time += dt;
        if !ui.paused {
            match ui.mode {
                Mode::Lenia => {
                    acc += dt;
                    while acc >= 0.075 {
                        ui.lenia.step();
                        acc -= 0.075;
                    }
                }
                Mode::Nebula => {
                    let m = ui.mouse.map(|(x, y, s)| (x, y, s));
                    ui.nebula.tick(dt, m);
                }
            }
        }
        draw_frame(out, palette, &ui, viewport.0, viewport.1, force_clear)?;
        force_clear = false;

        if event::poll(Duration::from_millis(28))? {
            loop {
                match event::read()? {
                    Event::Resize(c, r) => {
                        let next = ((c as usize).max(1), (r as usize).max(1));
                        if next != viewport {
                            viewport = next;
                            force_clear = true;
                        }
                    }
                    Event::Mouse(m) => match m.kind {
                        MouseEventKind::Down(btn) => {
                            ui.paint_down = Some(btn);
                            let (c, r) = (m.column, m.row);
                            match ui.mode {
                                Mode::Lenia => {
                                    if let Some((gx, gy)) = screen_to_grid(c, r, viewport.0, viewport.1) {
                                        ui.lenia.paint(gx, gy, 2, if btn == MouseButton::Left { 1.0 } else { 0.0 });
                                    }
                                }
                                Mode::Nebula => {
                                    if let Some((x, y)) = screen_to_canvas(c, r, viewport.0, viewport.1) {
                                        let s = if btn == MouseButton::Left { 1.0 } else { -1.0 };
                                        ui.mouse = Some((x, y, s));
                                    }
                                }
                            }
                        }
                        MouseEventKind::Drag(btn) => {
                            let (c, r) = (m.column, m.row);
                            match ui.mode {
                                Mode::Lenia => {
                                    if let Some((gx, gy)) = screen_to_grid(c, r, viewport.0, viewport.1) {
                                        ui.lenia.paint(gx, gy, 2, if btn == MouseButton::Left { 1.0 } else { 0.0 });
                                    }
                                }
                                Mode::Nebula => {
                                    if let Some((x, y)) = screen_to_canvas(c, r, viewport.0, viewport.1) {
                                        let s = if btn == MouseButton::Left { 1.0 } else { -1.0 };
                                        ui.mouse = Some((x, y, s));
                                    }
                                }
                            }
                        }
                        MouseEventKind::Up(_) => {
                            ui.paint_down = None;
                            if ui.mode == Mode::Nebula {
                                ui.mouse = None;
                            }
                        }
                        MouseEventKind::Moved => {
                            if ui.mode == Mode::Nebula {
                                if let Some((x, y)) = screen_to_canvas(m.column, m.row, viewport.0, viewport.1) {
                                    if let Some((_, _, s)) = ui.mouse {
                                        ui.mouse = Some((x, y, s));
                                    }
                                }
                            }
                        }
                        _ => {}
                    },
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
                        KeyCode::Tab | KeyCode::Char('m') | KeyCode::Char('M') => {
                            ui.toggle_mode();
                            acc = 0.0;
                        }
                        KeyCode::Char(' ') => ui.paused = !ui.paused,
                        KeyCode::Char('r') | KeyCode::Char('R') => ui.reseed(),
                        _ => {}
                    },
                    _ => {}
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
        let _ = ui.paint_down;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::PALETTES;

    #[test]
    fn lenia_seeded_state_is_alive_and_bounded() {
        let mut l = Lenia::new();
        assert!(l.alive > 0.01, "alive={}", l.alive);
        for _ in 0..8 {
            l.step();
        }
        assert!(l.state.iter().all(|&v| (0.0..=1.0).contains(&v)));
        assert!(l.alive > 0.001, "8 步后不应灭绝");
        assert_eq!(l.generation, 8);
    }

    #[test]
    fn lenia_paint_adds_and_erases_cells() {
        let mut l = Lenia::new();
        l.state.iter_mut().for_each(|v| *v = 0.0);
        l.alive = 0.0;
        l.paint(10, 10, 2, 1.0);
        assert!(l.state[Lenia::idx(10, 10)] > 0.5);
        assert!(l.alive > 0.0);
        l.paint(10, 10, 2, 0.0);
        assert_eq!(l.state[Lenia::idx(10, 10)], 0.0);
    }

    #[test]
    fn nebula_particles_stay_in_unit_bounds_and_move() {
        let mut n = Nebula::new();
        assert!(n.particles.len() > 300);
        let (x0, y0) = (n.particles[0].x, n.particles[0].y);
        for _ in 0..30 {
            n.tick(0.033, None);
        }
        for p in &n.particles {
            assert!((0.0..1.0).contains(&p.x), "x={}", p.x);
            assert!((0.0..1.0).contains(&p.y), "y={}", p.y);
        }
        let moved = (n.particles[0].x - x0).abs() + (n.particles[0].y - y0).abs() > 1e-4;
        assert!(moved);
    }

    #[test]
    fn nebula_accepts_mouse_force_without_breaking() {
        let mut n = Nebula::new();
        for _ in 0..20 {
            n.tick(0.033, Some((0.5, 0.5, 1.0)));
            n.tick(0.033, Some((0.5, 0.5, -1.0)));
        }
        assert!(n.particles.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
    }

    #[test]
    fn draw_frame_renders_both_modes_and_handles_tiny() {
        let pal = &PALETTES[2];
        let mut ui = Ui::new();
        let mut out = Vec::new();
        draw_frame(&mut out, pal, &ui, 100, 30, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("Lenia 连续生命"));
        assert!(text.contains("LENIA"));
        assert!(text.contains("左键涂抹"));

        ui.toggle_mode();
        let mut out2 = Vec::new();
        draw_frame(&mut out2, pal, &ui, 100, 30, true).unwrap();
        let text2 = String::from_utf8_lossy(&out2);
        assert!(text2.contains("粒子星云"));
        assert!(text2.contains("NEBULA"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, pal, &ui, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }

    #[test]
    fn renders_lit_braille_pixels_in_both_modes() {
        let pal = &PALETTES[3];
        let ui = Ui::new();
        let mut c = Canvas::new(160, 80);
        ui.lenia.render(&mut c, pal, 0.0);
        let lit = c.px.iter().filter(|p| p.r as u32 + p.g as u32 + p.b as u32 >= 30).count();
        assert!(lit > 40, "lenia lit={lit}");
        let mut c2 = Canvas::new(160, 80);
        ui.nebula.render(&mut c2, pal);
        let lit2 = c2.px.iter().filter(|p| p.r as u32 + p.g as u32 + p.b as u32 >= 30).count();
        assert!(lit2 > 80, "nebula lit={lit2}");
    }
}