//! SMTC（Windows System Media Transport Controls）读取当前系统的媒体播放会话。
//!
//! 走 WinRT 的 `Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager`
//! （与微软官方 SMTC 示例使用同一套 API），拿到当前媒体的标题、艺术家、专辑、
//! 播放状态与时间轴进度。
//!
//! 后台线程每 0.5 秒轮询一次，菜单主循环用 `Poller::poll()` 非阻塞取最新快照，
//! 这样 WinRT 调用就算偶尔卡顿也不会拖住菜单动画。

#![allow(dead_code)]

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// 简化的播放状态
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Playing,
    Paused,
    Stopped,
    Other,
}

/// 一次 SMTC 快照
#[derive(Clone, Debug)]
pub struct NowPlaying {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app: String,
    pub state: PlaybackState,
    pub position_ms: u64,
    pub duration_ms: u64,
    /// 快照读取时刻，用于在两次轮询之间外推进度
    pub updated_at: Instant,
}

impl NowPlaying {
    /// 从收到快照起按播放状态外推的当前进度（毫秒）
    pub fn current_position_ms(&self) -> u64 {
        let elapsed = if self.state == PlaybackState::Playing {
            self.updated_at.elapsed().as_millis().min(u64::MAX as u128) as u64
        } else {
            0
        };
        let pos = self.position_ms.saturating_add(elapsed);
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos
        }
    }

    /// 菜单右侧的「正在播放」纯文本（不含 ANSI、不含播放状态图标）
    pub fn display_text(&self) -> String {
        let title = if self.title.is_empty() { "未知曲目" } else { &self.title };
        let mut s = format!("♪ {title}");
        if !self.artist.is_empty() && self.artist != title {
            s.push_str(&format!(" - {}", self.artist));
        }
        if self.duration_ms > 0 {
            s.push_str(&format!(
                "  {} / {}",
                fmt_time(self.current_position_ms()),
                fmt_time(self.duration_ms)
            ));
        }
        s
    }

    /// 播放状态图标（暂停 / 停止时显示，固定跟在频谱条后面）
    pub fn state_glyph(&self) -> Option<&'static str> {
        match self.state {
            PlaybackState::Paused => Some("‖"),
            PlaybackState::Stopped => Some("■"),
            PlaybackState::Playing | PlaybackState::Other => None,
        }
    }
}

/// 毫秒 → `m:ss`
pub fn fmt_time(ms: u64) -> String {
    let total = ms / 1000;
    format!("{}:{:02}", total / 60, total % 60)
}

/// 把元数据里的换行/连续空白压成单个空格
fn clean(s: String) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// SMTC 轮询器：启动后台线程，主线程非阻塞读取最新快照
pub struct Poller {
    rx: Receiver<Option<NowPlaying>>,
}

