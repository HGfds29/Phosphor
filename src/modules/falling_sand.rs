//! 落沙沙盒模块：终端细胞自动机。
//!
//! 沙粒下落堆积、会沉入水中；水先下落再向两侧流动；支持墙体、橡皮擦。
//! 鼠标左键拖拽绘制，方向键 / WASD 移动笔刷，空格在笔刷处落料，数字键切换材料。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEventKind, MouseButton,
    MouseEventKind,
};
use crossterm::execute;
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, Palette, Rgb};
use crate::ui::{
    bg, display_width, draw_too_small, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

const BG: Rgb = Rgb::new(6, 8, 14);
const WHITE: Rgb = Rgb::new(242, 247, 255);
const SIM_STEP: f32 = 1.0 / 60.0;
const BRUSH_RADIUS: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Empty,
    Wall,
    Sand,
    Water,
}

#[derive(Clone, Copy)]
struct Cell {
    kind: Kind,
    tint: u8,
}

impl Cell {
    fn empty() -> Self {
        Self {
            kind: Kind::Empty,
            tint: 0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Material {
    Sand,
    Water,
    Wall,
    Eraser,
}

impl Material {
    fn label(self) -> &'static str {
        match self {
            Material::Sand => "沙",
            Material::Water => "水",
            Material::Wall => "墙",
            Material::Eraser => "橡皮",
        }
    }

    fn next(self) -> Self {
        match self {
            Material::Sand => Material::Water,
            Material::Water => Material::Wall,
            Material::Wall => Material::Eraser,
            Material::Eraser => Material::Sand,
        }
    }
}

struct Grid {
    w: usize,
    h: usize,
    cells: Vec<Cell>,
    moved: Vec<bool>,
    rng: u32,
    tick: u64,
}

impl Grid {
    fn new(w: usize, h: usize) -> Self {
        let mut g = Self {
            w,
            h,
            cells: vec![Cell::empty(); w * h],
            moved: vec![false; w * h],
            rng: 0x9E37_79B9,
            tick: 0,
        };
        g.seed_scene();
        g
    }

    fn seed_scene(&mut self) {
        let (w, h) = (self.w, self.h);
        if w < 12 || h < 8 {
            return;
        }
        // 右侧中部的悬空平台，让沙块落下来能堆成沙丘并往两边滑落
        let py = (h * 55 / 100).clamp(3, h - 3);
        let px0 = (w * 55 / 100).max(2);
        let px1 = (w * 80 / 100).min(w - 2);
        for x in px0..px1 {
            let idx = py * w + x;
            self.cells[idx] = Cell {
                kind: Kind::Wall,
                tint: 0,
            };
        }

        // 顶部中间靠右的沙块
        let sw = (w / 9).clamp(4, 10);
        let sh = (h / 4).clamp(2, 6);
        let center = w * 67 / 100;
        let sx0 = center.saturating_sub(sw / 2);
        let sx1 = (sx0 + sw).min(w - 2);
        for y in 1..=(sh).min(h / 2) {
            for x in sx0..sx1 {
                if self.rand() % 10 != 0 {
                    let idx = y * w + x;
                    self.cells[idx] = Cell {
                        kind: Kind::Sand,
                        tint: (self.rand() & 15) as u8,
                    };
                }
            }
        }

        // 左上角的水团
        let ww = (w / 10).clamp(4, 10);
        let wh = (h / 5).clamp(2, 5);
        for y in 2..(2 + wh).min(h / 2) {
            for x in 2..(2 + ww).min(w - 2) {
                if self.rand() % 8 != 0 {
                    let idx = y * w + x;
                    self.cells[idx] = Cell {
                        kind: Kind::Water,
                        tint: (self.rand() & 15) as u8,
                    };
                }
            }
        }
    }

    /// 窗口尺寸变化时尽量保留已有沙水墙体：底部对齐拷贝重叠区域，而不是整盘重置
    fn resized(&self, nw: usize, nh: usize) -> Self {
        if (nw, nh) == (self.w, self.h) {
            return Grid {
                w: self.w,
                h: self.h,
                cells: self.cells.clone(),
                moved: vec![false; self.w * self.h],
                rng: self.rng,
                tick: self.tick,
            };
        }
        let mut g = Grid {
            w: nw,
            h: nh,
            cells: vec![Cell::empty(); nw * nh],
            moved: vec![false; nw * nh],
            rng: self.rng,
            tick: self.tick,
        };
        let copy_w = nw.min(self.w);
        let copy_h = nh.min(self.h);
        let src_y0 = self.h - copy_h;
        let dst_y0 = nh - copy_h;
        for y in 0..copy_h {
            for x in 0..copy_w {
                g.cells[(dst_y0 + y) * nw + x] = self.cells[(src_y0 + y) * self.w + x];
            }
        }
        g
    }

    fn rand(&mut self) -> u32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn clear(&mut self) {
        self.cells.fill(Cell::empty());
        self.moved.fill(false);
    }

    fn paint(&mut self, cx: i32, cy: i32, mat: Material, radius: i32) {
        let (w, h) = (self.w as i32, self.h as i32);
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy > radius * radius + 1 {
                    continue;
                }
                let x = cx + dx;
                let y = cy + dy;
                if x < 0 || y < 0 || x >= w || y >= h {
                    continue;
                }
                let idx = y as usize * self.w + x as usize;
                match mat {
                    Material::Sand => {
                        if self.cells[idx].kind == Kind::Empty {
                            let tint = (self.rand() & 15) as u8;
                            self.cells[idx] = Cell {
                                kind: Kind::Sand,
                                tint,
                            };
                        }
                    }
                    Material::Water => {
                        if self.cells[idx].kind == Kind::Empty {
                            let tint = (self.rand() & 15) as u8;
                            self.cells[idx] = Cell {
                                kind: Kind::Water,
                                tint,
                            };
                        }
                    }
                    Material::Wall => {
                        self.cells[idx] = Cell {
                            kind: Kind::Wall,
                            tint: 0,
                        };
                    }
                    Material::Eraser => {
                        self.cells[idx] = Cell::empty();
                    }
                }
            }
        }
    }

