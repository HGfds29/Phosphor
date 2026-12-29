//! 终端真彩色模块：ANSI 24 位前景色、多色标渐变采样与整幅字符画渐变着色。

#![allow(dead_code)]

use std::path::Path;
use std::sync::{OnceLock, RwLock};

use serde_json::{Value, json};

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

/// 按名称或别名查找配色（内置配色 + 用户自定义配色；插件 theme.palette 也可使用）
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
        _ => usize::MAX,
    };
    if idx != usize::MAX {
        return PALETTES.get(idx);
    }
    custom_snapshot().into_iter().find(|p| p.name.to_lowercase() == key)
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

pub const MAX_CUSTOM_PALETTES: usize = 24;
pub const MAX_PALETTE_NAME_CHARS: usize = 16;

static CUSTOM_PALETTES: OnceLock<RwLock<Vec<&'static Palette>>> = OnceLock::new();

fn custom_slot() -> &'static RwLock<Vec<&'static Palette>> {
    CUSTOM_PALETTES.get_or_init(|| RwLock::new(Vec::new()))
}

fn custom_snapshot() -> Vec<&'static Palette> {
    custom_slot()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// 用户自定义配色列表（保存在 Config/palettes.json）
pub fn custom_palettes() -> Vec<&'static Palette> {
    custom_snapshot()
}

/// 全部可选配色：内置 + 自定义
pub fn all_palettes() -> Vec<&'static Palette> {
    let mut out: Vec<&'static Palette> = PALETTES.iter().collect();
    out.extend(custom_snapshot());
    out
}

pub fn rgb_hex(c: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn parse_hex_color(text: &str) -> Option<Rgb> {
    let s = text.trim();
    let s = s.strip_prefix('#')?;
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(s, 16).ok().map(Rgb::from_hex)
}

pub fn sanitize_palette_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty() {
        return Err("配色名称不能为空".into());
    }
    if name.chars().count() > MAX_PALETTE_NAME_CHARS {
        return Err(format!("配色名称不能超过 {MAX_PALETTE_NAME_CHARS} 个字符"));
    }
    if !name
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '·'))
    {
        return Err("配色名称只能包含中英文、数字、空格、-、_、·".into());
    }
    Ok(name.to_string())
}

fn validate_custom_stops(stops: &[Rgb]) -> Result<(), String> {
    if !(2..=6).contains(&stops.len()) {
        return Err("自定义配色的色标数量必须在 2~6 个之间".into());
    }
    Ok(())
}

fn custom_name_taken(name: &str, skip_index: Option<usize>, customs: &[&Palette]) -> bool {
    let key = name.trim().to_lowercase();
    if PALETTES.iter().any(|p| p.name.to_lowercase() == key) {
        return true;
    }
    customs
        .iter()
        .enumerate()
        .any(|(i, p)| Some(i) != skip_index && p.name.to_lowercase() == key)
}

/// 解析 `Config/palettes.json`，返回 (名称, 色标) 列表；格式错误会返回可读错误。
pub fn parse_custom_palettes(text: &str) -> Result<Vec<(String, Vec<Rgb>)>, String> {
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("自定义配色文件解析失败：{e}"))?;
    let arr = value
        .as_array()
        .ok_or_else(|| "自定义配色文件必须是 JSON 数组".to_string())?;
    if arr.len() > MAX_CUSTOM_PALETTES {
        return Err(format!("最多保存 {MAX_CUSTOM_PALETTES} 套自定义配色"));
    }
    let mut out: Vec<(String, Vec<Rgb>)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (i, item) in arr.iter().enumerate() {
        let raw_name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("第 {} 项缺少 name", i + 1))?;
        let name = sanitize_palette_name(raw_name)
            .map_err(|e| format!("第 {} 项：{e}", i + 1))?;
        if PALETTES.iter().any(|p| p.name.to_lowercase() == name.to_lowercase()) {
            return Err(format!("第 {} 项名称与内置配色重复：{name}", i + 1));
        }
        if !seen.insert(name.to_lowercase()) {
            return Err(format!("第 {} 项名称重复：{name}", i + 1));
        }
        let raw_stops = item
            .get("stops")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("「{name}」缺少 stops 色标数组"))?;
        if !(2..=6).contains(&raw_stops.len()) {
            return Err(format!("「{name}」的色标数量必须在 2~6 个之间"));
        }
        let mut stops = Vec::with_capacity(raw_stops.len());
        for raw in raw_stops {
            let hex = raw
                .as_str()
                .ok_or_else(|| format!("「{name}」的色标必须是 #RRGGBB 字符串"))?;
            let color = parse_hex_color(hex)
                .ok_or_else(|| format!("「{name}」包含无效颜色：{hex}"))?;
            stops.push(color);
        }
        out.push((name, stops));
    }
    Ok(out)
}

