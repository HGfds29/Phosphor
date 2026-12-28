//! 图片转终端艺术：本地图片浏览器 + Braille 点阵抖动/配色映射 + 逐行扫描生成动画。

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};
use image::DynamicImage;

use crate::color::{self, gradient_cycle, Palette, Rgb};
use crate::ui::{
    draw_too_small, display_width, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::{braille_colored_lines, Canvas, BG};

const MIN_COLS: usize = 44;
const MIN_ROWS: usize = 16;
const REVEAL_SECS: f32 = 1.15;
const WHITE: Rgb = Rgb::new(240, 248, 255);

fn is_image_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "gif" | "ico" | "tif" | "tiff" | "pnm" | "qoi"
    )
}

#[derive(Clone, Debug)]
struct Entry {
    path: PathBuf,
    name: String,
    is_dir: bool,
}

fn read_dir_entries(dir: &Path) -> Vec<Entry> {
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    if let Some(parent) = dir.parent() {
        dirs.push(Entry {
            path: parent.to_path_buf(),
            name: "..".into(),
            is_dir: true,
        });
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return dirs;
    };
    for ent in rd.flatten() {
        let path = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let is_dir = path.is_dir();
        if is_dir {
            dirs.push(Entry { path, name, is_dir });
        } else if is_image_file(&path) {
            files.push(Entry { path, name, is_dir });
        }
    }
    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    dirs.extend(files);
    dirs
}

fn pictures_dir() -> Option<PathBuf> {
    for var in ["USERPROFILE", "HOME"] {
        if let Ok(home) = std::env::var(var) {
            for sub in ["Pictures", "图片"] {
                let p = PathBuf::from(&home).join(sub);
                if p.is_dir() {
                    return Some(p);
                }
            }
        }
    }
    None
}

struct ArtFrame {
    w: usize,
    h: usize,
    dots: Vec<bool>,
    colors: Vec<Rgb>,
}

impl ArtFrame {
    fn lit_count(&self) -> usize {
        self.dots.iter().filter(|&&b| b).count()
    }
}

fn prepare_art(
    img: &DynamicImage,
    pw: usize,
    ph: usize,
    dither: bool,
    recolor: bool,
    palette: &Palette,
) -> ArtFrame {
    if pw == 0 || ph == 0 {
        return ArtFrame {
            w: 0,
            h: 0,
            dots: Vec::new(),
            colors: Vec::new(),
        };
    }
    let (sw, sh) = (img.width().max(1), img.height().max(1));
    let scale = (pw as f32 / sw as f32).min(ph as f32 / sh as f32);
    let aw = ((sw as f32 * scale).round() as usize).clamp(1, pw);
    let ah = ((sh as f32 * scale).round() as usize).clamp(1, ph);
    let resized = img.resize_exact(aw as u32, ah as u32, image::imageops::FilterType::Triangle);
    let rgb = resized.to_rgb8();
    let mut lum_buf = vec![0.0f32; aw * ah];
    let mut src_colors = Vec::with_capacity(aw * ah);
    for y in 0..ah {
        for x in 0..aw {
            let p = rgb.get_pixel(x as u32, y as u32);
            let l = (0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32) / 255.0;
            lum_buf[y * aw + x] = l;
            src_colors.push(Rgb::new(p[0], p[1], p[2]));
        }
    }
    if dither {
        for y in 0..ah {
            for x in 0..aw {
                let idx = y * aw + x;
                let old = lum_buf[idx];
                let new = if old >= 0.5 { 1.0 } else { 0.0 };
                let err = old - new;
                lum_buf[idx] = new;
                let mut spread = |dx: isize, dy: isize, k: f32| {
                    let nx = x as isize + dx;
                    let ny = y as isize + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < aw && (ny as usize) < ah {
                        lum_buf[ny as usize * aw + nx as usize] += err * k;
                    }
                };
                spread(1, 0, 7.0 / 16.0);
                spread(-1, 1, 3.0 / 16.0);
                spread(0, 1, 5.0 / 16.0);
                spread(1, 1, 1.0 / 16.0);
            }
        }
    }
    let mut dots = Vec::with_capacity(aw * ah);
    let mut colors = Vec::with_capacity(aw * ah);
    for i in 0..aw * ah {
        let l = lum_buf[i].clamp(0.0, 1.0);
        dots.push(l >= 0.5);
        let c = if recolor {
            gradient_cycle(palette.stops, 0.08 + l * 0.92)
        } else {
            let s = src_colors[i];
            Rgb::new(
                (s.r as u16 + 28).min(255) as u8,
                (s.g as u16 + 28).min(255) as u8,
                (s.b as u16 + 28).min(255) as u8,
            )
        };
        colors.push(c);
    }
    ArtFrame {
        w: aw,
        h: ah,
        dots,
        colors,
    }
}

