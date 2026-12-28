//! 系统监视器：CPU / 内存 / 磁盘 / 网络实时曲线，用 Braille 点阵绘制波形。
//!
//! Windows 下直接调用 kernel32 / iphlpapi 的系统计数接口，不依赖外部命令或额外 crate。

use std::collections::VecDeque;
use std::io::{self, Write};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::queue;
use crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate};

use crate::color::{self, Palette, Rgb};
use crate::ui::{
    display_width, draw_too_small, fg, gradient_rule_plain, put_at, queue_clear_screen, scale,
    terminal_cols_rows, truncate_width,
};

use super::braille::{render_braille, Canvas, BG};

const WHITE: Rgb = Rgb::new(244, 248, 255);
const MIN_COLS: usize = 64;
const MIN_ROWS: usize = 20;
const HISTORY_CAP: usize = 140;
const SAMPLE_INTERVAL_MS: u64 = 350;

#[derive(Default, Clone, Copy)]
struct Sample {
    cpu: f32,
    mem_pct: f32,
    mem_used_gb: f32,
    mem_total_gb: f32,
    disk_pct: f32,
    disk_used_gb: f32,
    disk_total_gb: f32,
    net_down_bps: f32,
    net_up_bps: f32,
}

/// 给分屏画廊 / 屏保用的轻量采样接口
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct QuickStats {
    pub cpu: f32,
    pub mem_pct: f32,
    pub disk_pct: f32,
    pub net_down_bps: f32,
    pub net_up_bps: f32,
}

pub(crate) struct QuickMonitor {
    sampler: Sampler,
}

impl QuickMonitor {
    pub(crate) fn new() -> Self {
        let mut sampler = Sampler::new();
        // 首次采样只建立基线（CPU / 网络速率需要前后两次差值）
        let _ = sampler.sample();
        Self { sampler }
    }

    pub(crate) fn sample(&mut self) -> QuickStats {
        let s = self.sampler.sample();
        QuickStats {
            cpu: s.cpu,
            mem_pct: s.mem_pct,
            disk_pct: s.disk_pct,
            net_down_bps: s.net_down_bps,
            net_up_bps: s.net_up_bps,
        }
    }
}

#[cfg(windows)]
mod win {
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct FileTime {
        pub low: u32,
        pub high: u32,
    }

    impl FileTime {
        pub fn value(self) -> u64 {
            ((self.high as u64) << 32) | self.low as u64
        }
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct MemoryStatusEx {
        pub length: u32,
        pub memory_load: u32,
        pub total_phys: u64,
        pub avail_phys: u64,
        pub total_page_file: u64,
        pub avail_page_file: u64,
        pub total_virtual: u64,
        pub avail_virtual: u64,
        pub avail_extended_virtual: u64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MibIfRow {
        pub wsz_name: [u16; 256],
        pub dw_index: u32,
        pub dw_type: u32,
        pub dw_mtu: u32,
        pub dw_speed: u32,
        pub dw_phys_addr_len: u32,
        pub b_phys_addr: [u8; 8],
        pub dw_admin_status: u32,
        pub dw_oper_status: u32,
        pub dw_last_change: u32,
        pub dw_in_octets: u32,
        pub dw_in_ucast_pkts: u32,
        pub dw_in_nucast_pkts: u32,
        pub dw_in_discards: u32,
        pub dw_in_errors: u32,
        pub dw_in_unknown_protos: u32,
        pub dw_out_octets: u32,
        pub dw_out_ucast_pkts: u32,
        pub dw_out_nucast_pkts: u32,
        pub dw_out_discards: u32,
        pub dw_out_errors: u32,
        pub dw_out_qlen: u32,
        pub dw_descr_len: u32,
        pub b_descr: [u8; 256],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GetSystemTimes(idle: *mut FileTime, kernel: *mut FileTime, user: *mut FileTime) -> i32;
        pub fn GlobalMemoryStatusEx(out: *mut MemoryStatusEx) -> i32;
        pub fn GetDiskFreeSpaceExW(
            path: *const u16,
            free_avail: *mut u64,
            total: *mut u64,
            total_free: *mut u64,
        ) -> i32;
    }

    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        pub fn GetIfTable(table: *mut u8, size: *mut u32, order: i32) -> u32;
    }
}

struct Sampler {
    #[cfg(windows)]
    prev_cpu: Option<(u64, u64, u64)>,
    prev_net: Option<(u64, u64, Instant)>,
}

impl Sampler {
    fn new() -> Self {
        Self {
            #[cfg(windows)]
            prev_cpu: None,
            prev_net: None,
        }
    }

