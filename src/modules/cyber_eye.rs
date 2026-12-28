//! 赛博之眼：8 瓣点阵虹膜、机械瞳孔与 HUD 遥测的赛博义眼模块。
//!
//! 几何来自点阵虹膜公式：
//! - 8 瓣花瓣轮廓（|cos(4φ)| 调制极径）；
//! - 瞳孔随低音收缩、虹膜随频谱起伏；
//! - 原版的数字棋盘格纹理用 Braille 点阵重绘，并叠加机械镜头环、扫描线、故障切片与两侧 HUD。
//!
//! 操作：空格暂停，H 切换 HUD，Q / Esc 返回菜单。

use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::audio::{self, AudioSnapshot, FINE_BANDS};
use crate::color::{self, Palette, Rgb};
use crate::smtc::{self, NowPlaying, PlaybackState};
use crate::ui::{
    display_width, draw_too_small, fg, gradient_rule_plain, put_at, queue_clear_screen,
    terminal_cols_rows, truncate_width,
};

use super::braille::{render_braille, Canvas, BG};

const WHITE: Rgb = Rgb::new(244, 248, 255);

/// 虹膜花瓣数量
const PETALS: f32 = 8.0;
/// 基础瞳孔半径（归一化坐标）
const PUPIL: f32 = 0.32;
/// 基础虹膜旋转速度 rad/s
const SPIN: f32 = 0.14;
/// 瞳孔半径的上下限
const PUPIL_MIN: f32 = 0.21;
const PUPIL_MAX: f32 = 0.36;
/// 瞳孔收缩/放大的时间常数（秒）：收缩稍快、放大更慢，像真实瞳孔的呼吸
const PUPIL_SHRINK_TAU: f32 = 0.55;
const PUPIL_GROW_TAU: f32 = 0.95;
/// 节拍触发条件：低音比上一帧抬升超过阈值、低音本身够响、且距上次触发已过冷却时间
const BEAT_RISE: f32 = 0.08;
const BEAT_FLOOR: f32 = 0.18;
const BEAT_COOLDOWN: f32 = 0.65;
/// 眼球外边界与眼白外边界
const EYE_EDGE: f32 = 0.90;
const SCLERA_EDGE: f32 = 0.85;

/// 计算给定极角下的虹膜花瓣极径（与原 Python 公式一致）
fn petal(phi: f32) -> f32 {
    let c = (PETALS * phi * 0.5).cos().abs();
    0.14 + 0.74 * c.powf(0.75) - 0.17 * c.powf(18.0)
}

struct Anim {
    clock: f32,
    spin: f32,
    bass: f32,
    energy: f32,
    prev_bass: f32,
    beat: f32,
    /// 当前平滑后的瞳孔半径（归一化坐标），只缓慢呼吸，不随节拍瞬跳
    pupil_r: f32,
    /// 距离上一次节拍触发过了多久（秒），用于冷却防连击
    since_beat: f32,
    paused: bool,
    hud: bool,
}

impl Anim {
    fn new() -> Self {
        Self {
            clock: 0.0,
            spin: 0.0,
            bass: 0.0,
            energy: 0.0,
            prev_bass: 0.0,
            beat: 0.0,
            pupil_r: PUPIL,
            since_beat: 99.0,
            paused: false,
            hud: true,
        }
    }

    /// 推进一帧动画：平滑低音/能量、冷却节拍，以及让瞳孔半径缓慢跟随
    fn tick(&mut self, snap: &AudioSnapshot, dt: f32) {
        let bass = avg_band(&snap.fine, 0, 8);
        let energy = avg_all(&snap.fine);
        let k = (dt * 8.5).min(1.0);
        self.bass += (bass - self.bass) * k;
        self.energy += (energy - self.energy) * k;
        self.since_beat += dt;
        // 只有低音明显抬起、且距上一次闪烁足够久才触发节拍，避免碎拍连击
        if bass > self.prev_bass + BEAT_RISE && bass > BEAT_FLOOR && self.since_beat >= BEAT_COOLDOWN {
            self.beat = 1.0;
            self.since_beat = 0.0;
        }
        self.prev_bass = bass;
        self.beat *= (-dt * 6.0).exp();
        self.clock += dt;
        self.spin += dt * (SPIN + self.bass * 0.48 + self.energy * 0.14);

        // 瞳孔只随平滑后的低音缓慢呼吸：完全不叠加节拍冲击，避免一帧内突缩
        let target = (PUPIL * (1.0 - self.bass * 0.17)
            + 0.005 * (self.clock * 1.6).sin())
        .clamp(PUPIL_MIN, PUPIL_MAX);
        let tau = if target < self.pupil_r {
            PUPIL_SHRINK_TAU
        } else {
            PUPIL_GROW_TAU
        };
        let follow = 1.0 - (-dt / tau).exp();
        self.pupil_r += (target - self.pupil_r) * follow;
    }
}