struct ArtState {
    img: DynamicImage,
    path: PathBuf,
    dither: bool,
    recolor: bool,
    frame: ArtFrame,
    reveal_start: f32,
    last_pw: usize,
    last_ph: usize,
}

impl ArtState {
    fn new(img: DynamicImage, path: PathBuf, _palette: &Palette, time: f32) -> Self {
        Self {
            img,
            path,
            dither: true,
            recolor: false,
            frame: ArtFrame {
                w: 0,
                h: 0,
                dots: Vec::new(),
                colors: Vec::new(),
            },
            reveal_start: time,
            last_pw: 0,
            last_ph: 0,
        }
    }

    fn ensure_frame(&mut self, pw: usize, ph: usize, palette: &Palette) {
        if pw != self.last_pw || ph != self.last_ph {
            self.frame = prepare_art(&self.img, pw, ph, self.dither, self.recolor, palette);
            self.last_pw = pw;
            self.last_ph = ph;
        }
    }

    fn rebuild(&mut self, palette: &Palette) {
        self.frame = prepare_art(
            &self.img,
            self.last_pw.max(1),
            self.last_ph.max(1),
            self.dither,
            self.recolor,
            palette,
        );
    }
}

struct Browser {
    dir: PathBuf,
    entries: Vec<Entry>,
    selected: usize,
    scroll: usize,
    message: String,
}

impl Browser {
    fn new(dir: PathBuf) -> Self {
        let entries = read_dir_entries(&dir);
        let message = if entries.iter().any(|e| !e.is_dir) {
            String::new()
        } else {
            "当前目录没有图片：用方向键进子目录，或按 P 跳到系统图片文件夹".to_string()
        };
        Self {
            dir,
            entries,
            selected: 0,
            scroll: 0,
            message,
        }
    }

    fn enter(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.entries = read_dir_entries(&self.dir);
        self.selected = 0;
        self.scroll = 0;
        self.message.clear();
    }

    fn move_sel(&mut self, delta: isize, visible: usize) {
        if self.entries.is_empty() {
            return;
        }
        let n = self.entries.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(n)) as usize;
        if visible > 0 {
            if self.selected < self.scroll {
                self.scroll = self.selected;
            } else if self.selected >= self.scroll + visible {
                self.scroll = self.selected + 1 - visible;
            }
        }
    }

    fn go_parent(&mut self) {
        if let Some(p) = self.dir.parent() {
            let p = p.to_path_buf();
            self.enter(p);
        }
    }
}

enum View {
    Browser(Browser),
    Art(ArtState),
}

struct Ui {
    view: View,
    time: f32,
}

impl Ui {
    fn new() -> Self {
        let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            view: View::Browser(Browser::new(dir)),
            time: 0.0,
        }
    }

    fn canvas_dims(cols: usize, rows: usize) -> (usize, usize) {
        let cw = cols.saturating_sub(2).max(1);
        let ch = rows.saturating_sub(6).max(1);
        (cw * 2, ch * 4)
    }
}