    fn sample(&mut self) -> Sample {
        let mut s = Sample::default();
        #[cfg(windows)]
        {
            s.cpu = self.cpu_percent();
            let (mem_pct, used, total) = memory_state();
            s.mem_pct = mem_pct;
            s.mem_used_gb = used;
            s.mem_total_gb = total;
            let (disk_pct, disk_used, disk_total) = disk_state();
            s.disk_pct = disk_pct;
            s.disk_used_gb = disk_used;
            s.disk_total_gb = disk_total;
            let (down, up) = self.net_rates();
            s.net_down_bps = down;
            s.net_up_bps = up;
        }
        s
    }

    #[cfg(windows)]
    fn cpu_percent(&mut self) -> f32 {
        let mut idle = win::FileTime::default();
        let mut kernel = win::FileTime::default();
        let mut user = win::FileTime::default();
        let ok = unsafe { win::GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        if ok == 0 {
            return 0.0;
        }
        let cur = (idle.value(), kernel.value(), user.value());
        let Some(prev) = self.prev_cpu else {
            self.prev_cpu = Some(cur);
            return 0.0;
        };
        self.prev_cpu = Some(cur);
        let d_idle = cur.0.wrapping_sub(prev.0);
        let d_kernel = cur.1.wrapping_sub(prev.1);
        let d_user = cur.2.wrapping_sub(prev.2);
        let total = d_kernel.saturating_add(d_user);
        if total == 0 {
            return 0.0;
        }
        (1.0 - d_idle as f32 / total as f32).clamp(0.0, 1.0) * 100.0
    }

    #[cfg(windows)]
    fn net_rates(&mut self) -> (f32, f32) {
        let now = Instant::now();
        let Some((in_b, out_b)) = net_totals() else {
            return (0.0, 0.0);
        };
        let Some((prev_in, prev_out, prev_t)) = self.prev_net else {
            self.prev_net = Some((in_b, out_b, now));
            return (0.0, 0.0);
        };
        let dt = now.duration_since(prev_t).as_secs_f32();
        if dt < 0.02 {
            return (0.0, 0.0);
        }
        self.prev_net = Some((in_b, out_b, now));
        let d_in = in_b.wrapping_sub(prev_in);
        let d_out = out_b.wrapping_sub(prev_out);
        // 计数器回绕或网卡重置时差值会异常巨大，直接按 0 处理
        let down = if d_in < 200_000_000_000 {
            d_in as f32 / dt
        } else {
            0.0
        };
        let up = if d_out < 200_000_000_000 {
            d_out as f32 / dt
        } else {
            0.0
        };
        (down, up)
    }
}

#[cfg(windows)]
fn memory_state() -> (f32, f32, f32) {
    let mut st = win::MemoryStatusEx::default();
    st.length = std::mem::size_of::<win::MemoryStatusEx>() as u32;
    let ok = unsafe { win::GlobalMemoryStatusEx(&mut st) };
    if ok == 0 || st.total_phys == 0 {
        return (0.0, 0.0, 0.0);
    }
    let total = st.total_phys as f32 / 1024.0 / 1024.0 / 1024.0;
    let used = (st.total_phys.saturating_sub(st.avail_phys)) as f32 / 1024.0 / 1024.0 / 1024.0;
    ((used / total) * 100.0, used, total)
}

#[cfg(windows)]
fn disk_state() -> (f32, f32, f32) {
    let mut drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    if !drive.ends_with('\\') {
        drive.push('\\');
    }
    let wide: Vec<u16> = drive.encode_utf16().chain(std::iter::once(0)).collect();
    let mut avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe { win::GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut total_free) };
    if ok == 0 || total == 0 {
        return (0.0, 0.0, 0.0);
    }
    let total_gb = total as f32 / 1024.0 / 1024.0 / 1024.0;
    let free_gb = avail as f32 / 1024.0 / 1024.0 / 1024.0;
    let used_gb = (total_gb - free_gb).max(0.0);
    ((used_gb / total_gb) * 100.0, used_gb, total_gb)
}

#[cfg(windows)]
fn net_totals() -> Option<(u64, u64)> {
    // 确认 FFI 结构与 Windows SDK 的 MIB_IFROW 大小一致（860 字节）
    const _: () = assert!(std::mem::size_of::<win::MibIfRow>() == 860);
    let mut size = 0u32;
    let ret = unsafe { win::GetIfTable(std::ptr::null_mut(), &mut size, 0) };
    // 122 = ERROR_INSUFFICIENT_BUFFER
    if ret != 122 || size < 4 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let ret = unsafe { win::GetIfTable(buf.as_mut_ptr(), &mut size, 0) };
    if ret != 0 {
        return None;
    }
    let count = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let row_size = std::mem::size_of::<win::MibIfRow>();
    let base = 4usize;
    if buf.len() < base + count.saturating_mul(row_size) {
        return None;
    }
    let mut total_in = 0u64;
    let mut total_out = 0u64;
    for i in 0..count {
        let off = base + i * row_size;
        let row = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(off) as *const win::MibIfRow) };
        // IF_OPER_STATUS_UP = 1；跳过软件回环接口（MIB_IF_TYPE_LOOPBACK = 24）
        if row.dw_oper_status == 1 && row.dw_type != 24 {
            total_in = total_in.wrapping_add(row.dw_in_octets as u64);
            total_out = total_out.wrapping_add(row.dw_out_octets as u64);
        }
    }
    Some((total_in, total_out))
}

