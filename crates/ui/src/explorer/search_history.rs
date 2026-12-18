//! 搜索功能区的最近查询与已保存查询。

use std::io;
use std::path::Path;
use std::sync::Mutex;

use cabin_core::i18n::tr;
use cabin_core::saved_search::{SavedSearch, escape, unescape};
use crate::config::{config_file, write_atomic};

const RECENT_FILE: &str = "recent-searches.txt";
const SAVED_FILE: &str = "saved-searches.txt";
const RECENT_LIMIT: usize = 12;

// 搜索可在后台结束，多个窗口写入时也要把读取、更新和原子替换串在一起。
static HISTORY_WRITE: Mutex<()> = Mutex::new(());

/// 返回最近提交的搜索表达式，最新的排在前面。
pub(super) fn recent_searches() -> Vec<String> {
    read_list(RECENT_FILE, parse_recent)
}

/// 记住一条已提交的查询。后台搜索失败时，仍可从这里取回原查询重试。
pub(super) fn remember_recent(query: &str) {
    if let Err(error) = update_history(RECENT_FILE, |previous| {
        let mut records = parse_recent(previous);
        if !note_recent(&mut records, query) {
            return None;
        }
        Some(
            records
                .iter()
                .map(|record| escape(record))
                .collect::<Vec<_>>()
                .join("\n"),
        )
    }) {
        tracing::warn!(%error, "记录最近搜索失败");
    }
}

/// 同步窗口里的最近查询顺序，返回是否发生变化。
pub(super) fn note_recent(records: &mut Vec<String>, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() || records.first().is_some_and(|first| first == query) {
        return false;
    }
    records.retain(|old| old != query);
    records.insert(0, query.to_string());
    records.truncate(RECENT_LIMIT);
    true
}

/// 返回已保存的搜索。它们独立于滚动更新的最近记录。
pub(super) fn saved_searches() -> Vec<SavedSearch> {
    read_list(SAVED_FILE, parse_saved)
}

/// 保存当前搜索，已有同一条时提到最前面。
pub(super) fn save_search(search: SavedSearch) -> io::Result<()> {
    update_history(SAVED_FILE, |previous| {
        let mut records = parse_saved(previous);
        if records.first() == Some(&search) {
            return None;
        }
        records.retain(|old| old != &search);
        records.insert(0, search);
        Some(
            records
                .iter()
                .map(SavedSearch::encode)
                .collect::<Vec<_>>()
                .join("\n"),
        )
    })
}

fn parse_recent(text: &str) -> Vec<String> {
    text.lines()
        .map(unescape)
        .filter(|query| !query.trim().is_empty())
        .take(RECENT_LIMIT)
        .collect()
}

fn parse_saved(text: &str) -> Vec<SavedSearch> {
    text.lines().filter_map(SavedSearch::parse).collect()
}

fn read_list<T>(name: &str, parse: impl FnOnce(&str) -> Vec<T>) -> Vec<T> {
    let Some(path) = config_file(name) else {
        return Vec::new();
    };
    match read_text(&path) {
        Ok(text) => parse(&text),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "读取搜索记录失败");
            Vec::new()
        }
    }
}

fn update_history(name: &str, edit: impl FnOnce(&str) -> Option<String>) -> io::Result<()> {
    let path = config_file(name)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                tr("找不到 Cabin 配置目录").to_string(),
            )
        })?;
    let _guard = HISTORY_WRITE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(new_text) = edit(&read_text(&path)?) {
        write_atomic(&path, new_text.as_bytes())?;
    }
    Ok(())
}

fn read_text(path: &Path) -> io::Result<String> {
    match std::fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::saved_search::SearchScope;
    use std::path::PathBuf;

    #[test]
    fn saved_search_round_trips_folder_scope_and_escaped_query() {
        let search = SavedSearch {
            query: "\"报告%09\"\text:pdf;docx".into(),
            scope: SearchScope::CurrentFolderOnly,
            root: Some(PathBuf::from(r"D:\资料%25")),
            show_folders: true,
        };
        let serialized = format!("bad record\n{}", search.encode());
        assert_eq!(parse_saved(&serialized), vec![search]);
    }

    #[test]
    fn recent_queries_keep_literal_percent_sequences_and_line_breaks() {
        let query = "md\n\"报告%0A\"";
        let serialized = format!("\n{}\nREADME", escape(query));
        assert_eq!(parse_recent(&serialized), [query, "README"]);
    }
}
