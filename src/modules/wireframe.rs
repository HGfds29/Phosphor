//! 3D 线框展台：旋转的多面体 / 超立方体 / 龙形线框，纯 3D 投影驱动，不需要音频。
//!
//! 所有模型都在 Braille 点阵上绘制：近亮远暗的霓虹边线、发光节点、展台底座刻度环。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, Palette, Rgb};
use crate::ui::{
    display_width, draw_too_small, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::{render_braille, Canvas, BG};

const WHITE: Rgb = Rgb::new(244, 248, 255);
const MIN_COLS: usize = 44;
const MIN_ROWS: usize = 16;
const CAMERA: f32 = 4.2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Icosahedron,
    Dodecahedron,
    Tesseract,
    Dragon,
}

impl Shape {
    fn label(self) -> &'static str {
        match self {
            Shape::Icosahedron => "正二十面体 Icosahedron",
            Shape::Dodecahedron => "正十二面体 Dodecahedron",
            Shape::Tesseract => "超立方体 Tesseract",
            Shape::Dragon => "龙形线框 Dragon",
        }
    }

    fn desc(self) -> &'static str {
        match self {
            Shape::Icosahedron => "12 顶点 · 30 边 · 柏拉图立体",
            Shape::Dodecahedron => "20 顶点 · 30 边 · 五边形面心",
            Shape::Tesseract => "16 顶点 · 32 边 · 四维超立方体投影",
            Shape::Dragon => "展开双翼的折线龙 · 低多边形线框",
        }
    }

    fn next(self) -> Self {
        match self {
            Shape::Icosahedron => Shape::Dodecahedron,
            Shape::Dodecahedron => Shape::Tesseract,
            Shape::Tesseract => Shape::Dragon,
            Shape::Dragon => Shape::Icosahedron,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}

impl V3 {
    fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    fn rotate_y(self, a: f32) -> V3 {
        let (s, c) = a.sin_cos();
        V3::new(self.x * c + self.z * s, self.y, -self.x * s + self.z * c)
    }

    fn rotate_x(self, a: f32) -> V3 {
        let (s, c) = a.sin_cos();
        V3::new(self.x, self.y * c - self.z * s, self.y * s + self.z * c)
    }
}

struct Mesh {
    verts: Vec<V3>,
    edges: Vec<(usize, usize)>,
}

impl Mesh {
    fn normalize(mut self, target: f32) -> Self {
        let max_r = self
            .verts
            .iter()
            .map(|v| (v.x * v.x + v.y * v.y + v.z * v.z).sqrt())
            .fold(0.0f32, f32::max);
        if max_r > 1e-5 {
            let k = target / max_r;
            for v in &mut self.verts {
                v.x *= k;
                v.y *= k;
                v.z *= k;
            }
        }
        self
    }
}

/// 对一组顶点按最小点距自动连边（正多面体所有棱等长）
fn auto_edges(verts: Vec<V3>) -> Mesh {
    let n = verts.len();
    let mut min_d = f32::MAX;
    for i in 0..n {
        for j in (i + 1)..n {
            let a = verts[i];
            let b = verts[j];
            let d = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt();
            if d > 1e-4 {
                min_d = min_d.min(d);
            }
        }
    }
    let mut edges = Vec::new();
    for i in 0..n {
        for j in (i + 1)..n {
            let a = verts[i];
            let b = verts[j];
            let d = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt();
            if (d - min_d).abs() <= min_d * 0.12 + 1e-3 {
                edges.push((i, j));
            }
        }
    }
    Mesh { verts, edges }
}

fn build_icosahedron() -> Mesh {
    let t = (1.0 + 5.0f32.sqrt()) / 2.0;
    let mut verts = Vec::with_capacity(12);
    for &s1 in &[-1.0f32, 1.0] {
        for &s2 in &[-1.0f32, 1.0] {
            verts.push(V3::new(0.0, s1, s2 * t));
            verts.push(V3::new(s1, s2 * t, 0.0));
            verts.push(V3::new(s2 * t, 0.0, s1));
        }
    }
    auto_edges(verts).normalize(1.15)
}

fn build_dodecahedron() -> Mesh {
    let t = (1.0 + 5.0f32.sqrt()) / 2.0;
    let inv = 1.0 / t;
    let mut verts = Vec::with_capacity(20);
    for &x in &[-1.0f32, 1.0] {
        for &y in &[-1.0f32, 1.0] {
            for &z in &[-1.0f32, 1.0] {
                verts.push(V3::new(x, y, z));
            }
        }
    }
    for &a in &[-inv, inv] {
        for &b in &[-1.0f32, 1.0] {
            verts.push(V3::new(0.0, a, b * t));
            verts.push(V3::new(a, b * t, 0.0));
            verts.push(V3::new(b * t, 0.0, a));
        }
    }
    auto_edges(verts).normalize(1.15)
}

fn build_tesseract(clock: f32) -> Mesh {
    // 16 个 4D 顶点，旋转 xw / yz 两个平面后做 4D→3D 透视投影
    let mut verts = Vec::with_capacity(16);
    let (s1, c1) = (clock * 0.55).sin_cos();
    let (s2, c2) = (clock * 0.37).sin_cos();
    for bits in 0..16u32 {
        let x = if bits & 1 != 0 { 1.0f32 } else { -1.0 };
        let y = if bits & 2 != 0 { 1.0f32 } else { -1.0 };
        let z = if bits & 4 != 0 { 1.0f32 } else { -1.0 };
        let w = if bits & 8 != 0 { 1.0f32 } else { -1.0 };
        // xw 平面旋转
        let x1 = x * c1 - w * s1;
        let w1 = x * s1 + w * c1;
        // yz 平面旋转
        let y1 = y * c2 - z * s2;
        let z1 = y * s2 + z * c2;
        let k = 3.2 / (3.2 - w1);
        verts.push(V3::new(x1 * k, y1 * k, z1 * k));
    }
    let mut edges = Vec::new();
    for i in 0..16usize {
        for bit in [1usize, 2, 4, 8] {
            let j = i ^ bit;
            if i < j {
                edges.push((i, j));
            }
        }
    }
    Mesh { verts, edges }.normalize(1.15)
}

fn add_chain(verts: &mut Vec<V3>, edges: &mut Vec<(usize, usize)>, pts: &[(f32, f32, f32)]) {
    let start = verts.len();
    for &(x, y, z) in pts {
        verts.push(V3::new(x, y, z));
    }
    for i in start..verts.len().saturating_sub(1) {
        edges.push((i, i + 1));
    }
}

fn build_dragon() -> Mesh {
    let mut verts = Vec::new();
    let mut edges = Vec::new();

    // 头 → 颈 → 躯干 → 卷尾
    add_chain(
        &mut verts,
        &mut edges,
        &[
            (1.62, 0.16, 0.0),
            (1.35, 0.34, 0.0),
            (1.05, 0.22, 0.0),
            (0.72, 0.16, 0.0),
            (0.28, 0.18, 0.0),
            (-0.25, 0.16, 0.0),
            (-0.78, 0.10, 0.0),
            (-1.25, 0.0, 0.0),
            (-1.66, 0.10, 0.08),
            (-1.98, 0.30, 0.18),
            (-2.06, 0.56, 0.12),
        ],
    );
    // 上下颌
    add_chain(
        &mut verts,
        &mut edges,
        &[(1.62, 0.16, 0.0), (1.48, -0.04, 0.0), (1.14, 0.02, 0.0)],
    );
    // 双角与双眼
    for sign in [-1.0f32, 1.0] {
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (1.22, 0.34, 0.10 * sign),
                (1.10, 0.68, 0.22 * sign),
                (0.86, 0.90, 0.30 * sign),
            ],
        );
        // 眼睛短线
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (1.36, 0.34, 0.07 * sign),
                (1.27, 0.36, 0.11 * sign),
            ],
        );
        // 前腿
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (0.46, 0.12, 0.14 * sign),
                (0.40, -0.24, 0.24 * sign),
                (0.54, -0.50, 0.30 * sign),
                (0.72, -0.58, 0.33 * sign),
            ],
        );
        // 后腿
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (-0.55, 0.06, 0.16 * sign),
                (-0.62, -0.28, 0.26 * sign),
                (-0.48, -0.52, 0.32 * sign),
                (-0.30, -0.60, 0.35 * sign),
            ],
        );
        // 翼骨
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (0.04, 0.16, 0.10 * sign),
                (0.16, 0.56, 0.40 * sign),
                (-0.16, 0.92, 0.92 * sign),
                (-0.24, 0.88, 1.34 * sign),
            ],
        );
        // 翼膜骨架
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (-0.16, 0.92, 0.92 * sign),
                (-0.56, 0.46, 1.54 * sign),
                (-0.96, 0.16, 1.44 * sign),
            ],
        );
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (-0.16, 0.92, 0.92 * sign),
                (-0.78, 0.30, 1.00 * sign),
                (-1.06, 0.06, 0.74 * sign),
            ],
        );
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (-0.24, 0.88, 1.34 * sign),
                (-0.56, 0.46, 1.54 * sign),
                (-0.96, 0.16, 1.44 * sign),
                (-0.16, 0.92, 0.92 * sign),
            ],
        );
        add_chain(
            &mut verts,
            &mut edges,
            &[
                (-0.24, 0.88, 1.34 * sign),
                (-0.56, 0.46, 1.54 * sign),
            ],
        );
    }
    // 尾鳍
    add_chain(
        &mut verts,
        &mut edges,
        &[
            (-1.98, 0.30, 0.18),
            (-2.10, 0.42, -0.10),
            (-1.72, 0.18, -0.08),
        ],
    );
    Mesh { verts, edges }.normalize(1.15)
}