    fn swap_moved(&mut self, a: usize, b: usize) {
        self.cells.swap(a, b);
        self.moved[a] = true;
        self.moved[b] = true;
    }

    fn step(&mut self) {
        if self.w == 0 || self.h == 0 {
            return;
        }
        self.moved.fill(false);
        self.tick += 1;
        let w = self.w;
        for y in (0..self.h).rev() {
            let ltr = ((y as u64 + self.tick) & 1) == 0;
            for k in 0..w {
                let x = if ltr { k } else { w - 1 - k };
                let idx = y * w + x;
                if self.moved[idx] {
                    continue;
                }
                match self.cells[idx].kind {
                    Kind::Sand => self.step_sand(x, y, idx),
                    Kind::Water => self.step_water(x, y, idx),
                    _ => {}
                }
            }
        }
    }

    fn step_sand(&mut self, x: usize, y: usize, idx: usize) {
        let w = self.w;
        if y + 1 >= self.h {
            return;
        }
        let below = idx + w;
        let bk = self.cells[below].kind;
        if bk == Kind::Empty || bk == Kind::Water {
            self.swap_moved(idx, below);
            return;
        }
        let left_first = (self.rand() & 1) == 0;
        for pass in 0..2 {
            let dx: i32 = if (pass == 0) == left_first { -1 } else { 1 };
            let nx = x as i32 + dx;
            if nx < 0 || nx >= w as i32 {
                continue;
            }
            let diag = (below as i32 + dx) as usize;
            let dk = self.cells[diag].kind;
            if dk == Kind::Empty || dk == Kind::Water {
                self.swap_moved(idx, diag);
                return;
            }
        }
    }

    fn step_water(&mut self, x: usize, y: usize, idx: usize) {
        let w = self.w;
        let left_first = (self.rand() & 1) == 0;
        if y + 1 < self.h {
            let below = idx + w;
            if self.cells[below].kind == Kind::Empty {
                self.swap_moved(idx, below);
                return;
            }
            for pass in 0..2 {
                let dx: i32 = if (pass == 0) == left_first { -1 } else { 1 };
                let nx = x as i32 + dx;
                if nx < 0 || nx >= w as i32 {
                    continue;
                }
                let diag = (below as i32 + dx) as usize;
                if self.cells[diag].kind == Kind::Empty {
                    self.swap_moved(idx, diag);
                    return;
                }
            }
        }
        // 无法下落时向左右流动
        for pass in 0..2 {
            let dx: i32 = if (pass == 0) == left_first { -1 } else { 1 };
            let nx = x as i32 + dx;
            if nx < 0 || nx >= w as i32 {
                continue;
            }
            let side = (idx as i32 + dx) as usize;
            if self.cells[side].kind == Kind::Empty {
                self.swap_moved(idx, side);
                return;
            }
        }
    }

