//! 启动画面与初始化：彩色 ASCII 横幅、欢迎语、分阶段渐变加载条与行内 Done。

use std::io::{self, Write};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::achievements::{Achievements, Flag};
use crate::color::{self, Palette, Rgb};
use crate::config;
use crate::online_menu;
use crate::plugins::{self, Registry};
use crate::spinner;
use crate::ui;

pub const BANNER: &str = r#"
 ______  __  __   ______   ______   ______  __  __   ______   ______    
/\  == \/\ \_\ \ /\  __ \ /\  ___\ /\  == \/\ \_\ \ /\  __ \ /\  == \   
\ \  _-/\ \  __ \\ \ \/\ \\ \___  \\ \  _-/\ \  __ \\ \ \/\ \\ \  __<   
 \ \_\   \ \_\ \_\\ \_____\\/\_____\\ \_\   \ \_\ \_\\ \_____\\ \_\ \_\ 
  \/_/    \/_/\/_/ \/_____/ \/_____/ \/_/    \/_/\/_/ \/_____/ \/_/ /_/ 
"#;

/// 每个启动阶段至少展示的动画时长，保证加载条平滑不突兀。
const STAGE_MIN: Duration = Duration::from_millis(420);
const FRAME_INTERVAL: Duration = Duration::from_millis(33);
const BAR_WIDTH: usize = 28;
const LABEL_WIDTH: usize = 20;
const SPINNER_MARKERS: [char; 4] = ['◐', '◓', '◑', '◒'];

fn accent_of(palette: &Palette) -> Rgb {
    *palette
        .stops
        .last()
        .unwrap_or(&Rgb::new(255, 255, 255))
}

/// 打印彩色横幅和欢迎语
pub fn print_splash(banner: &str, palette: &Palette, welcome: &str) {
    println!();
    print!("{}", color::paint_banner(banner, palette.stops));
    println!();
    let accent = accent_of(palette);
    let msg = format!("  {welcome}");
    println!("{}", color::paint(&msg, accent));
    // 立即刷出横幅，确保后续初始化加载条开始时横幅已经完整显示
    let _ = io::stdout().flush();
}

/// 启动完成后交给主菜单的状态
pub struct StartupState {
    pub registry: Registry,
    pub palette: &'static Palette,
}

/// 计算进度条填充格数与末尾半格字符（8 阶平滑填充）。
fn bar_fill(progress: f32) -> (usize, Option<char>) {
    let exact = progress.clamp(0.0, 1.0) * BAR_WIDTH as f32;
    let full = (exact.floor() as usize).min(BAR_WIDTH);
    let frac = exact - full as f32;
    if full >= BAR_WIDTH || frac < 0.125 {
        return (full, None);
    }
    let partial = ['▏', '▎', '▍', '▌', '▋', '▊', '▉'];
    let idx = ((frac * 8.0).floor() as usize).saturating_sub(1).min(6);
    (full, Some(partial[idx]))
}

/// 渲染带循环渐变 + 扫光高光的加载条。
fn render_progress_bar(palette: &Palette, progress: f32, tick: usize) -> String {
    let (full, partial) = bar_fill(progress);
    let white = Rgb::new(255, 255, 255);
    let dim = Rgb::new(58, 64, 82);
    let phase = tick as f32 * 0.022 + progress * 0.30;
    let sweep = (tick as f32 * 0.035).rem_euclid(1.18) - 0.09;
    let mut out = String::new();
    for i in 0..BAR_WIDTH {
        if i < full {
            let t = i as f32 / BAR_WIDTH as f32;
            let base = color::gradient_cycle(palette.stops, t + phase);
            let d = (t - sweep) / 0.10;
            let glint = (-d * d).exp() * 0.60;
            let cell = Rgb::mix(base, white, 0.10 + glint);
            out.push_str(&color::paint("█", cell));
        } else if i == full && partial.is_some() {
            let t = i as f32 / BAR_WIDTH as f32;
            let base = color::gradient_cycle(palette.stops, t + phase);
            let cell = Rgb::mix(base, white, 0.16);
            out.push_str(&color::paint(&partial.unwrap().to_string(), cell));
        } else {
            out.push_str(&color::paint("░", dim));
        }
    }
    out
}

/// 渲染一行启动阶段：marker（进行中/成功/失败）+ 阶段编号 + 名称 + 渐变加载条 + 百分比。
fn render_stage_line(
    palette: &Palette,
    stage: usize,
    total: usize,
    label: &str,
    progress: f32,
    tick: usize,
    marker: Option<char>,
    failed: bool,
) -> String {
    let accent = accent_of(palette);
    let white = Rgb::new(232, 237, 248);
    let dim = Rgb::new(108, 116, 138);
    let red = Rgb::new(255, 86, 98);
    let marker_ch = marker.unwrap_or(SPINNER_MARKERS[tick % SPINNER_MARKERS.len()]);
    let marker_color = if failed { red } else { accent };
    let label_text = ui::pad_right(&ui::truncate_width(label, LABEL_WIDTH), LABEL_WIDTH);
    let label_color = if failed { red } else { white };
    let pct = (progress.clamp(0.0, 1.0) * 100.0).round() as usize;
    let bar = render_progress_bar(palette, progress, tick);
    format!(
        "  {} {} {}  {} {} {}{}",
        color::paint(&marker_ch.to_string(), marker_color),
        color::paint(&format!("{stage}/{total}"), dim),
        color::paint(&label_text, label_color),
        color::paint("[", dim),
        bar,
        color::paint("]", dim),
        color::paint(&format!(" {:>3}%", pct), if failed { red } else { white })
    )
}

struct Loader<'a> {
    palette: &'a Palette,
    total: usize,
    completed: usize,
    frame: usize,
}

