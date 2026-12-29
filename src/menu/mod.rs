//! 主菜单 v3：流动渐变外框 + 扫光大字横幅 + 渐变高亮选中条 + 可展开/收起的分类列表
//! 操作：↑↓ / W S 移动，Enter / → 展开或收起分类，← 收起分类，C 设置配色，Q / Esc 退出
//! 放歌时自动读取网易云当前歌曲封面，取出现最多的颜色生成当前会话的配色。
//!
//! 防闪烁：每帧先在内存里拼好完整内容，用同步更新序列（?2026h…?2026l）一次性写出；
//! 不再每帧全屏 Clear，而是先给每行铺空格再画内容，清掉展开/收起后的残留。

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use crossterm::cursor::{Hide, Show};
use crossterm::terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::execute;

use crate::color::Palette;
use crate::plugins::Registry;

mod actions;
mod event_loop;
mod login_view;
mod main_view;
mod notify;
mod palette_editor_view;
mod picker_view;
mod state;
#[cfg(test)]
mod tests;
mod widgets;

use event_loop::event_loop;

/// 进入主菜单（阻塞直到用户退出），结束后恢复终端状态
pub fn run(banner: &str, palette: &'static Palette, registry: Registry) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, Hide, Clear(ClearType::All))?;

    // 崩溃保护：即使菜单里 panic，也先恢复终端、把信息写进 exe 目录 Config/crash.log
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
        let info_text = format!("{info}");
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        let mut logged = false;
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let cfg = dir.join("Config");
                let _ = std::fs::create_dir_all(&cfg);
                if let Ok(mut f) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(cfg.join("crash.log"))
                {
                    use std::io::Write as _;
                    let now = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let _ = writeln!(f, "==== panic @ unix {now} ====");
                    let _ = writeln!(f, "{info_text}");
                    let _ = writeln!(f, "{backtrace}");
                    logged = true;
                }
            }
        }
        // 登录状态下自动上报崩溃到账号服务器；最多阻塞 4 秒，避免退出时卡死
        if logged {
            let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
            let msg = info_text.clone();
            let bt = backtrace.clone();
            let spawned = std::thread::Builder::new()
                .name("phosphor-crash-report".into())
                .spawn(move || {
                    let _ = crate::server::report_crash_if_logged_in(&msg, &bt);
                    let _ = done_tx.send(());
                })
                .is_ok();
            if spawned {
                let _ = done_rx.recv_timeout(std::time::Duration::from_secs(4));
            }
        }
        prev_hook(info);
    }));

    let result = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        event_loop(&mut stdout, banner, palette, registry)
    })) {
        Ok(r) => r,
        Err(_) => Err(io::Error::other("菜单运行时崩溃，详情见 Config/crash.log")),
    };

    let _ = execute!(stdout, Show, LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
    result
}
