//! 最近访问的文件夹。
//!
//! 「历史记录」在 Ribbon 上一直是个占位命令；原生资源管理器的地址栏下拉与
//! 「快速访问 → 最近」都是同一件事：记住最近去过的目录，一键回去。
//!
//! 三条规则：
//!
//! - **最近访问的排最前**，重复访问只前移不新增；
//! - 去重按规范化路径（大小写 / 尾部斜杠不敏感），与 [`crate::folder_view`] 用同一个口径；
//! - 最多 [`MAX_RECENT`] 条：历史记录是"回手掏"，不是审计日志。
//!
//! 只记本地路径。虚拟位置（此电脑 / MTP / 压缩包）重启后不一定还能打开，
//! 记进去只会得到一个点不动的死项——与 `session` 的取舍一致。

use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::folder_view::normalize;

/// 最多记多少条文件夹。
pub const MAX_RECENT: usize = 12;
/// 最多记多少条最近打开的文件。原生「快速访问 → 最近使用的文件」是 20 条。
pub const MAX_RECENT_FILES: usize = 20;

/// 最近访问的路径（文件夹或文件），最新的在前。
///
/// 上限由构造时给定：「历史记录」用 [`MAX_RECENT`]，「最近使用的文件」用
/// [`MAX_RECENT_FILES`]，两套规则（去重 / 前移 / 截断）完全相同。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecentPlaces {
    paths: Vec<String>,
    used: HashMap<String, SystemTime>,
    limit: usize,
}

impl Default for RecentPlaces {
    fn default() -> Self {
        Self::with_limit(MAX_RECENT)
    }
}

impl RecentPlaces {
    pub fn new() -> Self {
        Self::default()
    }

    /// 指定上限（「最近使用的文件」用它）。
    pub fn with_limit(limit: usize) -> Self {
        Self {
            paths: Vec::new(),
            used: HashMap::new(),
            limit,
        }
    }

    /// 这份列表的上限。
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// 按访问顺序（最新在前）列出。路径保留用户看到的大小写。
    pub fn list(&self) -> &[String] {
        &self.paths
    }

    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// 记一次访问。已经在列表里就前移到第一位；返回是否真的改变了顺序。
    pub fn visit(&mut self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        let key = normalize(path);
        if self.paths.first().is_some_and(|first| normalize(first) == key) {
            return false;
        }
        self.paths.retain(|stored| normalize(stored) != key);
        self.paths.insert(0, path.to_string());
        if self.paths.len() > self.limit {
            let evicted = self.paths.remove(self.limit);
            self.used.remove(&normalize(&evicted));
        }
        true
    }

    /// 记录带时间的访问。即使路径已经在首位，新时间也需要保存。
    pub fn visit_at(&mut self, path: &str, used: SystemTime) -> bool {
        if path.is_empty() || self.limit == 0 {
            return false;
        }
        let key = normalize(path);
        if self.used.get(&key).is_some_and(|previous| *previous >= used) {
            return false;
        }
        self.paths.retain(|stored| normalize(stored) != key);
        self.paths.insert(0, path.to_string());
        self.used.insert(key.clone(), used);
        // Shell 打开异步完成，先按请求时间排序，再决定哪一条超过上限。
        let times = &self.used;
        self.paths.sort_by_key(|stored| std::cmp::Reverse(times.get(&normalize(stored)).copied()));
        if self.paths.len() > self.limit {
            if let Some(evicted) = self.paths.pop() {
                let evicted = normalize(&evicted);
                self.used.remove(&evicted);
                return evicted != key;
            }
        }
        true
    }

    /// 读取已知的访问时间。旧版本记录可能只有路径。
    pub fn last_used(&self, path: &str) -> Option<SystemTime> {
        self.used.get(&normalize(path)).copied()
    }

    /// 清空历史。返回是否本来就有内容。
    pub fn clear(&mut self) -> bool {
        let had = !self.paths.is_empty();
        self.paths.clear();
        self.used.clear();
        had
    }

    /// 摘掉一条（按规范化路径匹配）。返回是否真的删掉了。
    ///
    /// 「最近使用的文件」点不开、且路径已经不存在时用它清掉死项。
    pub fn remove(&mut self, path: &str) -> bool {
        let key = normalize(path);
        let before = self.paths.len();
        self.paths.retain(|stored| normalize(stored) != key);
        self.used.remove(&key);
        self.paths.len() != before
    }

    /// 序列化成 `settings.txt` 的多行（一行一个路径），键名固定是 `recent`。
    pub fn encode(&self) -> String {
        self.encode_with_key("recent")
    }