impl Poller {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("phosphor-smtc".to_string())
            .spawn(move || run_poller(tx));
        Self { rx }
    }

    /// 取走自上次调用以来的最新快照：
    /// - 没有新消息 → `None`
    /// - 有新消息 → `Some(Some(快照))`；没有活动媒体会话 → `Some(None)`
    pub fn poll(&self) -> Option<Option<NowPlaying>> {
        let mut latest = None;
        let mut got = false;
        loop {
            match self.rx.try_recv() {
                Ok(v) => {
                    latest = Some(v);
                    got = true;
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        if got { latest } else { None }
    }
}

#[cfg(windows)]
fn run_poller(tx: mpsc::Sender<Option<NowPlaying>>) {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as Manager;

    // 后台线程自己初始化 COM 多线程单元；主线程不初始化也不影响
    let _ = windows::core::init_mta();

    let mut manager: Option<Manager> = None;
    loop {
        if manager.is_none() {
            manager = match Manager::RequestAsync().and_then(|op| op.join()) {
                Ok(m) => Some(m),
                Err(_) => {
                    let _ = tx.send(None);
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            };
        }

        let snapshot = manager.as_ref().and_then(query_session);
        if tx.send(snapshot).is_err() {
            break; // 接收端已关闭（菜单退出），线程结束
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[cfg(windows)]
fn query_session(
    manager: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager,
) -> Option<NowPlaying> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status;

    let session = manager.GetCurrentSession().ok()?;
    let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;

    let title = clean(props.Title().map(|s| s.to_string_lossy()).unwrap_or_default());
    let artist = clean(props.Artist().map(|s| s.to_string_lossy()).unwrap_or_default());
    let album = clean(props.AlbumTitle().map(|s| s.to_string_lossy()).unwrap_or_default());
    let app = session
        .SourceAppUserModelId()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();

    let status = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .unwrap_or(Status::Closed);
    let state = if status == Status::Playing {
        PlaybackState::Playing
    } else if status == Status::Paused {
        PlaybackState::Paused
    } else if status == Status::Stopped || status == Status::Closed {
        PlaybackState::Stopped
    } else {
        PlaybackState::Other
    };

    let (position_ms, duration_ms) = match session.GetTimelineProperties() {
        Ok(tl) => {
            const TICKS_PER_MS: i64 = 10_000; // TimeSpan 单位是 100ns
            let start = tl.StartTime().map(|t| t.duration).unwrap_or(0);
            let end = tl.EndTime().map(|t| t.duration).unwrap_or(0);
            let pos = tl.Position().map(|t| t.duration).unwrap_or(0);
            let dur = (end.saturating_sub(start).max(0) as u64) / TICKS_PER_MS as u64;
            let p = (pos.saturating_sub(start).max(0) as u64) / TICKS_PER_MS as u64;
            (if dur > 0 { p.min(dur) } else { p }, dur)
        }
        Err(_) => (0, 0),
    };

    Some(NowPlaying {
        title,
        artist,
        album,
        app,
        state,
        position_ms,
        duration_ms,
        updated_at: Instant::now(),
    })
}

#[cfg(not(windows))]
fn run_poller(tx: mpsc::Sender<Option<NowPlaying>>) {
    // 非 Windows 平台没有 SMTC：发一次“无会话”后退出线程
    let _ = tx.send(None);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(state: PlaybackState) -> NowPlaying {
        NowPlaying {
            title: "晴天".into(),
            artist: "周杰伦".into(),
            album: "叶惠美".into(),
            app: "test".into(),
            state,
            position_ms: 83_000,
            duration_ms: 269_000,
            updated_at: Instant::now(),
        }
    }

    #[test]
    fn fmt_time_formats_minutes_and_seconds() {
        assert_eq!(fmt_time(0), "0:00");
        assert_eq!(fmt_time(83_000), "1:23");
        assert_eq!(fmt_time(269_000), "4:29");
    }

    #[test]
    fn display_text_shows_title_artist_and_progress() {
        let np = sample(PlaybackState::Paused);
        let text = np.display_text();
        assert!(text.starts_with("♪ 晴天 - 周杰伦"));
        assert!(text.contains("1:23 / 4:29"));
        assert_eq!(np.state_glyph(), Some("‖"));
    }

    #[test]
    fn playing_has_no_state_glyph() {
        let np = sample(PlaybackState::Playing);
        assert_eq!(np.state_glyph(), None);
    }

    #[test]
    fn display_text_falls_back_when_title_missing() {
        let mut np = sample(PlaybackState::Playing);
        np.title.clear();
        let text = np.display_text();
        assert!(text.starts_with("♪ 未知曲目 - 周杰伦"));
    }

    #[test]
    fn clean_collapses_whitespace() {
        assert_eq!(clean("  a\n\tb   c ".to_string()), "a b c");
    }

    #[test]
    fn poller_without_messages_returns_none() {
        let (_tx, rx) = mpsc::channel::<Option<NowPlaying>>();
        let p = Poller { rx };
        assert!(p.poll().is_none());
    }

    /// 真实调用一次 Windows SMTC，用于确认 WinRT 接口在本机能跑通（手动运行：cargo test smtc_live_probe -- --ignored --nocapture）
    #[cfg(windows)]
    #[test]
    #[ignore = "live probe：访问本机真实 SMTC"]
    fn smtc_live_probe() {
        let _ = windows::core::init_mta();
        let mgr = windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .expect("RequestAsync 失败")
            .join()
            .expect("join 失败");
        match query_session(&mgr) {
            Some(np) => println!(
                "SMTC OK: title={:?} artist={:?} album={:?} app={:?} state={:?} pos={}ms dur={}ms",
                np.title, np.artist, np.album, np.app, np.state, np.position_ms, np.duration_ms
            ),
            None => println!("SMTC OK: 接口可调用，当前没有活动媒体会话"),
        }
        // 诊断：看看时间轴接口到底返回了什么
        if let Ok(session) = mgr.GetCurrentSession() {
            match session.GetTimelineProperties() {
                Ok(tl) => println!(
                    "TIMELINE RAW: start={:?} end={:?} pos={:?} min_seek={:?} max_seek={:?} last_updated={:?}",
                    tl.StartTime().map(|t| t.duration),
                    tl.EndTime().map(|t| t.duration),
                    tl.Position().map(|t| t.duration),
                    tl.MinSeekTime().map(|t| t.duration),
                    tl.MaxSeekTime().map(|t| t.duration),
                    tl.LastUpdatedTime().map(|t| t.universal_time),
                ),
                Err(e) => println!("TIMELINE ERR: {e:?}"),
            }
            match session.TryGetMediaPropertiesAsync().and_then(|op| op.join()) {
                Ok(p) => println!("MEDIA RAW: title={:?} artist={:?} album={:?}", p.Title().map(|s| s.to_string_lossy()), p.Artist().map(|s| s.to_string_lossy()), p.AlbumTitle().map(|s| s.to_string_lossy())),
                Err(e) => println!("MEDIA ERR: {e:?}"),
            }
        }
    }
}
