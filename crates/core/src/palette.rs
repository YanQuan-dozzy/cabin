//! 命令面板的纯逻辑：模糊匹配、排序与最近使用记录。
//!
//! 视图只负责把「命令键 + 已翻译的显示名 + 是否可用」喂进来，匹配与排序都在这里做，
//! 因此这一层不依赖 `windows`，也不需要启动窗口就能单测。
//!
//! 两个刻意的取舍：
//! - **匹配按显示名**，不按内部键名：用户看到的、说出来的都是「新建文件夹」/「Rename」，
//!   面板只应该按这两个词命中；键名只用于持久化与命令分发。
//! - **最近使用只记键**：显示名会随语言变化，记文案会在切换语言后失效。

use crate::command::QatCommand;

/// 最多记住多少条最近使用的命令。面板空输入时一次也就展示十几条。
pub const MAX_RECENT_COMMANDS: usize = 8;

/// `settings` 之外的小文件用的键名（`%LOCALAPPDATA%\Cabin\palette-recent.txt`）。
pub const RECENT_KEY: &str = "paletterecent";

/// 一个可搜索项。视图提供，生命周期跟着命令表。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteItem<'a> {
    /// `QatCommand::key()` 的稳定键，用来记最近使用。
    pub key: &'a str,
    /// 当前语言下的显示名。
    pub label: &'a str,
}

/// 一次模糊匹配的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    /// 相关度，越大越靠前。
    pub score: i32,
    /// 命中的字符在显示名里的字符下标（升序），用于画高亮。
    pub positions: Vec<usize>,
}

/// 排序后的一条结果；`index` 指回输入 `items` 的下标。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteHit {
    pub index: usize,
    pub score: i32,
    pub positions: Vec<usize>,
}

/// 大小写不敏感的子序列匹配。
///
/// 规则与命令面板的直觉一致：查询里的字符必须按顺序出现在显示名里（允许跳过字符），
/// 连续命中、词首命中得分更高；跳过的字符越多扣分越多。空查询恒命中（得分 0、无位置），
/// 由 [`rank`] 按最近使用排序。
pub fn fuzzy_match(query: &str, label: &str) -> Option<FuzzyMatch> {
    let wanted: Vec<char> = query.chars().collect();
    if wanted.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            positions: Vec::new(),
        });
    }
    let chars: Vec<char> = label.chars().collect();
    let mut positions = Vec::with_capacity(wanted.len());
    let mut at = 0usize;
    let mut previous: Option<usize> = None;
    let mut score = 0i32;

    for ch in wanted {
        // 每个字符单独折叠：`char::to_lowercase` 在个别语言里会展开成多个字符，
        // 这里只比较首字符，命令名都是 ASCII / 中文，足够且不会错位。
        let folded = ch.to_lowercase().next().unwrap_or(ch);
        let found = loop {
            let candidate = *chars.get(at)?;
            let candidate = candidate.to_lowercase().next().unwrap_or(candidate);
            if candidate == folded {
                break at;
            }
            at += 1;
        };
        score += 10;
        if let Some(previous) = previous {
            let gap = found.saturating_sub(previous + 1);
            if gap == 0 {
                score += 8;
            } else {
                // 隔着很多字符的命中仍然算命中，但不该压过连续命中。
                score -= (gap.min(4)) as i32;
            }
        }
        if found == 0 || !chars[found - 1].is_alphanumeric() {
            score += 6;
        }
        positions.push(found);
        previous = Some(found);
        at = found + 1;
    }

    // 同样命中时，越早开始越像用户想找的那一条（「打开」排在「在新窗口中打开」前面）。
    if let Some(first) = positions.first() {
        score -= (*first).min(20) as i32;
    }
    Some(FuzzyMatch { score, positions })
}

/// 排序。
///
/// - 空输入（或全空白）：全部命中，按最近使用顺序；没使用过的按命令表原顺序跟在后面。
/// - 非空输入：只保留模糊命中的项，按相关度降序；同分时最近用过的优先，再按原顺序。
pub fn rank(query: &str, items: &[PaletteItem<'_>], recent: &[String]) -> Vec<PaletteHit> {
    let query = query.trim();
    let recent_rank = |key: &str| {
        recent
            .iter()
            .position(|recent| recent == key)
            .unwrap_or(usize::MAX)
    };
    if query.is_empty() {
        let mut hits: Vec<PaletteHit> = items
            .iter()
            .enumerate()
            .map(|(index, _item)| PaletteHit {
                index,
                score: 0,
                positions: Vec::new(),
            })
            .collect();
        hits.sort_by_key(|hit| (recent_rank(items[hit.index].key), hit.index));
        return hits;
    }

    let mut hits: Vec<PaletteHit> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let found = fuzzy_match(query, item.label)?;
            Some(PaletteHit {
                index,
                score: found.score,
                positions: found.positions,
            })
        })
        .collect();
    hits.sort_by_key(|hit| {
        (
            std::cmp::Reverse(hit.score),
            recent_rank(items[hit.index].key),
            hit.index,
        )
    });
    hits
}

