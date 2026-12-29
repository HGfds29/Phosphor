//! 成就与持久化数据：记录模块使用情况、彩蛋解锁状态，供主菜单与「成就徽章」页面读取。

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub used_modules: BTreeSet<String>,
    pub total_runs: u64,
    pub konami: bool,
    pub screensaver: bool,
    pub split_view: bool,
    pub seasonal: bool,
}

pub struct BadgeDef {
    pub id: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
}

pub const BADGES: &[BadgeDef] = &[
    BadgeDef {
        id: "first_light",
        name: "初次点亮",
        desc: "在 Phosphor 中运行第一个模块",
    },
    BadgeDef {
        id: "explorer",
        name: "模块探索者",
        desc: "累计体验 4 个不同的内置模块",
    },
    BadgeDef {
        id: "decathlon",
        name: "十项全能",
        desc: "累计体验 10 个不同的内置模块",
    },
    BadgeDef {
        id: "konami",
        name: "彩蛋猎人",
        desc: "发现了隐藏在主菜单里的秘密",
    },
    BadgeDef {
        id: "screensaver",
        name: "屏保漫游者",
        desc: "让 Phosphor 在无人操作时自由漫游",
    },
    BadgeDef {
        id: "split_view",
        name: "分屏指挥官",
        desc: "打开过多模块分屏画廊",
    },
    BadgeDef {
        id: "seasonal",
        name: "限定收藏家",
        desc: "在特别的日子遇见了限定色彩",
    },
];

/// 会参与「探索者 / 十项全能」统计的内置模块
pub const TRACKED_MODULES: &[&str] = &[
    "music_spectrum",
    "render3d",
    "falling_sand",
    "hyperdrive",
    "cyber_eye",
    "sysmon",
    "matrix_rain",
    "clock",
    "wireframe",
    "code_stream",
    "neon_city",
    "lenia",
    "image_art",
    "split_view",
    "screensaver",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    Konami,
    Screensaver,
    SplitView,
    Seasonal,
}

#[derive(Clone, Debug, Default)]
pub struct Achievements {
    pub stats: Stats,
}

impl Stats {
    pub fn unlocked_ids(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.total_runs >= 1 {
            out.push("first_light");
        }
        if self.used_modules.len() >= 4 {
            out.push("explorer");
        }
        if self.used_modules.len() >= 10 {
            out.push("decathlon");
        }
        if self.konami {
            out.push("konami");
        }
        if self.screensaver {
            out.push("screensaver");
        }
        if self.split_view {
            out.push("split_view");
        }
        if self.seasonal {
            out.push("seasonal");
        }
        out
    }

    pub fn from_json(text: &str) -> Self {
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            return Self::default();
        };
        let mut used = BTreeSet::new();
        if let Some(arr) = v.get("used_modules").and_then(Value::as_array) {
            for id in arr.iter().filter_map(Value::as_str) {
                if !id.trim().is_empty() {
                    used.insert(id.to_string());
                }
            }
        }
        Self {
            used_modules: used,
            total_runs: v.get("total_runs").and_then(Value::as_u64).unwrap_or(0),
            konami: v.get("konami").and_then(Value::as_bool).unwrap_or(false),
            screensaver: v
                .get("screensaver")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            split_view: v
                .get("split_view")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            seasonal: v.get("seasonal").and_then(Value::as_bool).unwrap_or(false),
        }
    }

    pub fn to_value(&self) -> Value {
        let used: Vec<&String> = self.used_modules.iter().collect();
        json!({
            "used_modules": used,
            "total_runs": self.total_runs,
            "konami": self.konami,
            "screensaver": self.screensaver,
            "split_view": self.split_view,
            "seasonal": self.seasonal,
        })
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.to_value()).unwrap_or_else(|_| "{}".into())
    }
}

fn achievements_path() -> Option<PathBuf> {
    crate::config::config_dir().map(|d| d.join("achievements.json"))
}

