//! 终端真彩色模块：ANSI 24 位前景色、多色标渐变采样与整幅字符画渐变着色。

#![allow(dead_code)]

/// 24 位 RGB 颜色
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// 从 0xRRGGBB 形式的十六进制数构造颜色
    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
        }
    }

    fn lerp(a: Rgb, b: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        Rgb::new(
            (a.r as f32 + (b.r as f32 - a.r as f32) * t).round() as u8,
            (a.g as f32 + (b.g as f32 - a.g as f32) * t).round() as u8,
            (a.b as f32 + (b.b as f32 - a.b as f32) * t).round() as u8,
        )
    }

    /// 两色线性混合：t = 0 取 a，t = 1 取 b
    pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        Rgb::new(
            (a.r as f32 + (b.r as f32 - a.r as f32) * t).round() as u8,
            (a.g as f32 + (b.g as f32 - a.g as f32) * t).round() as u8,
            (a.b as f32 + (b.b as f32 - a.b as f32) * t).round() as u8,
        )
    }
}

/// 在多个色标之间按 t ∈ [0, 1] 采样渐变颜色
pub fn gradient(stops: &[Rgb], t: f32) -> Rgb {
    if stops.is_empty() {
        return Rgb::new(255, 255, 255);
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let t = t.clamp(0.0, 1.0);
    let scaled = t * (stops.len() - 1) as f32;
    let idx = (scaled.floor() as usize).min(stops.len() - 2);
    Rgb::lerp(stops[idx], stops[idx + 1], scaled - idx as f32)
}

/// 单色着色（真彩色前景）
pub fn paint(text: &str, color: Rgb) -> String {
    format!("\x1b[38;2;{};{};{}m{}\x1b[0m", color.r, color.g, color.b, text)
}

/// 给一整幅多行字符画按对角线方向做渐变着色，空白字符不着色
pub fn paint_banner(art: &str, stops: &[Rgb]) -> String {
    let lines: Vec<&str> = art.trim_matches('\n').lines().collect();
    let rows = lines.len().max(1);
    let cols = lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1)
        .max(1);

    let mut out = String::new();
    for (y, line) in lines.iter().enumerate() {
        let mut current: Option<Rgb> = None;
        for (x, ch) in line.chars().enumerate() {
            if ch == ' ' {
                out.push(ch);
                continue;
            }
            let ty = if rows > 1 { y as f32 / (rows - 1) as f32 } else { 0.0 };
            let tx = if cols > 1 { x as f32 / (cols - 1) as f32 } else { 0.0 };
            let color = gradient(stops, (tx + ty) * 0.5);
            if current != Some(color) {
                out.push_str(&format!("\x1b[38;2;{};{};{}m", color.r, color.g, color.b));
                current = Some(color);
            }
            out.push(ch);
        }
        if current.is_some() {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
    }
    out
}

/// 循环渐变采样（首尾相接，可无缝滚动），t 自动取小数部分
pub fn gradient_cycle(stops: &[Rgb], t: f32) -> Rgb {
    if stops.is_empty() {
        return Rgb::new(255, 255, 255);
    }
    if stops.len() == 1 {
        return stops[0];
    }
    let n = stops.len();
    let t = t.rem_euclid(1.0);
    let scaled = t * n as f32;
    let idx = (scaled.floor() as usize) % n;
    let frac = scaled - scaled.floor();
    Rgb::lerp(stops[idx], stops[(idx + 1) % n], frac)
}

/// 带相位偏移的对角线循环渐变字符画：phase 随时间变化即可做出流动的彩色效果
pub fn paint_banner_phase(art: &str, stops: &[Rgb], phase: f32) -> String {
    let lines: Vec<&str> = art.trim_matches('\n').lines().collect();
    let rows = lines.len().max(1);
    let cols = lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1)
        .max(1);

    let mut out = String::new();
    for (y, line) in lines.iter().enumerate() {
        let mut current: Option<Rgb> = None;
        for (x, ch) in line.chars().enumerate() {
            if ch == ' ' {
                out.push(ch);
                continue;
            }
            let ty = if rows > 1 { y as f32 / (rows - 1) as f32 } else { 0.0 };
            let tx = if cols > 1 { x as f32 / (cols - 1) as f32 } else { 0.0 };
            let color = gradient_cycle(stops, (tx + ty) * 0.5 + phase);
            if current != Some(color) {
                out.push_str(&format!("\x1b[38;2;{};{};{}m", color.r, color.g, color.b));
                current = Some(color);
            }
            out.push(ch);
        }
        if current.is_some() {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
    }
    out
}

/// 流动渐变 + 斜向扫光：在色相流动的基础上叠加一道随时间斜着扫过字符画的高光带
pub fn paint_banner_shimmer(art: &str, stops: &[Rgb], phase: f32, time: f32) -> String {
    let lines: Vec<&str> = art.trim_matches('\n').lines().map(|l| l.trim_end()).collect();
    let rows = lines.len().max(1);
    let cols = lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1)
        .max(1);
    let white = Rgb::new(255, 255, 255);
    // 高光带中心：从左侧扫到右侧后循环
    let center = (time * 0.28).rem_euclid(1.3) - 0.15;

    let mut out = String::new();
    for (y, line) in lines.iter().enumerate() {
        let mut current: Option<Rgb> = None;
        for (x, ch) in line.chars().enumerate() {
            if ch == ' ' {
                out.push(ch);
                continue;
            }
            let ty = if rows > 1 { y as f32 / (rows - 1) as f32 } else { 0.0 };
            let tx = if cols > 1 { x as f32 / (cols - 1) as f32 } else { 0.0 };
            let base = gradient_cycle(stops, (tx + ty) * 0.5 + phase);
            // 斜向高光带（沿对角线方向的窄高斯带）
            let s = tx * 0.75 + ty * 0.15;
            let d = (s - center) / 0.07;
            let glint = (-d * d).exp() * 0.55;
            let color = Rgb::mix(base, white, glint);
            if current != Some(color) {
                out.push_str(&format!("\x1b[38;2;{};{};{}m", color.r, color.g, color.b));
                current = Some(color);
            }
            out.push(ch);
        }
        if current.is_some() {
            out.push_str("\x1b[0m");
        }
        out.push('\n');
    }
    out
}