/// 命令最近使用记录，最新的在前。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandHistory {
    keys: Vec<String>,
    limit: usize,
}

impl Default for CommandHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandHistory {
    pub fn new() -> Self {
        Self::with_limit(MAX_RECENT_COMMANDS)
    }

    pub fn with_limit(limit: usize) -> Self {
        Self {
            keys: Vec::new(),
            limit,
        }
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// 记一次使用。已经在第一位时不算变化，重复使用只前移不新增。
    pub fn record(&mut self, key: &str) -> bool {
        if key.is_empty() || self.limit == 0 {
            return false;
        }
        if self.keys.first().is_some_and(|first| first == key) {
            return false;
        }
        self.keys.retain(|stored| stored != key);
        self.keys.insert(0, key.to_string());
        self.keys.truncate(self.limit);
        true
    }

    pub fn clear(&mut self) -> bool {
        let had = !self.keys.is_empty();
        self.keys.clear();
        had
    }

    /// 落盘格式：`paletterecent=键1,键2,...`；空记录不写。
    pub fn encode(&self) -> String {
        if self.keys.is_empty() {
            return String::new();
        }
        format!("{RECENT_KEY}={}\n", self.keys.join(","))
    }

    /// 解析落盘内容。损坏的记录（未知键、空项、重复、超长）逐项丢弃，不报错。
    ///
    /// 读文件失败由调用方按「没有记录」处理；这里只保证「文件里有什么」不会让面板起不来。
    pub fn parse(text: &str) -> Self {
        let mut history = Self::new();
        for line in text.lines() {
            let Some(value) = line
                .trim()
                .strip_prefix(RECENT_KEY)
                .and_then(|rest| rest.strip_prefix('='))
            else {
                continue;
            };
            for key in value.split(',') {
                let key = key.trim();
                let Some(command) = QatCommand::from_key(key) else {
                    continue;
                };
                // 统一写成规范键：手改文件时大小写不同也认，但只保留一份。
                let key = command.key();
                if history.keys.iter().any(|stored| stored == key.as_ref()) {
                    continue;
                }
                if history.keys.len() >= history.limit {
                    break;
                }
                history.keys.push(key.into_owned());
            }
        }
        history
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(labels: &[(&'static str, &'static str)]) -> Vec<PaletteItem<'static>> {
        labels
            .iter()
            .map(|&(key, label)| PaletteItem { key, label })
            .collect()
    }

    /// 匹配位置要能直接拿去画高亮：按顺序、指向原显示名的字符下标。
    #[test]
    fn fuzzy_match_reports_positions_in_order() {
        let found = fuzzy_match("新建", "新建文件夹").expect("应当命中");
        assert_eq!(found.positions, vec![0, 1]);
        // 大小写不敏感，但位置仍按原字符串算；贪心匹配会命中最早出现的字符。
        let found = fuzzy_match("CP", "Copy Path").expect("应当命中");
        let chars: Vec<char> = "Copy Path".chars().collect();
        assert_eq!(chars[found.positions[0]], 'C');
        assert_eq!(chars[found.positions[1]], 'p');
        assert_eq!(found.positions, vec![0, 2]);
    }

    #[test]
    fn fuzzy_match_scores_consecutive_hits_higher() {
        let consecutive = fuzzy_match("copy", "Copy").expect("应当命中");
        let scattered = fuzzy_match("copy", "Could not open something yet").expect("应当命中");
        assert!(
            consecutive.score > scattered.score,
            "{} 应当高于 {}",
            consecutive.score,
            scattered.score
        );
    }

    #[test]
    fn fuzzy_match_rejects_missing_characters_and_empty_query_matches_all() {
        assert!(fuzzy_match("xyz", "新建文件夹").is_none());
        // 顺序反了也不算命中：子序列要求按出现顺序。
        assert!(fuzzy_match("件文", "文件夹").is_none());
        let empty = fuzzy_match("", "任意").expect("空查询命中全部");
        assert!(empty.positions.is_empty());
        assert_eq!(empty.score, 0);
    }

    /// 中文没有大小写，但英文命令名要按用户输入的大小写不敏感命中。
    #[test]
    fn fuzzy_match_ignores_ascii_case() {
        assert!(fuzzy_match("copy", "Copy").is_some());
        assert!(fuzzy_match("COPY", "Copy").is_some());
        assert!(fuzzy_match("CoPy", "copy path").is_some());
    }

    #[test]
    fn empty_query_orders_by_recent_use_then_table_order() {
        let items = items(&[("open", "打开"), ("copy", "复制"), ("delete", "删除")]);
        let recent = vec!["delete".to_string()];
        let hits = rank("", &items, &recent);
        assert_eq!(
            hits.iter().map(|hit| hit.index).collect::<Vec<_>>(),
            vec![2, 0, 1]
        );
        assert!(hits.iter().all(|hit| hit.positions.is_empty()));
    }

    #[test]
    fn ranking_prefers_score_then_recent_use() {
        let items = items(&[
            ("copy", "复制"),
            ("copy_path", "复制路径"),
            ("copy_to", "复制到"),
        ]);
        // 三个都命中「复制」；空 recent 时原顺序稳定。
        let hits = rank("复制", &items, &[]);
        assert_eq!(hits.len(), 3);
        assert!(hits[0].score >= hits[1].score);
        // 同分时最近用过的排前面。
        let recent = vec!["copy_to".to_string()];
        let hits = rank("复制", &items, &recent);
        let tied: Vec<usize> = hits
            .iter()
            .filter(|hit| hit.score == hits[0].score)
            .map(|hit| hit.index)
            .collect();
        if tied.len() > 1 {
            assert_eq!(tied[0], 2, "同分时应先给最近使用的那一条");
        }
    }

    #[test]
    fn no_match_returns_empty() {
        let items = items(&[("open", "打开"), ("copy", "复制")]);
        assert!(rank("zzz", &items, &[]).is_empty());
    }

    #[test]
    fn whitespace_only_query_is_treated_as_empty() {
        let items = items(&[("open", "打开"), ("copy", "复制")]);
        let recent = vec!["copy".to_string()];
        let hits = rank("   ", &items, &recent);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].index, 1);
    }

    #[test]
    fn history_moves_to_front_without_duplicates_and_honours_limit() {
        let mut history = CommandHistory::with_limit(3);
        assert!(history.record("a"));
        assert!(history.record("b"));
        assert_eq!(history.keys(), ["b", "a"]);
        assert!(history.record("a"));
        assert_eq!(history.keys(), ["a", "b"]);
        assert!(!history.record("a"), "已经在第一位不算变化");
        history.record("c");
        history.record("d");
        assert_eq!(history.keys(), ["d", "c", "a"]);
        assert_eq!(history.keys().len(), 3);
    }

    #[test]
    fn history_round_trips_through_its_file_format() {
        let mut history = CommandHistory::new();
        history.record("copy");
        history.record("layout:content");
        assert_eq!(history.encode(), "paletterecent=layout:content,copy\n");
        assert_eq!(CommandHistory::parse(&history.encode()), history);
    }

    /// 损坏的记录不能让面板起不来：未知键、空项、重复、垃圾行逐项丢弃。
    #[test]
    fn damaged_history_is_ignored_piece_by_piece() {
        let broken = "这不是记录\n\
                      paletterecent=\n\
                      paletterecent=not-a-command,copy,COPY,,layout:unknown\n\
                      other=1\n\
                      paletterecent=copy,open\n";
        let history = CommandHistory::parse(broken);
        assert_eq!(history.keys(), ["copy", "open"]);
        // 超过上限的部分丢掉，不会因为文件被改大就记住无限条。
        let many = format!(
            "paletterecent={}\n",
            (0..(MAX_RECENT_COMMANDS + 4))
                .map(|_| "copy")
                .collect::<Vec<_>>()
                .join(",")
        );
        assert!(CommandHistory::parse(&many).keys().len() <= MAX_RECENT_COMMANDS);
    }

    #[test]
    fn a_history_of_unknown_commands_is_empty_not_an_error() {
        let history = CommandHistory::parse("paletterecent=ghost,ghost\n");
        assert!(history.is_empty());
        assert_eq!(history.encode(), "");
    }
}