impl<'a> Loader<'a> {
    fn new(palette: &'a Palette, total: usize) -> Self {
        Self {
            palette,
            total,
            completed: 0,
            frame: 0,
        }
    }

    fn draw_active(&mut self, stage: usize, label: &str, progress: f32) {
        let line = render_stage_line(
            self.palette,
            stage,
            self.total,
            label,
            progress,
            self.frame,
            None,
            false,
        );
        self.frame = self.frame.wrapping_add(1);
        let mut out = io::stdout();
        let _ = write!(out, "\r\x1b[2K{}", line);
        let _ = out.flush();
    }

    /// 在后台线程执行真实任务，同时在前台平滑推进本阶段加载条；
    /// 任务提前完成也会播完本阶段最短动画，任务较慢时进度停在 90% 等待真实结果。
    fn run_stage<T, E>(
        &mut self,
        label: &str,
        task: impl FnOnce() -> Result<T, E> + Send + 'static,
        last: bool,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: Send + 'static,
    {
        let stage = self.completed + 1;
        let stage_start = self.completed as f32 / self.total as f32;
        let stage_end = stage as f32 / self.total as f32;
        let started = Instant::now();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("phosphor-boot".into())
            .spawn(move || {
                let _ = tx.send(task());
            })
            .expect("无法创建启动加载线程");

        let mut result: Option<Result<T, E>> = None;
        loop {
            if result.is_none() {
                match rx.try_recv() {
                    Ok(value) => result = Some(value),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        let failed = render_stage_line(
                            self.palette,
                            stage,
                            self.total,
                            label,
                            stage_end,
                            self.frame,
                            Some('✗'),
                            true,
                        );
                        let mut out = io::stdout();
                        let _ = writeln!(out, "\r\x1b[2K{}", failed);
                        panic!("启动加载任务异常终止：{label}");
                    }
                }
            }
            let elapsed = started.elapsed();
            let t = (elapsed.as_secs_f32() / STAGE_MIN.as_secs_f32()).clamp(0.0, 1.0);
            let progress = if result.is_some() {
                let eased = 1.0 - (1.0 - t).powi(3);
                stage_start + (stage_end - stage_start) * eased
            } else {
                let eased = 1.0 - (1.0 - t).powi(2);
                stage_start + (stage_end - stage_start) * 0.90 * eased
            };
            self.draw_active(stage, label, progress);
            if result.is_some() && elapsed >= STAGE_MIN {
                break;
            }
            thread::sleep(FRAME_INTERVAL);
        }

        let result = result.expect("启动阶段结果缺失");
        let ok = result.is_ok();
        let line = render_stage_line(
            self.palette,
            stage,
            self.total,
            label,
            stage_end,
            self.frame,
            Some(if ok { '✓' } else { '✗' }),
            !ok,
        );
        let mut out = io::stdout();
        if ok {
            self.completed += 1;
            if last {
                // Done 与加载条同处最后一行
                let prefix = format!("\r\x1b[2K{}  ", line);
                let accent = accent_of(self.palette);
                spinner::type_text(&prefix, "Done", Duration::from_millis(60), |c| {
                    color::paint(&c.to_string(), accent)
                });
            } else {
                let _ = writeln!(out, "\r\x1b[2K{}", line);
                let _ = out.flush();
            }
        } else {
            let _ = writeln!(out, "\r\x1b[2K{}", line);
            let _ = out.flush();
        }
        result
    }
}

/// 按阶段执行真实启动初始化并显示渐变加载条：
/// 配置与默认文件 → 本地在线菜单缓存校验（不联网）→ 插件与主题加载 → 成就与启动状态。
pub fn initialize(
    palette: &'static Palette,
    seasonal: Option<&'static Palette>,
) -> io::Result<StartupState> {
    let total = 4usize;
    let mut loader = Loader::new(palette, total);
    println!();

    if let Err(err) = loader.run_stage("核心配置与默认文件", config::init, false) {
        return Err(err);
    }

    let _ = loader.run_stage::<(), ()>(
        "在线菜单缓存校验",
        || {
            online_menu::init_local_at_startup();
            Ok(())
        },
        false,
    );

    let registry = loader
        .run_stage::<Registry, ()>("插件与主题加载", || Ok(plugins::Registry::load()), false)
        .unwrap_or_else(|_| unreachable!());
    let final_palette = registry.palette(palette);

    let seasonal_name = seasonal.map(|p| p.name);
    let final_name = final_palette.name;
    let _ = loader.run_stage::<(), ()>(
        "启动状态与成就",
        move || {
            let mut ach = Achievements::load();
            if seasonal_name == Some(final_name) {
                ach.unlock_flag(Flag::Seasonal);
            }
            Ok(())
        },
        true,
    );

    Ok(StartupState {
        registry,
        palette: final_palette,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_fill_is_bounded_and_smooth() {
        assert_eq!(bar_fill(0.0), (0, None));
        assert_eq!(bar_fill(1.0), (BAR_WIDTH, None));
        let (full, partial) = bar_fill(0.5);
        assert_eq!(full, BAR_WIDTH / 2);
        assert_eq!(partial, None);
        let (_, partial) = bar_fill(0.25 + 0.5 / BAR_WIDTH as f32);
        assert!(partial.is_some(), "应渲染半格字符以平滑过渡");
    }

    #[test]
    fn stage_line_contains_label_and_percentage() {
        let palette = &color::all_palettes()[0];
        let line = render_stage_line(palette, 2, 4, "插件与主题加载", 0.5, 0, Some('✓'), false);
        assert!(line.contains("2/4"));
        assert!(line.contains("插件与主题加载"));
        assert!(line.contains("50%"));
        assert!(line.contains('✓'));
    }
}