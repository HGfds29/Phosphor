//! 启动画面与初始化：彩色 ASCII 横幅、欢迎语、旋转初始化动画与行内 Done。

use std::io::{self, Write};
use std::time::Duration;

use crate::color::{self, Palette, Rgb};
use crate::config;
use crate::spinner;

pub const BANNER: &str = r#"
 ______  __  __   ______   ______   ______  __  __   ______   ______    
/\  == \/\ \_\ \ /\  __ \ /\  ___\ /\  == \/\ \_\ \ /\  __ \ /\  == \   
\ \  _-/\ \  __ \\ \ \/\ \\ \___  \\ \  _-/\ \  __ \\ \ \/\ \\ \  __<   
 \ \_\   \ \_\ \_\\ \_____\\/\_____\\ \_\   \ \_\ \_\\ \_____\\ \_\ \_\ 
  \/_/    \/_/\/_/ \/_____/ \/_____/ \/_/    \/_/\/_/ \/_____/ \/_/ /_/ 
"#;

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
    // 立即刷出横幅，确保后续初始化旋转动画开始时横幅已经完整显示
    let _ = io::stdout().flush();
}

/// 旋转动画期间真正执行初始化（创建 Config 和 plugins 目录、生成默认文件），
/// 完成后在同一行逐个打出 Done。
pub fn initialize(palette: &Palette) -> io::Result<()> {
    let accent = accent_of(palette);
    let init_result = spinner::run_task(
        12,
        Duration::from_millis(150),
        |f| color::paint(&format!("    初始化中{f}"), accent),
        config::init,
        |ok| {
            if ok {
                color::paint("    初始化完成 ", accent)
            } else {
                color::paint("    初始化失败 ", Rgb::new(255, 80, 80))
            }
        },
    );
    if init_result.is_ok() {
        spinner::type_text("", "Done", Duration::from_millis(60), |c| {
            color::paint(&format!("{c}"), accent)
        });
    }
    init_result
}