fn load_image(path: &Path) -> Result<DynamicImage, String> {
    image::open(path)
        .map_err(|e| format!("读取图片失败：{e}"))
        .and_then(|img| {
            if img.width() == 0 || img.height() == 0 {
                Err("图片尺寸为 0".into())
            } else {
                Ok(img)
            }
        })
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
    let title = " PHOSPHOR // 图片转终端艺术 ";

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

    match &ui.view {
        View::Browser(b) => {
            let left = format!(
                "图片浏览器 · {} 项 · {}",
                b.entries.len(),
                b.dir.display()
            );
            let left_shown = truncate_width(&left, inner_w.saturating_sub(4));
            put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), left_shown));
            let sep = Rgb::mix(mid, dim, 0.45);
            put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep), "─".repeat(inner_w)));

            let list_h = content_rows;
            let mut y = content_top;
            if b.entries.is_empty() {
                put_at(
                    &mut buf,
                    2,
                    content_top,
                    &format!("{}{}", fg(dim), "（空目录）"),
                );
            } else {
                let start = b.scroll.min(b.entries.len().saturating_sub(1));
                for (i, ent) in b.entries.iter().enumerate().skip(start).take(list_h) {
                    let selected = i == b.selected;
                    let icon = if ent.is_dir { "▸ " } else { "▣ " };
                    let suffix = if ent.is_dir { "/" } else { "" };
                    let marker = if selected { "▶ " } else { "  " };
                    let line = truncate_width(
                        &format!("{marker}{icon}{}{suffix}", ent.name),
                        inner_w.saturating_sub(4),
                    );
                    let col = if selected {
                        accent
                    } else if ent.is_dir {
                        mid
                    } else {
                        WHITE
                    };
                    put_at(&mut buf, 2, y, &format!("{}{}", fg(col), line));
                    y += 1;
                }
            }
            let msg = if b.message.is_empty() {
                String::new()
            } else {
                format!(" {}", b.message)
            };
            let msg_shown = truncate_width(&msg, inner_w.saturating_sub(2));
            put_at(&mut buf, 2, rows - 3, &format!("{}{}", fg(accent), msg_shown));
            let hint = " ↑↓ 选择   Enter 进入目录/打开图片   Backspace 上级   P 系统图片   Q/Esc 退出";
            put_at(
                &mut buf,
                2,
                rows - 2,
                &format!("{}{}", fg(dim), truncate_width(hint, inner_w.saturating_sub(2))),
            );
        }
        View::Art(art) => {
            let fname = art
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| art.path.display().to_string());
            let left = format!(
                "{} · {}×{} → {}×{} 点阵 · 抖动{} · 配色{}",
                fname,
                art.img.width(),
                art.img.height(),
                art.frame.w,
                art.frame.h,
                if art.dither { "开" } else { "关" },
                if art.recolor { "映射" } else { "原图" }
            );
            let elapsed = (ui.time - art.reveal_start).max(0.0);
            let reveal_rows = ((elapsed / REVEAL_SECS).clamp(0.0, 1.0) * art.frame.h as f32).ceil() as usize;
            let scanning = reveal_rows < art.frame.h;
            let right = if scanning {
                format!("扫描生成 {}/{} 行", reveal_rows, art.frame.h)
            } else {
                "生成完成".to_string()
            };
            let right_w = display_width(&right);
            let left_shown = truncate_width(&left, inner_w.saturating_sub(right_w + 4).max(1));
            put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), left_shown));
            if right_w + 2 < cols {
                put_at(
                    &mut buf,
                    cols - 2 - right_w,
                    1,
                    &format!("{}{}", fg(if scanning { accent } else { dim }), right),
                );
            }
            let sep = Rgb::mix(mid, dim, 0.45);
            put_at(&mut buf, 1, 2, &format!("{}{}", fg(sep), "─".repeat(inner_w)));

            let cw = inner_w;
            let ch = content_rows;
            let pw = cw * 2;
            let ph = ch * 4;
            let mut canvas = Canvas::new(pw, ph);
            let ox = pw.saturating_sub(art.frame.w) / 2;
            let oy = ph.saturating_sub(art.frame.h) / 2;
            let show_h = reveal_rows.min(art.frame.h);
            for y in 0..show_h {
                for x in 0..art.frame.w {
                    let i = y * art.frame.w + x;
                    if art.frame.dots[i] {
                        canvas.add_px(
                            (ox + x) as i32,
                            (oy + y) as i32,
                            art.frame.colors[i],
                            1.0,
                        );
                    }
                }
            }
            if scanning && art.frame.h > 0 {
                let sy = oy + show_h.min(art.frame.h - 1);
                let glint = Rgb::mix(gradient_cycle(palette.stops, ui.time * 0.8), WHITE, 0.5);
                let x0 = ox.saturating_sub(2);
                let x1 = (ox + art.frame.w + 2).min(pw.saturating_sub(1));
                for xx in x0..=x1 {
                    canvas.add_px(xx as i32, sy as i32, glint, 0.85);
                    if sy > 0 {
                        canvas.add_px(xx as i32, sy as i32 - 1, glint, 0.25);
                    }
                }
            }
            let lines = braille_colored_lines(&canvas.px, pw, ph);
            for (r, line) in lines.iter().enumerate() {
                put_at(&mut buf, 1, content_top + r, line);
            }

            let hint = " D 抖动   C 配色映射   R 重播扫描   Backspace 返回列表   Q/Esc 退出";
            put_at(
                &mut buf,
                2,
                rows - 2,
                &format!("{}{}", fg(dim), truncate_width(hint, inner_w.saturating_sub(2))),
            );
            put_at(
                &mut buf,
                2,
                rows - 3,
                &format!(
                    "{}{}",
                    fg(accent),
                    truncate_width(
                        &format!(" 逐行扫描生成中 · 点亮 {} 个 Braille 像素", art.frame.lit_count()),
                        inner_w.saturating_sub(2)
                    )
                ),
            );
        }
    }

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