/// 逐字符流动渐变着色（用于标语、小段文字）：空格保持原样
pub fn paint_text_gradient(text: &str, stops: &[Rgb], phase: f32) -> String {
    let total = text.chars().count().max(1) as f32;
    let mut out = String::new();
    let mut current: Option<Rgb> = None;
    for (x, ch) in text.chars().enumerate() {
        if ch == ' ' {
            out.push(ch);
            current = None;
            continue;
        }
        let color = gradient_cycle(stops, x as f32 / total * 0.7 + phase);
        if current != Some(color) {
            out.push_str(&format!("\x1b[38;2;{};{};{}m", color.r, color.g, color.b));
            current = Some(color);
        }
        out.push(ch);
    }
    out.push_str("\x1b[0m");
    out
}

/// 前景 + 背景着色（真彩色）
pub fn paint_on(text: &str, fg: Rgb, bg: Rgb) -> String {
    format!(
        "\x1b[38;2;{};{};{}m\x1b[48;2;{};{};{}m{}\x1b[0m",
        fg.r, fg.g, fg.b, bg.r, bg.g, bg.b, text
    )
}

/// 生成一段带循环渐变的横线（by 列位置采样，可随 phase 流动）
pub fn gradient_rule(len: usize, ch: char, stops: &[Rgb], phase: f32) -> String {
    let mut out = String::new();
    let denom = len.max(1) as f32;
    for x in 0..len {
        let c = gradient_cycle(stops, x as f32 / denom + phase);
        out.push_str(&format!("\x1b[38;2;{};{};{}m{}", c.r, c.g, c.b, ch));
    }
    out.push_str("\x1b[0m");
    out
}