struct History {
    data: VecDeque<f32>,
    cap: usize,
}

impl History {
    fn new(cap: usize) -> Self {
        Self {
            data: std::iter::repeat_n(0.0f32, cap).collect(),
            cap,
        }
    }

    fn push(&mut self, v: f32) {
        let v = if v.is_finite() { v.max(0.0) } else { 0.0 };
        if self.data.len() >= self.cap {
            self.data.pop_front();
        }
        self.data.push_back(v);
    }

    fn max(&self) -> f32 {
        self.data.iter().copied().fold(0.0f32, f32::max)
    }

    fn clear(&mut self) {
        self.data.clear();
        self.data.extend(std::iter::repeat_n(0.0f32, self.cap));
    }

    fn latest(&self) -> f32 {
        self.data.back().copied().unwrap_or(0.0)
    }
}

struct Monitor {
    cpu: History,
    mem: History,
    disk: History,
    net_down: History,
    net_up: History,
    latest: Sample,
    sampler: Sampler,
    last_sample: Instant,
    paused: bool,
}

impl Monitor {
    fn new() -> Self {
        let mut m = Self {
            cpu: History::new(HISTORY_CAP),
            mem: History::new(HISTORY_CAP),
            disk: History::new(HISTORY_CAP),
            net_down: History::new(HISTORY_CAP),
            net_up: History::new(HISTORY_CAP),
            latest: Sample::default(),
            sampler: Sampler::new(),
            last_sample: Instant::now(),
            paused: false,
        };
        m.sample_now();
        m
    }

    fn sample_now(&mut self) {
        let s = self.sampler.sample();
        self.latest = s;
        self.cpu.push(s.cpu);
        self.mem.push(s.mem_pct);
        self.disk.push(s.disk_pct);
        self.net_down.push(s.net_down_bps);
        self.net_up.push(s.net_up_bps);
        self.last_sample = Instant::now();
    }

    fn reset(&mut self) {
        self.cpu.clear();
        self.mem.clear();
        self.disk.clear();
        self.net_down.clear();
        self.net_up.clear();
        self.last_sample = Instant::now();
    }
}

