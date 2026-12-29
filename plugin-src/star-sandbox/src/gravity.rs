//! 引力星沙：交互式 N 体引力沙盒，准星发射星体，支持单核/双核引力源与 G 值调节。

use std::collections::VecDeque;

use crate::canvas::{
    BrailleCanvas, mix_rgb, push_hud_line, sample_stops, scale_rgb,
};
use crate::FrameContext;

struct Body {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    hue: f32,
    age: f32,
    trail: VecDeque<(f32, f32)>,
}

pub struct GravityState {
    bodies: Vec<Body>,
    g_mult: f32,
    binary: bool,
    orbit_phase: f32,
    trail_cap: usize,
    paused: bool,
    reticle: (f32, f32), // 0..1 相对位置
    last_ms: Option<u64>,
    launched: u64,
    pending_spawn: Option<(bool, bool)>,
    pending_reset: bool,
}

impl GravityState {
    pub fn new() -> Self {
        Self {
            bodies: Vec::new(),
            g_mult: 1.0,
            binary: false,
            orbit_phase: 0.0,
            trail_cap: 28,
            paused: false,
            reticle: (0.78, 0.5),
            last_ms: None,
            launched: 0,
            pending_spawn: None,
            pending_reset: false,
        }
    }

    /// 以逻辑坐标（子像素当量）计算中心引力源位置。
    fn attractors(&self, pw: f32, ph: f32) -> Vec<(f32, f32, f32)> {
        let cx = pw * 0.5;
        let cy = ph * 0.5;
        if self.binary {
            let r = (pw.min(ph) * 0.13).max(12.0);
            let (sin, cos) = self.orbit_phase.sin_cos();
            vec![
                (cx + r * cos, cy + r * sin, 0.5),
                (cx - r * cos, cy - r * sin, 0.5),
            ]
        } else {
            vec![(cx, cy, 1.0)]
        }
    }

    fn mu(&self, pw: f32, ph: f32) -> f32 {
        // mu 与画布尺寸绑定，保证不同窗口大小下公转周期手感一致
        let scale = (pw.min(ph) / 140.0).powi(3).max(0.15);
        1_350_000.0 * self.g_mult * scale
    }

    fn reset_orbits(&mut self, pw: f32, ph: f32) {
        self.bodies.clear();
        self.launched = 0;
        let mu = self.mu(pw, ph);
        let centers = self.attractors(pw, ph);
        let (cx, cy, _) = centers[0];
        for i in 0..150 {
            let t = i as f32 / 150.0;
            let r = 22.0 + t * 72.0;
            let ang = i as f32 * 2.39996; // 黄金角散布
            let speed = (mu / r).sqrt() * (0.94 + (i % 7) as f32 * 0.015);
            let x = cx + r * ang.cos();
            let y = cy + r * ang.sin();
            let vx = -speed * ang.sin();
            let vy = speed * ang.cos();
            self.bodies.push(Body {
                x,
                y,
                vx,
                vy,
                hue: t,
                age: 0.0,
                trail: VecDeque::new(),
            });
        }
    }

    pub fn event(&mut self, key: &str, shift: bool) -> i32 {
        let step = 0.035;
        match key {
            "left" => self.reticle.0 = (self.reticle.0 - step).clamp(0.04, 0.96),
            "right" => self.reticle.0 = (self.reticle.0 + step).clamp(0.04, 0.96),
            "up" => self.reticle.1 = (self.reticle.1 - step).clamp(0.05, 0.95),
            "down" => self.reticle.1 = (self.reticle.1 + step).clamp(0.05, 0.95),
            " " => {
                // Space 事件由 render 消费不方便，这里用挂起标记：直接设置 pending_launch
                self.pending_spawn = Some((false, shift));
            }
            "b" | "B" => self.pending_spawn = Some((true, shift)),
            "+" | "=" => self.g_mult = (self.g_mult + 0.15).min(5.0),
            "-" => self.g_mult = (self.g_mult - 0.15).max(0.1),
            "n" | "N" => self.binary = !self.binary,
            "t" | "T" => {
                self.trail_cap = match self.trail_cap {
                    0..=16 => 32,
                    17..=32 => 60,
                    _ => 12,
                };
            }
            "p" | "P" => self.paused = !self.paused,
            "r" | "R" => self.pending_reset = true,
            _ => {}
        }
        0
    }

    fn pending_flags_reset(&mut self) -> (Option<(bool, bool)>, bool) {
        (self.pending_spawn.take(), std::mem::take(&mut self.pending_reset))
    }

