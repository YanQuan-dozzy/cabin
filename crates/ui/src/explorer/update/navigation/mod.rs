//! 导航：目录加载、标签页、前进后退、地址栏、盘符轮询。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use cabin_core::tab::TabCloseScope;

use super::super::*;
use crate::menu::{MenuCommand, MenuRow};

const HOME_ADDRESS: &str = "shell:HomeFolder";

/// 地址栏回车对本地路径的第一层判断。
///
/// 压缩包必须按目录进入（与双击条目一致）；其余路径交给后台探测文件 / 目录。
/// 抽成纯映射方便单测，防止以后把压缩包误交给外部程序。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum AddressLocalRoute {
    BrowseArchive,
    Probe,
}

pub(in crate::explorer) fn address_local_route(path: &Path) -> AddressLocalRoute {
    if cabin_core::archive::is_archive_path(path) {
        AddressLocalRoute::BrowseArchive
    } else {
        AddressLocalRoute::Probe
    }
}

fn is_home_address(text: &str) -> bool {
    [
        HOME_ADDRESS,
        "shell:QuickAccessFolder",
        "shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}",
        "shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}",
    ]
    .iter()
    .any(|alias| text.trim_matches('"').eq_ignore_ascii_case(alias))
}

/// 补全候选的键盘步进：上下循环；列表为空返回 `None`。
///
/// 抽成纯函数是为了单测：从"没有高亮"开始按下要落到第一项、按上要落到最后一项，
/// 到了两端要绕回去（原生地址栏的候选也是这样循环）。
pub(in crate::explorer) fn step_suggestion(
    current: Option<usize>,
    step: i32,
    len: usize,
) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some(match (current, step < 0) {
        (None, false) => 0,
        (None, true) => len - 1,
        (Some(index), false) => (index + 1) % len,
        (Some(index), true) => (index + len - 1) % len,
    })
}

/// 这次输入变化是不是"删除了预览的后缀"。
///
/// 是的话就暂时不再补全：`C:\Windows\` 里选中着 `dows\`，用户按退格是想删字符，
/// 立刻把同一段补回来会让退格看起来失灵。下一次真正打字（新文本不再是显示文本的
/// 前缀）时解除。
pub(in crate::explorer) fn inline_suppressed_by_edit(displayed: &str, text: &str) -> bool {
    text.len() < displayed.len() && displayed.starts_with(text)
}

