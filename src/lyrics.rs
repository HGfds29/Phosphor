//! 歌词：按 SMTC 的歌名/歌手/专辑到网易云音乐搜索并拉取 LRC 歌词，
//! 解析出带时间轴的歌词行，再根据当前播放进度定位「上一句 / 当前句 / 下一句」。
//!
//! 网络请求在菜单的后台线程里做，不会卡住 30fps 的菜单重绘。

#![allow(dead_code)]

use std::time::Duration;

/// 一句歌词及其开始时间（毫秒）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
    pub time_ms: u64,
    pub text: String,
}

/// 当前进度对应的三段歌词视图
#[derive(Clone, Debug, PartialEq)]
pub struct LyricView<'a> {
    pub prev: Option<&'a str>,
    pub current: Option<&'a str>,
    pub next: Option<&'a str>,
    /// 当前句内的演唱进度 0.0 ~ 1.0（按当前句与下一句的时间差计算）
    pub progress: f32,
    /// 当前句序号（从 0 开始）；前奏阶段为 None
    pub index: Option<usize>,
    /// 总句数
    pub total: usize,
}

/// 一首歌的同步歌词
#[derive(Clone, Debug, Default)]
pub struct LyricTrack {
    pub lines: Vec<LyricLine>,
}

impl LyricTrack {
    /// 解析 LRC 文本：支持一行多个时间标签，忽略元数据与作词/作曲等制作信息行
    pub fn from_lrc(lrc: &str) -> Self {
        let mut lines = Vec::new();
        for raw in lrc.lines() {
            let mut rest = raw.trim();
            let mut stamps = Vec::new();
            while rest.starts_with('[') {
                let Some(end) = rest.find(']') else { break };
                let tag = &rest[1..end];
                rest = &rest[end + 1..];
                if let Some(ms) = parse_timestamp(tag) {
                    stamps.push(ms);
                } else {
                    // [ti:xxx] 之类的元数据标签直接跳过
                    break;
                }
            }
            if stamps.is_empty() {
                continue;
            }
            let text = rest.trim();
            if text.is_empty() || is_credit(text) {
                continue;
            }
            for ms in stamps {
                lines.push(LyricLine {
                    time_ms: ms,
                    text: text.to_string(),
                });
            }
        }
        lines.sort_by_key(|l| l.time_ms);
        Self { lines }
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// 按播放进度（毫秒）定位上一句 / 当前句 / 下一句以及当前句内进度
    pub fn view(&self, pos_ms: u64, duration_ms: u64) -> LyricView<'_> {
        let n = self.lines.len();
        if n == 0 {
            return LyricView {
                prev: None,
                current: None,
                next: None,
                progress: 0.0,
                index: None,
                total: 0,
            };
        }
        let idx = self.lines.partition_point(|l| l.time_ms <= pos_ms);
        if idx == 0 {
            // 前奏：还没唱到第一句
            return LyricView {
                prev: None,
                current: None,
                next: Some(&self.lines[0].text),
                progress: 0.0,
                index: None,
                total: n,
            };
        }
        let cur = idx - 1;
        let line = &self.lines[cur];
        let end_ms = if cur + 1 < n {
            self.lines[cur + 1].time_ms
        } else if duration_ms > line.time_ms {
            duration_ms
        } else {
            line.time_ms + 5000
        };
        let span = (end_ms.saturating_sub(line.time_ms)).max(1) as f32;
        let progress = ((pos_ms.saturating_sub(line.time_ms)) as f32 / span).clamp(0.0, 1.0);
        LyricView {
            prev: if cur > 0 {
                Some(&self.lines[cur - 1].text)
            } else {
                None
            },
            current: Some(&line.text),
            next: self.lines.get(cur + 1).map(|l| l.text.as_str()),
            progress,
            index: Some(cur),
            total: n,
        }
    }
}

/// `[mm:ss.xx]` / `[mm:ss.xxx]` → 毫秒
fn parse_timestamp(tag: &str) -> Option<u64> {
    let (mm, ss) = tag.split_once(':')?;
    let mm: u64 = mm.trim().parse().ok()?;
    let (sec_str, frac_str) = match ss.split_once('.') {
        Some((s, f)) => (s, f),
        None => (ss, ""),
    };
    let sec: u64 = sec_str.trim().parse().ok()?;
    let ms: u64 = if frac_str.is_empty() {
        0
    } else {
        let mut digits: String = frac_str.chars().take(3).collect();
        while digits.len() < 3 {
            digits.push('0');
        }
        digits.parse().ok()?
    };
    Some(mm * 60_000 + sec * 1000 + ms)
}