    fn counts(&self) -> (usize, usize) {
        let mut particles = 0usize;
        let mut walls = 0usize;
        for c in &self.cells {
            match c.kind {
                Kind::Sand | Kind::Water => particles += 1,
                Kind::Wall => walls += 1,
                Kind::Empty => {}
            }
        }
        (particles, walls)
    }
}

fn dims_from(cols: usize, rows: usize) -> (usize, usize) {
    let cols = cols.max(40);
    let rows = rows.max(18);
    // 半方块渲染：每个字符格容纳上下两个像素，纵向分辨率翻倍
    (cols - 2, (rows - 6) * 2)
}


fn pixel_color(cell: Cell, colors: &Colors) -> Rgb {
    match cell.kind {
        Kind::Empty => BG,
        Kind::Wall => colors.wall,
        Kind::Sand => colors.sand[(cell.tint as usize) & 15],
        Kind::Water => colors.water[(cell.tint as usize) & 15],
    }
}


fn variants(base: Rgb, dark: Rgb, light: Rgb) -> [Rgb; 16] {
    let mut arr = [base; 16];
    for (i, slot) in arr.iter_mut().enumerate() {
        let t = i as f32 / 15.0;
        *slot = if t < 0.5 {
            Rgb::mix(base, dark, (0.5 - t) * 0.85)
        } else {
            Rgb::mix(base, light, (t - 0.5) * 0.75)
        };
    }
    arr
}

struct Colors {
    accent: Rgb,
    mid: Rgb,
    dim: Rgb,
    wall: Rgb,
    sand: [Rgb; 16],
    water: [Rgb; 16],
}

impl Colors {
    fn new(palette: &Palette) -> Self {
        let accent = *palette.stops.last().unwrap_or(&WHITE);
        let low = palette.stops[0];
        let mid = palette.stops[palette.stops.len() / 2];
        let sand_base = Rgb::mix(mid, Rgb::new(236, 186, 96), 0.68);
        let water_base = Rgb::mix(accent, Rgb::new(74, 168, 255), 0.70);
        Self {
            accent,
            mid,
            dim: Rgb::new(112, 122, 146),
            wall: Rgb::mix(low, Rgb::new(132, 144, 166), 0.55),
            sand: variants(sand_base, low, Rgb::new(255, 236, 186)),
            water: variants(water_base, low, Rgb::new(198, 235, 255)),
        }
    }
}

struct DrawState<'a> {
    palette: &'a Palette,
    colors: &'a Colors,
    grid: &'a Grid,
    brush: (i32, i32),
    material: Material,
    paused: bool,
    time: f32,
}

fn draw(
    out: &mut impl Write,
    st: &DrawState,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    draw_sized(out, cols, tty_rows, st, force_clear)
}