fn same_completion_parent(left: &Path, right: &Path) -> bool {    // 草稿常带末尾分隔符。同一个父目录的两种写法需要随同一个监听失效。
    let mut left = left.components();
    let mut right = right.components();
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// 把 WNet 枚举结果转成完整 UNC 路径的补全条目。
fn network_suggestion_entries(
    level: &cabin_shell_win::UncLevel,
    cancel: &CancelToken,
) -> Vec<cabin_fs_win::PathCompletion> {
    match level {
        cabin_shell_win::UncLevel::Servers { .. } => cabin_shell_win::network_servers(cancel)
            .into_iter()
            .map(|server| cabin_fs_win::PathCompletion {
                path: PathBuf::from(format!(r"\\{server}")),
                is_dir: true,
            })
            .collect(),
        cabin_shell_win::UncLevel::Shares { server, .. } => {
            cabin_shell_win::server_shares(server, cancel)
                .into_iter()
                .map(|share| cabin_fs_win::PathCompletion {
                    path: PathBuf::from(format!(r"\\{server}\{share}")),
                    is_dir: true,
                })
                .collect()
        }
    }
}

/// 同一个 UNC 层内按前缀过滤；名字取路径最后一段（`\\SERVER\共享` → `共享`）。
pub(in crate::explorer) fn filter_network_suggestions(
    entries: &[cabin_fs_win::PathCompletion],
    prefix: &str,
    limit: usize,
) -> Vec<cabin_fs_win::PathCompletion> {
    let folded = prefix.to_lowercase();
    entries
        .iter()
        .filter(|entry| network_name_matches(&entry.path, &folded))
        .take(limit)
        .cloned()
        .collect()
}

fn network_name_matches(path: &Path, folded_prefix: &str) -> bool {
    let text = path.to_string_lossy();
    let name = text.rsplit(['\\', '/']).next().unwrap_or_default();
    name.to_lowercase().starts_with(folded_prefix)
}

fn crumb_branch_index(entries: &[Entry], branch: &EntryId) -> Option<usize> {
    if let Some(exact) = entries.iter().position(|entry| &entry.id == branch) {
        return Some(exact);
    }
    let path = branch.as_path()?;
    let mut aliases = entries.iter().enumerate().filter(|(_, entry)| {
        entry.id.as_path().is_some_and(|candidate| same_path(path, candidate))
    });
    let (index, _) = aliases.next()?;
    // 区分大小写的目录中可以存在多个拼写相近的分支。
    aliases.next().is_none().then_some(index)
}

/// 「此电脑」路径段下拉的行：已知文件夹与驱动器都来自 Shell 命名空间，名字与顺序照搬；
/// 本地枚举出来、Shell 还没列出的盘符（刚插入、命名空间未刷新）补在后面。
///
/// 纯映射，便于单测钉住「顺序 / 去重 / 勾选当前所在分支」。
pub(in crate::explorer) fn this_pc_crumb_rows(
    places: &[ThisPcPlace],
    extra_drives: &[(String, EntryId)],
    branch: Option<&EntryId>,
    folder_glyph: char,
) -> Vec<MenuRow> {
    let checked = |id: &EntryId| branch.is_some_and(|branch| same_target(branch, id));
    let mut rows: Vec<MenuRow> = places
        .iter()
        .map(|place| {
            MenuRow::item(
                place.name.clone(),
                MenuCommand::OpenCrumbFolder(place.location.clone()),
            )
            .glyph(folder_glyph)
            .checked(checked(&place.location))
        })
        .collect();
    for (label, id) in extra_drives {
        if places.iter().any(|place| same_target(&place.location, id)) {
            continue;
        }
        rows.push(
            MenuRow::item(label.clone(), MenuCommand::OpenCrumbFolder(id.clone()))
                .glyph(folder_glyph)
                .checked(checked(id)),
        );
    }
    if rows.is_empty() {
        rows.push(MenuRow::status("没有可显示的子文件夹"));
    }
    rows
}

/// 两个 `EntryId` 是否指同一处：路径按大小写不敏感比较（`E:\` 与 `e:\` 是同一个卷）；
/// 命名空间项只比 PIDL 字节。
fn same_target(left: &EntryId, right: &EntryId) -> bool {
    if left == right {
        return true;
    }
    match (left.as_path(), right.as_path()) {
        (Some(left), Some(right)) => same_path(left, right),
        _ => false,
    }
}


mod address;
mod input;
mod listing;
mod load;
mod tabs;


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_address_aliases_do_not_intercept_local_paths() {
        assert!(is_home_address(HOME_ADDRESS));
        assert!(is_home_address("\"SHELL:QuickAccessFolder\""));
        assert!(is_home_address("shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}"));
        assert!(is_home_address("shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}"));
        assert!(!is_home_address(r"C:\Home"));
        assert!(!is_home_address("主页"));
    }

    #[test]
    fn completion_parent_accepts_the_watched_folder_with_a_trailing_separator() {
        assert!(same_completion_parent(
            Path::new(r"C:\Users\Demo"),
            Path::new("c:/USERS/Demo/")
        ));
        assert!(same_completion_parent(
            Path::new(r"\\server\share\Demo"),
            Path::new(r"\\SERVER\Share\DEMO\")
        ));
        assert!(!same_completion_parent(
            Path::new(r"C:\Users\Demo"),
            Path::new(r"C:\Users\Demo\child\")
        ));
    }

    #[test]
    fn breadcrumb_branch_prefers_exact_spelling_and_skips_ambiguous_aliases() {
        let dir = Path::new(r"C:\test");
        let parent = Arc::new(EntryId::from(dir));
        let folders = ["Drafts", "drafts"].map(|name| {
            Entry::new(EntryId::from(dir.join(name)), name, Arc::clone(&parent), FileAttrs::DIRECTORY)
        });
        let exact = EntryId::from(dir.join("drafts"));
        assert_eq!(crumb_branch_index(&folders, &exact), Some(1));
        let alias = EntryId::from(dir.join("DRAFTS"));
        assert_eq!(crumb_branch_index(&folders, &alias), None);
        assert_eq!(crumb_branch_index(&folders[..1], &alias), Some(0));
    }

    fn this_pc_place(name: &str, location: EntryId) -> ThisPcPlace {
        ThisPcPlace {
            name: name.to_string(),
            icon_location: location.clone(),
            location,
            kind: ThisPcKind::Folder,
            tile_description: None,
            can_disconnect_media: false,
            cloud: cabin_core::cloud::CloudTraits::LOCAL,
        }
    }

    fn row_labels(rows: &[MenuRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                MenuRow::Item(item) => Some(item.label.as_str()),
                MenuRow::Separator => None,
            })
            .collect()
    }

    #[test]
    fn this_pc_crumb_dropdown_lists_namespace_places_then_missing_drives() {
        let documents = EntryId::from(PathBuf::from(r"C:\Users\Demo\Documents"));
        let system = EntryId::from(PathBuf::from(r"C:\"));
        let places = [
            this_pc_place("文档", documents.clone()),
            this_pc_place("本地磁盘 (C:)", system.clone()),
        ];
        // `C:` 已在命名空间清单里，不能补第二遍；`D:` 只被本地枚举看到（刚插入的卷）。
        let extra = [
            ("本地磁盘 (C:)".to_string(), system.clone()),
            ("新加卷 (D:)".to_string(), EntryId::from(PathBuf::from(r"D:\"))),
        ];

        let rows = this_pc_crumb_rows(&places, &extra, Some(&documents), 'a');
        assert_eq!(row_labels(&rows), ["文档", "本地磁盘 (C:)", "新加卷 (D:)"]);
        let MenuRow::Item(documents_row) = &rows[0] else {
            panic!("第一行应是菜单项");
        };
        assert_eq!(documents_row.mark, crate::menu::MenuMark::Check);
        assert!(documents_row.glyph.is_some());
        assert!(matches!(&rows[2], MenuRow::Item(item)
            if item.command == Some(MenuCommand::OpenCrumbFolder(EntryId::from(PathBuf::from(r"D:\"))))));
    }

    #[test]
    fn this_pc_crumb_dropdown_marks_the_branch_case_insensitively() {
        let places = [this_pc_place(
            "本地磁盘 (C:)",
            EntryId::from(PathBuf::from(r"C:\")),
        )];
        let branch = EntryId::from(PathBuf::from(r"c:\"));
        let rows = this_pc_crumb_rows(&places, &[], Some(&branch), 'a');
        assert!(matches!(&rows[0], MenuRow::Item(item)
            if item.mark == crate::menu::MenuMark::Check));

        // Shell 枚举失败、盘符也读不到时给一行说明，不能弹出空面板。
        let empty = this_pc_crumb_rows(&[], &[], None, 'a');
        assert!(matches!(&empty[0], MenuRow::Item(item) if !item.enabled));
    }
}
