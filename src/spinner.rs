//! 终端行内旋转动画：帧序列为 | / - \

use std::io::{self, Write};
use std::thread::sleep;
use std::time::Duration;

const FRAMES: [char; 4] = ['|', '/', '-', '\\'];

/// 在当前行播放旋转动画，共 `frames` 帧，每帧间隔 `interval`；
/// 渲染内容由 `render` 决定。动画播完后执行真实任务 `task`，
/// 再把整行覆盖为 `finish(是否成功)`（不换行，方便往同一行接着写），并返回任务结果。
pub fn run_task<T, E, F, G>(
    frames: usize,
    interval: Duration,
    render: F,
    task: impl FnOnce() -> Result<T, E>,
    finish: G,
) -> Result<T, E>
where
    F: Fn(char) -> String,
    G: Fn(bool) -> String,
{
    let mut out = io::stdout();
    for i in 0..frames {
        let frame = FRAMES[i % FRAMES.len()];
        let _ = write!(out, "\r\x1b[2K{}", render(frame));
        let _ = out.flush();
        sleep(interval);
    }
    let result = task();
    let _ = write!(out, "\r\x1b[2K{}", finish(result.is_ok()));
    let _ = out.flush();
    result
}

/// 先输出 `prefix`，再把 `text` 的字符逐个（带间隔）输出，最后换行。
/// 每个字符的呈现由 `render` 决定。
pub fn type_text<F>(prefix: &str, text: &str, interval: Duration, render: F)
where
    F: Fn(char) -> String,
{
    let mut out = io::stdout();
    let _ = write!(out, "{prefix}");
    for ch in text.chars() {
        let _ = write!(out, "{}", render(ch));
        let _ = out.flush();
        sleep(interval);
    }
    let _ = writeln!(out);
}