fn draw_sized(
    out: &mut impl Write,
    cols: usize,
    tty_rows: usize,
    st: &DrawState,
    force_clear: bool,
) -> io::Result<()> {
    const MIN_COLS: usize = 40;
    const MIN_ROWS: usize = 18;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, st.palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(40);
    let rows = tty_rows.max(18);
    let inner_w = cols - 2;
    let content_top = 3usize;
    let content_rows = rows - 6;
    let legend_row = rows - 3;
    let footer_row = rows - 2;
    let phase_border = -st.time * 0.06;
    let c = st.colors;

    let mut buf: Vec<u8> = Vec::with_capacity(32768);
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
    let corner = color::gradient_cycle(st.palette.stops, phase_border);
    put_at(&mut buf, 0, 0, &format!("{}╔", fg(corner)));
    put_at(
        &mut buf,
        1,
        0,
        &gradient_rule_plain(cols - 2, '═', st.palette.stops, phase_border),
    );
    put_at(&mut buf, cols - 1, 0, &format!("{}╗", fg(corner)));
    put_at(&mut buf, 0, rows - 1, &format!("{}╚", fg(corner)));
    put_at(
        &mut buf,
        1,
        rows - 1,
        &gradient_rule_plain(cols - 2, '═', st.palette.stops, phase_border),
    );
    put_at(&mut buf, cols - 1, rows - 1, &format!("{}╝", fg(corner)));
    for y in 1..rows - 1 {
        let col = color::gradient_cycle(st.palette.stops, y as f32 / rows as f32 + phase_border);
        put_at(&mut buf, 0, y, &format!("{}║", fg(col)));
        put_at(&mut buf, cols - 1, y, &format!("{}║", fg(col)));
    }

    // 标题
    let title = " PHOSPHOR // 落沙沙盒 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(c.accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(c.mid), ver));
    }

    // 信息行
    let (particles, walls) = st.grid.counts();
    let left = format!(
        "材料：{} · 粒子 {} · 墙体 {}",
        st.material.label(),
        particles,
        walls
    );
    let right = if st.paused {
        "‖ 已暂停".to_string()
    } else {
        "● 模拟运行中".to_string()
    };
    let right_w = display_width(&right);
    let left_shown = truncate_width(&left, inner_w.saturating_sub(right_w + 4).max(1));
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), left_shown));
    if right_w + 2 < cols {
        put_at(
            &mut buf,
            cols - 2 - right_w,
            1,
            &format!("{}{}", fg(if st.paused { c.mid } else { c.accent }), right),
        );
    }
    let sep_color = Rgb::mix(c.mid, c.dim, 0.45);
    put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep_color), "─".repeat(inner_w)));

    // 像素网格：用半方块 ▀ 一格渲染上下两个像素，各自独立颜色
    let w = st.grid.w.min(inner_w);
    let h = st.grid.h.min(content_rows * 2);
    let cell_rows = h.div_ceil(2).min(content_rows);
    let brush_row = (st.brush.1 / 2) as usize;
    for r in 0..cell_rows {
        let y0 = r * 2;
        let y1 = y0 + 1;
        let mut line = String::with_capacity(w * 40);
        let mut cur_fg: Option<Rgb> = None;
        let mut cur_bg: Option<Rgb> = None;
        for x in 0..w {
            if st.brush.0 == x as i32 && brush_row == r {
                if cur_bg != Some(BG) {
                    line.push_str(&bg(BG));
                    cur_bg = Some(BG);
                }
                if cur_fg != Some(WHITE) {
                    line.push_str(&fg(WHITE));
                    cur_fg = Some(WHITE);
                }
                line.push('+');
                continue;
            }
            let top_cell = if y0 < h {
                st.grid.cells[y0 * st.grid.w + x]
            } else {
                Cell::empty()
            };
            let bottom_cell = if y1 < h {
                st.grid.cells[y1 * st.grid.w + x]
            } else {
                Cell::empty()
            };
            let top = pixel_color(top_cell, c);
            let bottom = pixel_color(bottom_cell, c);
            if top == BG && bottom == BG {
                if cur_bg != Some(BG) {
                    line.push_str(&bg(BG));
                    cur_bg = Some(BG);
                }
                line.push(' ');
                continue;
            }
            if cur_bg != Some(bottom) {
                line.push_str(&bg(bottom));
                cur_bg = Some(bottom);
            }
            if cur_fg != Some(top) {
                line.push_str(&fg(top));
                cur_fg = Some(top);
            }
            line.push('▀');
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // 材料栏：当前材料用高亮色，后面是切换提示与画笔坐标
    let active = format!(" 当前：{} ", st.material.label());
    let active_w = display_width(&active);
    let buttons_all = format!(
        " [1] 沙  [2] 水  [3] 墙  [4] 橡皮    Tab 换材料    画笔 @ ({},{})",
        st.brush.0.max(0),
        st.brush.1.max(0)
    );
    let buttons = truncate_width(&buttons_all, inner_w.saturating_sub(active_w + 2));
    put_at(
        &mut buf,
        2,
        legend_row,
        &format!("{}{}{}{}", fg(c.accent), active, fg(c.dim), buttons),
    );

    // 操作提示
    let hint =
        " Q / Esc 返回    左键拖拽 绘制    方向键/WASD 移动画笔    空格 落料    Tab 换材料    P 暂停    C 清空";
    let hint_shown = truncate_width(hint, inner_w.saturating_sub(2));
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(c.dim), hint_shown));

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

/// 运行落沙沙盒模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let _ = execute!(out, EnableMouseCapture);
    let result = run_inner(out, palette);
    let _ = execute!(out, DisableMouseCapture);
    result
}