/// 判断是否是「作词 : 周杰伦」这类制作信息行
fn is_credit(text: &str) -> bool {
    let left = match text.split_once(':').or_else(|| text.split_once('：')) {
        Some((l, _)) => l.trim(),
        None => return false,
    };
    if left.is_empty() || left.chars().count() > 10 {
        return false;
    }
    const KEYWORDS: [&str; 16] = [
        "作词", "作曲", "编曲", "制作人", "和声", "吉他", "贝斯", "鼓", "录音", "混音", "母带",
        "监制", "出品", "发行", "录音师", "配唱",
    ];
    KEYWORDS.iter().any(|k| left.contains(k))
}

// ===== 在线歌词（网易云音乐公开接口，无需登录） =====

#[derive(Clone, Debug)]
struct Candidate {
    id: u64,
    name: String,
    artists: String,
    album: String,
}

/// 已知网易云歌曲 ID 时只按 ID 拉取精确歌词。
/// 精确 ID 没有歌词（纯音乐/未收录）就返回 None，绝不回退到搜索：
/// 搜索会把同名但不同歌手的歌（例如 Paperman 的《So Far So Good》搜成小田和正）套进来。
pub fn fetch_with_id(
    title: &str,
    artist: &str,
    album: &str,
    song_id: Option<u64>,
) -> Option<LyricTrack> {
    if let Some(id) = song_id {
        return fetch_by_id(id);
    }
    fetch(title, artist, album)
}

/// 按网易云歌曲 ID 直接拉取歌词
pub fn fetch_by_id(song_id: u64) -> Option<LyricTrack> {
    let client = build_client()?;
    fetch_lyric(&client, song_id)
}

fn build_client() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36")
        .timeout(Duration::from_secs(6))
        .build()
        .ok()
}

/// 搜索并拉取歌词：先用「歌名 + 歌手 + 专辑」精确搜，搜不到再用「歌名 + 歌手」、最后只用歌名
pub fn fetch(title: &str, artist: &str, album: &str) -> Option<LyricTrack> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let artist = artist.trim();
    let album = album.trim();

    let client = build_client()?;

    let mut queries: Vec<String> = Vec::new();
    if !artist.is_empty() && !album.is_empty() {
        queries.push(format!("{title} {artist} {album}"));
    }
    if !artist.is_empty() {
        queries.push(format!("{title} {artist}"));
    }
    queries.push(title.to_string());

    for query in queries {
        let candidates = search_candidates(&client, &query).unwrap_or_default();
        let ranked = rank_candidates(candidates, title, artist, album);
        // 只尝试最匹配的前 3 首，避免因一首没歌词而拖慢
        for cand in ranked.into_iter().take(3) {
            if let Some(track) = fetch_lyric(&client, cand.id) {
                if !track.is_empty() {
                    return Some(track);
                }
            }
        }
    }
    None
}

fn search_candidates(
    client: &reqwest::blocking::Client,
    query: &str,
) -> Option<Vec<Candidate>> {
    let url = format!(
        "https://music.163.com/api/search/get/?s={}&type=1&limit=10&offset=0",
        percent_encode(query)
    );
    let text = client
        .get(&url)
        .header("Referer", "https://music.163.com/")
        .send()
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let songs = v.pointer("/result/songs")?.as_array()?;
    let mut out = Vec::new();
    for song in songs {
        let Some(id) = song.get("id").and_then(|x| x.as_u64()) else {
            continue;
        };
        let name = song
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let artists = song
            .get("artists")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        let album = song
            .pointer("/album/name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        out.push(Candidate {
            id,
            name,
            artists,
            album,
        });
    }
    Some(out)
}

fn fetch_lyric(client: &reqwest::blocking::Client, song_id: u64) -> Option<LyricTrack> {
    let url = format!(
        "https://music.163.com/api/song/lyric?id={song_id}&lv=1&kv=1&tv=-1"
    );
    let text = client
        .get(&url)
        .header("Referer", "https://music.163.com/")
        .send()
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let lrc = v.pointer("/lrc/lyric").and_then(|x| x.as_str()).unwrap_or("");
    let track = LyricTrack::from_lrc(lrc);
    if track.is_empty() { None } else { Some(track) }
}

/// 去掉空白与标点，统一小写，便于比对歌名/歌手
fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

