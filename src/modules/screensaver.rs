//! 闲置屏保 / 模块轮播：依次展示赛博之眼、曲速星环、3D 线框、数字雨，任意键返回菜单。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::audio;
use crate::color::{Palette, Rgb};
use crate::ui::{
    draw_too_small, display_width, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::{braille_colored_lines, Canvas, BG};
use super::split_view::{draw_eye, draw_warp, draw_wireframe};

const MIN_COLS: usize = 44;
const MIN_ROWS: usize = 14;
const SCENE_SECS: f32 = 9.0;
const WHITE: Rgb = Rgb::new(240, 248, 255);

const SCENES: [&str; 4] = ["赛博之眼", "曲速星环", "3D 线框", "数字雨"];

#[derive(Clone)]
struct SsState {
    scene: usize,
    scene_time: f32,
    total_time: f32,
    audio: f32,
}

impl SsState {
    fn new() -> Self {
        Self {
            scene: 0,
            scene_time: 0.0,
            total_time: 0.0,
            audio: 0.0,
        }
    }

    fn tick(&mut self, dt: f32) {
        self.total_time += dt;
        self.scene_time += dt;
        while self.scene_time >= SCENE_SECS {
            self.scene_time -= SCENE_SECS;
            self.scene = (self.scene + 1) % SCENES.len();
        }
    }
}

fn draw_matrix(
    buf: &mut Vec<u8>,
    x: usize,
    y: usize,
    iw: usize,
    ih: usize,
    palette: &Palette,
    t: f32,
) {
    if iw == 0 || ih == 0 {
        return;
    }
    const GLYPHS: &[char] = &[
        '0', '1', '7', 'ｱ', 'ｲ', 'ｳ', 'ｴ', 'ｵ', 'ｶ', 'ｷ', 'ｸ', 'ｹ', 'ｺ', 'ｻ', 'ｼ', 'ｽ', 'ｾ', 'ｿ', 'ﾀ', 'ﾂ',
        'ﾃ', 'ﾅ', 'ﾆ', 'ﾇ', 'ﾈ', 'ﾊ', 'ﾋ', 'ﾎ', 'ﾏ', 'ﾐ', 'ﾑ', 'ﾒ', 'ﾓ', 'ﾔ', 'ﾕ', 'ﾖ', 'ﾗ', 'ﾘ', 'ﾙ', 'ﾚ',
        'ﾛ', 'ﾜ', 'ﾝ', ':', '=', '*', '+', '-',
    ];
    let accent = palette.stops[palette.stops.len() / 2];
    let bright = palette.stops[palette.stops.len() - 1];
    for row in 0..ih {
        let mut line = String::with_capacity(iw * 20);
        for col in 0..iw {
            let h = (col as u32).wrapping_mul(0x9E37_79B1) ^ 0x85EB_CA77;
            let speed = 2.6 + (h % 100) as f32 / 100.0 * 5.0;
            let span = (ih as f32 + 10.0).max(1.0);
            let head = (t * speed + (h % 97) as f32 * 0.61) % span - 5.0;
            let d = head - row as f32;
            if d >= 0.0 && d < 9.0 {
                let idx = ((col as u32 * 31 + row as u32 * 17 + (t * speed) as u32) % GLYPHS.len() as u32) as usize;
                let ch = GLYPHS[idx];
                let col_rgb = if d < 0.8 {
                    Rgb::mix(bright, WHITE, 0.7)
                } else {
                    Rgb::mix(accent, BG, (d / 9.0 * 0.78).clamp(0.0, 0.78))
                };
                line.push_str(&format!("\x1b[38;2;{};{};{}m{}", col_rgb.r, col_rgb.g, col_rgb.b, ch));
            } else {
                line.push(' ');
            }
        }
        line.push_str("\x1b[0m");
        put_at(buf, x, y + row, &line);
    }
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    st: &SsState,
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
    let accent = palette.stops[palette.stops.len() / 2];
    let mid = palette.stops[palette.stops.len() / 3];
    let dim = Rgb::mix(palette.stops[0], BG, 0.35);
    let phase = -st.total_time * 0.06;
    let title = " PHOSPHOR // 屏保轮播 ";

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

    // 顶部标题 + 流光分隔线
    put_at(&mut buf, 2, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 2 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }
    put_at(&mut buf, 1, 1, &gradient_rule_plain(inner_w, '─', palette.stops, phase));

    let content_y = 2usize;
    let content_h = rows.saturating_sub(4);
    let cw = inner_w;
    let ch = content_h;
    let scene = st.scene % SCENES.len();
    match scene {
        0 => {
            let mut canvas = Canvas::new(cw * 2, ch * 4);
            draw_eye(&mut canvas, palette, st.total_time, st.audio);
            let lines = braille_colored_lines(&canvas.px, cw * 2, ch * 4);
            for (r, line) in lines.iter().enumerate() {
                put_at(&mut buf, 1, content_y + r, line);
            }
        }
        1 => {
            let mut canvas = Canvas::new(cw * 2, ch * 4);
            draw_warp(&mut canvas, palette, st.total_time, st.audio);
            let lines = braille_colored_lines(&canvas.px, cw * 2, ch * 4);
            for (r, line) in lines.iter().enumerate() {
                put_at(&mut buf, 1, content_y + r, line);
            }
        }
        2 => {
            let mut canvas = Canvas::new(cw * 2, ch * 4);
            // 线框放到画面中央，留出一点边距
            let (pw, ph) = (canvas.w, canvas.h);
            let mut inner = Canvas::new(pw, ph);
            draw_wireframe(&mut inner, palette, st.total_time);
            canvas.px = inner.px;
            let lines = braille_colored_lines(&canvas.px, cw * 2, ch * 4);
            for (r, line) in lines.iter().enumerate() {
                put_at(&mut buf, 1, content_y + r, line);
            }
        }
        _ => draw_matrix(&mut buf, 1, content_y, cw, ch, palette, st.total_time),
    }

    // 底部：场景进度 + 提示
    let footer_y = rows - 2;
    put_at(&mut buf, 1, footer_y, &gradient_rule_plain(inner_w, '─', palette.stops, phase + 0.2));
    let dots: String = (0..SCENES.len())
        .map(|i| if i == scene { "● " } else { "○ " })
        .collect();
    let remain = (SCENE_SECS - st.scene_time).max(0.0);
    let left = format!(
        " {}{} · 下一幕：{} · {:.1}s",
        dots,
        SCENES[scene],
        SCENES[(scene + 1) % SCENES.len()],
        remain
    );
    let right = " 任意按键返回菜单 ";
    let right_w = display_width(right);
    let left_shown = truncate_width(&left, inner_w.saturating_sub(right_w + 2).max(1));
    put_at(&mut buf, 1, rows - 1, &format!("{}{}", fg(accent), left_shown));
    if right_w + 1 < cols {
        put_at(
            &mut buf,
            cols - 1 - right_w,
            rows - 1,
            &format!("{}{}", fg(dim), right),
        );
    }

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

/// 运行闲置屏保轮播：任意按键或点击返回。
pub fn run(out: &mut impl Write, palette: &Palette, spectrum: &audio::Spectrum) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut st = SsState::new();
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
        st.tick(dt);
        let snap = spectrum.snapshot();
        let target = (snap.rms * 3.0 + snap.bars.iter().sum::<f32>() / 4.0).clamp(0.0, 1.0);
        st.audio = st.audio * 0.88 + target * 0.12;
        draw_frame(out, palette, &st, viewport.0, viewport.1, force_clear)?;
        force_clear = false;

        if event::poll(Duration::from_millis(33))? {
            loop {
                match event::read()? {
                    Event::Key(k) if k.kind == KeyEventKind::Press => {
                        let _ = k.code;
                        return Ok(());
                    }
                    Event::Mouse(_) => return Ok(()),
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
    fn tick_rotates_scenes_after_duration() {
        let mut st = SsState::new();
        st.tick(SCENE_SECS - 0.1);
        assert_eq!(st.scene, 0);
        st.tick(0.2);
        assert_eq!(st.scene, 1);
        st.tick(SCENE_SECS);
        assert_eq!(st.scene, 2);
        st.tick(SCENE_SECS * 2.0);
        assert_eq!(st.scene, 0);
    }

    #[test]
    fn draw_frame_renders_every_scene_and_tiny_window() {
        let pal = &PALETTES[1];
        let mut st = SsState::new();
        for scene in 0..4 {
            st.scene = scene;
            st.total_time = 1.0 + scene as f32;
            let mut out = Vec::new();
            draw_frame(&mut out, pal, &st, 100, 30, true).unwrap();
            let text = String::from_utf8_lossy(&out);
            assert!(text.contains("PHOSPHOR // 屏保轮播"));
            assert!(text.contains(SCENES[scene]), "scene {} label missing", scene);
            assert!(text.contains("任意按键返回菜单"));
        }
        let mut tiny = Vec::new();
        draw_frame(&mut tiny, pal, &st, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }

    #[test]
    fn matrix_scene_produces_colored_rows() {
        let pal = &PALETTES[0];
        let st = SsState {
            scene: 3,
            scene_time: 1.0,
            total_time: 3.0,
            audio: 0.0,
        };
        let mut out = Vec::new();
        draw_frame(&mut out, pal, &st, 80, 24, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("数字雨"));
        assert!(text.matches("\x1b[38;2;").count() > 20);
    }
}