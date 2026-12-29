//! 终端行内逐字输出工具

use std::io::{self, Write};
use std::thread::sleep;
use std::time::Duration;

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