/// 用户给的歌手名与候选歌手是否对得上（整体包含，或至少有一个歌手名片段对得上）
fn artist_matches(artist: &str, candidate_artists: &str) -> bool {
    let na = normalize(artist);
    let nca = normalize(candidate_artists);
    if na.is_empty() || nca.is_empty() {
        return na.is_empty();
    }
    if nca == na || nca.contains(&na) || na.contains(&nca) {
        return true;
    }
    artist
        .split(|ch: char| matches!(ch, '/' | ',' | '、' | '&' | '＆' | ';' | ' ' | '·'))
        .map(normalize)
        .filter(|t| t.chars().count() >= 2)
        .any(|t| nca.contains(&t))
}

/// 给候选歌曲打分：歌名不匹配或歌手对不上一律淘汰（避免选到同名翻唱/别的歌）
fn score_candidate(c: &Candidate, title: &str, artist: &str, album: &str) -> Option<i32> {
    let nt = normalize(title);
    let nc = normalize(&c.name);
    if nt.is_empty() || nc.is_empty() {
        return None;
    }
    let mut score = if nc == nt {
        12
    } else if nc.contains(&nt) || nt.contains(&nc) {
        5
    } else {
        return None;
    };

    if !artist.trim().is_empty() {
        if !artist_matches(artist, &c.artists) {
            return None;
        }
        score += 8;
    }

    let nal = normalize(album);
    if !nal.is_empty() {
        let ncal = normalize(&c.album);
        if !ncal.is_empty() && (ncal == nal || ncal.contains(&nal) || nal.contains(&ncal)) {
            score += 3;
        }
    }
    // 同名时更接近原歌名（不带多余后缀）的优先
    score -= (c.name.chars().count() as i32 - title.chars().count() as i32).abs().min(4);
    Some(score)
}

fn rank_candidates(candidates: Vec<Candidate>, title: &str, artist: &str, album: &str) -> Vec<Candidate> {
    let mut scored: Vec<(i32, Candidate)> = candidates
        .into_iter()
        .filter_map(|c| score_candidate(&c, title, artist, album).map(|s| (s, c)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, c)| c).collect()
}

