//! 插件动作的运行时辅助：临时退出菜单全屏/raw 模式执行命令，以及打开外部链接。

use std::io::{self, Write};
use std::process::Command;

use crossterm::cursor::{Hide, Show};
use crossterm::execute;
use crossterm::terminal::{
    self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen,
};

use crate::color::{self, Palette, Rgb};

/// 暂时离开主菜单界面，在真实终端里执行命令；结束后按 Enter 返回并恢复菜单界面。
/// 返回可显示在菜单底栏的状态文本。
pub(crate) fn run_command(
    out: &mut impl Write,
    palette: &Palette,
    command: &str,
) -> io::Result<String> {
    out.flush()?;
    terminal::disable_raw_mode()?;
    execute!(io::stdout(), Show, LeaveAlternateScreen)?;
    io::stdout().flush()?;

    let status_text = execute_shell(command);

    let accent = *palette
        .stops
        .last()
        .unwrap_or(&Rgb::new(255, 255, 255));
    print!(
        "\n{}\n{}",
        color::paint(&status_text, accent),
        color::paint("按 Enter 返回 Phosphor…", Rgb::new(140, 146, 164))
    );
    io::stdout().flush()?;
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);

    terminal::enable_raw_mode()?;
    execute!(
        io::stdout(),
        EnterAlternateScreen,
        Hide,
        Clear(ClearType::All)
    )?;
    io::stdout().flush()?;
    Ok(status_text)
}

fn execute_shell(command: &str) -> String {
    #[cfg(windows)]
    let result = Command::new("cmd").args(["/C", command]).status();
    #[cfg(not(windows))]
    let result = Command::new("sh").args(["-c", command]).status();

    match result {
        Ok(status) if status.success() => "命令执行完成".to_string(),
        Ok(status) => match status.code() {
            Some(code) => format!("命令已结束（退出码 {code}）"),
            None => "命令被终止".to_string(),
        },
        Err(e) => format!("命令启动失败：{e}"),
    }
}

/// 用系统默认程序打开链接
pub(crate) fn open_url(url: &str) -> io::Result<()> {
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.spawn().map(|_| ())
}
