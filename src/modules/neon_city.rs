//! 霓虹城市飞越：纯 3D 程序化线框城市，Braille 点阵渲染，不依赖音频。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, gradient_cycle, Palette, Rgb};
use crate::ui::{
    draw_too_small, display_width, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::{braille_colored_lines, Canvas, BG};

const X_STEP: f32 = 5.4;
const Z_STEP: f32 = 8.0;
const FAR_Z: f32 = 68.0;
const CAM_Y: f32 = 2.6;
const MIN_COLS: usize = 44;
const MIN_ROWS: usize = 16;
const WHITE: Rgb = Rgb::new(240, 248, 255);

fn hash2(x: i32, z: i32, seed: u32) -> u32 {
    let mut h = (x as u32)
        .wrapping_mul(0x9E37_79B1)
        ^ (z as u32).wrapping_mul(0x85EB_CA77)
        ^ seed.wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^= h >> 16;
    h
}

fn h01(h: u32, salt: u32) -> f32 {
    let v = hash2(salt as i32, 0, h);
    (v & 0xFFFF) as f32 / 65535.0
}

#[derive(Clone, Copy, Debug)]
struct Building {
    x: f32,
    z: f32,
    w: f32,
    d: f32,
    h: f32,
    hue: f32,
    seed: u32,
}

fn building_at(cell_x: i32, cell_z: i32, seed: u32) -> Option<Building> {
    let h = hash2(cell_x, cell_z, seed);
    if h % 100 < 24 {
        return None;
    }
    let x = cell_x as f32 * X_STEP + (h01(h, 1) - 0.5) * 1.3;
    let z = cell_z as f32 * Z_STEP + (h01(h, 2) - 0.5) * 1.6;
    let w = 2.0 + 2.1 * h01(h, 3);
    let d = 3.0 + 3.6 * h01(h, 4);
    let mut height = 2.4 + 15.0 * h01(h, 5).powf(1.8);
    if h01(h, 6) > 0.82 {
        height = 21.0 + 14.0 * h01(h, 7);
    }
    Some(Building {
        x,
        z,
        w,
        d,
        h: height,
        hue: h01(h, 8),
        seed: h,
    })
}

fn city_buildings(travel: f32, seed: u32) -> Vec<Building> {
    let first = ((travel + 1.2) / Z_STEP).floor() as i32;
    let span = (FAR_Z / Z_STEP).ceil() as i32 + 2;
    let mut out = Vec::new();
    for cz in first..first + span {
        for cx in -6..=6 {
            if let Some(b) = building_at(cx, cz, seed) {
                let zr = b.z - travel;
                if zr > 1.4 && zr < FAR_Z {
                    out.push(Building { z: zr, ..b });
                }
            }
        }
    }
    out.sort_by(|a, b| b.z.total_cmp(&a.z));
    out
}

struct Camera {
    focal: f32,
    cx: f32,
    cy: f32,
}

impl Camera {
    fn new(pw: usize, ph: usize) -> Self {
        Self {
            focal: pw as f32 * 0.92,
            cx: pw as f32 * 0.5,
            cy: ph as f32 * 0.42,
        }
    }

    fn project(&self, x: f32, y: f32, z: f32) -> Option<(f32, f32)> {
        if z <= 0.55 {
            return None;
        }
        Some((
            self.cx + x / z * self.focal,
            self.cy + (CAM_Y - y) / z * self.focal,
        ))
    }
}

#[derive(Clone)]
struct Anim {
    travel: f32,
    speed: f32,
    time: f32,
    paused: bool,
    seed: u32,
}

impl Anim {
    fn new() -> Self {
        Self {
            travel: 0.0,
            speed: 1.0,
            time: 0.0,
            paused: false,
            seed: 0x51A7_2C3D,
        }
    }

    fn tick(&mut self, dt: f32) {
        self.time += dt;
        if !self.paused {
            self.travel += dt * 11.0 * self.speed;
        }
    }
}

fn draw_scene(canvas: &mut Canvas, palette: &Palette, anim: &Anim) {
    let cam = Camera::new(canvas.w, canvas.h);
    let pw = canvas.w as f32;
    let ph = canvas.h as f32;
    let stops = palette.stops;
    let horizon = cam.cy;

    // 星空：高处的微光，缓慢闪烁
    for i in 0..90u32 {
        let sx = (hash2(i as i32, 11, anim.seed) % 10000) as f32 / 10000.0 * pw;
        let sy = (hash2(i as i32, 23, anim.seed) % 10000) as f32 / 10000.0 * horizon * 0.92;
        let tw = 0.25 + 0.55 * (anim.time * 1.7 + i as f32 * 0.73).sin().abs();
        let col = gradient_cycle(stops, 0.1 + (i % 7) as f32 * 0.11);
        canvas.add_px(sx as i32, sy as i32, col, tw * 0.55);
    }

    // 地平线远处的霓虹薄雾光带
    let band = Rgb::mix(gradient_cycle(stops, 0.3), BG, 0.68);
    canvas.line(0.0, horizon, pw, horizon, band, 0.42);

    // 透视地面网格：纵向线
    let grid_dim = Rgb::mix(stops[stops.len() - 1], BG, 0.45);
    let grid_bright = Rgb::mix(gradient_cycle(stops, 0.2 + anim.time * 0.03), BG, 0.25);
    for gx in (-28..=28).step_by(4) {
        let Some((x0, y0)) = cam.project(gx as f32, 0.0, 1.1) else {
            continue;
        };
        let Some((x1, y1)) = cam.project(gx as f32, 0.0, FAR_Z) else {
            continue;
        };
        let col = if gx == 0 { grid_bright } else { grid_dim };
        canvas.line(x0, y0, x1, y1, col, 0.34);
    }
    // 横向线：按世界坐标滚动，制造前进感
    let base = (anim.travel / 4.0).floor() * 4.0;
    for k in 0..18 {
        let z = base + k as f32 * 4.0 - anim.travel + 1.9;
        if z < 1.1 {
            continue;
        }
        let Some((x0, y0)) = cam.project(-30.0, 0.0, z) else {
            continue;
        };
        let Some((x1, y1)) = cam.project(30.0, 0.0, z) else {
            continue;
        };
        let a = (0.36 * (1.0 - z / FAR_Z).max(0.0)).clamp(0.04, 0.36);
        canvas.line(x0, y0, x1, y1, grid_dim, a);
    }

    // 程序化建筑：近大远小、雾化渐隐
    let buildings = city_buildings(anim.travel, anim.seed);
    for b in &buildings {
        let xl = b.x - b.w * 0.5;
        let xr = b.x + b.w * 0.5;
        let zn = b.z - b.d * 0.5;
        let zf = b.z + b.d * 0.5;
        if zn <= 0.9 {
            continue;
        }
        let base_col = gradient_cycle(stops, b.hue * 0.8 + b.z * 0.006 + anim.time * 0.015);
        let trim_col = Rgb::mix(base_col, WHITE, 0.38);
        let fog = ((1.0 - b.z / FAR_Z).max(0.0)).powf(1.35);
        let alpha = (0.10 + fog * 0.85).clamp(0.08, 0.95);

        let corners = [
            (xl, 0.0, zn),
            (xr, 0.0, zn),
            (xr, b.h, zn),
            (xl, b.h, zn),
            (xl, 0.0, zf),
            (xr, 0.0, zf),
            (xr, b.h, zf),
            (xl, b.h, zf),
        ];
        let mut pts = [(0.0f32, 0.0f32); 8];
        let mut ok = [false; 8];
        for (i, &(x, y, z)) in corners.iter().enumerate() {
            if let Some(p) = cam.project(x, y, z) {
                pts[i] = p;
                ok[i] = true;
            }
        }
        // 近面四条竖线 + 地面边
        for &(a, c) in &[
            (0, 3),
            (1, 2),
            (0, 1),
            (2, 3),
            (0, 4),
            (1, 5),
            (3, 7),
            (2, 6),
        ] {
            if ok[a] && ok[c] {
                canvas.line(pts[a].0, pts[a].1, pts[c].0, pts[c].1, base_col, alpha);
            }
        }
        // 远面/顶面用更亮的高光勾边，近处建筑加十字辉光
        for &(a, c) in &[(4, 5), (5, 6), (6, 7), (7, 4), (4, 7), (5, 6)] {
            if ok[a] && ok[c] {
                let la = if a >= 4 && c >= 4 { alpha * 0.55 } else { alpha * 0.75 };
                canvas.line(pts[a].0, pts[a].1, pts[c].0, pts[c].1, trim_col, la);
            }
        }
        // 屋顶发光边
        if ok[2] && ok[3] {
            canvas.line(pts[2].0, pts[2].1, pts[3].0, pts[3].1, trim_col, (alpha * 0.95).min(1.0));
        }
        // 窗户点阵：远看像整栋楼在呼吸
        let cols = 3usize;
        let rows = ((b.h * 0.55) as usize).clamp(3, 11);
        let face_z = zn;
        for wy in 0..rows {
            let fy = b.h * (wy as f32 + 0.7) / (rows as f32 + 0.4);
            for wx in 0..cols {
                let bit = 9 + (wy * cols + wx) as u32;
                if h01(b.seed, bit) > 0.58 {
                    continue;
                }
                let fx = xl + b.w * (wx as f32 + 0.5) / cols as f32;
                if let Some((sx, sy)) = cam.project(fx, fy, face_z) {
                    let flick = 0.7 + 0.3 * (anim.time * 2.1 + (wy * 3 + wx) as f32).sin();
                    let wc = Rgb::mix(base_col, WHITE, 0.55);
                    canvas.add_px(sx.round() as i32, sy.round() as i32, wc, alpha * 0.58 * flick);
                }
            }
        }
        // 高楼顶部航空障碍灯
        if b.h > 18.0 && ok[2] && ok[3] {
            let top_x = (pts[2].0 + pts[3].0) * 0.5;
            let top_y = (pts[2].1 + pts[3].1) * 0.5 - 1.0;
            let blink = 0.45 + 0.55 * (anim.time * 3.2 + b.hue * 9.0).sin().abs();
            canvas.glow(top_x, top_y, Rgb::new(255, 64, 90), alpha * blink);
        }
    }

    // 空中飞行光轨：斜向掠过城市上空
    for lane in 0..3 {
        let lane_y = 9.5 + lane as f32 * 2.4;
        let lane_speed = 1.5 + lane as f32 * 0.35;
        let phase = (anim.time * lane_speed + lane as f32 * 2.1) % 1.0;
        for k in 0..6 {
            let z = 4.0 + ((k as f32 / 6.0 + phase) % 1.0) * 46.0;
            let x = -12.0 + (z * 0.42 + lane as f32 * 3.0) % 24.0;
            let Some((sx, sy)) = cam.project(x, lane_y, z) else {
                continue;
            };
            let Some((sx2, sy2)) = cam.project(x - 1.8, lane_y, z + 0.9) else {
                continue;
            };
            let col = gradient_cycle(stops, 0.4 + lane as f32 * 0.18 + k as f32 * 0.05);
            let a = (1.0 - z / 50.0).clamp(0.12, 0.9) * 0.75;
            canvas.line(sx2, sy2, sx, sy, col, a);
            canvas.glow(sx, sy, Rgb::mix(col, WHITE, 0.4), a);
        }
    }

    // 中心准星：速度感的小标记
    if anim.speed > 1.4 {
        let pulse = 0.4 + 0.4 * (anim.time * 9.0).sin().abs();
        let col = gradient_cycle(stops, anim.time * 0.12);
        let cx = pw * 0.5;
        let cy = ph * 0.58;
        canvas.line(cx - 7.0, cy, cx - 2.0, cy, col, pulse);
        canvas.line(cx + 2.0, cy, cx + 7.0, cy, col, pulse);
    }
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
    let inner_w = cols - 2;
    let content_top = 3usize;
    let content_rows = rows - 6;
    let accent = palette.stops[palette.stops.len() / 2];
    let mid = palette.stops[palette.stops.len() / 3];
    let dim = Rgb::mix(palette.stops[0], BG, 0.35);
    let phase = -anim.time * 0.05;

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

    // 标题与版本
    let title = " PHOSPHOR // 霓虹城市 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let info_left = format!(
        "NEON CITY FLYOVER · 速度 x{:.1} · 建筑 {} 栋",
        anim.speed,
        city_buildings(anim.travel, anim.seed).len()
    );
    let right = if anim.paused {
        "‖ 已暂停".to_string()
    } else {
        "● 自动巡航".to_string()
    };
    let right_w = display_width(&right);
    let left_shown = truncate_width(&info_left, inner_w.saturating_sub(right_w + 4).max(1));
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), left_shown));
    if right_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - right_w,
            1,
            &format!("{}{}", fg(if anim.paused { dim } else { accent }), right),
        );
    }
    let sep_color = Rgb::mix(mid, dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), "─".repeat(inner_w)));

    // Braille 画布
    let cw = inner_w;
    let ch = content_rows;
    let pw = cw * 2;
    let ph = ch * 4;
    let mut canvas = Canvas::new(pw, ph);
    draw_scene(&mut canvas, palette, anim);
    let lines = braille_colored_lines(&canvas.px, pw, ph);
    for (r, line) in lines.iter().enumerate() {
        put_at(&mut buf, 1, content_top + r, line);
    }

    // 底部速度条
    let meter_w = 22usize.min(inner_w.saturating_sub(22));
    let ratio = ((anim.speed - 0.2) / 2.8).clamp(0.0, 1.0);
    let filled = (ratio * meter_w as f32).round() as usize;
    let meter = format!(
        " 速度 [{}{}] {:.1}x ",
        "█".repeat(filled),
        "░".repeat(meter_w.saturating_sub(filled)),
        anim.speed
    );
    let legend = " ↑↓/W S 调速度   空格 暂停   R 回到起点   Q/Esc 返回";
    let legend_shown = truncate_width(legend, inner_w.saturating_sub(display_width(&meter) + 2));
    put_at(
        &mut buf,
        2,
        rows - 3,
        &format!("{}{}{}{}", fg(accent), meter, fg(dim), legend_shown),
    );
    let bottom = truncate_width(
        " 拖尾灯带 / 程序化楼群 / 无音频也能飞 · 3D WIREFRAME CITY",
        inner_w.saturating_sub(2),
    );
    put_at(&mut buf, 2, rows - 2, &format!("{}{}", fg(dim), bottom));

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