/// 最小 RFC 3986 百分号编码（查询参数用）
fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[ti:晴天]\n[ar:周杰伦]\n\
[00:00.000] 作词 : 周杰伦\n\
[00:01.000] 作曲 : 周杰伦\n\
[00:28.950]故事的小黄花\n\
[00:32.38]从出生那年就飘着\n\
[00:35.870][01:20.000]童年的荡秋千\n";

    #[test]
    fn parses_lrc_and_skips_metadata_and_credits() {
        let track = LyricTrack::from_lrc(SAMPLE);
        let texts: Vec<&str> = track.lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["故事的小黄花", "从出生那年就飘着", "童年的荡秋千", "童年的荡秋千"]);
        assert_eq!(track.lines[0].time_ms, 28_950);
        assert_eq!(track.lines[1].time_ms, 32_380);
        // 多个时间标签拆成多句并按时间排序
        assert_eq!(track.lines[2].time_ms, 35_870);
        assert_eq!(track.lines[3].time_ms, 80_000);
    }

    #[test]
    fn view_tracks_prev_current_next_and_progress() {
        let track = LyricTrack::from_lrc(SAMPLE);
        // 前奏
        let v = track.view(10_000, 269_000);
        assert_eq!(v.prev, None);
        assert_eq!(v.current, None);
        assert_eq!(v.next, Some("故事的小黄花"));
        assert_eq!(v.index, None);
        // 第一句中段：28.950 ~ 32.380，取 30.665 → 约 0.5
        let v = track.view(30_665, 269_000);
        assert_eq!(v.prev, None);
        assert_eq!(v.current, Some("故事的小黄花"));
        assert_eq!(v.next, Some("从出生那年就飘着"));
        assert!((v.progress - 0.5).abs() < 0.01);
        assert_eq!(v.index, Some(0));
        // 最后一句
        let v = track.view(90_000, 120_000);
        assert_eq!(v.prev, Some("童年的荡秋千"));
        assert_eq!(v.current, Some("童年的荡秋千"));
        assert_eq!(v.next, None);
        assert_eq!(v.total, 4);
    }

    #[test]
    fn parse_timestamp_variants() {
        assert_eq!(parse_timestamp("01:02.5"), Some(62_500));
        assert_eq!(parse_timestamp("01:02.05"), Some(62_050));
        assert_eq!(parse_timestamp("01:02.005"), Some(62_005));
        assert_eq!(parse_timestamp("01:02"), Some(62_000));
        assert_eq!(parse_timestamp("ti:晴天"), None);
    }

    #[test]
    fn rank_prefers_original_artist_over_cover() {
        let cands = vec![
            Candidate {
                id: 1,
                name: "晴天 (原唱 周杰伦)".into(),
                artists: "RyaVocal".into(),
                album: "".into(),
            },
            Candidate {
                id: 2,
                name: "晴天".into(),
                artists: "周杰伦".into(),
                album: "叶惠美".into(),
            },
        ];
        let ranked = rank_candidates(cands, "晴天", "周杰伦", "叶惠美");
        assert_eq!(ranked[0].id, 2);
    }

    #[test]
    fn rank_rejects_same_title_by_another_artist() {
        // 真实踩坑：Paperman 的《So Far So Good》搜到小田和正的同名日文歌
        let cands = vec![
            Candidate {
                id: 1933504096,
                name: "so far so good".into(),
                artists: "小田和正".into(),
                album: "".into(),
            },
            Candidate {
                id: 3355648952,
                name: "So Far So Good".into(),
                artists: "Paperman".into(),
                album: "So Far So Good".into(),
            },
        ];
        let ranked = rank_candidates(cands, "So Far So Good", "Paperman", "So Far So Good");
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].id, 3355648952);

        // 只有别的歌手的同名歌时宁可不显示歌词，也不能张冠李戴
        let wrong_only = vec![Candidate {
            id: 1933504096,
            name: "so far so good".into(),
            artists: "小田和正".into(),
            album: "".into(),
        }];
        assert!(rank_candidates(wrong_only, "So Far So Good", "Paperman", "").is_empty());
    }

    #[test]
    fn artist_match_accepts_multi_artist_lists_and_featured_names() {
        assert!(artist_matches(
            "Javier Penna / Cristian Poow",
            "Javier Penna/Cristian Poow"
        ));
        assert!(artist_matches(
            "Dj Nil / Anthony El Mejor / Violin Valentï",
            "Anthony El Mejor"
        ));
        assert!(artist_matches("A & B", "A、B"));
        assert!(!artist_matches("Paperman", "小田和正"));
        // 调用方没给歌手名时不做歌手限制
        assert!(artist_matches("", "小田和正"));
    }

    #[test]
    fn percent_encode_handles_chinese() {
        assert_eq!(percent_encode("晴天 a"), "%E6%99%B4%E5%A4%A9%20a");
    }

    /// 真实联网探针：默认查「晴天 - 周杰伦」，可用环境变量 LYRICS_TITLE / LYRICS_ARTIST / LYRICS_ALBUM 覆盖
    #[test]
    #[ignore = "live probe：访问真实网络接口"]
    fn lyrics_live_probe() {
        let title = std::env::var("LYRICS_TITLE").unwrap_or_else(|_| "晴天".into());
        let artist = std::env::var("LYRICS_ARTIST").unwrap_or_else(|_| "周杰伦".into());
        let album = std::env::var("LYRICS_ALBUM").unwrap_or_else(|_| "叶惠美".into());
        let track = fetch(&title, &artist, &album).expect("没拿到歌词");
        println!("lines={} first3={:?}", track.lines.len(), &track.lines[..3.min(track.lines.len())]);
        let v = track.view(30_665, 269_000);
        println!("view at 30.665s: prev={:?} current={:?} next={:?} progress={:.2}", v.prev, v.current, v.next, v.progress);
        assert!(!track.is_empty());
    }

    /// 真实联网探针：精确 ID 没有歌词时不能回退搜到同名别的歌
    #[test]
    #[ignore = "live probe：访问真实网络接口"]
    fn lyrics_live_exact_id_never_falls_back_to_search() {
        // Paperman《So Far So Good》精确 ID：无歌词；搜索会误搜到小田和正
        let none = fetch_with_id("So Far So Good", "Paperman", "So Far So Good", Some(3355648952));
        assert!(none.is_none(), "无歌词歌曲不应回退到搜索");
        // 即使没有精确 ID，只能走搜索，也不能要别的歌手的同名歌
        assert!(fetch("So Far So Good", "Paperman", "So Far So Good").is_none());
        // Coce《Person》精确 ID：有正常英文歌词
        let person = fetch_with_id("Person", "Coce", "", Some(3344620262)).expect("应拿到歌词");
        assert!(person.lines.iter().any(|l| l.text.contains("faster")));
    }
}
