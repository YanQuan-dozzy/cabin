//! 命名工作区：把当前这一套标签（位置 + 视图 + 筛选 + 还原点）存下来，之后一键打开。
//!
//! 与会话（`session.rs`）的分工：会话只回答「下次启动开什么」，一份、每次关窗重写；
//! 工作区回答「用户自己攒的这套标签，还想再打开」，多份、可命名、可覆盖、可删。
//! 因为「改一项工作区」和「走一个目录」会互相覆盖，所以存进独立的
//! `workspaces.txt`，与会话文件分开。
//!
//! 窗口位置（`window_*`）不进工作区：同一条工作区可能从任何窗口打开，
//! 记着旧矩形只会把新窗口精确叠到旧位置。

use crate::saved_search::{escape, unescape};
use crate::session::Session;

/// 工作区条数上限。够放常见的几套（项目、资料、照片…），再多说明该用会话或保存搜索了。
pub const MAX_WORKSPACES: usize = 24;

/// 名字长度上限（字符，不是字节）。再长在对话框里会换行，也超出标签栏可读范围。
pub const MAX_NAME_CHARS: usize = 48;

/// 工作区文件名（`%LOCALAPPDATA%\Cabin\workspaces.txt`）。
pub fn workspace_file_name() -> &'static str {
    "workspaces.txt"
}

/// 把用户输入整理成可用名字：去掉首尾空白与控制字符、限长。
///
/// 返回 `None` 表示这个名字不能用（空、只剩控制字符）。重名不算错误——保存到同名
/// 工作区就是覆盖，这是「先保存、再调整、再保存」的正常用法。
pub fn sanitize_name(raw: &str) -> Option<String> {
    let name: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect();
    let name = name.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 一条命名工作区。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub name: String,
    pub session: Session,
}

impl Workspace {
    /// 这套工作区实际会打开的标签数（失效目录要恢复时才知道，这里只数记录）。
    pub fn tab_count(&self) -> usize {
        self.session.locations().count()
    }
}

/// 全部工作区，顺序即文件顺序（保存时追加到末尾，覆盖时保持原位）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceBook {
    entries: Vec<Workspace>,
}

impl WorkspaceBook {
    /// 构造时就去重、限量：重名后者覆盖前者，没有标签的工作区直接丢掉。
    pub fn new(entries: Vec<Workspace>) -> Self {
        let mut book = Self::default();
        for entry in entries {
            book.push(entry);
        }
        book
    }

