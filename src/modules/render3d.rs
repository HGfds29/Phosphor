//! 终端 3D 渲染器模块。
//!
//! CPU 端做三角形光栅化 + Z-Buffer + 顶点光照（Lambert 漫反射、Blinn-Phong 高光、边缘轮廓光），
//! 再用 Unicode 盲文点阵（Braille，每格 2×4 点）输出，分辨率是半方块的 4 倍，边缘更细腻。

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

const BG: Rgb = Rgb::new(6, 8, 14);
const WHITE: Rgb = Rgb::new(244, 248, 255);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Torus,
    Sphere,
    Cube,
}

impl Shape {
    fn label(self) -> &'static str {
        match self {
            Shape::Torus => "环面 Torus",
            Shape::Sphere => "球体 Sphere",
            Shape::Cube => "立方体 Cube",
        }
    }

    fn next(self) -> Self {
        match self {
            Shape::Torus => Shape::Sphere,
            Shape::Sphere => Shape::Cube,
            Shape::Cube => Shape::Torus,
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
    fn add(self, o: V3) -> V3 {
        V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    fn mul(self, s: f32) -> V3 {
        V3::new(self.x * s, self.y * s, self.z * s)
    }
    fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn normalize(self) -> V3 {
        let l = self.len();
        if l > 1e-6 {
            self.mul(1.0 / l)
        } else {
            V3::new(0.0, 0.0, 1.0)
        }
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

#[derive(Clone, Copy)]
struct Tri {
    v: [V3; 3],
    n: [V3; 3],
}

fn push_quad(tris: &mut Vec<Tri>, p: [V3; 4], n: [V3; 4]) {
    tris.push(Tri {
        v: [p[0], p[1], p[2]],
        n: [n[0], n[1], n[2]],
    });
    tris.push(Tri {
        v: [p[0], p[2], p[3]],
        n: [n[0], n[2], n[3]],
    });
}

fn build_torus() -> Vec<Tri> {
    let (nu, nv) = (40usize, 20usize);
    let (big_r, small_r) = (0.95f32, 0.40f32);
    let ring = |u: f32, v: f32| -> (V3, V3) {
        let (su, cu) = u.sin_cos();
        let (sv, cv) = v.sin_cos();
        let rr = big_r + small_r * cv;
        (
            V3::new(rr * cu, small_r * sv, rr * su),
            V3::new(cv * cu, sv, cv * su),
        )
    };
    let mut tris = Vec::with_capacity(nu * nv * 2);
    for i in 0..nu {
        for j in 0..nv {
            let u0 = std::f32::consts::TAU * i as f32 / nu as f32;
            let u1 = std::f32::consts::TAU * (i + 1) as f32 / nu as f32;
            let v0 = std::f32::consts::TAU * j as f32 / nv as f32;
            let v1 = std::f32::consts::TAU * (j + 1) as f32 / nv as f32;
            let (p00, n00) = ring(u0, v0);
            let (p10, n10) = ring(u1, v0);
            let (p11, n11) = ring(u1, v1);
            let (p01, n01) = ring(u0, v1);
            push_quad(
                &mut tris,
                [p00, p10, p11, p01],
                [n00, n10, n11, n01],
            );
        }
    }
    tris
}

fn build_sphere() -> Vec<Tri> {
    let (lat, lon) = (20usize, 34usize);
    let point = |phi: f32, theta: f32| -> (V3, V3) {
        let (sp, cp) = phi.sin_cos();
        let (st, ct) = theta.sin_cos();
        let p = V3::new(cp * ct, sp, cp * st);
        (p, p)
    };
    let mut tris = Vec::with_capacity(lat * lon * 2);
    for i in 0..lat {
        for j in 0..lon {
            let phi0 = -std::f32::consts::FRAC_PI_2
                + std::f32::consts::PI * i as f32 / lat as f32;
            let phi1 = -std::f32::consts::FRAC_PI_2
                + std::f32::consts::PI * (i + 1) as f32 / lat as f32;
            let th0 = std::f32::consts::TAU * j as f32 / lon as f32;
            let th1 = std::f32::consts::TAU * (j + 1) as f32 / lon as f32;
            let (p00, n00) = point(phi0, th0);
            let (p10, n10) = point(phi0, th1);
            let (p11, n11) = point(phi1, th1);
            let (p01, n01) = point(phi1, th0);
            push_quad(
                &mut tris,
                [p00, p10, p11, p01],
                [n00, n10, n11, n01],
            );
        }
    }
    tris
}

fn build_cube() -> Vec<Tri> {
    let s = 0.78f32;
    let seg = 6usize;
    let mut tris = Vec::new();
    for axis in 0..3 {
        for sign in [-1.0f32, 1.0] {
            let mut normal = [0.0f32; 3];
            normal[axis] = sign;
            let n = V3::new(normal[0], normal[1], normal[2]);
            let ua = (axis + 1) % 3;
            let va = (axis + 2) % 3;
            let make = |u: f32, v: f32| -> V3 {
                let mut arr = [0.0f32; 3];
                arr[axis] = sign * s;
                arr[ua] = u;
                arr[va] = v;
                V3::new(arr[0], arr[1], arr[2])
            };
            for iu in 0..seg {
                for iv in 0..seg {
                    let u0 = -s + 2.0 * s * iu as f32 / seg as f32;
                    let u1 = -s + 2.0 * s * (iu + 1) as f32 / seg as f32;
                    let v0 = -s + 2.0 * s * iv as f32 / seg as f32;
                    let v1 = -s + 2.0 * s * (iv + 1) as f32 / seg as f32;
                    push_quad(
                        &mut tris,
                        [make(u0, v0), make(u1, v0), make(u1, v1), make(u0, v1)],
                        [n, n, n, n],
                    );
                }
            }
        }
    }
    tris
}

fn build_mesh(shape: Shape) -> Vec<Tri> {
    match shape {
        Shape::Torus => build_torus(),
        Shape::Sphere => build_sphere(),
        Shape::Cube => build_cube(),
    }
}

/// 顶点光照：调色板漫反射渐变 + 轮廓光 + Blinn-Phong 高光
fn shade(
    n: V3,
    pos: V3,
    cam_z: f32,
    palette: &Palette,
    accent: Rgb,
) -> Rgb {
    let light = V3::new(-0.45, 0.75, -0.55).normalize();
    let view = V3::new(-pos.x, -pos.y, -cam_z - pos.z).normalize();
    let ndl = n.dot(light).max(0.0);
    let ndv = n.dot(view).max(0.0);
    let rim = (1.0 - ndv).clamp(0.0, 1.0).powf(2.2);
    let half = light.add(view).normalize();
    let spec = n.dot(half).max(0.0).powf(36.0) * 0.8;

    let base = color::gradient(palette.stops, (0.16 + 0.76 * ndl).clamp(0.0, 1.0));
    let with_rim = Rgb::mix(base, accent, rim * 0.42);
    Rgb::mix(with_rim, WHITE, spec.min(0.85))
}


/// Braille 点阵里 2×4 的每个点对应的位（列优先，标准 Unicode 盲文编码）
const BRAILLE_BITS: [[u32; 2]; 4] = [
    [0x01, 0x08],
    [0x02, 0x10],
    [0x04, 0x20],
    [0x40, 0x80],
];

/// 把 2×4 点阵像素缓冲合成为 Braille 字符（每格一个平均前景色）
fn render_braille(pixels: &[Option<Rgb>], pw: usize, ph: usize) -> Vec<(char, Rgb)> {
    let cells_w = pw / 2;
    let cells_h = ph / 4;
    let mut out = Vec::with_capacity(cells_w * cells_h);
    for cy in 0..cells_h {
        for cx in 0..cells_w {
            let mut mask = 0u32;
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut count = 0u32;
            for (dy, row) in BRAILLE_BITS.iter().enumerate() {
                let py = cy * 4 + dy;
                for (dx, bit) in row.iter().enumerate() {
                    let px = cx * 2 + dx;
                    if let Some(c) = pixels[py * pw + px] {
                        mask |= *bit;
                        r += c.r as u32;
                        g += c.g as u32;
                        b += c.b as u32;
                        count += 1;
                    }
                }
            }
            if mask == 0 || count == 0 {
                out.push((' ', BG));
            } else {
                let ch = char::from_u32(0x2800 + mask).unwrap_or(' ');
                out.push((
                    ch,
                    Rgb::new((r / count) as u8, (g / count) as u8, (b / count) as u8),
                ));
            }
        }
    }
    out
}

struct FrameInput<'a> {
    palette: &'a Palette,
    shape: Shape,
    tris: &'a [Tri],
    spin: f32,
    paused: bool,
    time: f32,
}

#[allow(clippy::too_many_arguments)]
fn draw(
    out: &mut impl Write,
    palette: &Palette,
    shape: Shape,
    tris: &[Tri],
    spin: f32,
    paused: bool,
    time: f32,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    let fi = FrameInput {
        palette,
        shape,
        tris,
        spin,
        paused,
        time,
    };
    draw_sized(out, cols, tty_rows, &fi, force_clear)
}

fn draw_sized(
    out: &mut impl Write,
    cols: usize,
    tty_rows: usize,
    fi: &FrameInput,
    force_clear: bool,
) -> io::Result<()> {
    const MIN_COLS: usize = 40;
    const MIN_ROWS: usize = 18;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, fi.palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(40);
    let rows = tty_rows.max(18);
    let inner_w = cols.saturating_sub(2);

    let accent = *fi
        .palette
        .stops
        .last()
        .unwrap_or(&Rgb::new(255, 255, 255));
    let mid = fi.palette.stops[fi.palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);
    let phase_border = -fi.time * 0.06;

    let content_top = 3usize;
    let content_bottom = rows.saturating_sub(4);
    let content_rows = content_bottom.saturating_sub(content_top) + 1;
    let freq_row = rows.saturating_sub(3);
    let footer_row = rows.saturating_sub(2);

    let w = inner_w;
    let pw = w * 2;
    let ph = content_rows * 4;

    // ===== 3D 变换 + 光栅化（Braille 点阵分辨率：每格 2×4 像素） =====
    let mut pixels: Vec<Option<Rgb>> = vec![None; pw * ph];
    let mut zbuf: Vec<f32> = vec![f32::INFINITY; pw * ph];
    let ay = fi.spin * 0.62;
    let ax = 0.38 + (fi.spin * 0.31).sin() * 0.32;
    let cam_z = 4.1f32;
    let focal = ph as f32 * 1.12;
    let cx = pw as f32 / 2.0;
    let cy = ph as f32 / 2.0;

    for tri in fi.tris {
        let mut sv = [(0.0f32, 0.0f32, 0.0f32); 3];
        let mut col = [Rgb::new(0, 0, 0); 3];
        let mut back = 0.0f32;
        for k in 0..3 {
            let p = tri.v[k].rotate_y(ay).rotate_x(ax);
            let n = tri.n[k].rotate_y(ay).rotate_x(ax);
            back += n.z;
            let z = p.z + cam_z;
            if z < 0.2 {
                continue;
            }
            sv[k] = (cx + p.x * focal / z, cy - p.y * focal / z, z);
            col[k] = shade(n, p, cam_z, fi.palette, accent);
        }
        // 背面剔除：法线背向相机（相机在 -Z 方向）
        if back > 0.12 {
            continue;
        }
        let (x0, y0, z0) = (sv[0].0, sv[0].1, sv[0].2);
        let (x1, y1, z1) = (sv[1].0, sv[1].1, sv[1].2);
        let (x2, y2, z2) = (sv[2].0, sv[2].1, sv[2].2);
        let denom = (y1 - y2) * (x0 - x2) + (x2 - x1) * (y0 - y2);
        if denom.abs() < 1e-4 {
            continue;
        }
        let min_x = x0.min(x1).min(x2).floor().max(0.0) as i32;
        let max_x = x0.max(x1).max(x2).ceil().min(pw as f32 - 1.0) as i32;
        let min_y = y0.min(y1).min(y2).floor().max(0.0) as i32;
        let max_y = y0.max(y1).max(y2).ceil().min(ph as f32 - 1.0) as i32;
        if max_x < min_x || max_y < min_y {
            continue;
        }
        for py in min_y..=max_y {
            let fy = py as f32 + 0.5;
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let w0 = ((y1 - y2) * (fx - x2) + (x2 - x1) * (fy - y2)) / denom;
                let w1 = ((y2 - y0) * (fx - x2) + (x0 - x2) * (fy - y2)) / denom;
                let w2 = 1.0 - w0 - w1;
                if w0 < -1e-3 || w1 < -1e-3 || w2 < -1e-3 {
                    continue;
                }
                let z = w0 * z0 + w1 * z1 + w2 * z2;
                if z >= 0.2 {
                    let idx = py as usize * pw + px as usize;
                    if z < zbuf[idx] {
                        zbuf[idx] = z;
                        let r = (col[0].r as f32 * w0
                            + col[1].r as f32 * w1
                            + col[2].r as f32 * w2)
                            .clamp(0.0, 255.0) as u8;
                        let g = (col[0].g as f32 * w0
                            + col[1].g as f32 * w1
                            + col[2].g as f32 * w2)
                            .clamp(0.0, 255.0) as u8;
                        let b = (col[0].b as f32 * w0
                            + col[1].b as f32 * w1
                            + col[2].b as f32 * w2)
                            .clamp(0.0, 255.0) as u8;
                        pixels[idx] = Some(Rgb::new(r, g, b));
                    }
                }
            }
        }
    }

    // ===== 组装整帧 =====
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

    // 外框
    let corner = color::gradient_cycle(fi.palette.stops, phase_border);
    put_at(&mut buf, 0, 0, &format!("{}╔", fg(corner)));
    put_at(
        &mut buf,
        1,
        0,
        &gradient_rule_plain(cols - 2, '═', fi.palette.stops, phase_border),
    );
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));
    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(
        &mut buf,
        1,
        rows - 1,
        &gradient_rule_plain(cols - 2, '═', fi.palette.stops, phase_border),
    );
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));
    for y in 1..rows - 1 {
        let c = color::gradient_cycle(fi.palette.stops, y as f32 / rows as f32 + phase_border);
        put_at(&mut buf, 0, y, &format!("{}║", fg(c)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(c)));
    }

    // 标题与信息行
    let title = " PHOSPHOR // 3D 渲染器 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let left = format!(
        "◇ {} · {} 三角面 · 实时光照",
        fi.shape.label(),
        fi.tris.len()
    );
    let right = if fi.paused {
        "‖ 已暂停".to_string()
    } else {
        "● 旋转中".to_string()
    };
    let right_w = display_width(&right);
    let left_shown = truncate_width(&left, inner_w.saturating_sub(right_w + 4).max(1));
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), left_shown));
    if right_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - right_w,
            1,
            &format!("{}{}", fg(if fi.paused { mid } else { accent }), right),
        );
    }
    let sep_color = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), "─".repeat(inner_w)));

    // Braille 点阵输出内容
    let cells = render_braille(&pixels, pw, ph);
    for r in 0..content_rows {
        let mut line = String::with_capacity(w * 6);
        let mut cur_fg: Option<Rgb> = None;
        for x in 0..w {
            let (ch, f) = cells[r * w + x];
            if ch != ' ' && cur_fg != Some(f) {
                line.push_str(&fg(f));
                cur_fg = Some(f);
            }
            line.push(ch);
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // 底部提示
    let hint = format!(
        " Q / Esc 返回菜单    Tab 切换模型：{}    空格 {}    1 环面  2 球体  3 立方体",
        fi.shape.label(),
        if fi.paused { "继续" } else { "暂停" }
    );
    let hint_shown = truncate_width(&hint, inner_w.saturating_sub(2));
    let hint_w = display_width(&hint_shown);
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(dim), hint_shown));
    let brand = format!(" {} · 高精度点阵 ", fi.palette.name);
    let brand_w = display_width(&brand);
    if 2 + hint_w + 2 + brand_w <= cols.saturating_sub(2) {
        put_at(
            &mut buf,
            cols - 2 - brand_w,
            footer_row,
            &format!("{}{}", fg(mid), brand),
        );
    }
    // 频率行留作视角姿态提示
    let pose = format!(
        " Y {:.0}°   X {:.0}° ",
        (ay.to_degrees()).rem_euclid(360.0),
        (ax.to_degrees()).rem_euclid(360.0)
    );
    let pose_w = display_width(&pose);
    if pose_w + 4 < inner_w {
        put_at(
            &mut buf,
            2 + (inner_w - 2 - pose_w) / 2,
            freq_row,
            &format!("{}{}", fg(dim), pose),
        );
    }

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