/// 运行赛博之眼模块（阻塞直到用户返回菜单）
pub fn run(
    out: &mut impl Write,
    palette: &Palette,
    spectrum: &audio::Spectrum,
) -> io::Result<()> {
    let smtc = smtc::Poller::start();
    let mut now_playing: Option<NowPlaying> = None;
    let mut anim = Anim::new();
    let mut last = Instant::now();
    let mut viewport = terminal_cols_rows()?;
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        while let Some(update) = smtc.poll() {
            now_playing = update;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        let snap = spectrum.snapshot();
        if !anim.paused {
            anim.tick(&snap, dt);
        }
        draw_frame(
            out,
            palette,
            &snap,
            now_playing.as_ref(),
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
                        KeyCode::Char(' ') => anim.paused = !anim.paused,
                        KeyCode::Char('h') | KeyCode::Char('H') => anim.hud = !anim.hud,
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

fn avg_band(data: &[f32; FINE_BANDS], from: usize, to: usize) -> f32 {
    let to = to.min(FINE_BANDS);
    if from >= to {
        return 0.0;
    }
    data[from..to].iter().sum::<f32>() / (to - from) as f32
}

fn avg_all(data: &[f32; FINE_BANDS]) -> f32 {
    data.iter().sum::<f32>() / FINE_BANDS as f32
}

/// 在 64 段细频谱上按 t ∈ [0,1] 线性插值
fn sample_band(data: &[f32; FINE_BANDS], t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0) * (FINE_BANDS - 1) as f32;
    let i = x.floor() as usize;
    let j = (i + 1).min(FINE_BANDS - 1);
    let f = x - i as f32;
    data[i] * (1.0 - f) + data[j] * f
}

/// 按极角取频谱值，让虹膜边缘随声音起伏
fn sample_angle(data: &[f32; FINE_BANDS], theta: f32) -> f32 {
    sample_band(data, theta.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU)
}

/// 稳定整数哈希 → [0,1)
fn hash01(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

/// 沿圆画虚线弧；phase 取 0..1 的周期偏移用于旋转
#[allow(clippy::too_many_arguments)]
fn draw_dashed_ring(
    canvas: &mut Canvas,
    cx: f32,
    cy: f32,
    radius: f32,
    palette: &Palette,
    phase: f32,
    dashes: usize,
    duty: f32,
    alpha: f32,
    thickness: f32,
) {
    if radius <= 0.5 || dashes == 0 {
        return;
    }
    let steps = ((radius * 5.0) as usize).clamp(72, 720);
    for i in 0..steps {
        let t = i as f32 / steps as f32;
        let local = (t * dashes as f32 + phase).rem_euclid(1.0);
        if local > duty {
            continue;
        }
        let theta = t * std::f32::consts::TAU;
        let c = color::gradient_cycle(palette.stops, t + phase * 0.20);
        let (s, co) = theta.sin_cos();
        for off in [-thickness * 0.5, thickness * 0.5] {
            canvas.add_px(
                (cx + co * (radius + off)).round() as i32,
                (cy + s * (radius + off)).round() as i32,
                c,
                alpha,
            );
        }
    }
}

/// 在 Braille 像素画布上绘制赛博义眼
fn draw_eye(canvas: &mut Canvas, palette: &Palette, snap: &AudioSnapshot, anim: &Anim) {
    let pw = canvas.w as f32;
    let ph = canvas.h as f32;
    let cx = pw * 0.5;
    let cy = ph * 0.5;
    // 与原脚本一致：min(W,H) * 0.45，外眼半径 0.9 * unit
    let unit = pw.min(ph) * 0.45;
    let accent = palette.stops.last().copied().unwrap_or(WHITE);

    // 低音让瞳孔缓慢呼吸：半径由 Anim::tick 平滑推进，这里不再叠加节拍瞬跳
    let pupil_r = anim.pupil_r;
    let pupil_px = pupil_r * unit;
    let eye_px = EYE_EDGE * unit;

    // ===== 主体点阵：逐 Braille 像素求极坐标 =====
    for py in 0..canvas.h {
        let dy = py as f32 + 0.5 - cy;
        for px in 0..canvas.w {
            let dx = px as f32 + 0.5 - cx;
            // 半径平方快速剔除眼球外与瞳孔内
            let rn = (dx * dx + dy * dy).sqrt() / unit;
            if rn > EYE_EDGE || rn < pupil_r {
                continue;
            }
            let theta = dy.atan2(dx);
            let phi = theta - anim.spin;
            let spec = sample_angle(&snap.fine, theta);
            let pr_base = petal(phi).max(pupil_r + 0.02);
            let pr = (pr_base * (1.0 + anim.bass * 0.05) + spec * 0.075 + anim.beat * 0.018)
                .min(SCLERA_EDGE - 0.006);

            if rn < pr {
                // ===== 虹膜花瓣区：原版棋盘格纹理 + 霓虹渐变 =====
                let checker = (((phi * 4.0).floor() as i32 + (rn * 10.0).floor() as i32) & 1) == 0;
                let ang_t = theta.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
                let base = color::gradient_cycle(
                    palette.stops,
                    ang_t * 0.58 + rn * 0.82 + anim.clock * 0.035 + spec * 0.12,
                );
                let t = ((rn - pupil_r) / (pr - pupil_r).max(0.02)).clamp(0.0, 1.0);
                let inner_hot = (1.0 - t).powf(2.4);
                if checker {
                    let fiber = 0.74
                        + 0.26 * (phi * 34.0 + rn * 20.0 - anim.clock * 1.4).sin();
                    let col = Rgb::mix(
                        base,
                        WHITE,
                        (inner_hot * 0.46 + spec * 0.18 + anim.beat * 0.16).min(0.9),
                    );
                    let alpha =
                        (0.60 + 0.30 * inner_hot + anim.beat * 0.16 + spec * 0.10) * fiber;
                    canvas.add_px(px as i32, py as i32, col, alpha);
                } else {
                    // 暗格保留微弱的底色，让花瓣网格在深色里也有体积
                    canvas.add_px(px as i32, py as i32, base, 0.055);
                }

                // 花瓣外缘轮廓：冷白高光描边，让 8 瓣形状清晰
                if pr - rn < 0.017 {
                    let edge = Rgb::mix(accent, WHITE, 0.55 + 0.25 * spec);
                    canvas.add_px(px as i32, py as i32, edge, 0.88);
                }
                // 瞳孔内缘亮环
                if rn - pupil_r < 0.011 {
                    let rim = Rgb::mix(WHITE, accent, 0.25);
                    canvas.add_px(px as i32, py as i32, rim, 0.95);
                }
            } else if rn < SCLERA_EDGE {
                // ===== 眼白区：点阵质感 + 径向亮度衰减 + 扫描脉冲 =====
                let fade = ((SCLERA_EDGE - rn) / (SCLERA_EDGE - pr).max(0.02)).clamp(0.0, 1.0);
                let sweep = (anim.clock * 1.25 - rn * 10.0 + theta * 2.0).sin() * 0.5 + 0.5;
                let col = Rgb::mix(WHITE, accent, 0.12 + 0.16 * sweep);
                let grain = if ((px + py) & 1) == 0 { 0.74 } else { 1.0 };
                let alpha = (0.18 + 0.58 * fade + 0.16 * sweep + 0.10 * anim.energy)
                    * grain;
                canvas.add_px(px as i32, py as i32, col, alpha.min(0.96));
            }
        }
    }

    // ===== 瞳孔内部：暗色机械光圈、旋转刻度与核心脉冲 =====
    let pupil_fracs = [0.46f32, 0.70, 0.86];
    for (idx, frac) in pupil_fracs.iter().enumerate() {
        let r = pupil_px * frac;
        let phase = if idx % 2 == 0 {
            anim.spin * 0.30
        } else {
            -anim.spin * 0.22 + 0.35
        };
        draw_dashed_ring(
            canvas,
            cx,
            cy,
            r,
            palette,
            phase,
            12 - idx * 3,
            0.46 + 0.10 * anim.bass,
            0.20 + 0.16 * anim.bass + 0.10 * anim.beat,
            1.0,
        );
    }
    // 瞳孔外圈的内收刻度
    let ticks = 20usize;
    for i in 0..ticks {
        let a = i as f32 / ticks as f32 * std::f32::consts::TAU - anim.spin * 0.45;
        let long = i % 5 == 0;
        let r0 = pupil_px * if long { 0.56 } else { 0.72 };
        let r1 = pupil_px * 0.90;
        let (s, c) = a.sin_cos();
        let col = color::gradient_cycle(palette.stops, i as f32 / ticks as f32 + anim.clock * 0.03);
        canvas.line(
            cx + c * r0,
            cy + s * r0,
            cx + c * r1,
            cy + s * r1,
            col,
            0.20 + 0.18 * anim.bass + 0.08 * anim.beat,
        );
    }
    // 中心镜头高光：安静时几乎不亮，低音/节拍时脉冲
    let core_a = (0.10 + anim.bass * 0.50 + anim.beat * 0.14).min(0.9);
    canvas.glow(cx, cy, Rgb::mix(accent, WHITE, 0.65), core_a);

    // ===== 眼球外圈的 HUD 科技环 =====
    let ring_r = unit * 0.955;
    draw_dashed_ring(
        canvas,
        cx,
        cy,
        ring_r,
        palette,
        -anim.clock * 0.035,
        30,
        0.56,
        0.42,
        1.2,
    );
    draw_dashed_ring(
        canvas,
        cx,
        cy,
        unit * 0.925,
        palette,
        anim.clock * 0.06,
        8,
        0.34,
        0.30 + 0.12 * anim.bass,
        1.0,
    );
    // 外圈刻度线
    let tick_angles = 32usize;
    for i in 0..tick_angles {
        let angle = i as f32 / tick_angles as f32 * std::f32::consts::TAU - anim.spin * 0.10;
        let major = i % 4 == 0;
        let r0 = unit * if major { 0.895 } else { 0.912 };
        let r1 = unit * if major { 0.975 } else { 0.952 };
        let (s, c) = angle.sin_cos();
        let col = color::gradient_cycle(palette.stops, i as f32 / tick_angles as f32 + 0.1);
        canvas.line(
            cx + c * r0,
            cy + s * r0,
            cx + c * r1,
            cy + s * r1,
            col,
            if major { 0.55 } else { 0.30 },
        );
    }

    // ===== 垂直扫描线：像镜头逐行读取虹膜 =====
    let scan_t = (anim.clock * 0.16).rem_euclid(1.0);
    let scan_y = cy + (scan_t * 2.0 - 1.0) * eye_px;
    let span = eye_px;
    let col = Rgb::mix(accent, WHITE, 0.5);
    let half = span.ceil() as i32;
    for ox in -half..=half {
        let x = cx + ox as f32;
        let dy = scan_y - cy;
        let dx = x - cx;
        if dx * dx + dy * dy <= eye_px * eye_px {
            canvas.add_px(x.round() as i32, scan_y.round() as i32, col, 0.20);
            canvas.add_px(x.round() as i32, scan_y.round() as i32 - 1, col, 0.06);
            canvas.add_px(x.round() as i32, scan_y.round() as i32 + 1, col, 0.06);
        }
    }

    // 高能量时在眼白外沿添一圈微光
    if anim.energy > 0.35 {
        draw_dashed_ring(
            canvas,
            cx,
            cy,
            eye_px + 1.5,
            palette,
            anim.clock * 0.09,
            16,
            0.5,
            0.18 + 0.22 * anim.energy,
            1.0,
        );
    }

    }

/// 节拍强烈时把画布切成几条横向错位的故障带
fn apply_glitch(canvas: &mut Canvas, anim: &Anim) {
    if anim.beat <= 0.48 || canvas.h < 8 || canvas.w < 16 {
        return;
    }
    let strength = ((anim.beat - 0.48) / 0.52).clamp(0.0, 1.0);
    let step = (anim.clock * 26.0) as u32;
    let black = Rgb::new(0, 0, 0);
    // 瞳孔所在的中央行带不参与错位，保证瞳孔本身不会左右乱跳
    let cy = canvas.h as f32 * 0.5;
    let unit = canvas.w.min(canvas.h) as f32 * 0.45;
    let guard = anim.pupil_r * unit + 3.0;
    for k in 0..3u32 {
        let h1 = hash01(step.wrapping_mul(2654435761).wrapping_add(k * 97 + 11));
        let h2 = hash01(step.wrapping_mul(2246822519).wrapping_add(k * 53 + 7));
        let h3 = hash01(step.wrapping_mul(3266489917).wrapping_add(k * 31 + 3));
        let y0 = (h1 * canvas.h as f32) as usize;
        let rows = 2 + (h2 * 4.0) as usize;
        let y1 = (y0 + rows).min(canvas.h);
        if y0 as f32 <= cy + guard && y1 as f32 >= cy - guard {
            continue;
        }
        let shift = (((h3 * 2.0 - 1.0) * strength * 12.0).round() as i32).clamp(-12, 12);
        if shift == 0 {
            continue;
        }
        for y in y0..y1 {
            let start = y * canvas.w;
            let row = &mut canvas.px[start..start + canvas.w];
            if shift > 0 {
                let s = shift as usize;
                row.copy_within(0..canvas.w - s, s);
                for p in &mut row[..s] {
                    *p = black;
                }
            } else {
                let s = (-shift) as usize;
                row.copy_within(s..canvas.w, 0);
                for p in &mut row[canvas.w - s..] {
                    *p = black;
                }
            }
        }
    }
}

/// 在画面两侧留白区绘制 HUD 遥测面板（只在空间足够时显示）
#[allow(clippy::too_many_arguments)]
fn draw_hud(
    buf: &mut Vec<u8>,
    palette: &Palette,
    snap: &AudioSnapshot,
    anim: &Anim,
    cols: usize,
    content_top: usize,
    content_rows: usize,
    eye_radius_cells: f32,
) {
    if !anim.hud || content_rows < 8 {
        return;
    }
    let center_col = (cols + 1) as f32 * 0.5;
    let left_room = center_col - eye_radius_cells - 3.0;
    let right_start = (center_col + eye_radius_cells + 3.0).ceil() as usize;
    let right_room = cols.saturating_sub(2).saturating_sub(right_start);
    let accent = palette.stops.last().copied().unwrap_or(WHITE);
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);

    if left_room >= 24.0 {
        let x = 3usize;
        let bass = anim.bass * 100.0;
        let pupil_pct = anim.pupil_r * 100.0;
        let sync = if !snap.capturing {
            ("CONNECTING", dim)
        } else if anim.paused {
            ("PAUSED", mid)
        } else {
            ("LOCKED", accent)
        };
        let header = fg(color::gradient_cycle(palette.stops, anim.clock * 0.03));
        let label = fg(dim);
        let value = fg(WHITE);
        let lines = [
            format!("{header}◢ OPTIC // EYE-08"),
            format!("{label}  PETALS  {value}08  //  CYBER"),
            format!(
                "{label}  SPIN    {value}{:>6.2}{label} rad/s",
                SPIN + anim.bass * 0.48 + anim.energy * 0.14
            ),
            format!("{label}  PUPIL   {value}{:>5.1}%", pupil_pct),
            format!("{label}  BASS    {value}{:>5.0}%", bass),
            format!("{label}  STATE   {}{}", fg(sync.1), sync.0),
            format!("{label}  LINK    {value}BRAILLE 2×4",),
        ];
        for (row, line) in lines.iter().enumerate() {
            if row >= content_rows {
                break;
            }
            put_at(buf, x, content_top + row, line);
        }
    }

    if right_room >= 24 && right_start + 24 <= cols.saturating_sub(1) {
        let x = right_start;
        let low = avg_band(&snap.fine, 0, 12);
        let mid_band = avg_band(&snap.fine, 12, 36);
        let high = avg_band(&snap.fine, 36, FINE_BANDS);
        let bar = |v: f32| -> String {
            let n = ((v * 1.6).clamp(0.0, 1.0) * 8.0).round() as usize;
            format!("{}{}", "▮".repeat(n), "▯".repeat(8 - n))
        };
        let secs = anim.clock as u64;
        let header = fg(color::gradient_cycle(palette.stops, 0.32 + anim.clock * 0.03));
        let label = fg(dim);
        let value = fg(mid);
        let lines = [
            format!("{header}◤ SIGNAL // SPECTRUM"),
            format!("{label}  LOW   {value}{} {label}{:>3.0}%", bar(low), low * 100.0),
            format!(
                "{label}  MID   {value}{} {label}{:>3.0}%",
                bar(mid_band),
                mid_band * 100.0
            ),
            format!("{label}  HIGH  {value}{} {label}{:>3.0}%", bar(high), high * 100.0),
            format!("{label}  ENERGY{value}{} {label}{:>3.0}%", bar(anim.energy), anim.energy * 100.0),
            format!("{label}  FRAME {value}{:02}:{:02}", secs / 60, secs % 60),
            format!("{label}  SCAN  {value}LOCKED"),
        ];
        for (row, line) in lines.iter().enumerate() {
            if row >= content_rows {
                break;
            }
            put_at(buf, x, content_top + row, line);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    snap: &AudioSnapshot,
    now_playing: Option<&NowPlaying>,
    anim: &Anim,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    const MIN_COLS: usize = 40;
    const MIN_ROWS: usize = 18;
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(40);
    let rows = tty_rows.max(18);
    let inner_w = cols.saturating_sub(2);

    let accent = *palette.stops.last().unwrap_or(&WHITE);
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);
    let phase_border = -anim.clock * 0.06;

    let content_top = 3usize;
    let content_bottom = rows.saturating_sub(4);
    let content_rows = content_bottom.saturating_sub(content_top) + 1;
    let energy_row = rows.saturating_sub(3);
    let footer_row = rows.saturating_sub(2);

    let w = inner_w;
    let pw = w * 2;
    let ph = content_rows * 4;
    let mut canvas = Canvas::new(pw, ph);
    draw_eye(&mut canvas, palette, snap, anim);
    apply_glitch(&mut canvas, anim);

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
    let title = " PHOSPHOR // 赛博之眼 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    // 正在播放信息
    let track_text = match now_playing {
        Some(np) if !np.title.is_empty() => {
            let mut s = format!("♪ {}", np.title);
            if !np.artist.is_empty() && np.artist != np.title {
                s.push_str(&format!(" - {}", np.artist));
            }
            s
        }
        _ => "♪ 没有正在播放的媒体".to_string(),
    };
    let (status_text, status_color) = if !snap.capturing {
        ("○ 正在连接音频设备".to_string(), dim)
    } else if anim.paused {
        ("‖ 已暂停".to_string(), mid)
    } else {
        match now_playing.map(|np| np.state) {
            Some(PlaybackState::Paused) => ("‖ 暂停".to_string(), mid),
            _ => ("● LIVE".to_string(), accent),
        }
    };
    let status_w = display_width(&status_text);
    let left_info = "◈ CYBER IRIS · 8 瓣虹膜 · 音频驱动";
    let track_max = inner_w.saturating_sub(status_w + display_width(left_info) + 8).max(1);
    let track_shown = truncate_width(&track_text, track_max);
    put_at(&mut buf, 2, 1, &format!("{}{}", fg(WHITE), track_shown));
    if 2 + display_width(&track_shown) + 2 + display_width(left_info) < cols.saturating_sub(status_w + 2) {
        put_at(
            &mut buf,
            2 + display_width(&track_shown) + 2,
            1,
            &format!("{}{}", fg(accent), left_info),
        );
    }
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

    // Braille 主体
    let cells = render_braille(&canvas.px, pw, ph);
    for r in 0..content_rows {
        let mut line = String::with_capacity(w * 6);
        let mut cur_fg: Option<Rgb> = None;
        for x in 0..w {
            let (ch, c) = cells[r * w + x];
            if ch != ' ' && cur_fg != Some(c) {
                line.push_str(&fg(c));
                cur_fg = Some(c);
            }
            line.push(ch);
        }
        put_at(&mut buf, 1, content_top + r, &line);
    }

    // 两侧 HUD
    let eye_radius_cells = (EYE_EDGE * pw.min(ph) as f32 * 0.45) * 0.5;
    draw_hud(
        &mut buf,
        palette,
        snap,
        anim,
        cols,
        content_top,
        content_rows,
        eye_radius_cells,
    );

    // 底部能量与瞳孔读数
    let bass = avg_band(&snap.fine, 0, 8);
    let energy = avg_all(&snap.fine);
    let meter_cells = 14usize;
    let bass_n = ((bass * 1.6).clamp(0.0, 1.0) * meter_cells as f32).round() as usize;
    let energy_n = ((energy * 2.2).clamp(0.0, 1.0) * meter_cells as f32).round() as usize;
    let bass_bar = format!(
        "{}{}",
        "▮".repeat(bass_n),
        "▯".repeat(meter_cells.saturating_sub(bass_n))
    );
    let energy_bar = format!(
        "{}{}",
        "▮".repeat(energy_n),
        "▯".repeat(meter_cells.saturating_sub(energy_n))
    );
    let meter = format!(
        " 低音 {}  {:>3.0}%   能量 {}  {:>3.0}%   瞳孔 {:>4.1}% ",
        bass_bar,
        (bass * 100.0).clamp(0.0, 999.0),
        energy_bar,
        (energy * 100.0).clamp(0.0, 999.0),
        anim.pupil_r * 100.0
    );
    let meter_shown = truncate_width(&meter, inner_w.saturating_sub(2));
    let mut styled_meter = String::new();
    let mut cur: Option<Rgb> = None;
    for (i, ch) in meter_shown.chars().enumerate() {
        let c = color::gradient_cycle(palette.stops, i as f32 / 75.0 + anim.clock * 0.04);
        if cur != Some(c) {
            styled_meter.push_str(&fg(c));
            cur = Some(c);
        }
        styled_meter.push(ch);
    }
    put_at(&mut buf, 2, energy_row, &styled_meter);

    // 底部提示
    let hint = format!(
        " Q / Esc 返回菜单    空格 {}    H {}HUD    8 瓣虹膜 · 点阵义眼",
        if anim.paused { "继续" } else { "暂停" },
        if anim.hud { "隐藏" } else { "显示" }
    );
    let hint_shown = truncate_width(&hint, inner_w.saturating_sub(2));
    let hint_w = display_width(&hint_shown);
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(dim), hint_shown));
    let brand = format!(" {} · Braille 点阵引擎 ", palette.name);
    let brand_w = display_width(&brand);
    if 2 + hint_w + 2 + brand_w <= cols.saturating_sub(2) {
        put_at(
            &mut buf,
            cols - 2 - brand_w,
            footer_row,
            &format!("{}{}", fg(mid), brand),
        );
    }

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_palette() -> &'static Palette {
        &color::PALETTES[0]
    }

    fn lit_count(canvas: &Canvas) -> usize {
        canvas
            .px
            .iter()
            .filter(|c| c.r as u32 + c.g as u32 + c.b as u32 >= 30)
            .count()
    }

    #[test]
    fn petal_curve_matches_formula_and_period() {
        let p0 = petal(0.0);
        assert!((p0 - 0.71).abs() < 1e-4, "center notch should be 0.71, got {p0}");
        let valley = petal(std::f32::consts::FRAC_PI_4 / 2.0);
        assert!((valley - 0.14).abs() < 1e-4, "valley should be 0.14, got {valley}");
        // 公式里的 -0.17*c^18 会在每组花瓣顶部压出凹槽，两侧肩部约 0.798
        let mut max_r = 0.0f32;
        for i in 0..256 {
            let phi = i as f32 / 256.0 * std::f32::consts::FRAC_PI_4;
            max_r = max_r.max(petal(phi));
        }
        assert!((max_r - 0.798).abs() < 0.01, "shoulder max ~0.798, got {max_r}");
        // 周期为 π/4，2π 内正好 8 组花瓣
        for i in 0..64 {
            let a = i as f32 / 64.0 * std::f32::consts::TAU;
            let b = a + std::f32::consts::FRAC_PI_4;
            assert!((petal(a) - petal(b)).abs() < 2e-3);
        }
    }

    #[test]
    fn eye_draws_iris_ring_and_keeps_pupil_dark() {
        let snap = AudioSnapshot::default();
        let anim = Anim::new();
        let mut canvas = Canvas::new(200, 120);
        draw_eye(&mut canvas, test_palette(), &snap, &anim);
        assert!(lit_count(&canvas) > 500, "eye should draw plenty of pixels");

        // 瞳孔中心保持暗（只有微弱核心高光）
        let center = canvas.px[(canvas.h / 2) * canvas.w + canvas.w / 2];
        let center_sum = center.r as u32 + center.g as u32 + center.b as u32;
        assert!(center_sum < 180, "pupil center should stay dark, got {center_sum}");

        // 虹膜环带里应有大量亮像素
        let cx = canvas.w as f32 * 0.5;
        let cy = canvas.h as f32 * 0.5;
        let unit = canvas.w.min(canvas.h) as f32 * 0.45;
        let mut ring_bright = 0usize;
        for y in 0..canvas.h {
            for x in 0..canvas.w {
                let r = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt() / unit;
                if (0.34..0.62).contains(&r) {
                    let p = canvas.px[y * canvas.w + x];
                    if p.r as u32 + p.g as u32 + p.b as u32 > 120 {
                        ring_bright += 1;
                    }
                }
            }
        }
        assert!(ring_bright > 200, "iris ring should be bright, got {ring_bright}");
    }

    #[test]
    fn audio_and_beat_change_the_render() {
        let mut quiet = Canvas::new(200, 120);
        let mut loud_snap = AudioSnapshot::default();
        loud_snap.fine = [0.8; FINE_BANDS];
        loud_snap.capturing = true;
        let mut loud = Canvas::new(200, 120);
        let anim = Anim::new();
        draw_eye(&mut quiet, test_palette(), &AudioSnapshot::default(), &anim);
        draw_eye(&mut loud, test_palette(), &loud_snap, &anim);
        assert_ne!(quiet.px, loud.px, "audio should drive the eye");

        let mut beat_anim = Anim::new();
        beat_anim.beat = 0.95;
        apply_glitch(&mut quiet, &beat_anim);
        assert_eq!(quiet.px.len(), 200 * 120);
    }

    #[test]
    fn pupil_radius_only_breathes_slowly() {
        let mut anim = Anim::new();
        let mut prev = anim.pupil_r;
        let mut max_step = 0.0f32;
        let mut beats = 0usize;
        let dt = 1.0 / 30.0;
        for i in 0..240 {
            // 模拟底鼓：每帧低音在极响/极静之间剧烈跳变
            let mut snap = AudioSnapshot::default();
            snap.capturing = true;
            snap.fine = [if i % 2 == 0 { 0.95 } else { 0.05 }; FINE_BANDS];
            anim.tick(&snap, dt);
            if anim.since_beat == 0.0 {
                beats += 1;
            }
            let step = (anim.pupil_r - prev).abs();
            max_step = max_step.max(step);
            prev = anim.pupil_r;
            assert!((PUPIL_MIN..=PUPIL_MAX).contains(&anim.pupil_r));
        }
        assert!(max_step < 0.004, "pupil jumped {max_step} in one frame");
        assert!(beats <= 13, "beat triggered too often: {beats}");
    }

    #[test]
    fn glitch_never_shifts_pupil_rows() {
        let mut canvas = Canvas::new(200, 120);
        for y in 0..canvas.h {
            for x in 0..canvas.w {
                canvas.px[y * canvas.w + x] =
                    Rgb::new((x * 7 % 256) as u8, (y * 5 % 256) as u8, 120);
            }
        }
        let original = canvas.px.clone();
        let cy = canvas.h as f32 * 0.5;
        let unit = canvas.w.min(canvas.h) as f32 * 0.45;
        let guard = PUPIL * unit + 3.0;
        let mut anim = Anim::new();
        for i in 0..64 {
            anim.clock = i as f32 / 12.0;
            anim.beat = 0.95;
            apply_glitch(&mut canvas, &anim);
        }
        assert_ne!(canvas.px, original, "glitch should still affect outer bands");
        for y in 0..canvas.h {
            if y as f32 >= cy - guard && (y as f32) < cy + guard {
                assert_eq!(
                    &canvas.px[y * canvas.w..(y + 1) * canvas.w],
                    &original[y * canvas.w..(y + 1) * canvas.w],
                    "row {y} crossing pupil should not be shifted"
                );
            }
        }
    }

    #[test]
    fn draw_frame_survives_normal_and_tiny_windows() {
        let snap = AudioSnapshot::default();
        let anim = Anim::new();
        let mut out = Vec::new();
        draw_frame(&mut out, test_palette(), &snap, None, &anim, 100, 28, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("赛博之眼"));
        assert!(text.contains("OPTIC"));

        let mut no_hud = Vec::new();
        let mut anim_no_hud = Anim::new();
        anim_no_hud.hud = false;
        draw_frame(&mut no_hud, test_palette(), &snap, None, &anim_no_hud, 100, 28, true).unwrap();
        assert!(!String::from_utf8_lossy(&no_hud).contains("OPTIC"));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, test_palette(), &snap, None, &anim, 20, 8, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }
}