impl Achievements {
    pub fn load() -> Self {
        let stats = achievements_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|t| Stats::from_json(&t))
            .unwrap_or_default();
        Self { stats }
    }

    pub fn save(&self) {
        let Some(path) = achievements_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, self.stats.to_json()).is_ok() {
            let _ = fs::remove_file(&path);
            let _ = fs::rename(&tmp, &path);
        }
    }

    fn diff(before: &[&'static str], after: &[&'static str]) -> Vec<&'static BadgeDef> {
        after
            .iter()
            .filter(|id| !before.contains(id))
            .filter_map(|id| BADGES.iter().find(|b| b.id == *id))
            .collect()
    }

    /// 记录一次内置模块运行，返回本次新解锁的徽章
    pub fn record_module(&mut self, id: &str) -> Vec<&'static BadgeDef> {
        let before = self.stats.unlocked_ids();
        self.stats.used_modules.insert(id.to_string());
        self.stats.total_runs = self.stats.total_runs.saturating_add(1);
        let after = self.stats.unlocked_ids();
        let newly = Self::diff(&before, &after);
        self.save();
        newly
    }

    /// 记录一次彩蛋/特殊事件解锁，返回本次新解锁的徽章
    pub fn unlock_flag(&mut self, flag: Flag) -> Vec<&'static BadgeDef> {
        let before = self.stats.unlocked_ids();
        match flag {
            Flag::Konami => self.stats.konami = true,
            Flag::Screensaver => self.stats.screensaver = true,
            Flag::SplitView => self.stats.split_view = true,
            Flag::Seasonal => self.stats.seasonal = true,
        }
        let after = self.stats.unlocked_ids();
        let newly = Self::diff(&before, &after);
        self.save();
        newly
    }

    pub fn badge_status(&self) -> Vec<(&'static BadgeDef, bool)> {
        let unlocked = self.stats.unlocked_ids();
        BADGES
            .iter()
            .map(|b| (b, unlocked.contains(&b.id)))
            .collect()
    }

    pub fn unlocked_count(&self) -> usize {
        self.stats.unlocked_ids().len()
    }

    /// 生成给 text_viewer 的成就页面
    pub fn render_page(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "已解锁 {}/{} 个徽章 · 累计运行 {} 次 · 体验过 {}/{} 个内置模块\n\n",
            self.unlocked_count(),
            BADGES.len(),
            self.stats.total_runs,
            self.stats.used_modules.len(),
            TRACKED_MODULES.len()
        ));
        for (badge, got) in self.badge_status() {
            if got {
                out.push_str(&format!("◆ 已解锁  {} —— {}\n", badge.name, badge.desc));
            } else {
                out.push_str("◇ 未解锁  ？？？\n");
            }
        }
        out.push('\n');
        out.push_str("未解锁的徽章不会提前显示名称和解锁条件，保留一点神秘感，自己去发现吧。\n");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip_keeps_flags_and_used_modules() {
        let mut s = Stats::default();
        s.used_modules.insert("clock".into());
        s.used_modules.insert("cyber_eye".into());
        s.total_runs = 7;
        s.konami = true;
        s.seasonal = true;
        let parsed = Stats::from_json(&s.to_json());
        assert_eq!(parsed.used_modules.len(), 2);
        assert!(parsed.used_modules.contains("cyber_eye"));
        assert_eq!(parsed.total_runs, 7);
        assert!(parsed.konami);
        assert!(parsed.seasonal);
        assert!(!parsed.screensaver);
    }

    #[test]
    fn invalid_json_falls_back_to_empty_stats() {
        let parsed = Stats::from_json("not json");
        assert_eq!(parsed.total_runs, 0);
        assert!(parsed.used_modules.is_empty());
        assert!(parsed.unlocked_ids().is_empty());
    }

    #[test]
    fn badge_rules_unlock_at_thresholds() {
        let mut s = Stats::default();
        assert!(s.unlocked_ids().is_empty());
        s.total_runs = 1;
        assert!(s.unlocked_ids().contains(&"first_light"));
        for id in ["a", "b", "c", "d"] {
            s.used_modules.insert(id.into());
        }
        let ids = s.unlocked_ids();
        assert!(ids.contains(&"explorer"));
        assert!(!ids.contains(&"decathlon"));
        for i in 0..10 {
            s.used_modules.insert(format!("m{i}"));
        }
        assert!(s.unlocked_ids().contains(&"decathlon"));
        s.konami = true;
        s.screensaver = true;
        s.split_view = true;
        s.seasonal = true;
        let ids = s.unlocked_ids();
        for id in ["konami", "screensaver", "split_view", "seasonal"] {
            assert!(ids.contains(&id), "missing {id}");
        }
    }

    #[test]
    fn render_page_lists_all_badges_with_status() {
        let mut a = Achievements::default();
        a.stats.total_runs = 1;
        let page = a.render_page();
        assert!(page.contains("初次点亮"));
        assert!(page.contains("已解锁 1/7 个徽章"));
        assert!(page.contains("◆ 已解锁"));
        assert!(page.contains("◇ 未解锁"));
        assert!(page.matches("◇ 未解锁  ？？？").count() == 6);
        assert!(!page.contains("彩蛋猎人"), "未解锁徽章名称不应提前剧透");
        assert!(!page.contains("提示"), "未解锁徽章不应显示提示");
        assert!(!page.contains("↑↑↓↓←→←→ B A"), "彩蛋秘技不应出现在成就页面");
        let _ = Flag::Konami;
    }
}