/// 运行霓虹城市飞越模块（阻塞直到用户返回菜单）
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
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.1);
        last = Instant::now();
        anim.tick(dt);
        draw_frame(out, palette, &anim, viewport.0, viewport.1, force_clear)?;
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
                        KeyCode::Char(' ') => anim.paused = !anim.paused,
                        KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('W') => {
                            anim.speed = (anim.speed + 0.2).min(3.0);
                        }
                        KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('S') => {
                            anim.speed = (anim.speed - 0.2).max(0.2);
                        }
                        KeyCode::Char('r') | KeyCode::Char('R') => {
                            anim.travel = 0.0;
                            anim.speed = 1.0;
                            anim.time = 0.0;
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
    use crate::color::PALETTES;

    #[test]
    fn buildings_are_deterministic_and_have_reasonable_sizes() {
        let a = building_at(2, 3, 42);
        let b = building_at(2, 3, 42);
        assert_eq!(a.map(|x| x.h), b.map(|x| x.h));
        let mut found = false;
        for cx in -5..5 {
            for cz in 1..8 {
                if let Some(b) = building_at(cx, cz, 0x51A7_2C3D) {
                    found = true;
                    assert!(b.w >= 2.0 && b.w <= 4.1);
                    assert!(b.d >= 3.0 && b.d <= 6.6);
                    assert!(b.h >= 2.4 && b.h <= 35.1);
                }
            }
        }
        assert!(found, "城市生成器至少应生成一栋楼");
    }

    #[test]
    fn travel_moves_buildings_closer_and_respawn_ahead() {
        let near = city_buildings(0.0, 7);
        let later = city_buildings(20.0, 7);
        assert!(!near.is_empty());
        assert!(!later.is_empty());
        assert_ne!(near[0].z, later[0].z);
        for b in later {
            assert!(b.z > 1.4 && b.z < FAR_Z);
        }
    }

    #[test]
    fn animation_tick_respects_pause_and_speed() {
        let mut a = Anim::new();
        a.tick(1.0);
        let t1 = a.travel;
        assert!(t1 > 0.0);
        a.paused = true;
        a.tick(1.0);
        assert_eq!(a.travel, t1);
        a.paused = false;
        a.speed = 2.0;
        a.tick(1.0);
        assert!(a.travel > t1);
    }

    #[test]
    fn draw_frame_renders_title_and_handles_tiny_windows() {
        let pal = &PALETTES[0];
        let anim = Anim::new();
        let mut out = Vec::new();
        draw_frame(&mut out, pal, &anim, 100, 30, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("PHOSPHOR // 霓虹城市"));
        assert!(text.contains("NEON CITY FLYOVER"));
        assert!(text.contains("速度"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, pal, &anim, 20, 8, true).unwrap();
        let tiny_text = String::from_utf8_lossy(&tiny);
        assert!(tiny_text.contains("窗口太小"));
    }

    #[test]
    fn scene_draws_lit_pixels() {
        let pal = &PALETTES[1];
        let mut canvas = Canvas::new(200, 80);
        let mut anim = Anim::new();
        anim.tick(2.0);
        draw_scene(&mut canvas, pal, &anim);
        let lit = canvas.px.iter().filter(|c| c.r as u32 + c.g as u32 + c.b as u32 >= 30).count();
        assert!(lit > 150, "lit={lit}");
    }
}