    fn spawn_planet(&mut self, pw: f32, ph: f32, burst: bool, retrograde: bool) {
        let cx = pw * 0.5;
        let cy = ph * 0.5;
        let (rx, ry) = (self.reticle.0 * pw, self.reticle.1 * ph);
        let mu = self.mu(pw, ph);
        let dir_sign = if retrograde { -1.0 } else { 1.0 };

        if burst {
            // 从准星位置向外绽放一圈星环
            for i in 0..36 {
                let a = i as f32 / 36.0 * std::f32::consts::TAU;
                let speed = 42.0 + (i % 5) as f32 * 11.0;
                let x = rx + 3.0 * a.cos();
                let y = ry + 3.0 * a.sin();
                self.bodies.push(Body {
                    x,
                    y,
                    vx: a.cos() * speed,
                    vy: a.sin() * speed,
                    hue: (self.launched as f32 * 0.03 + i as f32 / 36.0).rem_euclid(1.0),
                    age: 0.0,
                    trail: VecDeque::new(),
                });
                self.launched += 1;
            }
            // 给新星环一个朝向中心轨道切向的整体初速度，更容易形成旋涡而非直接撞核
            let dx = rx - cx;
            let dy = ry - cy;
            let dist = (dx * dx + dy * dy).sqrt().max(10.0);
            let orbital = (mu / dist).sqrt() * 0.55 * dir_sign;
            let tvx = -dy / dist * orbital;
            let tvy = dx / dist * orbital;
            let n = self.bodies.len();
            for b in self.bodies[n.saturating_sub(36)..].iter_mut() {
                b.vx += tvx;
                b.vy += tvy;
            }
        } else {
            // 从准星发射一颗绕中心轨道运行的行星
            let dx = rx - cx;
            let dy = ry - cy;
            let dist = (dx * dx + dy * dy).sqrt().max(8.0);
            let speed = (mu / dist).sqrt() * dir_sign;
            self.bodies.push(Body {
                x: rx,
                y: ry,
                vx: -dy / dist * speed,
                vy: dx / dist * speed,
                hue: (self.launched as f32 * 0.071).rem_euclid(1.0),
                age: 0.0,
                trail: VecDeque::new(),
            });
            self.launched += 1;
        }
        while self.bodies.len() > 520 {
            self.bodies.remove(0);
        }
    }