fn fmt_rate(bps: f32) -> String {
    let bps = bps.max(0.0);
    if bps >= 1024.0 * 1024.0 {
        format!("{:.2} MB/s", bps / (1024.0 * 1024.0))
    } else if bps >= 1024.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{:.0} B/s", bps)
    }
}

fn fmt_gb(gb: f32) -> String {
    if gb >= 1024.0 {
        format!("{:.2} TB", gb / 1024.0)
    } else if gb >= 100.0 {
        format!("{:.0} GB", gb)
    } else {
        format!("{:.1} GB", gb)
    }
}

/// 运行系统监视器模块（阻塞直到用户返回菜单）
pub fn run(out: &mut impl Write, palette: &Palette) -> io::Result<()> {
    let mut viewport = terminal_cols_rows()?;
    let mut mon = Monitor::new();
    let mut clock = 0.0f32;
    let mut last = Instant::now();
    let mut force_clear = true;

    loop {
        let actual = terminal_cols_rows()?;
        if actual != viewport {
            viewport = actual;
            force_clear = true;
        }
        let dt = last.elapsed().as_secs_f32().clamp(0.0, 0.2);
        last = Instant::now();
        if !mon.paused {
            clock += dt;
            if mon.last_sample.elapsed() >= Duration::from_millis(SAMPLE_INTERVAL_MS) {
                mon.sample_now();
            }
        }
        draw_frame(
            out,
            palette,
            &mon,
            clock,
            viewport.0,
            viewport.1,
            force_clear,
        )?;
        force_clear = false;

        if event::poll(Duration::from_millis(50))? {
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
                        KeyCode::Char(' ') => {
                            mon.paused = !mon.paused;
                            if !mon.paused {
                                mon.last_sample = Instant::now();
                            }
                        }
                        KeyCode::Char('r') | KeyCode::Char('R') => mon.reset(),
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

fn draw_chart(
    canvas: &mut Canvas,
    palette: &Palette,
    series: &[(&History, f32, bool)],
    max_val: f32,
    clock: f32,
    mid: Rgb,
) {
    let w = canvas.w;
    let h = canvas.h;
    if w < 4 || h < 4 {
        return;
    }
    let max_val = max_val.max(1.0);

    // 网格横线（25% / 50% / 75%）
    for frac in [0.25f32, 0.5, 0.75] {
        let y = ((1.0 - frac) * (h - 1) as f32).round() as i32;
        for x in (0..w).step_by(3) {
            canvas.add_px(x as i32, y, scale(mid, 0.45), 0.22);
        }
    }

    // 面积填充
    for &(hist, _white_mix, fill) in series {
        if !fill {
            continue;
        }
        let n = hist.data.len();
        if n < 2 {
            continue;
        }
        for x in 0..w {
            let idx = ((x as f32 / (w - 1).max(1) as f32) * (n - 1) as f32).round() as usize;
            let v = (hist.data[idx] / max_val).clamp(0.0, 1.0);
            let y_top = ((1.0 - v) * (h - 1) as f32).round() as i32;
            let col = color::gradient_cycle(
                palette.stops,
                x as f32 / w as f32 * 0.8 + clock * 0.03,
            );
            for y in (y_top..h as i32).step_by(2) {
                let depth = (y - y_top) as f32 / h as f32;
                canvas.add_px(x as i32, y, col, 0.10 * (1.0 - depth * 0.55));
            }
        }
    }

    // 曲线
    for &(hist, white_mix, _fill) in series {
        let n = hist.data.len();
        if n < 2 {
            continue;
        }
        let point = |i: usize| -> (f32, f32) {
            let t = i as f32 / (n - 1) as f32;
            let val = (hist.data[i] / max_val).clamp(0.0, 1.0);
            (t * (w - 1) as f32, (1.0 - val) * (h - 1) as f32)
        };
        let mut prev = point(0);
        for i in 1..n {
            let cur = point(i);
            let base = color::gradient_cycle(
                palette.stops,
                i as f32 / n as f32 * 0.85 + clock * 0.03,
            );
            let col = Rgb::mix(base, WHITE, white_mix);
            canvas.line(prev.0, prev.1, cur.0, cur.1, col, 0.92);
            // 当前值亮点
            if i + 1 == n {
                canvas.glow(cur.0, cur.1, Rgb::mix(col, WHITE, 0.5), 0.85);
            }
            prev = cur;
        }
    }
}

fn draw_panel(
    buf: &mut Vec<u8>,
    palette: &Palette,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    label: &str,
    detail: &str,
    series: &[(&History, f32, bool)],
    max_val: f32,
    clock: f32,
    accent: Rgb,
    mid: Rgb,
) {
    if w < 8 || h < 3 {
        return;
    }
    let label_shown = truncate_width(label, w.saturating_sub(2));
    put_at(
        buf,
        x + 1,
        y,
        &format!("{}● {}{}", fg(accent), fg(WHITE), label_shown),
    );
    let used = display_width(&label_shown) + 2;
    if w > used + 2 {
        let detail_shown = truncate_width(detail, w - used - 1);
        put_at(
            buf,
            x + 1 + used,
            y,
            &format!("{}{}", fg(mid), detail_shown),
        );
    }
    let chart_w = w.saturating_sub(2);
    let chart_rows = h.saturating_sub(1);
    if chart_w < 2 || chart_rows < 1 {
        return;
    }
    let pw = chart_w * 2;
    let ph = chart_rows * 4;
    let mut canvas = Canvas::new(pw, ph);
    draw_chart(&mut canvas, palette, series, max_val, clock, mid);
    let cells = render_braille(&canvas.px, pw, ph);
    for r in 0..chart_rows {
        let mut line = String::with_capacity(chart_w * 6);
        let mut cur_fg: Option<Rgb> = None;
        for cx in 0..chart_w {
            let (ch, c) = cells[r * chart_w + cx];
            if ch != ' ' && cur_fg != Some(c) {
                line.push_str(&fg(c));
                cur_fg = Some(c);
            }
            line.push(ch);
        }
        put_at(buf, x + 1, y + 1 + r, &line);
    }
}

fn draw_frame(
    out: &mut impl Write,
    palette: &Palette,
    mon: &Monitor,
    clock: f32,
    cols: usize,
    tty_rows: usize,
    force_clear: bool,
) -> io::Result<()> {
    if cols < MIN_COLS || tty_rows < MIN_ROWS {
        return draw_too_small(out, cols, tty_rows, palette, MIN_COLS, MIN_ROWS);
    }
    let cols = cols.max(MIN_COLS);
    let rows = tty_rows.max(MIN_ROWS);
    let inner_w = cols.saturating_sub(2);
    let content_top = 3usize;
    let content_bottom = rows.saturating_sub(4);
    let content_rows = content_bottom.saturating_sub(content_top) + 1;
    let meter_row = rows.saturating_sub(3);
    let footer_row = rows.saturating_sub(2);

    let accent = *palette.stops.last().unwrap_or(&WHITE);
    let mid = palette.stops[palette.stops.len() / 2];
    let dim = Rgb::new(112, 122, 146);
    let phase_border = -clock * 0.06;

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

    let title = " PHOSPHOR // 系统监视器 ";
    put_at(&mut buf, 3, 0, &format!("{}{}", fg(accent), title));
    let ver = format!(" v{} ", crate::version::APP_VERSION);
    let ver_w = display_width(&ver);
    let ver_x = cols.saturating_sub(ver_w + 2);
    if ver_x > 3 + display_width(title) + 1 {
        put_at(&mut buf, ver_x, 0, &format!("{}{}", fg(mid), ver));
    }

    let left_info = "◈ SYSMON · 实时性能曲线 · CPU / 内存 / 磁盘 / 网络";
    put_at(
        &mut buf,
        2,
        1,
        &format!("{}{}", fg(WHITE), truncate_width(left_info, inner_w.saturating_sub(18))),
    );
    let (status_text, status_color) = if mon.paused {
        ("‖ 已暂停".to_string(), mid)
    } else {
        ("● LIVE".to_string(), accent)
    };
    let status_w = display_width(&status_text);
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

    // ===== 四个面板 =====
    let left_w = inner_w / 2;
    let right_w = inner_w - left_w;
    let top_h = content_rows.div_ceil(2);
    let sep_y = content_top + top_h.saturating_sub(1);
    // 水平分隔线
    if sep_y > content_top && sep_y < content_bottom {
        put_at(
            &mut buf,
            1,
            sep_y,
            &format!("{}{}", fg(scale(mid, 0.35)), "─".repeat(inner_w)),
        );
    }
    let bottom_y = sep_y + 1;
    let bottom_h = content_bottom.saturating_sub(bottom_y) + 1;
    let top_chart_h = top_h.saturating_sub(1);

    let s = &mon.latest;
    let cpu_label = format!("CPU {:>5.1}%", s.cpu);
    let cpu_detail = format!("峰值 {:.0}% · 140 点窗口", mon.cpu.max().min(100.0));
    draw_panel(
        &mut buf,
        palette,
        1,
        content_top,
        left_w,
        top_chart_h,
        &cpu_label,
        &cpu_detail,
        &[(&mon.cpu, 0.0, true)],
        100.0,
        clock,
        accent,
        mid,
    );

    let mem_label = format!(
        "内存 {:>5.1}%  {}/{}",
        s.mem_pct,
        fmt_gb(s.mem_used_gb),
        fmt_gb(s.mem_total_gb)
    );
    let mem_detail = format!("峰值 {:.0}%", mon.mem.max());
    draw_panel(
        &mut buf,
        palette,
        1 + left_w,
        content_top,
        right_w,
        top_chart_h,
        &mem_label,
        &mem_detail,
        &[(&mon.mem, 0.12, true)],
        100.0,
        clock,
        accent,
        mid,
    );

    let disk_label = format!(
        "磁盘 {:>5.1}%  {}/{}",
        s.disk_pct,
        fmt_gb(s.disk_used_gb),
        fmt_gb(s.disk_total_gb)
    );
    draw_panel(
        &mut buf,
        palette,
        1,
        bottom_y,
        left_w,
        bottom_h,
        &disk_label,
        "系统盘使用率",
        &[(&mon.disk, 0.0, true)],
        100.0,
        clock,
        accent,
        mid,
    );

    let net_peak = mon.net_down.max().max(mon.net_up.max()).max(1024.0) * 1.15;
    let net_label = format!(
        "网络  ↓ {}  ↑ {}",
        fmt_rate(mon.net_down.latest()),
        fmt_rate(mon.net_up.latest())
    );
    let net_detail = format!("峰值 {}", fmt_rate(net_peak));
    draw_panel(
        &mut buf,
        palette,
        1 + left_w,
        bottom_y,
        right_w,
        bottom_h,
        &net_label,
        &net_detail,
        &[
            (&mon.net_down, 0.0, true),
            (&mon.net_up, 0.55, false),
        ],
        net_peak,
        clock,
        accent,
        mid,
    );

    // ===== 底部提示 =====
    let meter = format!(
        " CPU {:>5.1}%   内存 {:>5.1}%   磁盘 {:>5.1}%   网络 ↓ {}  ↑ {}   采样间隔 {}ms ",
        s.cpu,
        s.mem_pct,
        s.disk_pct,
        fmt_rate(s.net_down_bps),
        fmt_rate(s.net_up_bps),
        SAMPLE_INTERVAL_MS
    );
    let meter_shown = truncate_width(&meter, inner_w.saturating_sub(2));
    let mut styled = String::new();
    let mut cur: Option<Rgb> = None;
    for (i, ch) in meter_shown.chars().enumerate() {
        let c = color::gradient_cycle(palette.stops, i as f32 / 78.0 + clock * 0.035);
        if cur != Some(c) {
            styled.push_str(&fg(c));
            cur = Some(c);
        }
        styled.push(ch);
    }
    put_at(&mut buf, 2, meter_row, &styled);

    let hint = format!(
        " Q / Esc 返回菜单    空格 {}    R 清空历史    Braille 点阵 · 实时系统监视",
        if mon.paused { "继续" } else { "暂停" }
    );
    let hint_shown = truncate_width(&hint, inner_w.saturating_sub(2));
    put_at(&mut buf, 2, footer_row, &format!("{}{}", fg(dim), hint_shown));

    write!(buf, "\x1b[0m")?;
    queue!(buf, EndSynchronizedUpdate)?;
    out.write_all(&buf)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_monitor() -> Monitor {
        let mut m = Monitor {
            cpu: History::new(32),
            mem: History::new(32),
            disk: History::new(32),
            net_down: History::new(32),
            net_up: History::new(32),
            latest: Sample {
                cpu: 23.5,
                mem_pct: 61.2,
                mem_used_gb: 9.8,
                mem_total_gb: 16.0,
                disk_pct: 54.0,
                disk_used_gb: 512.0,
                disk_total_gb: 953.0,
                net_down_bps: 1_500_000.0,
                net_up_bps: 84_000.0,
            },
            sampler: Sampler::new(),
            last_sample: Instant::now(),
            paused: false,
        };
        for i in 0..32 {
            m.cpu.push(20.0 + (i as f32 * 0.7).sin() * 12.0 + 15.0);
            m.mem.push(60.0 + (i as f32 * 0.3).cos() * 4.0);
            m.disk.push(54.0);
            m.net_down.push(800_000.0 + (i as f32 * 0.5).sin().abs() * 1_200_000.0);
            m.net_up.push(60_000.0 + (i as f32 * 0.8).cos().abs() * 50_000.0);
        }
        m
    }

    #[test]
    fn rate_and_size_formatting() {
        assert_eq!(fmt_rate(512.0), "512 B/s");
        assert_eq!(fmt_rate(2048.0), "2 KB/s");
        assert_eq!(fmt_rate(2.5 * 1024.0 * 1024.0), "2.50 MB/s");
        assert_eq!(fmt_gb(16.0), "16.0 GB");
        assert_eq!(fmt_gb(512.0), "512 GB");
        assert_eq!(fmt_gb(2048.0), "2.00 TB");
    }

    #[test]
    fn history_keeps_capacity_and_max() {
        let mut h = History::new(8);
        assert_eq!(h.data.len(), 8);
        for v in [1.0, 5.0, 2.0, -3.0, 8.0] {
            h.push(v);
        }
        assert_eq!(h.data.len(), 8);
        assert!((h.max() - 8.0).abs() < 1e-5);
        assert_eq!(h.latest(), 8.0);
        h.clear();
        assert_eq!(h.data.len(), 8);
        assert_eq!(h.max(), 0.0);
    }

    #[test]
    fn draw_frame_renders_all_panels_and_respects_min_size() {
        let mon = test_monitor();
        let mut out = Vec::new();
        draw_frame(&mut out, &color::PALETTES[0], &mon, 1.5, 100, 30, true).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("系统监视器"));
        assert!(text.contains("SYSMON"));
        assert!(text.contains("CPU"));
        assert!(text.contains("内存"));
        assert!(text.contains("磁盘"));
        assert!(text.contains("网络"));
        assert!(text.chars().any(|c| ('\u{2800}'..='\u{28ff}').contains(&c)));

        let mut tiny = Vec::new();
        draw_frame(&mut tiny, &color::PALETTES[0], &mon, 1.5, 30, 10, true).unwrap();
        assert!(String::from_utf8_lossy(&tiny).contains("窗口太小"));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "live probe：读取本机真实 CPU / 内存 / 磁盘 / 网络"]
    fn sysmon_live_probe() {
        let mut sampler = Sampler::new();
        let _ = sampler.sample();
        std::thread::sleep(Duration::from_millis(400));
        let s = sampler.sample();
        assert!((0.0..=100.0).contains(&s.cpu));
        assert!((0.0..=100.0).contains(&s.mem_pct));
        assert!(s.mem_total_gb > 0.0);
        assert!((0.0..=100.0).contains(&s.disk_pct));
        assert!(s.disk_total_gb > 0.0);
    }
}