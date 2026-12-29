//! 旋涡星系：差分自转的 Braille 星系盘 + 核球辉光 + 超新星冲击波。

use crate::canvas::{
    BrailleCanvas, Rgb, mix_rgb, push_hud_line, sample_stops, scale_rgb,
};
use crate::FrameContext;

struct Star {
    r: f32,        // 归一化半径 0..1
    theta: f32,    // 初始角度
    height: f32,   // 盘厚方向偏移
    hue: f32,      // 色相位置
    bright: f32,   // 基准亮度
}

/// 无外部依赖的确定性伪随机数发生器（xorshift64*）。
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn unit(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u32 << 24) as f32
    }

    fn gauss(&mut self) -> f32 {
        // 4 个均匀分布之和近似正态
        (self.unit() + self.unit() + self.unit() + self.unit() - 2.0) * 1.732
    }
}

pub struct GalaxyState {
    stars: Vec<Star>,
    angle: f32,
    spin: f32,
    tilt: f32,
    burst: f32, // <= 0 表示未激活；0..1 表示冲击波进程
    color_mode: u8,
    glow: bool,
    last_ms: Option<u64>,
}

impl GalaxyState {
    pub fn new() -> Self {
        let mut rng = Rng(0x9E3779B97F4A7C15);
        let mut stars = Vec::with_capacity(3600);
        // 旋臂星（3 条主旋臂）
        for _ in 0..2500 {
            let u: f32 = rng.unit();
            let r = 0.14 + 0.86 * u.powf(0.75);
            let arm = (rng.next_u64() % 3) as f32;
            let scatter = 0.16 * (0.4 + r);
            let theta = arm * (std::f32::consts::TAU / 3.0) + r * 5.2 + rng.gauss() * scatter;
            stars.push(Star {
                r,
                theta,
                height: rng.gauss() * (0.018 + 0.035 * (1.0 - r)),
                hue: (r * 0.85 + rng.unit() * 0.25).rem_euclid(1.0),
                bright: 0.45 + rng.unit() * 0.55,
            });
        }
        // 中央核球星团
        for _ in 0..800 {
            let r = rng.unit().powf(1.8) * 0.28;
            stars.push(Star {
                r,
                theta: rng.unit() * std::f32::consts::TAU,
                height: rng.gauss() * 0.045,
                hue: 0.0,
                bright: 0.7 + rng.unit() * 0.5,
            });
        }
        // 外围晕星
        for _ in 0..260 {
            stars.push(Star {
                r: 0.55 + rng.unit() * 0.65,
                theta: rng.unit() * std::f32::consts::TAU,
                height: rng.gauss() * 0.12,
                hue: rng.unit(),
                bright: 0.25 + rng.unit() * 0.3,
            });
        }
        Self {
            stars,
            angle: 0.0,
            spin: 1.0,
            tilt: 0.92,
            burst: -1.0,
            color_mode: 0,
            glow: true,
            last_ms: None,
        }
    }

    pub fn event(&mut self, key: &str, _shift: bool) -> i32 {
        match key {
            "left" => self.spin = (self.spin - 0.25).clamp(-4.0, 4.0),
            "right" => self.spin = (self.spin + 0.25).clamp(-4.0, 4.0),
            "up" => self.tilt = (self.tilt + 0.08).clamp(0.12, 1.52),
            "down" => self.tilt = (self.tilt - 0.08).clamp(0.12, 1.52),
            " " => self.burst = 0.0,
            "c" | "C" => self.color_mode = (self.color_mode + 1) % 3,
            "g" | "G" => self.glow = !self.glow,
            _ => {}
        }
        0
    }

    fn star_color(&self, hue: f32, stops: &[Rgb]) -> Rgb {
        match self.color_mode {
            0 => sample_stops(stops, hue),
            1 => {
                // 恒星温度：蓝白 -> 金白 -> 橙红
                let c1 = (140, 200, 255);
                let c2 = (255, 244, 214);
                let c3 = (255, 150, 70);
                if hue < 0.5 {
                    mix_rgb(c1, c2, hue * 2.0)
                } else {
                    mix_rgb(c2, c3, (hue - 0.5) * 2.0)
                }
            }
            _ => {
                // 霓虹双生色
                mix_rgb((0, 255, 220), (255, 60, 210), hue)
            }
        }
    }