    pub fn list(&self) -> &[Workspace] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, name: &str) -> Option<&Workspace> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// 保存成名为 `name` 的工作区。已存在同名则原地覆盖并返回 `true`。
    ///
    /// 名字不合法或标签为空时返回 `None`，调用方据此提示，不写半条记录。
    pub fn save(&mut self, name: &str, session: Session) -> Option<bool> {
        let name = sanitize_name(name)?;
        if session.locations().count() == 0 {
            return None;
        }
        let mut session = session;
        // 窗口矩形属于窗口，不属于工作区；清掉以免恢复时把新窗口搬到旧位置。
        session.placement = None;
        let entry = Workspace { name, session };
        if let Some(existing) = self.entries.iter_mut().find(|item| item.name == entry.name) {
            *existing = entry;
            return Some(true);
        }
        self.push(entry);
        Some(false)
    }

    /// 追加并维持上限；超上限时丢最旧的，与本文件「先入先出」的顺序一致。
    fn push(&mut self, entry: Workspace) {
        if let Some(existing) = self.entries.iter_mut().find(|item| item.name == entry.name) {
            *existing = entry;
            return;
        }
        if self.entries.len() == MAX_WORKSPACES {
            self.entries.remove(0);
        }
        self.entries.push(entry);
    }

    /// 删除一条。返回是否真的删掉了（对话框里按名字删，名字可能已经被改掉）。
    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.name != name);
        self.entries.len() != before
    }

    /// 落盘格式：
    /// ```text
    /// # Cabin workspaces v1
    /// workspace=项目现场
    /// active=0
    /// tab=D:\work
    /// tabview=details|name|asc
    /// workspace=照片
    /// tab=D:\photos
    /// ```
    /// 名字用 `escape` 转义（去掉换行 / 制表符 / `%` 带来的歧义），正文就是会话格式，
    /// 所以读的时候直接交给 [`Session::parse`]。
    pub fn serialize(&self) -> String {
        let mut text = String::from("# Cabin workspaces v1\n");
        for entry in &self.entries {
            text.push_str(&format!("workspace={}\n", escape(&entry.name)));
            text.push_str(&entry.session.serialize());
        }
        text
    }

    /// 解析整份文件。坏行、坏名字、空工作区一律跳过——一条坏记录不该让其余工作区消失。
    pub fn parse(text: &str) -> Self {
        let mut entries: Vec<Workspace> = Vec::new();
        let mut current: Option<(String, String)> = None;
        let finish = |current: Option<(String, String)>, entries: &mut Vec<Workspace>| {
            let Some((name, body)) = current else {
                return;
            };
            let session = Session::parse(&body);
            if session.locations().count() == 0 {
                return;
            }
            if let Some(name) = sanitize_name(&name) {
                entries.push(Workspace { name, session });
            }
        };
        for line in text.lines() {
            let trimmed = line.trim_end();
            if let Some(rest) = trimmed.strip_prefix("workspace=") {
                finish(current.take(), &mut entries);
                let name = unescape(rest.trim());
                current = Some((name, String::new()));
            } else if let Some((_, body)) = current.as_mut() {
                body.push_str(trimmed);
                body.push('\n');
            }
        }
        finish(current.take(), &mut entries);
        Self::new(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_search::{SavedSearch, SearchScope};
    use crate::sort::{SortDirection, SortKey};
    use crate::view_mode::ViewMode;
    use std::path::PathBuf;

    fn session_with(paths: &[&str]) -> Session {
        let mut session = Session::new(paths.iter().map(PathBuf::from).collect(), 0);
        session = session.with_views(vec![
            Some(crate::session::TabView {
                mode: ViewMode::LargeIcons,
                sort: SortKey::Name,
                direction: SortDirection::Descending,
            });
            paths.len()
        ]);
        session
    }

    #[test]
    fn workspaces_round_trip_paths_views_and_searches() {
        let mut session = session_with(&["/work", "/docs"]);
        let search = SavedSearch {
            query: "report".to_string(),
            scope: SearchScope::CurrentFolder,
            // 解析时会丢掉「目录范围却没有绝对根」的查询，这里给一个真实根；
            // `/work` 在 Windows 上不是绝对路径（没有盘符前缀），按平台取根。
            root: Some(PathBuf::from(if cfg!(windows) { r"C:\work" } else { "/work" })),
            show_folders: true,
        };
        session = session.with_searches(vec![Some(search.clone()), None]);
        let mut book = WorkspaceBook::default();
        assert_eq!(book.save("项目现场", session), Some(false));

        let text = book.serialize();
        let parsed = WorkspaceBook::parse(&text);
        assert_eq!(parsed.len(), 1);
        let entry = parsed.get("项目现场").expect("名字应原样回来");
        assert_eq!(entry.tab_count(), 2);
        assert_eq!(entry.session.view(0), session_with(&["/work", "/docs"]).view(0));
        assert_eq!(entry.session.search(0), Some(&search));
    }

    #[test]
    fn saving_again_overwrites_in_place_instead_of_appending() {
        let mut book = WorkspaceBook::default();
        book.save("甲", session_with(&["C:\\one"]));
        book.save("乙", session_with(&["C:\\two"]));
        assert_eq!(book.save("甲", session_with(&["C:\\three", "C:\\four"])), Some(true));
        assert_eq!(book.len(), 2, "覆盖不能多出一条");
        assert_eq!(book.list()[0].name, "甲", "覆盖保持原来的顺序");
        assert_eq!(book.get("甲").unwrap().tab_count(), 2);
    }

    #[test]
    fn removing_a_workspace_reports_whether_it_existed() {
        let mut book = WorkspaceBook::default();
        book.save("甲", session_with(&["C:\\one"]));
        assert!(book.remove("甲"));
        assert!(!book.remove("甲"));
        assert!(book.is_empty());
    }

    #[test]
    fn names_are_trimmed_limited_and_stripped_of_control_characters() {
        assert_eq!(sanitize_name("  项目  ").as_deref(), Some("项目"));
        assert_eq!(sanitize_name(" \t\n "), None);
        assert_eq!(sanitize_name("a\tb").as_deref(), Some("ab"));
        let long = "x".repeat(MAX_NAME_CHARS + 10);
        assert_eq!(sanitize_name(&long).unwrap().chars().count(), MAX_NAME_CHARS);
        // 空会话不能存成「打开后什么都没有」的工作区。
        assert_eq!(WorkspaceBook::default().save("空", Session::default()), None);
    }

    #[test]
    fn names_with_equals_and_percent_survive_the_round_trip() {
        let mut book = WorkspaceBook::default();
        book.save("a=b%c", session_with(&["C:\\one"]));
        let text = book.serialize();
        let parsed = WorkspaceBook::parse(&text);
        assert!(parsed.get("a=b%c").is_some(), "名字里的 = 与 % 不能当成格式字符");
    }

    #[test]
    fn the_book_stops_at_the_limit_by_dropping_the_oldest() {
        let mut book = WorkspaceBook::default();
        for index in 0..MAX_WORKSPACES + 5 {
            book.save(&format!("w{index}"), session_with(&["C:\\one"]));
        }
        assert_eq!(book.len(), MAX_WORKSPACES);
        assert!(book.get("w0").is_none(), "最早的一条应被丢掉");
        assert!(book.get(&format!("w{}", MAX_WORKSPACES + 4)).is_some());
    }

    #[test]
    fn garbage_lines_are_skipped_without_losing_good_workspaces() {
        let text = "# Cabin workspaces v1\nworkspace=好\ntab=C:\\ok\nworkspace=\ntab=C:\\nameless\n";
        let book = WorkspaceBook::parse(text);
        assert_eq!(book.len(), 1);
        assert!(book.get("好").is_some());
        // 版本行与空正文都不能变成空工作区。
        assert_eq!(WorkspaceBook::parse("").len(), 0);
        assert_eq!(WorkspaceBook::parse("# Cabin workspaces v1\n").len(), 0);
    }
}