/// 生成一段带循环渐变 + 移动高光带的横线：高光带位置 sweep_pos ∈ [0,1]，
/// 用来给边框/分隔线做“流光扫过”的动效
pub fn gradient_rule_sweep(len: usize, ch: char, stops: &[Rgb], phase: f32, sweep_pos: f32) -> String {
    let white = Rgb::new(255, 255, 255);
    let mut out = String::new();
    let denom = len.max(1) as f32;
    for x in 0..len {
        let t = x as f32 / denom;
        let base = gradient_cycle(stops, t + phase);
        let d = (t - sweep_pos) / 0.07;
        let glint = (-d * d).exp() * 0.72;
        let c = Rgb::mix(base, white, glint);
        out.push_str(&format!("\x1b[38;2;{};{};{}m{}", c.r, c.g, c.b, ch));
    }
    out.push_str("\x1b[0m");
    out
}

/// 一套配色方案：名字 + 渐变色标
pub struct Palette {
    pub name: &'static str,
    pub stops: &'static [Rgb],
}

/// 内置配色库
pub const PALETTES: &[Palette] = &[
    Palette {
        name: "荧光绿",
        stops: &[
            Rgb::from_hex(0x0E6B5C),
            Rgb::from_hex(0x39FF14),
            Rgb::from_hex(0xE8FFF0),
        ],
    },
    Palette {
        name: "赛博青紫",
        stops: &[
            Rgb::from_hex(0x00D4FF),
            Rgb::from_hex(0x7A5CFF),
            Rgb::from_hex(0xFF3EC8),
        ],
    },
    Palette {
        name: "熔岩",
        stops: &[
            Rgb::from_hex(0x5A0F0F),
            Rgb::from_hex(0xFF4D00),
            Rgb::from_hex(0xFFD166),
        ],
    },
    Palette {
        name: "极光",
        stops: &[
            Rgb::from_hex(0x0B486B),
            Rgb::from_hex(0x2CEFA6),
            Rgb::from_hex(0x8A7CFF),
        ],
    },
    Palette {
        name: "冰蓝",
        stops: &[
            Rgb::from_hex(0x0E3A5C),
            Rgb::from_hex(0x4FC3F7),
            Rgb::from_hex(0xFFFFFF),
        ],
    },
    Palette {
        name: "日落",
        stops: &[
            Rgb::from_hex(0x3D1E6D),
            Rgb::from_hex(0xFF5F6D),
            Rgb::from_hex(0xFFC371),
        ],
    },
    Palette {
        name: "紫罗兰",
        stops: &[
            Rgb::from_hex(0x2A0845),
            Rgb::from_hex(0xA64BFF),
            Rgb::from_hex(0xF2C4FF),
        ],
    },
    Palette {
        name: "黄金",
        stops: &[
            Rgb::from_hex(0x6B3F00),
            Rgb::from_hex(0xFFB300),
            Rgb::from_hex(0xFFF3B0),
        ],
    },
];

/// 隐藏配色：主菜单输入 Konami 秘技后解锁
pub const HIDDEN_PALETTE: Palette = Palette {
    name: "隐藏·彩虹过载",
    stops: &[
        Rgb::from_hex(0xFF2BD6),
        Rgb::from_hex(0x00F5FF),
        Rgb::from_hex(0xFFE45C),
        Rgb::from_hex(0x7CFF4F),
    ],
};

const NEW_YEAR_PALETTE: Palette = Palette {
    name: "限定·新年焰火",
    stops: &[
        Rgb::from_hex(0x6A4A00),
        Rgb::from_hex(0xFFD34D),
        Rgb::from_hex(0x4DE8FF),
        Rgb::from_hex(0xFFFFFF),
    ],
};

const HALLOWEEN_PALETTE: Palette = Palette {
    name: "限定·万圣夜",
    stops: &[
        Rgb::from_hex(0x2A0B45),
        Rgb::from_hex(0xFF7A00),
        Rgb::from_hex(0xA855F7),
        Rgb::from_hex(0xFFF1B8),
    ],
};

