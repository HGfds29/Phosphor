//! 专辑封面取色：下载当前歌曲封面，统计像素中出现最多的几种颜色，生成渐变配色。

use std::collections::HashMap;
use std::time::Duration;

use crate::color::{self, Palette, Rgb};

/// 解码前把封面缩到的小图尺寸：只用于统计主色，够快也够准
const SAMPLE: u32 = 64;
/// 图片最大允许字节数，防止异常响应把内存吃满
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// 下载封面并提取主色；封面拿不到/解码失败时退回网易云页面给出的主题色
pub fn fetch_palette(url: Option<&str>, theme_colors: &[[u8; 3]]) -> Option<&'static Palette> {
    let extracted = url
        .and_then(fetch_cover_pixels)
        .and_then(|pixels| palette_from_pixels(pixels.iter().copied()))
        .or_else(|| {
            let colors: Vec<Rgb> = theme_colors
                .iter()
                .map(|c| Rgb::new(c[0], c[1], c[2]))
                .collect();
            palette_from_colors(&colors)
        });
    extracted.map(|(name, stops)| color::dynamic_palette(name, stops))
}

/// 下载并解码封面为 RGB 像素列表
fn fetch_cover_pixels(url: &str) -> Option<Vec<Rgb>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .build()
        .ok()?;
    let mut candidates = Vec::new();
    if url.contains("music.126.net") && !url.contains('?') {
        candidates.push(format!("{url}?param=500y500"));
    }
    candidates.push(url.to_string());
    for candidate in candidates {
        let Ok(resp) = client
            .get(&candidate)
            .header("User-Agent", "Mozilla/5.0 Phosphor/1.0")
            .send()
            .and_then(|r| r.error_for_status())
        else {
            continue;
        };
        let Ok(bytes) = resp.bytes() else { continue };
        if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
            continue;
        }
        let Ok(img) = image::load_from_memory(&bytes) else {
            continue;
        };
        let small = img.resize_exact(SAMPLE, SAMPLE, image::imageops::FilterType::Triangle);
        let rgb = small.to_rgb8();
        let pixels = rgb
            .pixels()
            .map(|p| Rgb::new(p[0], p[1], p[2]))
            .collect::<Vec<_>>();
        if !pixels.is_empty() {
            return Some(pixels);
        }
    }
    None
}

/// 从像素统计出现最多的 3 种颜色并整理成渐变；返回 (配色名, 3 个色标)
fn palette_from_pixels(pixels: impl Iterator<Item = Rgb> + Clone) -> Option<(String, Vec<Rgb>)> {
    // 每通道量化到 4 bit（16 档），4096 个桶；纯白/纯黑/近灰像素不参与主色竞争，
    // 避免白底封面把整个界面染成一片白。
    let mut vivid: HashMap<u16, Bin> = HashMap::new();
    let mut bright: HashMap<u16, Bin> = HashMap::new();
    let mut all: HashMap<u16, Bin> = HashMap::new();
    let mut seen = 0usize;
    for px in pixels.clone() {
        seen += 1;
        let bin = bin_key(px);
        all.entry(bin).or_default().add(px);
        if luma(px) >= 42.0 {
            bright.entry(bin).or_default().add(px);
        }
        if is_vivid(px) {
            vivid.entry(bin).or_default().add(px);
        }
    }
    if seen == 0 {
        return None;
    }
    let mut picks = top_bins(&vivid, 3, 44);
    if picks.len() < 2 {
        // 封面缺少高饱和色块：退到「不算太暗」的多数色，而不是直接抓黑色阴影
        picks = top_bins(&bright, 3, 44);
    }
    if picks.len() < 2 {
        // 整张封面都极暗/极灰时才用全部像素兜底，后续统一提亮
        picks = top_bins(&all, 3, 44);
    }
    palette_from_picks(picks)
}