    pub fn render(&mut self, ctx: &FrameContext) -> String {
        let now = ctx.time_ms;
        let dt = self
            .last_ms
            .map(|prev| (now.saturating_sub(prev) as f32 / 1000.0).clamp(0.0, 0.12))
            .unwrap_or(1.0 / 30.0);
        self.last_ms = Some(now);
        self.angle = (self.angle + dt * self.spin * 0.32).rem_euclid(std::f32::consts::TAU);
        if self.burst >= 0.0 {
            self.burst += dt * 0.55;
            if self.burst > 1.0 {
                self.burst = -1.0;
            }
        }

        let hud_top = 3usize; // 第 1..3 行（1 起）给 HUD
        let hud_bottom = 2usize; // 最后两行给分隔线与按键提示
        let inner_rows = ctx.rows.saturating_sub(hud_top + hud_bottom).max(2);
        let inner_cols = ctx.cols.saturating_sub(4).max(4);
        let mut canvas = BrailleCanvas::new(inner_cols, inner_rows);
        let (pw, ph) = (canvas.width_px() as f32, canvas.height_px() as f32);
        let cx = pw * 0.5;
        let cy = ph * 0.5;
        // 星系盘外半径（子像素）
        let max_r = (pw.min(ph * 2.1)) * 0.47;

        // 中央柔和核球辉光
        if self.glow {
            let core_color = match self.color_mode {
                0 => sample_stops(&ctx.stops, 0.0),
                1 => (255, 232, 190),
                _ => (0, 245, 220),
            };
            let mut rng = Rng(0x517CC1B727220A95);
            for i in 0..420 {
                let ang = rng.unit() * std::f32::consts::TAU + self.angle * 0.4;
                let rad = rng.unit().powf(2.2) * max_r * 0.24;
                let x = (cx + rad * ang.cos()) as i32;
                let y = (cy + rad * ang.sin() * self.tilt.sin()) as i32;
                canvas.dot_add(x, y, core_color, 0.22 + (i % 7) as f32 * 0.03);
            }
        }

        let sin_t = self.tilt.sin();
        let cos_t = self.tilt.cos();
        let burst_r = if self.burst >= 0.0 {
            self.burst * 1.08
        } else {
            -1.0
        };
        let burst_color = (255, 250, 235);

        for star in &self.stars {
            // 差分自转：内圈角速度快，外圈慢
            let omega = 1.0 / (0.22 + star.r * 1.4);
            let th = star.theta + self.angle * omega * 2.2;
            let rr = star.r * max_r;
            let sx = rr * th.cos();
            let sz = rr * th.sin();
            let sy = star.height * max_r * cos_t - sz * sin_t;
            let depth = star.height * max_r * sin_t + sz * cos_t; // 深度（前后明暗）
            let depth_f = (0.85 + (depth / max_r) * 0.25).clamp(0.55, 1.15);

            let mut col = self.star_color(star.hue, &ctx.stops);
            let mut gain = star.bright * depth_f;

            // 冲击波掠过处恒星被点亮
            if burst_r > 0.0 {
                let dist = (star.r - burst_r).abs();
                if dist < 0.055 {
                    let boost = (1.0 - dist / 0.055) * (1.0 - self.burst) * 1.4;
                    col = mix_rgb(col, burst_color, boost.min(1.0));
                    gain += boost * 1.6;
                }
            }

            let px = (cx + sx) as i32;
            let py = (cy + sy) as i32;
            canvas.dot_add(px, py, col, gain.min(1.4));
        }

        // 超新星冲击波圆环（投影子椭圆）
        if burst_r > 0.0 {
            let ring_gain = (1.0 - self.burst) * 0.85;
            let steps = 220;
            for i in 0..steps {
                let a = i as f32 / steps as f32 * std::f32::consts::TAU;
                let r0 = burst_r * max_r;
                let x = (cx + r0 * a.cos()) as i32;
                let y = (cy + r0 * a.sin() * sin_t) as i32;
                canvas.dot_add(x, y, burst_color, ring_gain * 0.45);
            }
        }

        // 组装整帧 ANSI：行号 1 起
        let mut out = String::with_capacity(inner_rows * inner_cols * 12 + 1024);
        let w = ctx.cols;
        let mode_names = ["主调色板", "恒星温度", "霓虹双生"];
        let accent = sample_stops(&ctx.stops, 0.12);
        let dim = scale_rgb(sample_stops(&ctx.stops, 0.55), 0.72);
        let foot = sample_stops(&ctx.stops, 0.85);

        let top_border = format!("┌{}┐", "─".repeat(w.saturating_sub(2)));
        push_hud_line(&mut out, 1, &top_border, w, dim);

        let header = format!(
            " 星沙锻造场 // 旋涡星系  ·  倾角 {:>3}°  转速 {:+.2}x  星体 {}  配色 {} [{}]  {}",
            (self.tilt.to_degrees()).round() as i32,
            self.spin,
            self.stars.len(),
            ctx.palette_name,
            mode_names[self.color_mode as usize],
            if self.glow { "辉光ON" } else { "辉光OFF" }
        );
        push_hud_line(&mut out, 2, &header, w, accent);

        let sub_border = format!("├{}┤", "─".repeat(w.saturating_sub(2)));
        push_hud_line(&mut out, 3, &sub_border, w, dim);

        canvas.push_ansi(&mut out, hud_top);

        let sep_row = hud_top + inner_rows + 1; // 1 起
        push_hud_line(&mut out, sep_row, &sub_border, w, dim);
        let foot_line = "  ←/→ 转速   ↑/↓ 倾角   Space 超新星爆发   C 配色模式   G 辉光   Q/Esc 返回 ";
        push_hud_line(
            &mut out,
            sep_row + 1,
            foot_line,
            w.saturating_sub(1),
            foot,
        );

        out
    }
}