    /// 同上，但能改键名——「最近使用的文件」落盘用 `recentfile`，与文件夹那份分开。
    pub fn encode_with_key(&self, key: &str) -> String {
        let mut text = String::new();
        for path in &self.paths {
            text.push_str(&format!("{key}={}\n", escape(path)));
        }
        text
    }

    /// 单独保存时间，让旧版本仍可读取原有的路径和顺序。
    pub(crate) fn encode_timestamps(&self, key: &str) -> String {
        let mut text = String::new();
        for path in &self.paths {
            let Some(used) = self.last_used(path) else {
                continue;
            };
            let (sign, elapsed) = match used.duration_since(UNIX_EPOCH) {
                Ok(elapsed) => ("", elapsed),
                Err(error) => ("-", error.duration()),
            };
            text.push_str(&format!(
                "{key}={sign}{}|{}|{}\n",
                elapsed.as_secs(),
                elapsed.subsec_nanos(),
                escape(path),
            ));
        }
        text
    }

    /// 恢复已有路径的时间。无对应路径、语法错误或可表示范围之外的时间直接跳过。
    pub(crate) fn restore_timestamp(&mut self, value: &str) {
        let mut fields = value.splitn(3, '|');
        let (Some(seconds), Some(nanos), Some(path)) = (
            fields.next(),
            fields.next(),
            fields.next().and_then(Self::parse_line),
        ) else {
            return;
        };
        let (negative, seconds) = match seconds.strip_prefix('-') {
            Some(seconds) => (true, seconds),
            None => (false, seconds),
        };
        let (Ok(seconds), Ok(nanos)) = (seconds.parse::<u64>(), nanos.parse::<u32>()) else {
            return;
        };
        if nanos >= 1_000_000_000 {
            return;
        }
        let elapsed = Duration::new(seconds, nanos);
        let used = if negative {
            UNIX_EPOCH.checked_sub(elapsed)
        } else {
            UNIX_EPOCH.checked_add(elapsed)
        };
        let key = normalize(&path);
        if let Some(used) = used.filter(|_| self.paths.iter().any(|path| normalize(path) == key)) {
            self.used.insert(key, used);
        }
    }

    /// 解析一行 `recent=` 的值。空值 / 坏转义之后为空都返回 `None`。
    pub fn parse_line(value: &str) -> Option<String> {
        let path = unescape(value);
        (!path.is_empty()).then_some(path)
    }

    /// 从设置文件读回一条（保持文件顺序，不重新排序）。
    pub fn insert_parsed(&mut self, path: String) {
        if self.paths.len() >= self.limit {
            return;
        }
        let key = normalize(&path);
        if self.paths.iter().any(|stored| normalize(stored) == key) {
            return;
        }
        self.paths.push(path);
    }
}