/// 网易云页面现成的封面主色（linear-gradient 里的颜色）兜底
fn palette_from_colors(colors: &[Rgb]) -> Option<(String, Vec<Rgb>)> {
    let mut picks: Vec<(Rgb, u64)> = Vec::new();
    for &c in colors {
        if !picks.iter().any(|(p, _)| color_distance(*p, c) >= 30) {
            picks.push((c, colors.len() as u64));
        }
    }
    if picks.is_empty() {
        return None;
    }
    // 兜底只保留最亮的几个色，避免把页面里的近黑阴影当主色
    picks.sort_by_key(|(c, _)| std::cmp::Reverse(luma(*c) as i32));
    picks.truncate(3);
    palette_from_picks(picks)
}

fn palette_from_picks(picks: Vec<(Rgb, u64)>) -> Option<(String, Vec<Rgb>)> {
    if picks.is_empty() {
        return None;
    }
    let mut colors: Vec<Rgb> = picks
        .iter()
        .map(|(c, _)| boost_vivid(*c, 128.0, 0.52))
        .collect();
    // 提亮后如果两种颜色已经靠得很近，只保留更亮、更显眼的一个
    colors.sort_by_key(|c| luma(*c) as i32);
    colors.dedup_by(|a, b| color_distance(*a, *b) < 38 * 38);

    let primary = colors
        .iter()
        .copied()
        .max_by(|a, b| {
            // 主色取饱和度与亮度综合最抢眼的那个，用于配色名
            let sa = chroma(*a) as f32 + luma(*a) * 0.35;
            let sb = chroma(*b) as f32 + luma(*b) * 0.35;
            sa.partial_cmp(&sb).unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(Rgb::new(255, 255, 255));
    let name = format!("封面 #{:02X}{:02X}{:02X}", primary.r, primary.g, primary.b);

    // 统一整理成「深但不脏 → 高饱和主色 → 明亮高光」三段渐变，避免封面原图偏暗把整个界面拖黑
    let stops: Vec<Rgb> = match colors.len() {
        0 => return None,
        1 => {
            let base = boost_vivid(colors[0], 138.0, 0.6);
            vec![deep_tone(base), base, bright_highlight(base)]
        }
        2 => {
            let low = deep_tone(boost_vivid(colors[0], 110.0, 0.5));
            let high = boost_vivid(colors[1], 148.0, 0.58);
            vec![low, high, bright_highlight(high)]
        }
        _ => {
            let low = deep_tone(boost_vivid(colors[0], 110.0, 0.5));
            let mid = boost_vivid(colors[colors.len() / 2], 142.0, 0.58);
            let high = boost_vivid(*colors.last().unwrap(), 172.0, 0.42);
            vec![low, mid, bright_highlight(high)]
        }
    };
    Some((name, stops))
}

/// 把偏暗/偏灰的颜色抬到足够鲜亮：保住色相，同时提高饱和度与亮度
fn boost_vivid(c: Rgb, min_luma: f32, min_sat: f32) -> Rgb {
    let (h, mut s, mut v) = rgb_to_hsv(c);
    if s >= 0.08 {
        s = s.max(min_sat).min(1.0);
    }
    let mut out = hsv_to_rgb(h, s, v);
    let mut guard = 0;
    while luma(out) < min_luma && guard < 12 {
        v = (v + 0.07).min(1.0);
        out = hsv_to_rgb(h, s, v);
        guard += 1;
    }
    if luma(out) < min_luma {
        let t = ((min_luma - luma(out)) / 150.0).clamp(0.08, 0.55);
        out = Rgb::mix(out, Rgb::new(255, 255, 255), t);
    }
    out
}

/// 渐变的暗部色标：保留主色色相，但不要太深，保证在深色终端里仍能看出颜色
fn deep_tone(c: Rgb) -> Rgb {
    let (h, s, v) = rgb_to_hsv(c);
    let mut out = hsv_to_rgb(h, (s * 1.05).min(1.0), (v * 0.52).clamp(0.36, 0.64));
    let mut guard = 0;
    while luma(out) < 58.0 && guard < 8 {
        out = Rgb::mix(out, c, 0.16);
        guard += 1;
    }
    out
}

/// 高光色标：偏白但保留主色色相，让渐变末端足够亮
fn bright_highlight(c: Rgb) -> Rgb {
    let mut out = Rgb::mix(c, Rgb::new(255, 255, 255), 0.46);
    let mut guard = 0;
    while luma(out) < 205.0 && guard < 8 {
        out = Rgb::mix(out, Rgb::new(255, 255, 255), 0.15);
        guard += 1;
    }
    out
}

fn rgb_to_hsv(c: Rgb) -> (f32, f32, f32) {
    let r = c.r as f32 / 255.0;
    let g = c.g as f32 / 255.0;
    let b = c.b as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta < 1e-6 {
        0.0
    } else if (max - r).abs() < 1e-6 {
        60.0 * (((g - b) / delta) % 6.0)
    } else if (max - g).abs() < 1e-6 {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let h = if h < 0.0 { h + 360.0 } else { h };
    let s = if max <= 0.0 { 0.0 } else { delta / max };
    (h, s, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> Rgb {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    Rgb::new(
        ((r + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn chroma(c: Rgb) -> u8 {
    c.r.max(c.g).max(c.b).saturating_sub(c.r.min(c.g).min(c.b))
}

#[derive(Default)]
struct Bin {
    count: u64,
    r: u64,
    g: u64,
    b: u64,
}

impl Bin {
    fn add(&mut self, c: Rgb) {
        self.count += 1;
        self.r += c.r as u64;
        self.g += c.g as u64;
        self.b += c.b as u64;
    }

    fn avg(&self) -> Rgb {
        if self.count == 0 {
            return Rgb::new(0, 0, 0);
        }
        Rgb::new(
            (self.r / self.count) as u8,
            (self.g / self.count) as u8,
            (self.b / self.count) as u8,
        )
    }
}

fn bin_key(c: Rgb) -> u16 {
    (((c.r >> 4) as u16) << 8) | (((c.g >> 4) as u16) << 4) | (c.b >> 4) as u16
}

fn luma(c: Rgb) -> f32 {
    0.299 * c.r as f32 + 0.587 * c.g as f32 + 0.114 * c.b as f32
}

fn is_vivid(c: Rgb) -> bool {
    let l = luma(c);
    let chroma = chroma(c);
    (42.0..=238.0).contains(&l) && chroma >= 16
}

fn color_distance(a: Rgb, b: Rgb) -> i32 {
    let dr = a.r as i32 - b.r as i32;
    let dg = a.g as i32 - b.g as i32;
    let db = a.b as i32 - b.b as i32;
    dr * dr + dg * dg + db * db
}

/// 按出现次数从多到少挑颜色，并保证挑出来的颜色彼此有足够区分度
fn top_bins(bins: &HashMap<u16, Bin>, max: usize, min_dist: i32) -> Vec<(Rgb, u64)> {
    let mut list: Vec<(Rgb, u64)> = bins.values().map(|b| (b.avg(), b.count)).collect();
    list.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let min_sq = min_dist * min_dist;
    let mut picked: Vec<(Rgb, u64)> = Vec::new();
    for (c, count) in list {
        if picked.iter().any(|(p, _)| color_distance(*p, c) < min_sq) {
            continue;
        }
        picked.push((c, count));
        if picked.len() >= max {
            break;
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_most_frequent_colors_in_luma_order() {
        let mut px = Vec::new();
        px.extend(std::iter::repeat(Rgb::new(200, 30, 30)).take(500));
        px.extend(std::iter::repeat(Rgb::new(30, 80, 220)).take(300));
        px.extend(std::iter::repeat(Rgb::new(80, 240, 80)).take(150));
        px.extend(std::iter::repeat(Rgb::new(255, 255, 255)).take(400));
        let (name, stops) = palette_from_pixels(px.into_iter()).expect("should extract");
        assert!(name.starts_with("封面 #"), "name = {name}");
        assert_eq!(stops.len(), 3);
        assert!(luma(stops[0]) <= luma(stops[1]) && luma(stops[1]) <= luma(stops[2]));
        // 红、蓝、绿三种主色都应保留色相，而且不会被压成近黑色
        assert!(stops.iter().any(|c| c.r > c.g && c.r > c.b));
        assert!(stops.iter().any(|c| c.b > c.r && c.b > c.g));
        assert!(stops.iter().any(|c| c.g > c.r && c.g > c.b));
        assert!(luma(stops[2]) >= 200.0, "highlight too dark: {:?}", stops);
        assert!(luma(stops[1]) >= 120.0, "mid too dark: {:?}", stops);
    }

    #[test]
    fn dark_cover_colors_are_brightened_not_near_black() {
        let mut px = Vec::new();
        px.extend(std::iter::repeat(Rgb::new(32, 10, 14)).take(700));
        px.extend(std::iter::repeat(Rgb::new(50, 18, 22)).take(200));
        px.extend(std::iter::repeat(Rgb::new(10, 8, 12)).take(100));
        let (name, stops) = palette_from_pixels(px.into_iter()).expect("should extract");
        assert!(name.starts_with("封面 #"));
        assert_eq!(stops.len(), 3);
        assert!(luma(stops[0]) >= 45.0, "shadow too dark: {:?}", stops);
        assert!(luma(stops[1]) >= 120.0, "mid too dark: {:?}", stops);
        assert!(luma(stops[2]) >= 200.0, "highlight too dark: {:?}", stops);
        assert!(stops[1].r > stops[1].b, "hue should stay red: {:?}", stops);
    }

    #[test]
    fn single_color_cover_derives_contrast_stops() {
        let px = std::iter::repeat(Rgb::new(120, 60, 200)).take(100);
        let (_, stops) = palette_from_pixels(px).expect("should extract");
        assert_eq!(stops.len(), 3);
        assert!(luma(stops[2]) - luma(stops[0]) >= 70.0);
        assert_ne!(stops[0], stops[1]);
        assert_ne!(stops[1], stops[2]);
    }

    #[test]
    fn grayscale_cover_falls_back_to_all_pixels() {
        let mut px = Vec::new();
        px.extend(std::iter::repeat(Rgb::new(128, 128, 128)).take(90));
        px.extend(std::iter::repeat(Rgb::new(60, 60, 60)).take(10));
        let (_, stops) = palette_from_pixels(px.into_iter()).expect("should extract");
        assert_eq!(stops.len(), 3);
    }

    #[test]
    fn theme_color_fallback_builds_palette() {
        let colors = [Rgb::new(157, 16, 21), Rgb::new(69, 7, 9)];
        let (name, stops) = palette_from_colors(&colors).expect("should build");
        assert!(name.starts_with("封面 #"));
        assert_eq!(stops.len(), 3);
        assert!(luma(stops[1]) >= 120.0, "fallback mid too dark: {:?}", stops);
        assert!(luma(stops[2]) >= 200.0, "fallback highlight too dark: {:?}", stops);
        assert!(stops[1].r > stops[1].g, "fallback hue should stay red");
    }

    #[test]
    #[ignore = "live probe：访问真实网易云封面 URL"]
    fn cover_live_probe() {
        let url = "https://p4.music.126.net/7L4ROhfRFkJxroC3zbqPqw==/109951171796456806.jpg";
        let palette = fetch_palette(Some(url), &[]).expect("should fetch and extract");
        let lumas: Vec<f32> = palette.stops.iter().map(|c| luma(*c)).collect();
        println!(
            "COVER LIVE: name={} stops={:?} lumas={:?}",
            palette.name, palette.stops, lumas
        );
        assert!(luma(palette.stops[1]) >= 110.0, "mid too dark: {lumas:?}");
        assert!(luma(palette.stops[2]) >= 190.0, "highlight too dark: {lumas:?}");
    }

    #[test]
    fn decodes_png_cover_pixels() {
        use image::{ImageBuffer, Rgb as ImgRgb};
        let img: ImageBuffer<ImgRgb<u8>, Vec<u8>> =
            ImageBuffer::from_fn(16, 16, |_, _| ImgRgb([30, 120, 220]));
        let mut bytes = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .expect("encode png");
        let decoded = image::load_from_memory(&bytes).expect("decode png");
        let rgb = decoded.to_rgb8();
        assert_eq!(rgb.pixels().count(), 16 * 16);
        assert_eq!(rgb.get_pixel(3, 3).0, [30, 120, 220]);
    }
}
