//! 播放进度与歌词状态：SMTC/CDP 进度兜底时钟、网易云曲目匹配和歌词加载状态。

use std::time::Instant;

use crate::lyrics::LyricTrack;
use crate::netease_cdp::{self, CdpProgress};

/// 歌词面板的加载状态
pub(crate) enum LyricState {
    /// 没有播放会话
    Idle,
    /// 正在后台搜索/拉取歌词
    Loading,
    /// 没搜到或接口失败
    Failed,
    /// 已拿到同步歌词
    Ready(LyricTrack),
}

/// 播放进度兜底：部分播放器（如网易云音乐）的 SMTC 时间轴永远返回 0，
/// 这时按 SMTC 的播放/暂停状态自己累计播放时长，否则歌词会一直卡在开头。
pub(crate) struct PlaybackClock {
    key: String,
    acc_ms: u64,
    running_since: Option<Instant>,
}

impl PlaybackClock {
    pub(crate) fn new() -> Self {
        Self {
            key: String::new(),
            acc_ms: 0,
            running_since: None,
        }
    }

    /// 换歌：从 0 开始重新计时
    pub(crate) fn reset(&mut self, key: &str, playing: bool) {
        self.key.clear();
        self.key.push_str(key);
        self.acc_ms = 0;
        self.running_since = if playing { Some(Instant::now()) } else { None };
    }

    pub(crate) fn clear(&mut self) {
        self.key.clear();
        self.acc_ms = 0;
        self.running_since = None;
    }

    /// 播放状态切换：暂停时把已播放时长结算进累计值，恢复时重新开始计时
    pub(crate) fn set_playing(&mut self, playing: bool) {
        match (self.running_since.is_some(), playing) {
            (true, false) => {
                if let Some(t) = self.running_since.take() {
                    self.acc_ms = self
                        .acc_ms
                        .saturating_add(t.elapsed().as_millis().min(u64::MAX as u128) as u64);
                }
            }
            (false, true) => self.running_since = Some(Instant::now()),
            _ => {}
        }
    }

    /// 播放器提供了可靠的 SMTC 时间轴时，用权威进度校准兜底时钟
    pub(crate) fn sync_to(&mut self, pos_ms: u64, playing: bool) {
        self.acc_ms = pos_ms;
        self.running_since = if playing { Some(Instant::now()) } else { None };
    }

    pub(crate) fn position_ms(&self) -> u64 {
        self.acc_ms.saturating_add(
            self.running_since
                .map(|t| t.elapsed().as_millis().min(u64::MAX as u128) as u64)
                .unwrap_or(0),
        )
    }
}

/// 网易云 CDP 进度跟踪器：把 CDP 样本转成不会卡死的实时进度。
/// 正常时直接跟随滑块位置；如果滑块样本长时间不变（页面进度没刷新）但仍在播放，
/// 就按最后变化的样本位置 + 真实流逝时间继续外推，避免歌词停在原地。
pub(crate) struct CdpTracker {
    title: String,
    duration_ms: u64,
    last_sample_pos_ms: u64,
    anchor_pos_ms: u64,
    anchor_at: Instant,
    playing: bool,
}