    pub fn render(&mut self, ctx: &FrameContext) -> String {
        let now = ctx.time_ms;
        let dt = self
            .last_ms
            .map(|prev| (now.saturating_sub(prev) as f32 / 1000.0).clamp(0.0, 0.06))
            .unwrap_or(1.0 / 30.0);
        self.last_ms = Some(now);

        let hud_top = 3usize;
        let inner_rows = ctx.rows.saturating_sub(5).max(2);
        let inner_cols = ctx.cols.saturating_sub(4).max(4);
        let mut canvas = BrailleCanvas::new(inner_cols, inner_rows);
        let (pw, ph) = (canvas.width_px() as f32, canvas.height_px() as f32);

        // 处理初始化与挂起动作
        let (spawn, reset) = self.pending_flags_reset();
        if self.bodies.is_empty() || reset {
            self.reset_orbits(pw, ph);
        }
        if let Some((burst, retro)) = spawn {
            self.spawn_planet(pw, ph, burst, retro);
        }

        // 引力源推进
        if !self.paused {
            self.orbit_phase = (self.orbit_phase + dt * 0.85).rem_euclid(std::f32::consts::TAU);
            let attractors = self.attractors(pw, ph);
            let mu = self.mu(pw, ph);
            let eps2 = 20.0 * 20.0; // 软化参数平方，避免近心点数值爆炸
            let max_dist2 = (pw.max(ph) * 1.45).powi(2);

            for b in self.bodies.iter_mut() {
                if !self.paused {
                    let mut ax = 0.0f32;
                    let mut ay = 0.0f32;
                    for (ax0, ay0, w) in &attractors {
                        let dx = ax0 - b.x;
                        let dy = ay0 - b.y;
                        let r2 = dx * dx + dy * dy + eps2;
                        let inv_r3 = 1.0 / (r2 * r2.sqrt());
                        ax += mu * w * dx * inv_r3;
                        ay += mu * w * dy * inv_r3;
                    }
                    // 半隐式欧拉积分，能量表现优于显式欧拉
                    b.vx += ax * dt;
                    b.vy += ay * dt;
                    // 限制极端速度保证画面稳定
                    let v2 = b.vx * b.vx + b.vy * b.vy;
                    let vmax = 520.0;
                    if v2 > vmax * vmax {
                        let s = vmax / v2.sqrt();
                        b.vx *= s;
                        b.vy *= s;
                    }
                    b.x += b.vx * dt;
                    b.y += b.vy * dt;
                    b.age += dt;
                }
            }

            // 移除逃逸过远的星体
            let cx = pw * 0.5;
            let cy = ph * 0.5;
            self.bodies.retain(|b| {
                let dx = b.x - cx;
                let dy = b.y - cy;
                dx * dx + dy * dy < max_dist2
            });

            // 更新拖尾
            for b in self.bodies.iter_mut() {
                b.trail.push_back((b.x, b.y));
                while b.trail.len() > self.trail_cap {
                    b.trail.pop_front();
                }
            }
        }

        // 绘制轨道参考虚线圈
        let ring_col = scale_rgb(sample_stops(&ctx.stops, 0.45), 0.5);
        for ring_r in [0.22f32, 0.38] {
            let r = pw.min(ph) * ring_r;
            let steps = (r * 2.0) as usize;
            for i in 0..steps {
                if i % 6 < 3 {
                    continue;
                }
                let a = i as f32 / steps as f32 * std::f32::consts::TAU;
                canvas.dot_add(
                    (pw * 0.5 + r * a.cos()) as i32,
                    (ph * 0.5 + r * a.sin()) as i32,
                    ring_col,
                    0.25,
                );
            }
        }

        // 绘制引力核辉光
        let cores = self.attractors(pw, ph);
        for (kx, ky, _) in &cores {
            for i in 0..48 {
                let a = i as f32 * 2.39996 + self.orbit_phase;
                let rad = (i as f32 / 48.0).sqrt() * 9.0;
                canvas.dot_add(
                    (kx + rad * a.cos()) as i32,
                    (ky + rad * a.sin()) as i32,
                    (255, 244, 220),
                    0.45,
                );
            }
        }

        // 绘制星体与拖尾
        for b in &self.bodies {
            let base = sample_stops(&ctx.stops, b.hue);
            let tlen = b.trail.len().max(1) as f32;
            for (i, (tx, ty)) in b.trail.iter().enumerate() {
                let f = (i as f32 + 1.0) / tlen;
                let c = mix_rgb((24, 34, 60), base, f);
                canvas.dot_add(*tx as i32, *ty as i32, c, 0.14 + f * 0.42);
            }
            let speed = (b.vx * b.vx + b.vy * b.vy).sqrt();
            let head_col = mix_rgb(base, (255, 255, 255), (speed / 260.0).clamp(0.0, 0.65));
            let hx = b.x as i32;
            let hy = b.y as i32;
            canvas.dot_add(hx, hy, head_col, 1.15);
            // 周围一圈柔光十字
            for (ox, oy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                canvas.dot_add(hx + ox, hy + oy, base, 0.35);
            }
        }

        // 绘制准星（虚线十字 + 轨道切向预览线）
        let (rx, ry) = (self.reticle.0 * pw, self.reticle.1 * ph);
        let dx = rx - pw * 0.5;
        let dy = ry - ph * 0.5;
        let dist = (dx * dx + dy * dy).sqrt().max(1.0);
        let tx = -dy / dist * 16.0;
        let ty = dx / dist * 16.0;
        canvas.line(
            (rx - tx) as i32,
            (ry - ty) as i32,
            (rx + tx) as i32,
            (ry + ty) as i32,
            (120, 210, 220),
            0.45,
        );
        let ret_col = (220, 255, 250);
        for d in -18i32..=18i32 {
            if d.abs() < 4 || d.abs() % 2 != 0 {
                continue;
            }
            canvas.dot_add(rx as i32 + d, ry as i32, ret_col, 0.7);
            canvas.dot_add(rx as i32, ry as i32 + d, ret_col, 0.7);
        }

        // 组装整帧 ANSI
        let mut out = String::with_capacity(inner_rows * inner_cols * 12 + 1024);
        let w = ctx.cols;
        let accent = sample_stops(&ctx.stops, 0.12);
        let dim = scale_rgb(sample_stops(&ctx.stops, 0.55), 0.72);
        let foot = sample_stops(&ctx.stops, 0.85);

        let top_border = format!("┌{}┐", "─".repeat(w.saturating_sub(2)));
        push_hud_line(&mut out, 1, &top_border, w, dim);
        let header = format!(
            " 星沙锻造场 // 引力星沙  ·  星体 {:>3}  G ×{:.2}  引力核 {}  拖尾 {:>2}  发射 {}  {}",
            self.bodies.len(),
            self.g_mult,
            if self.binary { "双核" } else { "单核" },
            self.trail_cap,
            self.launched,
            if self.paused { "已暂停" } else { "运行中" }
        );
        push_hud_line(&mut out, 2, &header, w, accent);
        let sub_border = format!("├{}┤", "─".repeat(w.saturating_sub(2)));
        push_hud_line(&mut out, 3, &sub_border, w, dim);

        canvas.push_ansi(&mut out, hud_top);

        let sep_row = hud_top + inner_rows + 1;
        push_hud_line(&mut out, sep_row, &sub_border, w, dim);
        let foot_line = "  方向键 准星   Space 发射(Shift逆行)   B 星环   +/- G值   N 单/双核   T 拖尾   P 暂停   R 重置   Q 返回 ";
        push_hud_line(&mut out, sep_row + 1, foot_line, w.saturating_sub(1), foot);

        out
    }

}