pub fn serialize_custom_palettes(palettes: &[&Palette]) -> String {
    let arr: Vec<Value> = palettes
        .iter()
        .map(|p| {
            json!({
                "name": p.name,
                "stops": p.stops.iter().map(|c| rgb_hex(*c)).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::to_string_pretty(&Value::Array(arr)).unwrap_or_else(|_| "[]".into())
}

pub fn save_custom_palettes_to(path: &Path, palettes: &[&Palette]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("无法创建配色配置目录：{e}"))?;
    }
    let text = serialize_custom_palettes(palettes);
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("无法写入自定义配色文件：{e}"))?;
    let _ = std::fs::remove_file(path);
    std::fs::rename(&tmp, path).map_err(|e| format!("无法保存自定义配色文件：{e}"))
}

pub fn load_custom_palettes_from(path: &Path) -> Result<usize, String> {
    if !path.exists() {
        *custom_slot().write().unwrap_or_else(|e| e.into_inner()) = Vec::new();
        return Ok(0);
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("无法读取 {}：{e}", path.display()))?;
    let entries = parse_custom_palettes(&text)?;
    let mut loaded = Vec::with_capacity(entries.len());
    for (name, stops) in entries {
        loaded.push(dynamic_palette(name, stops));
    }
    let count = loaded.len();
    *custom_slot().write().unwrap_or_else(|e| e.into_inner()) = loaded;
    Ok(count)
}

pub fn load_custom_palettes() -> Result<usize, String> {
    let Some(path) = crate::config::config_dir().map(|d| d.join("palettes.json")) else {
        return Ok(0);
    };
    load_custom_palettes_from(&path)
}

fn custom_palettes_path() -> Result<std::path::PathBuf, String> {
    crate::config::config_dir()
        .map(|d| d.join("palettes.json"))
        .ok_or_else(|| "找不到 Config 目录，无法保存自定义配色".to_string())
}

pub fn next_custom_palette_name() -> String {
    let customs = custom_snapshot();
    for n in 1..=999 {
        let candidate = format!("自定义配色 {n}");
        if !custom_name_taken(&candidate, None, &customs) {
            return candidate;
        }
    }
    "自定义配色".into()
}

pub fn create_custom_palette(raw_name: &str, stops: Vec<Rgb>) -> Result<&'static Palette, String> {
    let name = sanitize_palette_name(raw_name)?;
    validate_custom_stops(&stops)?;
    let mut current = custom_snapshot();
    if current.len() >= MAX_CUSTOM_PALETTES {
        return Err(format!("最多保存 {MAX_CUSTOM_PALETTES} 套自定义配色"));
    }
    if custom_name_taken(&name, None, &current) {
        return Err(format!("配色名称已存在：{name}"));
    }
    let palette = dynamic_palette(name, stops);
    current.push(palette);
    save_custom_palettes_to(&custom_palettes_path()?, &current)?;
    *custom_slot().write().unwrap_or_else(|e| e.into_inner()) = current;
    Ok(palette)
}

pub fn update_custom_palette(
    index: usize,
    raw_name: &str,
    stops: Vec<Rgb>,
) -> Result<&'static Palette, String> {
    let name = sanitize_palette_name(raw_name)?;
    validate_custom_stops(&stops)?;
    let mut current = custom_snapshot();
    if index >= current.len() {
        return Err("要编辑的自定义配色不存在".into());
    }
    if custom_name_taken(&name, Some(index), &current) {
        return Err(format!("配色名称已存在：{name}"));
    }
    let palette = dynamic_palette(name, stops);
    current[index] = palette;
    save_custom_palettes_to(&custom_palettes_path()?, &current)?;
    *custom_slot().write().unwrap_or_else(|e| e.into_inner()) = current;
    Ok(palette)
}

pub fn delete_custom_palette(index: usize) -> Result<(), String> {
    let mut current = custom_snapshot();
    if index >= current.len() {
        return Err("要删除的自定义配色不存在".into());
    }
    current.remove(index);
    save_custom_palettes_to(&custom_palettes_path()?, &current)?;
    *custom_slot().write().unwrap_or_else(|e| e.into_inner()) = current;
    Ok(())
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

    #[test]
    fn custom_palette_json_roundtrip_and_validation() {
        let stops = vec![
            Rgb::from_hex(0x112233),
            Rgb::from_hex(0xFF00AA),
            Rgb::from_hex(0x00FFEE),
        ];
        let p = dynamic_palette("测试配色".into(), stops.clone());
        let text = serialize_custom_palettes(&[p]);
        let parsed = parse_custom_palettes(&text).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "测试配色");
        assert_eq!(parsed[0].1, stops);
        assert_eq!(rgb_hex(Rgb::from_hex(0x0A0B0C)), "#0A0B0C");

        assert!(parse_custom_palettes("not json").is_err());
        assert!(parse_custom_palettes(r##"[{"name":"","stops":["#000000","#FFFFFF"]}]"##).is_err());
        assert!(parse_custom_palettes(r##"[{"name":"坏色","stops":["#000000","nope"]}]"##).is_err());
        assert!(parse_custom_palettes(r##"[{"name":"单色","stops":["#000000"]}]"##).is_err());
        assert!(parse_custom_palettes(r##"[{"name":"熔岩","stops":["#000000","#FFFFFF"]}]"##).is_err());
        assert!(parse_custom_palettes(r##"[{"name":"同名","stops":["#000000","#FFFFFF"]},{"name":"同名","stops":["#000000","#FFFFFF"]}]"##).is_err());
        assert_eq!(sanitize_palette_name("  星夜 Aurora_1  ").unwrap(), "星夜 Aurora_1");
        assert!(sanitize_palette_name("引号\"禁止").is_err());
        assert!(sanitize_palette_name("一二三四五六七八九十一二三四五六七").is_err());
    }

    #[test]
    fn custom_palette_file_can_be_saved_and_reloaded() {
        let dir = std::env::temp_dir().join(format!("phosphor-palette-test-{}", std::process::id()));
        let path = dir.join("palettes.json");
        let p1 = dynamic_palette("测试存储一".into(), vec![Rgb::new(1, 2, 3), Rgb::new(200, 100, 50)]);
        let p2 = dynamic_palette("测试存储二".into(), vec![Rgb::new(9, 9, 9), Rgb::new(10, 10, 10), Rgb::new(250, 250, 250)]);
        save_custom_palettes_to(&path, &[p1, p2]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let parsed = parse_custom_palettes(&text).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].0, "测试存储一");
        assert_eq!(parsed[1].1[2], Rgb::new(250, 250, 250));
        let _ = std::fs::remove_dir_all(&dir);
    }
}