/// 与 `folder_view` 同一套转义（`%` 与 `\n` 是唯一会造成歧义的字符）。
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            ch if ch.is_control() => out.push_str(&format!("%{:02X}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[at + 1..at + 3]) {
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value as char);
                    at += 3;
                    continue;
                }
            }
        }
        let ch = text[at..].chars().next().expect("至少一个字符");
        out.push(ch);
        at += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_open_cannot_evict_a_newer_file_or_backdate_it() {
        let mut recent = RecentPlaces::with_limit(2);
        let early = UNIX_EPOCH + std::time::Duration::from_secs(1);
        let later = UNIX_EPOCH + std::time::Duration::from_secs(2);
        let latest = UNIX_EPOCH + std::time::Duration::from_secs(3);
        assert!(recent.visit_at(r"C:\latest.txt", latest));
        assert!(recent.visit_at(r"C:\later.txt", later));
        assert!(!recent.visit_at(r"C:\slow.txt", early));
        assert!(!recent.visit_at(r"c:\LATEST.TXT", early));
        assert_eq!(recent.list(), [r"C:\latest.txt", r"C:\later.txt"]);
        assert_eq!(recent.last_used(r"C:\latest.txt"), Some(latest));
    }

    #[test]
    fn a_custom_limit_is_used_for_both_visit_and_restore() {
        let mut files = RecentPlaces::with_limit(MAX_RECENT_FILES);
        assert_eq!(files.limit(), MAX_RECENT_FILES);
        for index in 0..(MAX_RECENT_FILES + 3) {
            files.visit(&format!(r"C:\dir\file-{index}.txt"));
        }
        assert_eq!(files.len(), MAX_RECENT_FILES, "超过上限要截断");
        // 从设置文件读回时也认这个上限。
        let mut restored = RecentPlaces::with_limit(2);
        for index in 0..5 {
            restored.insert_parsed(format!(r"C:\f{index}.txt"));
        }
        assert_eq!(restored.list(), [r"C:\f0.txt", r"C:\f1.txt"]);
    }

    #[test]
    fn encode_with_key_uses_the_given_prefix() {
        let mut files = RecentPlaces::with_limit(MAX_RECENT_FILES);
        files.visit(r"C:\a.txt");
        let text = files.encode_with_key("recentfile");
        assert_eq!(text, "recentfile=C:\\a.txt\n", "键名要与文件夹那份分开");
        assert_eq!(files.encode(), "recent=C:\\a.txt\n");
    }

    #[test]
    fn remove_drops_only_the_matching_path() {
        let mut files = RecentPlaces::with_limit(MAX_RECENT_FILES);
        files.visit(r"C:\a.txt");
        files.visit(r"C:\b.txt");
        // 大小写不同也算同一条。
        assert!(files.remove(r"c:\A.TXT"));
        assert_eq!(files.list(), [r"C:\b.txt"]);
        assert!(!files.remove(r"C:\a.txt"), "已经不在列表里了");
    }

    #[test]
    fn reopening_updates_time_and_removed_paths_drop_their_metadata() {
        let mut files = RecentPlaces::with_limit(2);
        let first = UNIX_EPOCH + Duration::from_secs(10);
        let later = first + Duration::from_secs(2);
        assert!(files.visit_at(r"C:\a.txt", first));
        assert!(files.visit_at(r"c:\A.TXT", later));
        assert_eq!(files.last_used(r"C:\a.txt"), Some(later));
        assert!(!files.visit_at(r"C:\a.txt", later));

        files.visit_at(r"C:\b.txt", later);
        files.visit_at(r"C:\c.txt", later);
        assert_eq!(files.last_used(r"C:\a.txt"), None);
        assert!(files.remove(r"c:\B.txt"));
        assert_eq!(files.last_used(r"C:\b.txt"), None);
        assert!(files.clear());
        assert_eq!(files.last_used(r"C:\c.txt"), None);
    }

    #[test]
    fn visiting_moves_to_front_without_duplicates() {
        let mut recent = RecentPlaces::new();
        assert!(recent.visit(r"C:\a"));
        assert!(recent.visit(r"D:\b"));
        assert_eq!(recent.list(), [r"D:\b", r"C:\a"]);

        // 大小写 / 尾部斜杠不同也算同一个目录：只前移，不新增。
        assert!(recent.visit(r"c:\A\"));
        assert_eq!(recent.list(), [r"c:\A\", r"D:\b"]);
        assert_eq!(recent.len(), 2);

        // 已经在第一位：不算变化。
        assert!(!recent.visit(r"c:\a"));
    }

    #[test]
    fn capacity_is_bounded_and_newest_survives() {
        let mut recent = RecentPlaces::new();
        for index in 0..(MAX_RECENT + 5) {
            recent.visit(&format!(r"C:\dir-{index}"));
        }
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent.list()[0], format!(r"C:\dir-{}", MAX_RECENT + 4));
        assert!(
            !recent.list().iter().any(|path| path == r"C:\dir-0"),
            "最旧的应当被挤掉"
        );
    }

    #[test]
    fn empty_paths_and_clear_behave() {
        let mut recent = RecentPlaces::new();
        assert!(!recent.visit(""));
        assert!(!recent.clear(), "本来就是空的不算变化");
        recent.visit(r"C:\a");
        assert!(recent.clear());
        assert!(recent.is_empty());
    }

    #[test]
    fn encode_parse_round_trip_keeps_percent_and_unicode() {
        let mut recent = RecentPlaces::new();
        recent.visit(r"E:\资料\100%");
        recent.visit(r"E:\a=b|c");

        let text = recent.encode();
        assert_eq!(text.lines().count(), 2);

        let mut restored = RecentPlaces::new();
        for line in text.lines() {
            let value = line.strip_prefix("recent=").expect("固定前缀");
            restored.insert_parsed(RecentPlaces::parse_line(value).expect("应当能解析"));
        }
        assert_eq!(restored.list(), recent.list());
    }

    #[test]
    fn parsed_entries_keep_file_order() {
        let mut recent = RecentPlaces::new();
        recent.insert_parsed(r"C:\first".to_string());
        recent.insert_parsed(r"C:\second".to_string());
        assert_eq!(recent.list(), [r"C:\first", r"C:\second"]);
        // 文件里出现重复（手工改过）只留第一条。
        recent.insert_parsed(r"c:\FIRST".to_string());
        assert_eq!(recent.len(), 2);
    }
}