impl CdpTracker {
    pub(crate) fn new() -> Self {
        Self {
            title: String::new(),
            duration_ms: 0,
            last_sample_pos_ms: 0,
            anchor_pos_ms: 0,
            anchor_at: Instant::now(),
            playing: false,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.title.clear();
        self.duration_ms = 0;
        self.last_sample_pos_ms = 0;
        self.anchor_pos_ms = 0;
        self.anchor_at = Instant::now();
        self.playing = false;
    }

    pub(crate) fn update(&mut self, s: &CdpProgress) -> u64 {
        let new_track = self.title != s.title || self.duration_ms != s.duration_ms;
        if new_track {
            self.title.clone_from(&s.title);
            self.duration_ms = s.duration_ms;
            self.last_sample_pos_ms = s.pos_ms;
            self.anchor_pos_ms = s.pos_ms;
            self.anchor_at = s.updated_at;
        } else if s.pos_ms != self.last_sample_pos_ms {
            self.last_sample_pos_ms = s.pos_ms;
            self.anchor_pos_ms = s.pos_ms;
            self.anchor_at = s.updated_at;
        }
        self.playing = s.playing;
        let elapsed = if self.playing {
            self.anchor_at
                .elapsed()
                .as_millis()
                .min(u64::MAX as u128) as u64
        } else {
            0
        };
        netease_cdp::extrapolate_position(
            self.anchor_pos_ms,
            self.duration_ms,
            self.playing,
            elapsed,
        )
    }
}

/// 用网易云本地库的「开始播放时间戳」估算初始进度。
/// 时间戳只在开始播放时写入：中途暂停后墙钟继续走，暂停久了直接算会超过整首歌时长，
/// 以前 clamp 到 duration 会让进度永远停在最后一秒，歌词就再也不动了。
/// - 正在播放且超过时长：按单曲循环持续播放取模；
/// - 已暂停且超过时长：旧时间戳已经不可信，直接从头开始。
pub(crate) fn initial_net_clock_ms(
    now_unix_ms: i64,
    started_unix_ms: i64,
    duration_ms: u64,
    playing: bool,
) -> u64 {
    let elapsed = (now_unix_ms as i128 - started_unix_ms as i128)
        .max(0)
        .min(u64::MAX as i128) as u64;
    if duration_ms > 0 && elapsed >= duration_ms {
        if playing {
            elapsed % duration_ms
        } else {
            0
        }
    } else {
        elapsed
    }
}

/// 兜底时钟在持续播放超过整首时长时（单曲循环）按曲长回绕，避免歌词停在末句
pub(crate) fn fallback_clock_position(pos_ms: u64, duration_ms: u64, playing: bool) -> u64 {
    if duration_ms > 0 && playing {
        pos_ms % duration_ms
    } else {
        pos_ms
    }
}

/// 把歌名压成只含小写字母/数字的形式，用于比较 SMTC 与网易云页面里的当前曲目
pub(crate) fn normalize_track_title(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

/// 当前 SMTC 会话是否来自网易云。
/// 新版网易云有时不再上报 `cloudmusic.exe`，而是 `Microsoft.AutoGenerated.{GUID}`；
/// 因此除了匹配进程名，只要本地 CDP 调试端口连得上也视为网易云会话。
pub(crate) fn is_netease_app(app: &str, cdp_available: bool) -> bool {
    let lower = app.to_lowercase();
    lower.contains("cloudmusic")
        || lower.starts_with("microsoft.autogenerated.{")
        || cdp_available
}

/// CDP 读到的歌名与当前 SMTC 曲目是否对得上（避免换歌瞬间把旧歌进度套到新歌上）
pub(crate) fn track_title_matches(a: &str, b: &str) -> bool {
    let (a, b) = (normalize_track_title(a), normalize_track_title(b));
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b
        || (a.chars().count().min(b.chars().count()) >= 4
            && (a.contains(b.as_str()) || b.contains(a.as_str())))
}

/// 毫秒偏移格式化成 `+0.5s` / `-1.0s`
pub(crate) fn fmt_offset(ms: i64) -> String {
    let sign = if ms < 0 { '-' } else { '+' };
    format!("{sign}{:.1}s", ms.abs() as f32 / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn fmt_offset_formats_signed_seconds() {
        assert_eq!(fmt_offset(0), "+0.0s");
        assert_eq!(fmt_offset(-500), "-0.5s");
        assert_eq!(fmt_offset(1500), "+1.5s");
    }

    #[test]
    fn cdp_tracker_keeps_advancing_when_slider_stalls() {
        let mut tracker = CdpTracker::new();
        let stale = Instant::now() - Duration::from_secs(3);
        let first = CdpProgress {
            title: "步步高".into(),
            artist: "彭修文".into(),
            pos_ms: 0,
            duration_ms: 139_000,
            playing: true,
            cover_url: None,
            theme_colors: Vec::new(),
            updated_at: stale,
        };
        let p1 = tracker.update(&first);
        assert!((3_000..3_500).contains(&p1), "p1 = {p1}");

        // 滑块样本位置没变（卡在 0），仍按播放状态继续外推
        let stalled = CdpProgress {
            updated_at: Instant::now(),
            ..first.clone()
        };
        let p2 = tracker.update(&stalled);
        assert!((3_000..3_800).contains(&p2), "p2 = {p2}");

        // 滑块恢复更新后立刻跟随真实样本
        let moved = CdpProgress {
            pos_ms: 5_000,
            updated_at: Instant::now(),
            ..first.clone()
        };
        let p3 = tracker.update(&moved);
        assert!((5_000..5_300).contains(&p3), "p3 = {p3}");

        // 暂停后冻结在当前位置
        let paused = CdpProgress {
            playing: false,
            pos_ms: 6_000,
            updated_at: Instant::now(),
            ..first.clone()
        };
        tracker.update(&paused);
        assert_eq!(tracker.update(&paused), 6_000);
    }

    #[test]
    fn initial_net_clock_handles_paused_long_time_and_looping() {
        let started = 1_798_263_916_591i64;
        let dur = 123_982u64;
        // 刚开始 30 秒且在播放：按实际经过时间定位
        assert_eq!(
            initial_net_clock_ms(started + 30_000, started, dur, true),
            30_000
        );
        // 暂停了 7 分钟：墙钟早已超过歌曲时长，旧时间戳不可信，从头开始而不是卡在末尾
        assert_eq!(
            initial_net_clock_ms(started + 420_000, started, dur, false),
            0
        );
        // 连续播放 7 分钟（单曲循环）：按曲长取模
        assert_eq!(
            initial_net_clock_ms(started + 420_000, started, dur, true),
            420_000u64 % dur
        );
        // 开始时间戳比现在晚（时钟回拨）：归零
        assert_eq!(initial_net_clock_ms(started - 1_000, started, dur, true), 0);
    }

    #[test]
    fn fallback_clock_wraps_when_looping_but_not_when_paused() {
        assert_eq!(
            fallback_clock_position(130_000, 123_982, true),
            130_000 % 123_982
        );
        assert_eq!(fallback_clock_position(130_000, 123_982, false), 130_000);
        assert_eq!(fallback_clock_position(130_000, 0, true), 130_000);
    }

    #[test]
    fn track_title_match_ignores_case_and_punctuation() {
        assert!(track_title_matches("MONTAGEM 486", "montagem 486"));
        assert!(track_title_matches("LUA NA PRAÇA", "lua na praça"));
        assert!(track_title_matches("晴天", "晴天"));
        assert!(track_title_matches("Song", "Song (Live)"));
        assert!(!track_title_matches("", "Song"));
        assert!(!track_title_matches("abc", "xyz"));
    }

    #[test]
    fn netease_app_detection_handles_autogenerated_smtc_id() {
        assert!(is_netease_app("cloudmusic.exe", false));
        assert!(is_netease_app(
            "Microsoft.AutoGenerated.{38C30067-4BA1-B2DF-A5C6-DA60E217BA4C}",
            false
        ));
        assert!(is_netease_app("Spotify.exe", true));
        assert!(!is_netease_app("Spotify.exe", false));
    }

    #[test]
    fn vip_marquee_title_matches_smtc_title() {
        // 兜底选择器（旧 DOM）可能把 VIP 试听标签拼进标题，仍需能匹配
        assert!(track_title_matches(
            "MONTAGEM SEGURAR",
            "MONTAGEM SEGURAR MONTAGEM SEGURAR VIP 试听"
        ));
    }
}