/// 运行图片转终端艺术模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut ui = Ui::new();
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
        ui.time += dt;
        if let View::Art(art) = &mut ui.view {
            let (pw, ph) = Ui::canvas_dims(viewport.0, viewport.1);
            art.ensure_frame(pw, ph, palette);
        }
        draw_frame(out, palette, &ui, viewport.0, viewport.1, force_clear)?;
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
                    Event::Key(key) if key.kind == KeyEventKind::Press => {
                        if matches!(key.code, KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q')) {
                            return Ok(());
                        }
                        let visible = viewport.1.saturating_sub(6).max(1);
                        match &mut ui.view {
                            View::Browser(b) => match key.code {
                                KeyCode::Up | KeyCode::Char('w') | KeyCode::Char('k') => {
                                    b.move_sel(-1, visible)
                                }
                                KeyCode::Down | KeyCode::Char('s') | KeyCode::Char('j') => {
                                    b.move_sel(1, visible)
                                }
                                KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => {
                                    b.go_parent();
                                }
                                KeyCode::Char('p') | KeyCode::Char('P') => {
                                    if let Some(p) = pictures_dir() {
                                        b.enter(p);
                                    } else {
                                        b.message = "没有找到系统图片文件夹".into();
                                    }
                                }
                                KeyCode::Enter => {
                                    if let Some(ent) = b.entries.get(b.selected).cloned() {
                                        if ent.is_dir {
                                            b.enter(ent.path);
                                        } else {
                                            match load_image(&ent.path) {
                                                Ok(img) => {
                                                    let mut art = ArtState::new(
                                                        img,
                                                        ent.path,
                                                        palette,
                                                        ui.time,
                                                    );
                                                    let (pw, ph) =
                                                        Ui::canvas_dims(viewport.0, viewport.1);
                                                    art.ensure_frame(pw, ph, palette);
                                                    ui.view = View::Art(art);
                                                    force_clear = true;
                                                }
                                                Err(e) => b.message = e,
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            },
                            View::Art(art) => match key.code {
                                KeyCode::Char('d') | KeyCode::Char('D') => {
                                    art.dither = !art.dither;
                                    art.rebuild(palette);
                                    force_clear = true;
                                }
                                KeyCode::Char('c') | KeyCode::Char('C') => {
                                    art.recolor = !art.recolor;
                                    art.rebuild(palette);
                                    force_clear = true;
                                }
                                KeyCode::Char('r') | KeyCode::Char('R') => {
                                    art.reveal_start = ui.time;
                                }
                                KeyCode::Left | KeyCode::Backspace | KeyCode::Char('h') => {
                                    if let View::Art(a) = std::mem::replace(
                                        &mut ui.view,
                                        View::Browser(Browser::new(PathBuf::from("."))),
                                    ) {
                                        let dir = a
                                            .path
                                            .parent()
                                            .map(Path::to_path_buf)
                                            .unwrap_or_else(|| PathBuf::from("."));
                                        ui.view = View::Browser(Browser::new(dir));
                                    }
                                    force_clear = true;
                                }
                                _ => {}
                            },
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
    use crate::color::PALETTES;
    use image::{ImageBuffer, Rgb as ImgRgb};
    use std::io::Cursor;

    fn gradient_png() -> DynamicImage {
        let img: ImageBuffer<ImgRgb<u8>, Vec<u8>> = ImageBuffer::from_fn(64, 32, |x, y| {
            ImgRgb([(x * 4) as u8, (y * 8) as u8, 200])
        });
        let mut bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        image::load_from_memory(&bytes).unwrap()
    }

    #[test]
    fn image_extension_filter_works() {
        assert!(is_image_file(Path::new("a.PNG")));
        assert!(is_image_file(Path::new("photo.jpeg")));
        assert!(is_image_file(Path::new("cover.webp")));
        assert!(!is_image_file(Path::new("readme.txt")));
        assert!(!is_image_file(Path::new("music.mp3")));
        assert!(!is_image_file(Path::new("no_ext")));
    }

    #[test]
    fn prepare_art_preserves_aspect_and_draws_dots() {
        let img = gradient_png();
        let pal = &PALETTES[1];
        let frame = prepare_art(&img, 100, 80, true, false, pal);
        assert!(frame.w <= 100 && frame.h <= 80);
        assert!(frame.w >= 90 && frame.h >= 45, "w={} h={}", frame.w, frame.h);
        assert!(frame.lit_count() > 10);
        // 原图模式保留彩色像素
        let colored = frame
            .colors
            .iter()
            .filter(|c| c.b > c.r || c.g > c.r)
            .count();
        assert!(colored > 0);
        let mapped = prepare_art(&img, 100, 80, true, true, pal);
        assert_eq!(mapped.w, frame.w);
        assert_eq!(mapped.lit_count(), frame.lit_count());
    }

    #[test]
    fn dither_changes_threshold_pattern() {
        let img: ImageBuffer<ImgRgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(32, 32, |_, _| ImgRgb([120, 120, 120]));
        let dynimg = DynamicImage::ImageRgb8(img);
        let pal = &PALETTES[0];
        let no_dither = prepare_art(&dynimg, 32, 32, false, false, pal);
        let dithered = prepare_art(&dynimg, 32, 32, true, false, pal);
        // 均匀灰度 120/255 < 0.5，无抖动全灭；抖动会在误差扩散后点亮部分点
        assert_eq!(no_dither.lit_count(), 0);
        assert!(dithered.lit_count() > 0);
    }

    #[test]
    fn browser_lists_image_files_only_and_handles_empty() {
        let dir = std::env::temp_dir().join(format!(
            "phosphor_img_art_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "x").unwrap();
        fs::write(dir.join("b.png"), "not really png").unwrap();
        let entries = read_dir_entries(&dir);
        assert!(entries.iter().any(|e| e.name == "b.png"));
        assert!(!entries.iter().any(|e| e.name == "a.txt"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn draw_frame_renders_browser_art_and_tiny() {
        let pal = &PALETTES[4];
        let mut ui = Ui::new();
        let mut out = Vec::new();
        draw_frame(&mut out, pal, &ui, 100, 30, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("图片转终端艺术"));
        assert!(text.contains("图片浏览器"));

        let img = gradient_png();
        let mut art = ArtState::new(img, PathBuf::from("test.png"), pal, 0.0);
        art.ensure_frame(196, 96, pal);
        ui.view = View::Art(art);
        ui.time = 2.0;
        let mut out2 = Vec::new();
        draw_frame(&mut out2, pal, &ui, 100, 30, true).unwrap();
        let text2 = String::from_utf8_lossy(&out2);
        assert!(text2.contains("生成完成"));
        assert!(text2.contains("Braille 像素"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, pal, &ui, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}