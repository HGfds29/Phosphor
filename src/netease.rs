//! 读取网易云音乐本地播放记录（webdb.dat 的 historyTracks 表），作为 SMTC 的补充：
//! SMTC 不提供网易云的时间轴和时长为 0，但本地库里有当前歌曲的精确 ID、时长和开播时间戳。
//! 只读访问，不影响网易云本身；读不到就返回 None，调用方自动退回普通估算。

#![allow(dead_code)]

use std::path::PathBuf;

/// 从网易云本地库匹配到的当前歌曲信息
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalTrackInfo {
    pub id: u64,
    pub duration_ms: u64,
    /// 网易云记录的这首歌开始播放的 Unix 毫秒时间戳
    pub started_unix_ms: i64,
    pub name: String,
    pub artists: String,
}

/// 在网易云本地播放历史里查找当前歌曲（按歌名 + 歌手匹配，取最新一条）
pub fn lookup(title: &str, artist: &str) -> Option<LocalTrackInfo> {
    let path = webdb_path()?;
    let conn = rusqlite::Connection::open_with_flags(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(200));

    let mut stmt = conn
        .prepare("SELECT CAST(id AS TEXT), jsonStr, playtime FROM historyTracks ORDER BY playtime DESC LIMIT 30")
        .ok()?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })
        .ok()?;

    let nt = normalize(title);
    if nt.is_empty() {
        return None;
    }
    let na = normalize(artist);
    let mut best: Option<(i32, LocalTrackInfo)> = None;

    for row in rows.flatten() {
        let (id_text, json, playtime) = row;
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else {
            continue;
        };
        let name = v
            .get("name")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let nn = normalize(&name);
        if nn.is_empty() {
            continue;
        }
        let mut score = if nn == nt {
            20
        } else if nn.contains(&nt) || nt.contains(&nn) {
            8
        } else {
            continue;
        };

        let artists = v
            .get("artists")
            .and_then(|x| x.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        let nca = normalize(&artists);
        if !na.is_empty() {
            // 当前歌还没入库时，宁可不返回也不能从旧历史里挑一首同名不同歌手的歌，
            // 否则会把错误歌曲的 ID 当精确歌词来源
            if nca.is_empty() {
                continue;
            }
            if nca == na || nca.contains(&na) || na.contains(&nca) {
                score += 10;
            } else {
                let any = artist
                    .split(|ch: char| matches!(ch, '/' | ',' | '、' | '&' | '＆' | ';' | ' ' | '·'))
                    .map(normalize)
                    .filter(|t| t.chars().count() >= 2)
                    .any(|t| nca.contains(&t));
                if any {
                    score += 6;
                } else {
                    continue;
                }
            }
        }
        // 只靠「歌名包含」而没有歌手佐证的弱匹配不要（得分过低）
        if score < 14 {
            continue;
        }
        let Some(id) = v
            .get("id")
            .and_then(|x| x.as_str())
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| id_text.parse::<u64>().ok())
        else {
            continue;
        };
        let duration_ms = v.get("duration").and_then(|x| x.as_u64()).unwrap_or(0);
        let info = LocalTrackInfo {
            id,
            duration_ms,
            started_unix_ms: playtime,
            name,
            artists,
        };
        if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, info));
        }
        // 完全匹配且已是最新一条，直接返回
        if score >= 30 {
            break;
        }
    }
    best.map(|(_, info)| info)
}

fn webdb_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let path = PathBuf::from(base)
        .join("NetEase")
        .join("CloudMusic")
        .join("Library")
        .join("webdb.dat");
    if path.exists() { Some(path) } else { None }
}

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实探针：读取本机网易云本地库，看能否匹配到当前歌
    #[test]
    #[ignore = "live probe：读取本机网易云本地数据库"]
    fn netease_live_probe() {
        let title = std::env::var("NETEASE_TITLE").unwrap_or_else(|_| "晴天".into());
        let artist = std::env::var("NETEASE_ARTIST").unwrap_or_else(|_| "周杰伦".into());
        println!("lookup({title:?}, {artist:?}) = {:?}", lookup(&title, &artist));
    }
}