const CHRISTMAS_PALETTE: Palette = Palette {
    name: "限定·圣诞夜",
    stops: &[
        Rgb::from_hex(0x0B4D2C),
        Rgb::from_hex(0x2BD67B),
        Rgb::from_hex(0xFF3B3B),
        Rgb::from_hex(0xFFF0B3),
    ],
};

/// 特殊日期限定配色：12/31~1/1 新年、10/31 万圣夜、12/24~12/25 圣诞夜
pub fn seasonal_palette_for(month: u32, day: u32) -> Option<&'static Palette> {
    match (month, day) {
        (12, 31) | (1, 1) => Some(&NEW_YEAR_PALETTE),
        (10, 31) => Some(&HALLOWEEN_PALETTE),
        (12, 24) | (12, 25) => Some(&CHRISTMAS_PALETTE),
        _ => None,
    }
}

/// 按名称或别名查找内置配色（插件 theme.palette 使用）
pub fn find_palette(name: &str) -> Option<&'static Palette> {
    let key = name.trim().to_lowercase();
    let idx = match key.as_str() {
        "荧光绿" | "neon-green" | "neon_green" | "green" => 0,
        "赛博青紫" | "cyber" | "cyberpunk" => 1,
        "熔岩" | "lava" => 2,
        "极光" | "aurora" => 3,
        "冰蓝" | "ice" | "ice-blue" => 4,
        "日落" | "sunset" => 5,
        "紫罗兰" | "violet" => 6,
        "黄金" | "gold" | "golden" => 7,
        _ => return None,
    };
    PALETTES.get(idx)
}

/// 随机挑一套内置配色（借 RandomState 的进程级随机种子，每次启动结果不同）
pub fn pick_palette() -> &'static Palette {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u8(0);
    let idx = (hasher.finish() % PALETTES.len() as u64) as usize;
    &PALETTES[idx]
}

/// 运行时动态配色（专辑封面取色等）：小对象只泄漏一次，换取全项目统一的 `&'static Palette`
pub fn dynamic_palette(name: String, stops: Vec<Rgb>) -> &'static Palette {
    let name: &'static str = Box::leak(name.into_boxed_str());
    let stops: &'static [Rgb] = Box::leak(stops.into_boxed_slice());
    Box::leak(Box::new(Palette { name, stops }))
}

/// 在 Windows 控制台开启 ANSI 转义支持；其他平台无操作
pub fn enable_ansi() {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;

        unsafe extern "system" {
            fn GetStdHandle(std_handle: u32) -> *mut c_void;
            fn GetConsoleMode(handle: *mut c_void, mode: *mut u32) -> i32;
            fn SetConsoleMode(handle: *mut c_void, mode: u32) -> i32;
        }

        const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
        const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;

        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        if handle.is_null() || handle as isize == -1 {
            return;
        }
        let mut mode = 0u32;
        if GetConsoleMode(handle, &mut mode) != 0 {
            let _ = SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seasonal_palettes_only_on_special_dates() {
        assert_eq!(seasonal_palette_for(1, 1).unwrap().name, "限定·新年焰火");
        assert_eq!(seasonal_palette_for(12, 31).unwrap().name, "限定·新年焰火");
        assert_eq!(seasonal_palette_for(10, 31).unwrap().name, "限定·万圣夜");
        assert_eq!(seasonal_palette_for(12, 24).unwrap().name, "限定·圣诞夜");
        assert_eq!(seasonal_palette_for(12, 25).unwrap().name, "限定·圣诞夜");
        assert!(seasonal_palette_for(12, 28).is_none());
        assert!(seasonal_palette_for(6, 1).is_none());
    }

    #[test]
    fn hidden_palette_is_bright_and_distinct() {
        assert_eq!(HIDDEN_PALETTE.stops.len(), 4);
        let sum: u32 = HIDDEN_PALETTE
            .stops
            .iter()
            .map(|c| c.r as u32 + c.g as u32 + c.b as u32)
            .sum();
        assert!(sum > 4 * 300, "隐藏配色不能太暗，sum={sum}");
    }
}