fn build_mesh(shape: Shape, clock: f32) -> Mesh {
    match shape {
        Shape::Icosahedron => build_icosahedron(),
        Shape::Dodecahedron => build_dodecahedron(),
        Shape::Tesseract => build_tesseract(clock),
        Shape::Dragon => build_dragon(),
    }
}

struct Anim {
    shape: Shape,
    clock: f32,
    angle_y: f32,
    angle_x: f32,
    /// 旋转速度倍率
    spin: f32,
    paused: bool,
}

impl Anim {
    fn new() -> Self {
        Self {
            shape: Shape::Dragon,
            clock: 0.0,
            angle_y: 0.6,
            angle_x: 0.25,
            spin: 1.0,
            paused: false,
        }
    }

    fn tick(&mut self, dt: f32) {
        if self.paused {
            return;
        }
        self.clock += dt;
        self.angle_y += dt * self.spin * 0.62;
        self.angle_x += dt * self.spin * 0.21;
    }
}

/// 运行 3D 线框展台模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut anim = Anim::new();
    let mut last = Instant::now();
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        anim.tick(dt);
        draw_frame(
            out,
            palette,
            &anim,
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
                        }
                    }
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
                        KeyCode::Tab | KeyCode::Right | KeyCode::Char('m') | KeyCode::Char('M') => {
                            anim.shape = anim.shape.next();
                        }
                        KeyCode::Char('1') => anim.shape = Shape::Icosahedron,
                        KeyCode::Char('2') => anim.shape = Shape::Dodecahedron,
                        KeyCode::Char('3') => anim.shape = Shape::Tesseract,
                        KeyCode::Char('4') => anim.shape = Shape::Dragon,
                        KeyCode::Char(' ') => anim.paused = !anim.paused,
                        KeyCode::Up | KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('w')
                        | KeyCode::Char('W') => {
                            anim.spin = (anim.spin + 0.15).min(3.0);
                        }
                        KeyCode::Down | KeyCode::Char('-') | KeyCode::Char('s')
                        | KeyCode::Char('S') => {
                            anim.spin = (anim.spin - 0.15).max(0.2);
                        }
                        KeyCode::Char('r') | KeyCode::Char('R') => {
                            anim.angle_y = 0.6;
                            anim.angle_x = 0.25;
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

#[allow(clippy::too_many_arguments)]
fn draw_scene(
    canvas: &mut Canvas,
    palette: &Palette,
    shape: Shape,
    angle_y: f32,
    angle_x: f32,
    clock: f32,
) -> (usize, usize) {
    let pw = canvas.w as f32;
    let ph = canvas.h as f32;
    let cx = pw * 0.5;
    let cy = ph * 0.5 - ph * 0.03;
    let fit = (pw.min(ph) * 0.5 - 2.0).max(6.0);
    let proj_k = fit * 3.0;
    let accent = *palette.stops.last().unwrap_or(&WHITE);

    // ===== 展台底座：椭圆刻度环 =====
    let base_y = cy + fit * 0.86;
    let base_rx = fit * 0.58;
    let base_ry = fit * 0.15;
    let segs = 72usize;
    for i in 0..segs {
        if i % 6 == 5 {
            continue; // 虚线间隙
        }
        let a0 = i as f32 / segs as f32 * std::f32::consts::TAU + clock * 0.25;
        let a1 = (i + 1) as f32 / segs as f32 * std::f32::consts::TAU + clock * 0.25;
        let col = color::gradient_cycle(palette.stops, i as f32 / segs as f32 + clock * 0.04);
        canvas.line(
            cx + a0.cos() * base_rx,
            base_y + a0.sin() * base_ry,
            cx + a1.cos() * base_rx,
            base_y + a1.sin() * base_ry,
            col,
            0.42,
        );
    }
    let inner_segs = 36usize;
    for i in 0..inner_segs {
        let a = i as f32 / inner_segs as f32 * std::f32::consts::TAU - clock * 0.35;
        let col = color::gradient_cycle(palette.stops, i as f32 / inner_segs as f32 + 0.25);
        let (s, c) = a.sin_cos();
        canvas.line(
            cx + c * base_rx * 0.72,
            base_y + s * base_ry * 0.72,
            cx + c * base_rx * 0.82,
            base_y + s * base_ry * 0.82,
            col,
            0.30,
        );
    }

    // ===== 模型顶点旋转 + 透视投影 =====
    let mesh = build_mesh(shape, clock);
    let mut projected: Vec<(f32, f32, f32)> = Vec::with_capacity(mesh.verts.len());
    for v in &mesh.verts {
        let r = v.rotate_y(angle_y).rotate_x(angle_x);
        let persp = proj_k / (CAMERA - r.z).max(0.6);
        let sx = cx + r.x * persp;
        let sy = cy + r.y * persp;
        projected.push((sx, sy, r.z));
    }

    // ===== 边线：霓虹主线 + 微偏移辉光 =====
    let edge_count = mesh.edges.len().max(1);
    for (ei, &(a, b)) in mesh.edges.iter().enumerate() {
        let (x0, y0, z0) = projected[a];
        let (x1, y1, z1) = projected[b];
        let depth = (((z0 + z1) * 0.5 + 1.2) / 2.4).clamp(0.0, 1.0);
        let col = color::gradient_cycle(
            palette.stops,
            ei as f32 / edge_count as f32 * 0.82 + depth * 0.14 + clock * 0.025,
        );
        let alpha = (0.34 + depth * 0.62).min(0.98);
        canvas.line(x0, y0, x1, y1, col, alpha);
        // 轻微错位的第二笔做发光描边
        canvas.line(x0 + 0.9, y0 + 0.9, x1 + 0.9, y1 + 0.9, col, alpha * 0.24);
    }

    // ===== 节点辉光 =====
    for &(x, y, z) in &projected {
        let depth = ((z + 1.2) / 2.4).clamp(0.0, 1.0);
        canvas.glow(
            x,
            y,
            Rgb::mix(accent, WHITE, 0.45 + depth * 0.35),
            0.22 + depth * 0.50,
        );
    }

    (mesh.verts.len(), mesh.edges.len())
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    anim: &Anim,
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

    let pw = inner_w * 2;
    let ph = content_rows * 4;
    let mut canvas = Canvas::new(pw, ph);
    let (vert_count, edge_count) =
        draw_scene(&mut canvas, palette, anim.shape, anim.angle_y, anim.angle_x, anim.clock);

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

    let title = " PHOSPHOR // 3D 线框展台 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let left_info = "◈ WIREFRAME LAB · 纯 3D 线框投影 · 不需要音频驱动";
    put_at(
        &mut buf,
        2,
        1,
        &format!("{}{}", fg(WHITE), truncate_width(left_info, inner_w.saturating_sub(18))),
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

    // ===== Braille 内容 =====
    let cells = render_braille(&canvas.px, pw, ph);
    for r in 0..content_rows {
        let mut line = String::with_capacity(inner_w * 6);
        let mut cur_fg: Option<Rgb> = None;
        for x in 0..inner_w {
            let (ch, c) = cells[r * inner_w + x];
            if ch != ' ' && cur_fg != Some(c) {
                line.push_str(&fg(c));
                cur_fg = Some(c);
            }
            line.push(ch);
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // ===== 底部状态行 =====
    let meter = format!(
        " 模型 {}  ·  {}  ·  顶点 {:>3}  边 {:>3}  转速 {:>4.2}x ",
        anim.shape.label(),
        anim.shape.desc(),
        vert_count,
        edge_count,
        anim.spin
    );
    let meter_shown = truncate_width(&meter, inner_w.saturating_sub(2));
    let mut styled = String::new();
    let mut cur: Option<Rgb> = None;
    for (i, ch) in meter_shown.chars().enumerate() {
        let c = color::gradient_cycle(palette.stops, i as f32 / 72.0 + anim.clock * 0.035);
        if cur != Some(c) {
            styled.push_str(&fg(c));
            cur = Some(c);
        }
        styled.push(ch);
    }
    put_at(&mut buf, 2, meter_row, &styled);

    let hint = format!(
        " Q / Esc 返回菜单    Tab / 1-4 切换模型    ↑↓ 旋转速度    空格 {}    R 重置视角",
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

    fn lit_count(canvas: &Canvas) -> usize {
        canvas
            .px
            .iter()
            .filter(|c| c.r as u32 + c.g as u32 + c.b as u32 >= 30)
            .count()
    }

    #[test]
    fn all_shapes_build_valid_meshes() {
        let ico = build_mesh(Shape::Icosahedron, 0.0);
        assert_eq!(ico.verts.len(), 12);
        assert_eq!(ico.edges.len(), 30);
        let dode = build_mesh(Shape::Dodecahedron, 0.0);
        assert_eq!(dode.verts.len(), 20);
        assert_eq!(dode.edges.len(), 30);
        let tess = build_mesh(Shape::Tesseract, 1.3);
        assert_eq!(tess.verts.len(), 16);
        assert_eq!(tess.edges.len(), 32);
        let dragon = build_mesh(Shape::Dragon, 0.0);
        assert!(dragon.verts.len() > 40);
        assert!(dragon.edges.len() > 40);
    }

    #[test]
    fn every_shape_draws_lit_pixels() {
        for (i, shape) in [
            Shape::Icosahedron,
            Shape::Dodecahedron,
            Shape::Tesseract,
            Shape::Dragon,
        ]
        .into_iter()
        .enumerate()
        {
            let mut canvas = Canvas::new(220, 100);
            draw_scene(
                &mut canvas,
                &color::PALETTES[0],
                shape,
                0.6 + i as f32 * 0.4,
                0.25,
                1.7,
            );
            let lit = lit_count(&canvas);
            assert!(lit > 150, "{} should draw lit pixels, got {lit}", shape.label());
        }
    }

    fn strip_ansi(s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    for n in chars.by_ref() {
                        if n.is_ascii_alphabetic() {
                            break;
                        }
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn draw_frame_renders_title_and_respects_min_size() {
        let anim = Anim::new();
        let mut out = Vec::new();
        draw_frame(&mut out, &color::PALETTES[0], &anim, 100, 30, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("3D 线框展台"));
        assert!(text.contains("WIREFRAME LAB"));
        // 状态行逐字符渐变，每个字符前都带 ANSI 颜色序列，先去色再断言文案
        let plain = strip_ansi(&text);
        assert!(plain.contains("龙形线框"), "plain = {plain}");

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, &color::PALETTES[0], &anim, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}