fn run_inner(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let colors = Colors::new(palette);
    let mut viewport = terminal_cols_rows()?;
    let mut force_clear = true;
    let (gw, gh) = dims_from(viewport.0, viewport.1);
    let mut grid = Grid::new(gw, gh);
    let mut brush = (gw as i32 / 2, gh as i32 / 2);
    let mut material = Material::Sand;
    let mut paused = false;
    let mut acc = 0.0f32;
    let mut last = Instant::now();
    let started = Instant::now();

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
            let (nw, nh) = dims_from(viewport.0, viewport.1);
            if (nw, nh) != (grid.w, grid.h) {
                grid = grid.resized(nw, nh);
                brush.0 = brush.0.clamp(0, grid.w as i32 - 1);
                brush.1 = brush.1.clamp(0, grid.h as i32 - 1);
            }
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.12);
        last = Instant::now();
        if !paused {
            acc += dt;
            let mut steps = 0;
            while acc >= SIM_STEP && steps < 4 {
                grid.step();
                acc -= SIM_STEP;
                steps += 1;
            }
            if acc > SIM_STEP * 4.0 {
                acc = 0.0;
            }
        }
        let st = DrawState {
            palette,
            colors: &colors,
            grid: &grid,
            brush,
            material,
            paused,
            time: started.elapsed().as_secs_f32(),
        };
        draw(out, &st, viewport.0, viewport.1, force_clear)?;
        force_clear = false;

        if event::poll(Duration::from_millis(33))? {
            loop {
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => match key.code {
                        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => return Ok(()),
                        KeyCode::Char('1') => material = Material::Sand,
                        KeyCode::Char('2') => material = Material::Water,
                        KeyCode::Char('3') => material = Material::Wall,
                        KeyCode::Char('4') => material = Material::Eraser,
                        KeyCode::Tab | KeyCode::Enter => material = material.next(),
                        KeyCode::Char(' ') => {
                            grid.paint(brush.0, brush.1, material, BRUSH_RADIUS)
                        }
                        KeyCode::Char('p') | KeyCode::Char('P') => paused = !paused,
                        KeyCode::Char('c') | KeyCode::Char('C') => grid.clear(),
                        KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('k') => {
                            brush.1 = (brush.1 - 2).max(0);
                        }
                        KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('j') => {
                            brush.1 = (brush.1 + 2).min(grid.h as i32 - 1);
                        }
                        KeyCode::Left | KeyCode::Char('a') | KeyCode::Char('h') => {
                            brush.0 = (brush.0 - 1).max(0);
                        }
                        KeyCode::Right | KeyCode::Char('d') | KeyCode::Char('l') => {
                            brush.0 = (brush.0 + 1).min(grid.w as i32 - 1);
                        }
                        _ => {}
                    },
                    Event::Mouse(m) => {
                        let gx = m.column as i32 - 1;
                        let gy = (m.row as i32 - 3) * 2;
                        if gx >= 0 && gy >= 0 && gx < grid.w as i32 && gy < grid.h as i32 {
                            brush = (gx, gy);
                            match m.kind {
                                MouseEventKind::Down(MouseButton::Left)
                                | MouseEventKind::Drag(MouseButton::Left) => {
                                    grid.paint(gx, gy, material, BRUSH_RADIUS);
                                }
                                MouseEventKind::Down(MouseButton::Right)
                                | MouseEventKind::Drag(MouseButton::Right) => {
                                    grid.paint(gx, gy, Material::Eraser, BRUSH_RADIUS);
                                }
                                _ => {}
                            }
                        }
                    }
                    Event::Resize(c, r) => {
                        let next = ((c as usize).max(1), (r as usize).max(1));
                        if next != viewport {
                            viewport = next;
                            force_clear = true;
                            let (nw, nh) = dims_from(viewport.0, viewport.1);
                            if (nw, nh) != (grid.w, grid.h) {
                                grid = grid.resized(nw, nh);
                                brush.0 = brush.0.clamp(0, grid.w as i32 - 1);
                                brush.1 = brush.1.clamp(0, grid.h as i32 - 1);
                            }
                        }
                    }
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
    fn sand_falls_to_bottom() {
        let mut g = Grid::new(20, 10);
        g.clear();
        g.cells[5] = Cell {
            kind: Kind::Sand,
            tint: 1,
        };
        for _ in 0..30 {
            g.step();
        }
        let bottom = 9 * g.w + 5;
        assert_eq!(g.cells[bottom].kind, Kind::Sand);
    }

    #[test]
    fn wall_blocks_sand() {
        let mut g = Grid::new(20, 10);
        g.clear();
        // 整行墙封住，沙只能停在墙上方
        for x in 0..g.w {
            g.cells[4 * g.w + x] = Cell {
                kind: Kind::Wall,
                tint: 0,
            };
        }
        g.cells[2 * g.w + 5] = Cell {
            kind: Kind::Sand,
            tint: 0,
        };
        for _ in 0..30 {
            g.step();
        }
        assert_eq!(g.cells[3 * g.w + 5].kind, Kind::Sand);
        assert!(g.cells[5 * g.w..].iter().all(|c| c.kind != Kind::Sand));
    }

    #[test]
    fn sand_sinks_through_water() {
        let mut g = Grid::new(3, 3);
        g.clear();
        g.cells[2 * g.w] = Cell {
            kind: Kind::Wall,
            tint: 0,
        };
        g.cells[2 * g.w + 2] = Cell {
            kind: Kind::Wall,
            tint: 0,
        };
        g.cells[2 * g.w + 1] = Cell {
            kind: Kind::Water,
            tint: 0,
        };
        g.cells[g.w + 1] = Cell {
            kind: Kind::Sand,
            tint: 0,
        };
        g.step();
        assert_eq!(g.cells[2 * g.w + 1].kind, Kind::Sand);
        assert_eq!(g.cells[g.w + 1].kind, Kind::Water);
    }

    #[test]
    fn water_spreads_along_floor() {
        let mut g = Grid::new(20, 10);
        g.clear();
        // 一列水落到地面后会向两侧摊开，水量守恒
        for y in 5..10 {
            g.cells[y * g.w + 10] = Cell {
                kind: Kind::Water,
                tint: 0,
            };
        }
        for _ in 0..60 {
            g.step();
        }
        let count = g.cells.iter().filter(|c| c.kind == Kind::Water).count();
        assert_eq!(count, 5);
        let min_x = (0..g.w)
            .filter(|&x| (0..g.h).any(|y| g.cells[y * g.w + x].kind == Kind::Water))
            .min()
            .unwrap();
        let max_x = (0..g.w)
            .filter(|&x| (0..g.h).any(|y| g.cells[y * g.w + x].kind == Kind::Water))
            .max()
            .unwrap();
        assert!(max_x - min_x >= 1, "water did not spread: {min_x}..{max_x}");
    }

    #[test]
    fn eraser_clears_particles_and_draws_respect_walls() {
        let mut g = Grid::new(30, 15);
        g.clear();
        g.paint(10, 5, Material::Wall, 2);
        assert_eq!(g.cells[5 * g.w + 10].kind, Kind::Wall);
        g.paint(10, 5, Material::Sand, 2);
        // 沙不会覆盖已有墙体
        assert_eq!(g.cells[5 * g.w + 10].kind, Kind::Wall);
        g.paint(10, 5, Material::Eraser, 2);
        assert_eq!(g.cells[5 * g.w + 10].kind, Kind::Empty);
    }

    #[test]
    fn renders_seeded_scene_without_panicking() {
        let palette = &color::PALETTES[2];
        let colors = Colors::new(palette);
        for (cols, rows) in [(40usize, 18usize), (100, 30), (180, 48)] {
            let (gw, gh) = dims_from(cols, rows);
            let grid = Grid::new(gw, gh);
            let st = DrawState {
                palette,
                colors: &colors,
                grid: &grid,
                brush: (gw as i32 / 2, gh as i32 / 2),
                material: Material::Sand,
                paused: false,
                time: 1.0,
            };
            let mut out = Vec::new();
            draw_sized(&mut out, cols, rows, &st, false).unwrap();
            let text = String::from_utf8_lossy(&out);
            assert!(text.contains("PHOSPHOR // 落沙沙盒"));
            assert!(text.contains('▀'), "no half-block pixels rendered");
            assert!(text.contains("[48;2;"), "no per-pixel background color");
            assert!(text.contains("\x1b[?2026h"));
            assert!(text.contains("\x1b[?2026l"));
        }
    }
}