/// 运行 3D 渲染器模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut shape = Shape::Torus;
    let mut tris = build_mesh(shape);
    let mut spin = 0.0f32;
    let mut paused = false;
    let mut last = Instant::now();
    let started = Instant::now();
    let mut viewport = terminal_cols_rows()?;
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        if !paused {
            spin += dt;
        }
        draw(
            out,
            palette,
            shape,
            &tris,
            spin,
            paused,
            started.elapsed().as_secs_f32(),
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
                        KeyCode::Tab | KeyCode::Char('m') | KeyCode::Char('M') => {
                            shape = shape.next();
                            tris = build_mesh(shape);
                        }
                        KeyCode::Char(' ') => paused = !paused,
                        KeyCode::Char('1') => {
                            shape = Shape::Torus;
                            tris = build_mesh(shape);
                        }
                        KeyCode::Char('2') => {
                            shape = Shape::Sphere;
                            tris = build_mesh(shape);
                        }
                        KeyCode::Char('3') => {
                            shape = Shape::Cube;
                            tris = build_mesh(shape);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meshes_have_valid_triangles_and_unit_normals() {
        for shape in [Shape::Torus, Shape::Sphere, Shape::Cube] {
            let tris = build_mesh(shape);
            assert!(tris.len() > 200, "{} tris = {}", shape.label(), tris.len());
            for t in &tris {
                for n in t.n {
                    assert!((n.len() - 1.0).abs() < 1e-3, "bad normal {:?}", n);
                }
            }
        }
    }

    #[test]
    fn all_shapes_render_pixels() {
        let palette = &color::PALETTES[1];
        for shape in [Shape::Torus, Shape::Sphere, Shape::Cube] {
            let tris = build_mesh(shape);
            let fi = FrameInput {
                palette,
                shape,
                tris: &tris,
                spin: 1.2,
                paused: false,
                time: 1.2,
            };
            for (w, h) in [(40, 18), (100, 30), (180, 48), (12, 6)] {
                let mut out = Vec::new();
                draw_sized(&mut out, w, h, &fi, false).unwrap();
                let text = String::from_utf8_lossy(&out);
                if w >= 40 && h >= 18 {
                    assert!(text.contains("PHOSPHOR // 3D 渲染器"));
                    assert!(
                        text.chars()
                            .any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)),
                        "no braille pixels for {}",
                        shape.label()
                    );
                } else {
                    assert!(text.contains("窗口太小"));
                }
                assert!(text.contains("\x1b[?2026h"));
                assert!(text.contains("\x1b[?2026l"));
            }
        }
    }

    #[test]
    fn render_braille_handles_empty_frames() {
        let pixels = vec![None; 16 * 12];
        let cells = render_braille(&pixels, 16, 12);
        assert_eq!(cells.len(), 24);
        assert!(cells.iter().all(|&(ch, c)| ch == ' ' && c == BG));
    }

    #[test]
    fn render_braille_encodes_single_dots() {
        // 左上第一个点 → U+2801
        let mut pixels = vec![None; 4 * 4];
        pixels[0] = Some(Rgb::new(255, 0, 0));
        let cells = render_braille(&pixels, 4, 4);
        assert_eq!(cells[0].0, '\u{2801}');
        assert_eq!(cells[0].1, Rgb::new(255, 0, 0));
        // 第二格右下单元格的左下点（dy=3, dx=0）→ U+2840
        let mut pixels = vec![None; 4 * 8];
        pixels[7 * 4 + 2] = Some(Rgb::new(0, 255, 0));
        let cells = render_braille(&pixels, 4, 8);
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[3].0, '\u{2840}');
        assert_eq!(cells[3].1, Rgb::new(0, 255, 0));
    }
}