//! 组件级单测：覆盖分组、排序、撤销、框架几何等纯逻辑。
//!
//! 从 `explorer::mod` 整体搬出，测试体与断言未改。
use super::update::preview::{share_copy_supported, share_hint};
use super::update::search::{
    local_search_roots, scan_budget, search_summary, sort_appended_search_hits, sort_search_hits,
};
use super::update::{
    AddressLocalRoute, address_local_route, filter_network_suggestions, KeyboardMenuTarget,
    keyboard_menu_target,
};
use super::*;

use crate::menu::{MenuCommand, MenuRow};

#[test]
fn recycle_folder_rows_show_zero_kb_and_the_shell_type() {
    use cabin_core::entry::FileAttrs;
    let mut folder = Entry::new(
        EntryId::from_path(Path::new("C:/sample")),
        "sample",
        Arc::new(EntryId::RecycleBin),
        FileAttrs::DIRECTORY,
    );
    folder.shell_type = Some(Arc::from("测试文件夹"));
    let key = RowCacheKey {
        entries: 0,
        revision: 0,
        assets: 0,
        show_extensions: true,
        show_created: false,
        show_accessed: false,
        show_attributes: false,
        show_path: false,
        compact_sizes: true,
        auto_size_units: true,
        folder_sizes: 0,
    };
    let icons = LoadedIcons::default();
    let row = listing_row(&folder, key, &icons);
    assert_eq!(row.size.as_ref(), "0 KB");
    assert_eq!(row.kind.as_ref(), "测试文件夹");
    folder.parent = Arc::new(EntryId::from_path(Path::new("C:/")));
    assert!(listing_row(&folder, key, &icons).size.is_empty());
}

#[test]
fn selecting_files_switches_the_ribbon_only_to_applicable_contextual_tools() {
    // 普通文件 / 文件夹没有通用「管理」页签：选区从空变非空也不抢当前页签。
    assert_eq!(
        manage_ribbon_target(false, true, RibbonTab::Home, FolderKind::Files, None, false, false),
        None
    );
    // 图片文件夹 / 选中图片时切到「图片工具」。
    assert_eq!(
        manage_ribbon_target(false, true, RibbonTab::View, FolderKind::Pictures, None, false, false),
        Some(RibbonTab::Pictures)
    );
    assert_eq!(
        manage_ribbon_target(false, true, RibbonTab::Home, FolderKind::Files, None, true, false),
        Some(RibbonTab::Pictures)
    );
    // 选中应用程序文件（.bat / .exe 等）时切到「应用程序工具」。
    assert_eq!(
        manage_ribbon_target(false, true, RibbonTab::Home, FolderKind::Files, None, false, true),
        Some(RibbonTab::ApplicationTools)
    );
    // 选中音乐 / 视频时原生切到对应的上下文页签。
    assert_eq!(
        manage_ribbon_target(
            false,
            true,
            RibbonTab::Home,
            FolderKind::Files,
            Some(MediaKind::Audio),
            false,
            false
        ),
        Some(RibbonTab::MusicTools)
    );
    assert_eq!(
        manage_ribbon_target(
            false,
            true,
            RibbonTab::Home,
            FolderKind::Files,
            Some(MediaKind::Video),
            false,
            false
        ),
        Some(RibbonTab::VideoTools)
    );
    // 用户已经停在别的上下文页签，或当前是「此电脑」：不抢页签。
    assert_eq!(
        manage_ribbon_target(false, true, RibbonTab::Pictures, FolderKind::Pictures, None, false, false),
        None
    );
    assert_eq!(
        manage_ribbon_target(false, true, RibbonTab::Home, FolderKind::ThisPc, None, false, false),
        None
    );
    // 已有选中项时不再重复切换（用户手动点回主页后要保持）。
    assert_eq!(
        manage_ribbon_target(true, true, RibbonTab::Home, FolderKind::Files, None, false, false),
        None
    );
    // 清空选择后从上下文页签回主页；其它页签不动。
    assert_eq!(
        manage_ribbon_target(true, false, RibbonTab::ApplicationTools, FolderKind::Files, None, false, false),
        Some(RibbonTab::Home)
    );
    assert_eq!(
        manage_ribbon_target(true, false, RibbonTab::MusicTools, FolderKind::Files, None, false, false),
        Some(RibbonTab::Home)
    );
    assert_eq!(
        manage_ribbon_target(true, false, RibbonTab::VideoTools, FolderKind::Files, None, false, false),
        Some(RibbonTab::Home)
    );
    assert_eq!(
        manage_ribbon_target(true, false, RibbonTab::View, FolderKind::Files, None, false, false),
        None
    );
    // 页签单行显示工具名：所有上下文页签都不再叠「管理」主标签。
    assert_eq!(RibbonTab::Pictures.label(), "图片工具");
    assert_eq!(RibbonTab::ApplicationTools.label(), "应用程序工具");
    assert_eq!(RibbonTab::MusicTools.label(), "音乐工具");
    assert_eq!(RibbonTab::VideoTools.label(), "视频工具");
    assert_eq!(RibbonTab::RecycleBin.label(), "回收站工具");
    assert_eq!(RibbonTab::DriveTools.label(), "驱动器工具");
    assert_eq!(RibbonTab::Search.label(), "搜索工具");
    assert!(RibbonTab::Pictures.is_contextual());
    assert!(RibbonTab::ApplicationTools.is_contextual());
    assert!(RibbonTab::MusicTools.is_contextual());
    assert!(RibbonTab::VideoTools.is_contextual());
    // 清空选择后从图片工具也回主页；但本来就没有选中项时，手动点图片工具要停得住。
    assert_eq!(
        manage_ribbon_target(true, false, RibbonTab::Pictures, FolderKind::Pictures, None, false, false),
        Some(RibbonTab::Home)
    );
    assert_eq!(
        manage_ribbon_target(false, false, RibbonTab::Pictures, FolderKind::Pictures, None, false, false),
        None
    );
    assert_eq!(
        manage_ribbon_target(false, false, RibbonTab::Search, FolderKind::Pictures, None, false, false),
        None
    );
}

#[test]
fn media_tools_tab_follows_the_selected_media_kind() {
    // 已停在音乐工具时改点视频文件，页签跟着换成视频工具。
    assert_eq!(
        media_ribbon_target(RibbonTab::MusicTools, Some(MediaKind::Video)),
        Some(RibbonTab::VideoTools)
    );
    assert_eq!(
        media_ribbon_target(RibbonTab::VideoTools, Some(MediaKind::Audio)),
        Some(RibbonTab::MusicTools)
    );
    // 混选 / 清空后退出媒体页签。
    assert_eq!(
        media_ribbon_target(RibbonTab::MusicTools, None),
        Some(RibbonTab::Home)
    );
    // 类型没变、或用户停在普通页签时不介入。
    assert_eq!(
        media_ribbon_target(RibbonTab::MusicTools, Some(MediaKind::Audio)),
        None
    );
    assert_eq!(
        media_ribbon_target(RibbonTab::Home, Some(MediaKind::Audio)),
        None
    );
    assert_eq!(media_ribbon_target(RibbonTab::ApplicationTools, None), None);
}

#[test]
fn pane_drag_resizes_both_edges_and_arms_collapse_only_past_the_minimum() {
    let mut navigation = PaneDrag {
        divider: PaneDivider::Navigation,
        pointer_id: 1,
        start_x: 156.0,
        start_width: 156.0,
        opposite_width: 260.0,
        width: 156.0,
        collapse: false,
    };
    navigation.track(700.0, 110.0, 830.0, 12.0);
    assert_eq!(navigation.width, 700.0);
    navigation.track(105.0, 110.0, 830.0, 12.0);
    assert_eq!(navigation.width, 110.0);
    assert!(!navigation.collapse);
    navigation.track(95.0, 110.0, 830.0, 12.0);
    assert!(navigation.collapse);
    navigation.track(950.0, 110.0, 830.0, 12.0);
    assert_eq!(navigation.width, 830.0);
    assert!(!navigation.collapse);

    let mut side = PaneDrag {
        divider: PaneDivider::Side,
        start_x: 1020.0,
        start_width: 260.0,
        opposite_width: 156.0,
        ..navigation
    };
    side.track(880.0, 180.0, 920.0, 12.0);
    assert_eq!(side.width, 400.0);
    assert!(!side.collapse);
    side.track(1210.0, 180.0, 920.0, 12.0);
    assert_eq!(side.width, 180.0);
    assert!(side.collapse);
}

/// 「发送到」子菜单只摊候选、不改顺序：下标要和 `ExplorerView::send_to` 对得上，
/// 否则点「邮件收件人」会执行到另一个 SendTo 项。
#[test]
fn send_to_rows_follow_the_candidate_order() {
    let entries = vec![
        cabin_shell_win::SendToEntry {
            label: "蓝牙".to_string(),
            path: PathBuf::from(r"C:\SendTo\Bluetooth.lnk"),
        },
        cabin_shell_win::SendToEntry {
            label: "邮件收件人".to_string(),
            path: PathBuf::from(r"C:\SendTo\Mail Recipient.MAPIMail"),
        },
    ];
    let rows = super::menu_overlay::send_to_rows(&entries, &[], 0);
    assert_eq!(rows.len(), 2);
    for (index, row) in rows.iter().enumerate() {
        let MenuRow::Item(item) = row else {
            panic!("第 {index} 行不是菜单项");
        };
        assert_eq!(item.label, entries[index].label);
        assert_eq!(item.command, Some(MenuCommand::SendTo(index)));
    }
    // 有别盘符被排除时补一行不可点的说明；它不占 `SendToDrive` 下标。
    let rows = super::menu_overlay::send_to_rows(&entries, &["本地磁盘 (C:)".to_string()], 2);
    let MenuRow::Item(hint) = rows.last().expect("最后一行是说明") else {
        panic!("说明行不是菜单项");
    };
    assert!(!hint.enabled && hint.command.is_none(), "说明行不可点");
    let drive_index = rows
        .iter()
        .position(|row| matches!(row, MenuRow::Item(item) if item.command == Some(MenuCommand::SendToDrive(0))))
        .expect("驱动器行");
    assert!(drive_index < rows.len() - 1, "说明在驱动器之后");
    // 没有候选时不该生成子菜单（调用方据此整条不画）。
    assert!(super::menu_overlay::send_to_rows(&[], &[], 0).is_empty());
}

/// 单选文件夹的条目菜单多出「在新标签页 / 新窗口中打开」；文件与多选不出现。
#[test]
fn folder_menu_offers_new_tab_and_new_window() {
    let rows = ExplorerView::open_in_rows(true);
    assert_eq!(rows.len(), 2, "文件夹给两行");
    let labels: Vec<&str> = rows
        .iter()
        .filter_map(|row| match row {
            MenuRow::Item(item) => Some(item.label.as_str()),
            MenuRow::Separator => None,
        })
        .collect();
    assert_eq!(labels, vec!["在新标签页中打开", "在新窗口中打开"]);
    assert!(matches!(
        &rows[0],
        MenuRow::Item(item) if item.command == Some(MenuCommand::OpenInNewTab)
    ));
    assert!(matches!(
        &rows[1],
        MenuRow::Item(item) if item.command == Some(MenuCommand::OpenInNewWindow)
    ));
    assert!(ExplorerView::open_in_rows(false).is_empty(), "文件 / 多选不画");
}

/// 驱动器排在 SendTo 项后面，中间有分隔线；驱动器的命令下标单独从 0 起。
#[test]
fn send_to_rows_append_drives_after_a_separator() {
    let entries = vec![cabin_shell_win::SendToEntry {
        label: "邮件收件人".to_string(),
        path: PathBuf::from(r"C:\SendTo\Mail Recipient.MAPIMail"),
    }];
    let drives = vec!["本地磁盘 (C:)".to_string(), "可移动磁盘 (E:)".to_string()];
    let rows = super::menu_overlay::send_to_rows(&entries, &drives, 0);
    assert_eq!(rows.len(), 4);
    assert!(matches!(rows[1], MenuRow::Separator));
    for (index, label) in drives.iter().enumerate() {
        let MenuRow::Item(item) = &rows[index + 2] else {
            panic!("第 {} 行不是菜单项", index + 2);
        };
        assert_eq!(&item.label, label);
        assert_eq!(item.command, Some(MenuCommand::SendToDrive(index)));
    }
    // 只有驱动器时不留一条孤零零的分隔线。
    let only_drives = super::menu_overlay::send_to_rows(&[], &drives, 0);
    assert_eq!(only_drives.len(), 2);
    assert!(matches!(only_drives[0], MenuRow::Item(_)));
}

/// 历史下拉的文案：标题优先（虚拟位置没有路径可拼），标题为空时按类型兜底。
#[test]
fn history_labels_prefer_the_recorded_title() {
    let entry = cabin_core::tab::HistoryEntry {
        location: EntryId::from_pidl(cabin_core::Pidl::from_bytes([1u8, 2, 3].as_slice())),
        title: "资料.zip".to_string(),
        scroll_offset: [0.0; 2],
        selection: Vec::new(),
        search: None,
    };
    assert_eq!(super::menu_overlay::history_label(&entry, "主页"), "资料.zip");

    let untitled = cabin_core::tab::HistoryEntry {
        title: String::new(),
        ..entry.clone()
    };
    // 没有标题的虚拟位置至少有个可以点的名字，不会渲染成空白行。
    assert_eq!(super::menu_overlay::history_label(&untitled, "主页"), "位置");

    let path = cabin_core::tab::HistoryEntry {
        location: EntryId::from_path(Path::new(r"C:\Windows")),
        title: String::new(),
        scroll_offset: [0.0; 2],
        selection: Vec::new(),
        search: None,
    };
    assert_eq!(super::menu_overlay::history_label(&path, "主页"), r"C:\Windows");
    let home = cabin_core::tab::HistoryEntry {
        location: EntryId::Home,
        ..path.clone()
    };
    assert_eq!(super::menu_overlay::history_label(&home, "主页"), "主页");
    let this_pc = cabin_core::tab::HistoryEntry {
        location: EntryId::ThisPc,
        ..path
    };
    assert_eq!(super::menu_overlay::history_label(&this_pc, "主页"), "此电脑");
}

/// 「查看 → 显示」子菜单的顺序与勾选：对齐 26H2 原图的
/// 导航窗格 / 紧凑视图 / 项目复选框 / 文件扩展名 / 隐藏的项目。
#[test]
fn view_show_submenu_lists_navigation_then_display_toggles() {
    let settings = cabin_core::Settings {
        nav_pane: true,
        compact: true,
        show_known_extensions: true,
        show_hidden: false,
        checkboxes: true,
        ..cabin_core::Settings::default()
    };
    let rows = ExplorerView::view_show_rows(&settings);
    let items: Vec<(&str, bool)> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Item(item) => (
                item.label.as_str(),
                item.mark == crate::menu::MenuMark::Check,
            ),
            MenuRow::Separator => panic!("「显示」子菜单不应有分隔线"),
        })
        .collect();
    assert_eq!(
        items,
        vec![
            ("导航窗格", true),
            ("紧凑视图", true),
            ("项目复选框", true),
            ("文件扩展名", true),
            ("隐藏的项目", false),
        ]
    );
}

/// 最近记录弹层：空表给一行不可点的提示；带「清除」时排在分隔线之后；
/// 每行命令按下标绑定打开目标，不依赖菜单打开后的全局状态。
#[test]
fn recent_menu_rows_keep_status_and_clear_after_separator() {
    let empty = ExplorerView::recent_menu_rows(&[], true, |index| {
        MenuCommand::RecentOpen(PathBuf::from(index.to_string()))
    });
    assert_eq!(empty.len(), 1);
    assert!(matches!(&empty[0], MenuRow::Item(item) if !item.enabled));

    let items = vec![r"C://a".to_string(), r"C://b".to_string()];
    let rows = ExplorerView::recent_menu_rows(&items, true, |index| {
        MenuCommand::RecentOpen(PathBuf::from(&items[index]))
    });
    assert!(matches!(&rows[0], MenuRow::Item(item) if item.command == Some(MenuCommand::RecentOpen(PathBuf::from(r"C://a")))));
    assert!(matches!(&rows[1], MenuRow::Item(item) if item.command == Some(MenuCommand::RecentOpen(PathBuf::from(r"C://b")))));
    assert!(matches!(&rows[2], MenuRow::Separator));
    assert!(matches!(&rows[3], MenuRow::Item(item) if item.command == Some(MenuCommand::RecentClear)));
    assert!(MenuCommand::ColumnFilterToggle { column: ColumnId::Type, label: "JPG 文件".into() }.keeps_open());
    assert!(!MenuCommand::RecentClear.keeps_open());
}

/// 排序键的顺序与圆点：原生 Win10 实测是名称 / 修改日期 / 类型 / 大小 / 创建日期 / 作者 / 标记 / 标题。
#[test]
fn sort_menu_lists_native_keys_and_marks_the_current_one() {
    let mut spec = cabin_core::SortSpec::default();
    spec.toggle(SortKey::DateCreated);
    let rows = ExplorerView::sort_key_rows(spec, SortKey::menu_keys(FolderKind::Files));
    let items: Vec<(&str, bool)> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Item(item) => (
                item.label.as_str(),
                item.mark == crate::menu::MenuMark::Radio,
            ),
            MenuRow::Separator => panic!("排序键之间不应有分隔线"),
        })
        .collect();
    assert_eq!(
        items,
        vec![
            ("名称", false),
            ("修改日期", false),
            ("类型", false),
            ("大小", false),
            ("创建日期", true),
            ("作者", false),
            ("标记", false),
            ("标题", false),
        ]
    );
}

/// Win11 26H2 的排序下拉：名称 / 修改日期 / 类型 / 更多 ▸ ‖ 递增 / 递减。
///
/// 对照命令栏「排序」截图：前三个键在顶层，其余五个收进「更多」子菜单，
/// 当前键在子菜单里带圆点。
#[test]
fn win11_sort_menu_folds_extra_keys_into_the_more_submenu() {
    let mut spec = cabin_core::SortSpec::default();
    spec.toggle(SortKey::DateCreated);
    let rows = ExplorerView::win11_sort_rows(spec, FolderKind::Files);
    let labels: Vec<&str> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Item(item) => item.label.as_str(),
            MenuRow::Separator => "—",
        })
        .collect();
    assert_eq!(labels, vec!["名称", "修改日期", "类型", "更多", "—", "递增", "递减"]);

    let MenuRow::Item(more) = &rows[3] else { panic!("第四行应是「更多」子菜单") };
    let nested: Vec<(&str, bool)> = more
        .children
        .iter()
        .map(|row| match row {
            MenuRow::Item(item) => (
                item.label.as_str(),
                item.mark == crate::menu::MenuMark::Radio,
            ),
            MenuRow::Separator => panic!("「更多」子菜单不应有分隔线"),
        })
        .collect();
    assert_eq!(
        nested,
        vec![
            ("大小", false),
            ("创建日期", true),
            ("作者", false),
            ("标记", false),
            ("标题", false),
        ]
    );
    // 方向是单选：创建日期默认降序，所以「递增」不带圆点。
    let MenuRow::Item(ascending) = &rows[5] else { panic!() };
    assert_eq!(ascending.mark, crate::menu::MenuMark::None);
}

/// 回收站的排序菜单只列原生五项：名称 / 原位置 / 删除日期 / 类型 / 大小。
#[test]
fn recycle_bin_sort_menu_uses_origin_and_deleted_keys() {
    let mut spec = cabin_core::SortSpec::default();
    spec.toggle(SortKey::DateDeleted);
    let rows = ExplorerView::sort_key_rows(spec, SortKey::menu_keys(FolderKind::RecycleBin));
    let items: Vec<(&str, bool)> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Item(item) => (
                item.label.as_str(),
                item.mark == crate::menu::MenuMark::Radio,
            ),
            MenuRow::Separator => panic!("排序键之间不应有分隔线"),
        })
        .collect();
    assert_eq!(
        items,
        vec![
            ("名称", false),
            ("原位置", false),
            ("删除日期", true),
            ("类型", false),
            ("大小", false),
        ]
    );
}

#[test]
fn pin_label_matches_the_native_wording() {
    assert_eq!(
        super::menu_overlay::pin_label(true),
        "从快速访问取消固定"
    );
    assert_eq!(super::menu_overlay::pin_label(false), "固定到快速访问");
}

/// 图标视图按「一行格子」虚拟化：条带必须刚好覆盖每个条目一次，越界与零列不能算出怪范围。
#[test]
fn icon_strips_cover_every_entry_once() {
    assert_eq!(icon_strip_count(10, 4), 3);
    assert_eq!(icon_strip_range(0, 4, 10), 0..4);
    assert_eq!(icon_strip_range(1, 4, 10), 4..8);
    assert_eq!(icon_strip_range(2, 4, 10), 8..10);

    let mut seen = Vec::new();
    for strip in 0..icon_strip_count(10, 4) {
        seen.extend(icon_strip_range(strip, 4, 10));
    }
    assert_eq!(seen, (0..10).collect::<Vec<_>>());

    // 空目录 / 列数为 0 时退回一格，不能除零。
    assert_eq!(icon_strip_count(0, 0), 1);
    assert_eq!(icon_strip_range(0, 0, 5), 0..1);
    assert!(icon_strip_range(9, 4, 10).is_empty());
}

/// 地址栏补全的键盘步进：从没高亮开始、到两端绕回、空列表不动。
#[test]
fn address_suggestion_steps_wrap_both_ways() {
    assert_eq!(step_suggestion(None, 1, 3), Some(0));
    assert_eq!(step_suggestion(None, -1, 3), Some(2));
    assert_eq!(step_suggestion(Some(1), 1, 3), Some(2));
    assert_eq!(step_suggestion(Some(2), 1, 3), Some(0));
    assert_eq!(step_suggestion(Some(0), -1, 3), Some(2));
    assert_eq!(step_suggestion(Some(0), 1, 0), None);
}

/// 内联补全被"删除"打断后不能马上补回来，否则退格删不掉字符。
#[test]
fn deleting_the_inline_suffix_suppresses_the_next_completion() {
    // `C:\Windows\` 里选中着 `dows\`，按退格得到 `C:\Win`：这是删除。
    assert!(inline_suppressed_by_edit(r"C:\Windows\", r"C:\Win"));
    assert!(inline_suppressed_by_edit(r"C:\Windows\", r"C:\Windows"));
    // 接着敲一个字符：不是删除，恢复补全。
    assert!(!inline_suppressed_by_edit(r"C:\Windows\", r"C:\Windo2"));
    // 光标不在末尾、中间插字同样算输入。
    assert!(!inline_suppressed_by_edit(r"C:\Windows\", r"C:\Windwos"));
}

/// 过期监听的迟到消息必须丢掉，枚举途中的变化要攒到 `Loaded` 之后。
#[test]
fn watcher_messages_are_filtered_by_revision_and_loading_state() {
    let change = DirChange {
        added: vec!["a.txt".to_string()],
        ..DirChange::default()
    };

    assert_eq!(watch_action(3, 4, false, &change), WatchAction::Ignore);
    assert_eq!(
        watch_action(4, 4, false, &DirChange::default()),
        WatchAction::Ignore
    );
    assert_eq!(watch_action(4, 4, true, &change), WatchAction::Defer);
    assert_eq!(watch_action(4, 4, false, &change), WatchAction::Reload);

    // 溢出 / 句柄失效的消息即使名单为空也必须刷新：整目录状态已经不可信。
    let overflow = DirChange {
        reload: true,
        ..DirChange::default()
    };
    assert_eq!(watch_action(4, 4, false, &overflow), WatchAction::Reload);
}

/// B04：命令栏随窗口宽度减项，宽度够时保持原生排布。
///
/// 阈值由渲染用的同一套宽度算式算出，这里锁住「1280 全量 / 800 只见图标 /
/// 600 只剩常用项」这三档，防止以后调间距把某档挤到重叠。
#[test]
fn command_bar_density_follows_window_width() {
    let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win11);
    for home_filter in [false, true] {
        assert_eq!(
            CommandBarDensity::for_width(1280.0, home_filter, &tokens),
            CommandBarDensity::Full
        );
        assert_eq!(
            CommandBarDensity::for_width(800.0, home_filter, &tokens),
            CommandBarDensity::Icons
        );
        assert_eq!(
            CommandBarDensity::for_width(600.0, home_filter, &tokens),
            CommandBarDensity::Minimal
        );
    }
    // 三档宽度必须单调递减，否则档位切换会出现「变宽反而更挤」。
    let full = command_bar_left_width(CommandBarDensity::Full, false, &tokens);
    let icons = command_bar_left_width(CommandBarDensity::Icons, false, &tokens);
    let minimal = command_bar_left_width(CommandBarDensity::Minimal, false, &tokens);
    assert!(full > icons && icons > minimal);
    // Win11 主页多一枚「筛选器」：两档都要给这次下拉留出宽度。
    assert!(command_bar_left_width(CommandBarDensity::Full, true, &tokens) > full);
    assert!(command_bar_left_width(CommandBarDensity::Icons, true, &tokens) > icons);
}

/// 命令栏右端常驻「预览」：宽度只够左半排时必须降档，否则右上角会叠成一团。
#[test]
fn command_bar_reserves_room_for_the_preview_button() {
    let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win11);
    let left = command_bar_left_width(CommandBarDensity::Full, false, &tokens);
    let right = command_bar_label_width("预览", false, &tokens);
    // 客户区只留出左半排的量（还多 1px）：这一档不能再判成 Full。
    let just_full = left + right + tokens.icon_gap * 2.0;
    assert_eq!(
        CommandBarDensity::for_width(just_full, false, &tokens),
        CommandBarDensity::Full
    );
    // 少掉「预览」的宽度就降到纯图标档——不降档的话「预览」会压到「查看」上。
    assert_eq!(
        CommandBarDensity::for_width(just_full - tokens.command_button_width, false, &tokens),
        CommandBarDensity::Icons
    );
    // 再窄连纯图标档都放不下时收进「…」。
    let icons_left = command_bar_left_width(CommandBarDensity::Icons, false, &tokens);
    assert_eq!(
        CommandBarDensity::for_width(
            icons_left + right + tokens.icon_gap * 2.0 - tokens.command_button_width,
            false,
            &tokens
        ),
        CommandBarDensity::Minimal
    );
}

#[test]
fn command_bar_moves_actions_to_overflow_before_they_overlap() {
    let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win11);
    let button = tokens.command_button_width;
    let side_padding = tokens.icon_gap * 2.0;
    let minimal_width = command_bar_left_width(CommandBarDensity::Minimal, false, &tokens) + button;
    assert_eq!(
        CommandBarDensity::for_width(minimal_width + side_padding, false, &tokens),
        CommandBarDensity::Minimal
    );
    let just_narrower = minimal_width - tokens.hairline_width;
    let density = CommandBarDensity::for_width(just_narrower + side_padding, false, &tokens);
    assert_eq!(density, CommandBarDensity::Overflow);
    assert_eq!(density.preview_width(just_narrower, false, &tokens), button);
    assert_eq!(density.preview_width(button, false, &tokens), 0.0);
}

/// 此电脑页的平铺格按可用宽度减列，永远不超出列表区。
#[test]
fn tile_columns_shrink_with_window() {
    // 220 宽的文件夹格、格间无间距：1280 下 4 列，900 下 3 列，480 下 2 列。
    assert_eq!(tile_columns(1052.0, 220.0, 0.0, 4), 4);
    assert_eq!(tile_columns(672.0, 220.0, 0.0, 4), 3);
    assert_eq!(tile_columns(470.0, 220.0, 0.0, 4), 2);
    assert_eq!(tile_columns(200.0, 220.0, 0.0, 4), 1);
    // 上限是原生列数，再宽也不加。
    assert_eq!(tile_columns(4000.0, 260.0, 8.0, 3), 3);
}

/// 小于阈值的抖动仍是单击，超过阈值才发起拖放。
#[test]
fn drag_threshold_ignores_click_jitter() {
    assert!(!exceeds_drag_threshold(0.0, 0.0));
    assert!(!exceeds_drag_threshold(2.0, 2.0));
    assert!(exceeds_drag_threshold(4.0, 0.0));
    assert!(exceeds_drag_threshold(0.0, -6.0));
}

/// 框选的几何换算：详细信息是单列、行距含间隙；列表是多列、行距等于行高。
#[test]
fn marquee_geometry_maps_visual_rows_to_rects() {
    let details = MarqueeGeometry {
        layout: RowLayout::Details,
        rows: 100,
        per_column: 1,
        row_width: Some(400.0),
        column_width: 0.0,
        pitch: 37.0,
        band: 31.0,
        band_offset: 3.0,
        inset: 8.0,
    };
    // 行顶端要让开半个行间隙，行内容高度不含间隙。
    assert_eq!(details.row_top(0), 3.0);
    assert_eq!(details.row_top(2), 77.0);
    assert_eq!(details.row_bounds(1), (0.0, 40.0, 400.0, 71.0));
    // 列铺满列表时（`row_width` 为 `None`）行铺满内容区。
    let full = MarqueeGeometry {
        row_width: None,
        ..details
    };
    assert_eq!(full.row_bounds(0).2, f64::INFINITY);

    let list = MarqueeGeometry {
        layout: RowLayout::List,
        rows: 100,
        per_column: 10,
        row_width: Some(200.0),
        column_width: 200.0,
        pitch: 40.0,
        band: 40.0,
        band_offset: 0.0,
        inset: 8.0,
    };
    // 第 13 个视觉行是第 2 列的偏移 3：y 只按列内偏移算，x 按列号算。
    assert_eq!(list.row_top(13), 120.0);
    assert_eq!(list.row_bounds(13), (200.0, 120.0, 400.0, 160.0));
}

#[test]
fn marquee_uses_sampled_horizontal_shift_for_win10_flow_columns() {
    let list = MarqueeGeometry {
        layout: RowLayout::List,
        rows: 100,
        per_column: 10,
        row_width: Some(200.0),
        column_width: 200.0,
        pitch: 40.0,
        band: 40.0,
        band_offset: 0.0,
        inset: 8.0,
    };
    let origin = (12.0, 6.0);
    let second_column = (13, 32.0, 126.0);
    assert_eq!(list.sampled_shift(second_column, origin, ThemeFamily::Win10), (-188.0, 0.0));
    // 分组列表和内容视图现在也能横向滚动，原先不扣横向偏移会命中前一列。
    let content = MarqueeGeometry { layout: RowLayout::Content, ..list };
    assert_eq!(content.sampled_shift(second_column, origin, ThemeFamily::Win10), (-188.0, 0.0));
    let details = MarqueeGeometry { layout: RowLayout::Details, ..list };
    assert_eq!(details.sampled_shift((1, 32.0, 46.0), origin, ThemeFamily::Win10), (0.0, 0.0));
}

#[test]
fn marquee_candidates_match_full_hit_test_with_gaps_and_partial_last_column() {
    let list = MarqueeGeometry {
        layout: RowLayout::Content,
        rows: 10_007,
        per_column: 10,
        row_width: Some(200.0),
        column_width: 200.0,
        pitch: 40.0,
        band: 40.0,
        band_offset: 0.0,
        inset: 8.0,
    };
    let details = MarqueeGeometry {
        layout: RowLayout::Details,
        band: 32.0,
        band_offset: 4.0,
        ..list
    };
    for (geometry, left, top, right, bottom) in [
        (list, 199_999.0, 160.0, 200_500.0, 280.0),
        (list, -240.0, -40.0, -20.0, 60.0),
        (details, 10.0, 399_956.0, 100.0, 400_020.0),
        (details, 10.0, 37.0, 100.0, 43.0),
    ] {
        let expected: Vec<_> = (0..geometry.rows).filter(|&index| {
            let (x0, y0, x1, y1) = geometry.row_bounds(index);
            left <= x1 && right >= x0 && top <= y1 && bottom >= y0
        }).collect();
        assert_eq!(geometry.candidates(left, top, right, bottom).collect::<Vec<_>>(), expected);
    }
}

#[test]
fn grouped_projection_paints_entry_state_in_visual_order() {
    let mut selection = SelectionModel::new();
    selection.set_single(2);
    let data: Vec<_> = ["折叠项", "后一组", "前一组"].into_iter().map(|name| Row {
        name: Arc::from(name),
        id: Some(EntryId::from_path(Arc::from(Path::new(name)))),
        ..Row::empty()
    }).collect();
    let groups = Arc::new(vec![
        GroupSlot::Header { label: "A".into(), count: 1, collapsed: false },
        GroupSlot::Entry(2),
        GroupSlot::Header { label: "B".into(), count: 1, collapsed: true },
        GroupSlot::Header { label: "C".into(), count: 1, collapsed: false },
        GroupSlot::Entry(1),
    ]);
    let visible = GroupVisible::from_slots(&groups, data.len());
    let projection = RowProjection {
        data: Arc::new(data),
        groups,
        visuals: RowVisualState::new(selection, Some(1), None, None, None),
        group_by: Some(SortKey::Name),
    };
    assert_eq!(visible.order, vec![2, 1]);
    assert_eq!(visible.visual_at(0), None);
    assert_eq!(visible.visual_at(2), Some(1));
    assert_eq!(visible.rank_of(1), Some(1));
    assert_eq!(projection.len(), 5);
    let first = projection.paint(1).expect("组内文件");
    assert_eq!(&*first.name, "前一组");
    assert!(first.selected && first.focused && !first.hovered);
    assert!(projection.paint(2).expect("折叠组标题").collapsed);
    assert!(projection.paint(4).expect("后一组文件").hovered);
    assert!(projection.paint(5).is_none());
}

/// 同一个文件在图标网格与详情 / 列表里必须念出相同的 N / M：组标题不占号。
#[test]
fn both_views_report_the_same_entry_position() {
    let groups = vec![
        GroupSlot::Header { label: "A".into(), count: 2, collapsed: false },
        GroupSlot::Entry(0),
        GroupSlot::Entry(1),
        GroupSlot::Header { label: "B".into(), count: 1, collapsed: false },
        GroupSlot::Entry(2),
    ];
    let listed = GroupVisible::from_slots(&groups, 3);

    for entry in 0..3 {
        // 图标网格直接拿条目下标；详情 / 列表拿到的是视觉行号，要先换算回条目。
        let icon = entry_position(&listed, 3, entry);
        let visual = listed.visual_at(entry).expect("条目在可见布局里");
        let row = entry_index_at(&groups, 3, visual).expect("这一视觉行是条目");
        assert_eq!(entry_position(&listed, 3, row), icon, "第 {entry} 条的播报必须一致");
    }

    // 组标题不占号：视觉行 0 / 3 都是标题，没有位置文本。
    assert_eq!(entry_index_at(&groups, 3, 0), None);
    assert_eq!(entry_index_at(&groups, 3, 3), None);
    // 序号只数条目，总数是条目数（5 个视觉行里只有 3 个是条目）。
    assert_eq!(entry_position(&listed, 3, 2), (2, 3));
    assert_eq!(row_help_text(entry_position(&listed, 3, 2)), "列表项，第 3 项，共 3 项");

    // 未分组：视觉行号就是条目下标，总数就是条目数。
    let flat = GroupVisible::default();
    assert_eq!(entry_index_at(&[], 4, 2), Some(2));
    assert_eq!(entry_index_at(&[], 4, 4), None);
    assert_eq!(entry_position(&flat, 4, 2), (2, 4));
}

/// 拖动只在越过阈值的那一刻触发一次，之后同一手势的移动不再重复发起。
#[test]
fn drag_tracker_fires_once_per_gesture() {
    let drag = DragTracker::default();
    assert!(!drag.moved(3, true, 10.0, 10.0), "没按下的移动不能拖");

    drag.press(3, 10.0, 10.0);
    assert!(!drag.moved(3, true, 11.0, 11.0), "阈值内的抖动仍是单击");
    assert!(drag.moved(3, true, 20.0, 10.0), "越过阈值才发起拖放");
    assert!(!drag.moved(3, true, 60.0, 60.0), "已经发起过，不能再发一条");
}

/// 换行或松手都让起点作废：否则下一次移动会从旧起点算出超大位移，凭空拖起来。
#[test]
fn drag_tracker_forgets_origin_on_row_change_or_release() {
    let drag = DragTracker::default();
    drag.press(3, 10.0, 10.0);
    assert!(!drag.moved(4, true, 80.0, 80.0), "移动到了别的行");
    assert!(!drag.moved(4, true, 90.0, 90.0), "起点已经作废");

    drag.press(3, 10.0, 10.0);
    assert!(!drag.moved(3, false, 80.0, 80.0), "按键已经松开");
    assert!(!drag.moved(3, true, 90.0, 90.0), "起点已经作废");

    // 右键 / 空白处按下会把起点清掉，之后左键移动不该接上旧起点。
    drag.press(3, 10.0, 10.0);
    drag.clear();
    assert!(!drag.moved(3, true, 90.0, 90.0));
}

/// 原地剪切粘贴不该被当成冲突；冲突名单按文件名忽略大小写匹配。
#[test]
fn conflicts_skip_items_already_in_destination() {
    let item = EntryId::from_path(Arc::from(Path::new("C:/a/Report.TXT")));
    let same_dir = EntryId::from_path(Arc::from(Path::new("C:/a")));
    let other_dir = EntryId::from_path(Arc::from(Path::new("C:/b")));

    assert!(is_inside(&item, &same_dir), "源就在目标目录里");
    assert!(!is_inside(&item, &other_dir));
    assert!(item_conflicts(&item, &["report.txt".to_string()]));
    assert!(!item_conflicts(&item, &["report.pdf".to_string()]));
}

/// 行内改名只用于自绘名称列的视图，图标视图仍走对话框。
#[test]
fn inline_rename_is_available_in_every_view() {
    // 图标视图改成自绘格子后，名称区也能放编辑框，四种视图统一走行内改名。
    for mode in [
        ViewMode::Details,
        ViewMode::List,
        ViewMode::Content,
        ViewMode::SmallIcons,
        ViewMode::MediumIcons,
        ViewMode::LargeIcons,
        ViewMode::ExtraLargeIcons,
        ViewMode::Tiles,
    ] {
        assert!(inline_rename_supported(mode), "{mode:?} 应该支持行内改名");
    }
}

/// 改名框宽度：贴着文字走，短名字用最小宽度兜住，长名字封顶在名称列。
#[test]
fn rename_box_width_hugs_the_name_and_stays_in_the_column() {
    let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win11);
    let column = tokens.col_name_width;

    // 单字：吃最小宽度，但不会超过列宽。
    let short = rename_box_width("a", column, &tokens);
    assert_eq!(short, tokens.rename_box_min_width.min(column));

    // 宽度跟着名字走：长名字比短名字宽，同字数的中文比英文宽（全角）。
    let latin = rename_box_width("screenshots", column, &tokens);
    let longer = rename_box_width("screenshots-and-more", column, &tokens);
    let cjk = rename_box_width("截图目录截图目录", column, &tokens);
    let same_count_latin = rename_box_width("abcdefgh", column, &tokens);
    let long = rename_box_width("a-very-long-file-name-with-many-chars.txt", column, &tokens);
    assert!(latin > short);
    assert!(longer > latin);
    assert!(cjk > same_count_latin);
    assert!(long <= column, "改名框不能超过名称列");

    // 列比最小宽度还窄时不能算出比列还宽的框，也不能因为 clamp 的上下界反过来而 panic。
    let narrow = tokens.rename_box_min_width / 4.0;
    assert!(rename_box_width("名字", narrow, &tokens) <= narrow);
}

/// 窗口级快捷键要在焦点离开列表后仍然生效，但 Enter 必须留给焦点元素。
#[test]
fn window_shortcuts_cover_global_keys_but_not_enter() {
    let none = InputModifiers::NONE;
    let ctrl = InputModifiers::CONTROL;
    let alt = InputModifiers::ALT;
    assert!(window_shortcut(VK_F5, none));
    assert!(window_shortcut(VK_F2, none));
    // F11 全屏是窗口级命令：焦点不在文件区时也要能按。
    assert!(window_shortcut(VK_F11, none));
    assert!(window_shortcut(VirtualKey::DELETE, none));
    assert!(window_shortcut(VirtualKey::L, ctrl));
    // Ctrl+N 开新窗口，且不能和 Ctrl+Shift+N（新建文件夹）混为一谈。
    assert!(window_shortcut(VirtualKey::N, ctrl));
    let mut ctrl_shift = ctrl;
    ctrl_shift |= InputModifiers::SHIFT;
    assert!(window_shortcut(VirtualKey::N, ctrl_shift));
    // Ctrl+Shift+V 也是窗口级快捷键（粘贴快捷方式），不能和 Ctrl+V 混为一谈。
    assert!(window_shortcut(VirtualKey::V, ctrl_shift));
    assert!(window_shortcut(VirtualKey::UP, alt));
    assert!(!window_shortcut(VirtualKey::ENTER, none));
    // 普通字母不接管，否则按钮与输入框都没法用键盘操作。
    assert!(!window_shortcut(VirtualKey::A, none));
    // Ctrl+A 只在列表焦点内生效：图标视图的选中由 GridView 自己维护。
    assert!(!window_shortcut(VirtualKey::A, ctrl));
}

#[test]
fn window_shortcuts_route_recycle_autofit_and_history_back() {
    let none = InputModifiers::NONE;
    let ctrl = InputModifiers::CONTROL;
    let mut ctrl_shift = ctrl;
    ctrl_shift |= InputModifiers::SHIFT;

    assert!(window_shortcut(VirtualKey::D, ctrl));
    assert!(!window_shortcut(VirtualKey::D, none));
    assert!(!window_shortcut(VirtualKey::D, ctrl_shift));
    assert!(window_shortcut(VK_NUMPAD_ADD, ctrl));
    assert!(!window_shortcut(VK_NUMPAD_ADD, none));
    assert!(!window_shortcut(VirtualKey(0xBB), ctrl)); // VK_OEM_PLUS（主键区）
    assert!(window_shortcut(VirtualKey::BACK, none));
    assert!(!window_shortcut(VirtualKey::BACK, ctrl));
}

/// 原生「查看」快捷键：Ctrl+Shift+1..8 依次对应 8 种视图，映射顺序必须与菜单一致。
#[test]
fn view_shortcuts_follow_native_menu_order() {
    let mut ctrl_shift = InputModifiers::CONTROL;
    ctrl_shift |= InputModifiers::SHIFT;
    for (offset, mode) in ViewMode::ALL.iter().enumerate() {
        #[allow(clippy::cast_possible_truncation)]
        let key = VirtualKey(0x31 + offset as u32);
        assert_eq!(view_mode_for_shortcut(key, ctrl_shift), Some(*mode), "{mode:?}");
    }
    // 0 / 9 与「缺 Shift」都不算视图快捷键，不能把普通数字键吞掉。
    assert_eq!(view_mode_for_shortcut(VirtualKey(0x30), ctrl_shift), None);
    assert_eq!(view_mode_for_shortcut(VirtualKey(0x39), ctrl_shift), None);
    assert_eq!(
        view_mode_for_shortcut(VirtualKey(0x31), InputModifiers::CONTROL),
        None
    );
}

/// Ctrl+9 选择第九个标签；有十个以上时也不跳到末尾。
#[test]
fn tab_switch_shortcuts_use_visual_order_and_wrap() {
    let ctrl = InputModifiers::CONTROL;
    let mut ctrl_shift = ctrl;
    ctrl_shift |= InputModifiers::SHIFT;
    let mut ctrl_alt = ctrl;
    ctrl_alt |= InputModifiers::ALT;
    let tab = VirtualKey::TAB;
    let ninth = VirtualKey(0x39);

    assert_eq!(
        tab_switch_shortcut(tab, ctrl).and_then(|key| key.target(3, 4)),
        Some(0)
    );
    assert_eq!(
        tab_switch_shortcut(tab, ctrl_shift).and_then(|key| key.target(0, 4)),
        Some(3)
    );
    assert_eq!(
        tab_switch_shortcut(ninth, ctrl).and_then(|key| key.target(0, 10)),
        Some(8)
    );
    assert_eq!(
        tab_switch_shortcut(ninth, ctrl).and_then(|key| key.target(0, 8)),
        None
    );
    assert_eq!(tab_switch_shortcut(tab, InputModifiers::NONE), None);
    assert_eq!(tab_switch_shortcut(tab, ctrl_alt), None);
    assert_eq!(tab_switch_shortcut(VirtualKey(0x31), ctrl_shift), None);
}

/// F3 / Ctrl+E / Alt+D 与 Ctrl+L 同效，必须由根节点接管才能在任意焦点下生效。
#[test]
fn window_shortcut_routes_search_address_and_view_keys() {
    let none = InputModifiers::NONE;
    let ctrl = InputModifiers::CONTROL;
    let alt = InputModifiers::ALT;
    let mut ctrl_shift = ctrl;
    ctrl_shift |= InputModifiers::SHIFT;

    assert!(window_shortcut(VK_F3, none));
    assert!(window_shortcut(VirtualKey::E, ctrl));
    assert!(window_shortcut(VirtualKey::D, alt));
    assert!(window_shortcut(VirtualKey(0x36), ctrl_shift));
    // 只按数字（或只按 Ctrl）不劫持：普通输入与列表导航还要用。
    assert!(!window_shortcut(VirtualKey(0x36), ctrl));
    assert!(!window_shortcut(VirtualKey(0x36), none));
}

/// 键盘唤起的上下文菜单与地址栏历史：原生 `Shift+F10` / 菜单键 / `F4` / `Alt+↓`。
#[test]
fn keyboard_menu_and_address_history_shortcuts_are_routed() {
    let none = InputModifiers::NONE;
    let alt = InputModifiers::ALT;
    let mut shift = InputModifiers::NONE;
    shift |= InputModifiers::SHIFT;

    assert!(window_shortcut(VK_F10, shift));
    // 裸 F10 不接管：原生它是把焦点交给功能区 / 菜单栏，这里没有对应物。
    assert!(!window_shortcut(VK_F10, none));
    assert!(window_shortcut(VK_APPS, none));
    assert!(window_shortcut(VK_F4, none));
    assert!(window_shortcut(VirtualKey::DOWN, alt));
    // 裸 ↓ 是列表导航，不能当成地址栏历史。
    assert!(!window_shortcut(VirtualKey::DOWN, none));

    // 菜单落点：有选中项给条目菜单，空选择给文件夹背景菜单。
    assert_eq!(keyboard_menu_target(false), KeyboardMenuTarget::Item);
    assert_eq!(keyboard_menu_target(true), KeyboardMenuTarget::Background);
}

/// 自定义右键菜单不随观感关闭：Win10 / Win11 观感都走自绘弹层，只有样式选 Win10 才回经典菜单。
#[test]
fn custom_overlay_menus_are_available_in_win10_appearance_too() {
    use cabin_core::settings::MenuStyle;
    for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
        assert!(
            super::menu_overlay::overlay_menus_for(family, MenuStyle::Win11),
            "{family:?} 观感下应启用自绘右键菜单"
        );
        assert!(
            !super::menu_overlay::overlay_menus_for(family, MenuStyle::Win10),
            "显式选 Win10 样式时仍走系统经典菜单"
        );
    }
}

#[test]
fn only_the_focused_row_has_a_visible_selection_border() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win10);
    assert_eq!(
        row_selection_border(true, &tokens),
        tokens.palette.row_selected_border
    );
    assert_eq!(
        row_selection_border(false, &tokens),
        cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
    );
}

/// 预览文档的 run 必须与 `RichTextBlock` 的段落一一对应，粗体标记不能丢。
#[test]
fn preview_doc_maps_to_rich_text_runs() {
    let doc = preview::markdown_document("# Title");
    let mapped = rich_text(&doc);
    let expected = RichText::new([RichTextParagraph::new([RichTextInline::Run(
        RichTextRun {
            text: "Title".to_string(),
            is_bold: true,
            is_italic: false,
        },
    )])]);
    assert_eq!(mapped, expected);
}

#[test]
fn a_previous_preview_cannot_update_the_reopened_pane() {
    let mut state = PreviewState { visible: true, ..PreviewState::default() };
    state.invalidate_request();
    let first = state.request_generation;
    assert!(state.accepts(first));

    state.visible = false;
    state.clear();
    state.visible = true;
    state.invalidate_request();
    assert!(!state.accepts(first));
    assert!(state.accepts(state.request_generation));
}

#[test]
fn share_hint_separates_empty_selection_from_unimplemented_ui() {
    assert_eq!(share_hint(0), "先选择要共享的项目");
    assert!(share_hint(1).contains("1 个项目"));
    assert!(share_hint(1).contains("尚未接入"));
    assert!(share_hint(3).contains("3 个项目"));
}

#[test]
fn share_panel_offers_file_copy_only_for_paths() {
    let local = EntryId::from_path(Arc::from(Path::new(r"C:\example.txt")));
    assert!(share_copy_supported(std::slice::from_ref(&local)));
    assert!(!share_copy_supported(&[]));
    assert!(!share_copy_supported(&[local, EntryId::ThisPc]));
}

/// 列表视图的自动列宽：短名夹到下限，超长中文名夹到上限，中间值随长度增长。
#[test]
fn list_column_width_follows_the_longest_name() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win10);
    // 用 `Row::empty` 兜底：新增字段（拖放目标 / 高亮）不该让列宽测试跟着改。
    let row = |name: &str| Row {
        name: name.into(),
        ..Row::empty()
    };

    assert_eq!(
        list_column_width(&[row("a.txt")], &tokens),
        tokens.list_column_min
    );
    let medium =
        list_column_width(&[row("这是一个中等长度的文件名.txt")], &tokens);
    assert!(medium > tokens.list_column_min && medium < tokens.list_column_max);
    let long = list_column_width(
        &[row("这是一个非常非常长的文件名用来测试列宽截断效果再补几个字")],
        &tokens,
    );
    assert_eq!(long, tokens.list_column_max);
    // 非列宽路径（导航 / 地址栏）仍在用的估算函数：ASCII 只有半角宽度
    assert!(estimate_text_width("ab", 12.0) < estimate_text_width("中文", 12.0));
}

/// VIEW-2：追加属性列按列 id 从行快照取已格式化的文本，自适应宽度跟着内容增长。
#[test]
fn appended_property_columns_read_their_formatted_text() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win11);
    let mut row = Row::empty();
    // 内容要宽过表头才会撑开列：空列宽就是表头「相机型号」四个汉字，短值「X-T5」比它窄。
    row.extras = vec![(
        ColumnId::CameraModel,
        cabin_core::columns::ExtraValue::from_value(
            cabin_core::columns::ColumnValueKind::Text,
            cabin_core::columns::ColumnValue::Text("X-T5 中画幅机身".into()),
        ),
    )];
    assert_eq!(row.extra(ColumnId::CameraModel), "X-T5 中画幅机身");
    assert_eq!(row.extra(ColumnId::IsoSpeed), "", "缺项按空串显示");
    assert_eq!(column_label(ColumnId::CameraModel), "相机型号");
    assert!(
        autofit_width(&[row], ColumnId::CameraModel, &tokens)
            > autofit_width(&[], ColumnId::CameraModel, &tokens),
        "有内容的列应比空列宽"
    );
}

/// 中键：文件直接打开；文件夹在 Win11 开新标签，Win10 有路径才开新窗口。
#[test]
fn middle_click_opens_folders_in_new_containers() {
    assert_eq!(middle_action(false, true, true), MiddleAction::OpenFile);
    assert_eq!(middle_action(false, false, false), MiddleAction::OpenFile);
    assert_eq!(middle_action(true, true, false), MiddleAction::NewTab);
    assert_eq!(middle_action(true, false, true), MiddleAction::NewWindow);
    assert_eq!(middle_action(true, false, false), MiddleAction::Ignore);
}

/// 虚拟面包屑沿 Shell 父链向上，最后一段是当前目录，且不会无限展开。
#[test]
fn virtual_crumbs_end_at_the_current_location() {
    let Some(host) = ShellHost::spawn().ok() else {
        return;
    };
    let Ok(id) = host.resolve("C:\\Windows") else {
        return;
    };
    let crumbs = virtual_crumbs(&host, &id, "Windows", &CancelToken::new());
    assert!(!crumbs.is_empty());
    assert_eq!(crumbs.last().map(|(label, _)| label.as_str()), Some("Windows"));
    assert_eq!(crumbs.last().map(|(_, id)| id), Some(&id));
    assert!(crumbs.len() <= 16, "父链要有上限");
}

/// 地址栏编辑态草稿：本地目录用路径，虚拟位置用 Shell 解析路径，拿不到才为空。
#[test]
fn address_edit_text_prefers_path_then_virtual_parsing_name() {
    assert_eq!(
        ExplorerView::address_edit_text(Some(Path::new(r"C:\Users\me")), Some("ignored")),
        r"C:\Users\me"
    );
    assert_eq!(
        ExplorerView::address_edit_text(None, Some(r"C:\a.zip\sub")),
        r"C:\a.zip\sub"
    );
    assert_eq!(ExplorerView::address_edit_text(None, None), "");
}

/// 缩略图目标：本地项带落盘缓存键，虚拟项只问 Shell（没有可当键的路径）。
#[test]
fn thumbnail_targets_keep_virtual_items_without_disk_keys() {
    use cabin_core::entry::{Entry, FileAttrs};
    use cabin_core::id::Pidl;
    use super::listing_thumbnails::thumbnail_key;

    let parent = Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\x"))));
    let local = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\x\a.jpg"))),
        "a.jpg",
        Arc::clone(&parent),
        FileAttrs::default(),
    );
    let virtual_id = EntryId::from_pidl(Pidl::from_bytes(vec![0, 0]));
    let remote = Entry::new(
        virtual_id.clone(),
        "b.jpg",
        parent,
        FileAttrs::default(),
    );
    let targets: Vec<_> = [&local, &remote].into_iter()
        .filter_map(|entry| thumbnail_key(entry, 96))
        .collect();
    assert_eq!(targets.len(), 2);
    assert!(targets[0].stamp.is_some(), "本地项应带落盘键");
    assert!(targets[1].stamp.is_none(), "虚拟项没有落盘键");
    assert_eq!(targets[1].id, virtual_id);
}

/// 导航树自动展开的祖先链：从盘根到直接父目录，不含当前目录；相对路径不参与。
#[test]
fn nav_ancestors_reveal_the_current_folder() {
    assert_eq!(
        nav_ancestors(Path::new(r"C:\Users\me\Documents")),
        vec![
            PathBuf::from(r"C:\"),
            PathBuf::from(r"C:\Users"),
            PathBuf::from(r"C:\Users\me"),
        ]
    );
    assert_eq!(
        nav_ancestors(Path::new(r"C:\Users")),
        vec![PathBuf::from(r"C:\")]
    );
    // 盘根没有祖先；相对路径在树里没有对应节点。
    assert!(nav_ancestors(Path::new(r"C:\")).is_empty());
    assert!(nav_ancestors(Path::new(r"relative\dir")).is_empty());
}

/// 导航惰性子树：只收普通目录，隐藏 / 系统 / 文件都被过滤，名称按不区分大小写排序。
#[test]
fn nav_children_keep_plain_directories_only() {
    use cabin_core::entry::{Entry, FileAttrs};
    use std::sync::Arc;

    let parent = Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\x"))));
    let entry = |name: &str, attrs: FileAttrs| {
        let path = PathBuf::from(format!(r"C:\x\{name}"));
        Entry::new(
            EntryId::from_path(Arc::from(path.as_path())),
            name,
            Arc::clone(&parent),
            attrs,
        )
    };
    let hidden = FileAttrs(FileAttrs::DIRECTORY.0 | FileAttrs::HIDDEN.0);

    let children = nav_children(vec![
        entry("beta", FileAttrs::DIRECTORY),
        entry("Alpha", FileAttrs::DIRECTORY),
        entry("hidden", hidden),
        entry("file.txt", FileAttrs::default()),
    ]);
    let names: Vec<&str> = children.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(names, vec!["Alpha", "beta"]);
}

/// 此电脑页背景右键的去重：同一次按下会在格子与背景各到一次，坐标相同只算格子那次。
#[test]
fn duplicate_background_press_is_recognised_by_coordinates() {
    assert!(same_press(Some((100.0, 50.0)), (100.0, 50.0)));
    // 事件坐标经过 DIP 换算，允许半像素误差。
    assert!(same_press(Some((100.0, 50.0)), (100.4, 49.6)));
    assert!(!same_press(Some((100.0, 50.0)), (101.0, 50.0)));
    // 没有更内层的处理记录：背景照常弹菜单。
    assert!(!same_press(None, (100.0, 50.0)));
}

/// 列头筛选的名称桶与原生一致：数字 / 三段字母 / 其他。
#[test]
fn name_filter_buckets_follow_native_segments() {
    assert_eq!(name_filter_bucket("7zip.exe"), "0 - 9");
    assert_eq!(name_filter_bucket("alpha"), "A - H");
    assert_eq!(name_filter_bucket("photo.jpg"), "I - P");
    assert_eq!(name_filter_bucket("zebra"), "Q - Z");
    assert_eq!(name_filter_bucket("文档"), "其他");
    // 大小写不影响分桶。
    assert_eq!(name_filter_bucket("Zebra"), "Q - Z");
}

/// 创建日期列：排序键、表头文案、筛选桶与分组都取 ctime，不是 mtime。
///
/// 这是「复制过的老文件」与原生对齐的关键：复制把修改时间改成"刚刚"，
/// 创建时间才是原文件被创建的那天。
#[test]
fn created_column_uses_ctime_everywhere() {
    use cabin_core::entry::{Entry, FileAttrs, FileTime};
    use std::sync::Arc;

    let now = today_days();
    let days_ago = |days: i64| {
        FileTime::from_system_time(
            std::time::UNIX_EPOCH
                + std::time::Duration::from_secs(((now - days) * 86_400) as u64),
        )
    };
    let parent = Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\x"))));
    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\x\copied.txt"))),
        "copied.txt",
        parent,
        FileAttrs::default(),
    );
    // 今天复制过来（修改时间=今天），但原文件是一年多以前创建的。
    entry.mtime = days_ago(0);
    entry.ctime = days_ago(400);

    assert_eq!(
        sort_key_for(ColumnId::DateCreated),
        Some(SortKey::DateCreated)
    );
    assert_eq!(column_label(ColumnId::DateCreated), "创建日期");
    assert_eq!(
        filter_bucket(ColumnId::DateModified, &entry, false, now),
        "今天"
    );
    assert_eq!(
        filter_bucket(ColumnId::DateCreated, &entry, false, now),
        "很久以前"
    );
    assert_eq!(
        group_order(SortKey::DateCreated, &entry, false, now).1,
        "很久以前"
    );
    // 没有创建时间的位置（虚拟 / 网络）落到「未知」，不会显示成 1601 年。
    let unknown = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\x\virtual.txt"))),
        "virtual.txt",
        Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\x")))),
        FileAttrs::default(),
    );
    assert_eq!(
        filter_bucket(ColumnId::DateCreated, &unknown, false, now),
        "未知"
    );
}

/// 访问日期列：排序键、表头文案、筛选桶与分组都取 atime；没有该时间的位置落到「未知」。
///
/// 取值来自一次目录枚举（`FindFirstFile` 的 `ftLastAccessTime`），不额外读属性存储，
/// 所以这一列在虚拟位置上是空白。
#[test]
fn accessed_column_uses_atime_everywhere() {
    use cabin_core::entry::{Entry, FileAttrs, FileTime};
    use std::sync::Arc;

    let now = today_days();
    let days_ago = |days: i64| {
        FileTime::from_system_time(
            std::time::UNIX_EPOCH
                + std::time::Duration::from_secs(((now - days) * 86_400) as u64),
        )
    };
    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\x\a.txt"))),
        "a.txt",
        Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\x")))),
        FileAttrs::default(),
    );
    // 修改时间是一年多以前，昨天才打开过：访问日期必须读 atime，不能退回 mtime。
    entry.mtime = days_ago(400);
    entry.atime = days_ago(1);

    assert_eq!(
        sort_key_for(ColumnId::DateAccessed),
        Some(SortKey::DateAccessed)
    );
    assert_eq!(column_label(ColumnId::DateAccessed), "访问日期");
    assert_eq!(
        SortKey::DateAccessed.default_direction(),
        SortDirection::Descending
    );
    assert_eq!(
        filter_bucket(ColumnId::DateAccessed, &entry, false, now),
        "昨天"
    );
    assert_eq!(
        group_order(SortKey::DateAccessed, &entry, false, now).1,
        "昨天"
    );
    assert_eq!(filter_rank(ColumnId::DateAccessed, "未知"), 8);

    // 虚拟位置没有访问时间：分桶落到「未知」，不会显示成 1601 年。
    let virtual_entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\x\virtual.txt"))),
        "virtual.txt",
        Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\x")))),
        FileAttrs::default(),
    );
    assert_eq!(
        filter_bucket(ColumnId::DateAccessed, &virtual_entry, false, now),
        "未知"
    );

    // 排序菜单保持原生八项：新列只从列头进入，也不进「更多…」。
    assert!(!SortKey::menu_keys(FolderKind::Files).contains(&SortKey::DateAccessed));
    assert!(!SortKey::more_keys(FolderKind::Files, false).contains(&SortKey::DateAccessed));
}

/// 属性列：文案与「属性」对话框共用 core 的同一份实现，且不触发 Shell 属性扫描。
#[test]
fn attributes_column_shares_the_properties_dialog_text() {
    use cabin_core::entry::{Entry, FileAttrs};
    use std::sync::Arc;

    let entry = |attrs: FileAttrs, name: &str| {
        Entry::new(
            EntryId::from_path(Arc::from(Path::new(name))),
            name,
            Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\x")))),
            attrs,
        )
    };
    let plain = entry(FileAttrs::default(), "a.txt");
    let marked = entry(FileAttrs::READONLY | FileAttrs::HIDDEN, "b.txt");

    assert_eq!(
        sort_key_for(ColumnId::Attributes),
        Some(SortKey::Attributes)
    );
    assert_eq!(column_label(ColumnId::Attributes), "属性");
    assert_eq!(
        SortKey::Attributes.default_direction(),
        SortDirection::Ascending
    );
    assert_eq!(filter_bucket(ColumnId::Attributes, &plain, false, 0), "普通");
    assert_eq!(
        filter_bucket(ColumnId::Attributes, &marked, false, 0),
        "只读、隐藏"
    );
    assert_eq!(
        group_order(SortKey::Attributes, &marked, false, 0).1,
        "只读、隐藏"
    );
    assert_eq!(filter_rank(ColumnId::Attributes, "普通"), 0);

    // 这一列的取值来自内存里的 FileAttrs，排序 / 分组都不该去读属性存储。
    let columns = ColumnSet::from_order([ColumnId::Attributes]);
    assert!(!super::properties::scan_needed(
        ViewMode::Details,
        &columns,
        SortKey::Attributes,
        Some(SortKey::Attributes)
    ));
    // 排序菜单保持原生八项，新列只从列头进入。
    assert!(!SortKey::more_keys(FolderKind::Files, false).contains(&SortKey::Attributes));
}

/// 新增的属性列：标题文案、自动列宽、分组 / 筛选兜底与排序键。
#[test]
fn new_property_columns_have_labels_and_blank_fallbacks() {
    use cabin_core::entry::{Entry, FileAttrs, FileTime};
    use std::sync::Arc;

    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\media\a.mp3"))),
        "a.mp3",
        Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\media")))),
        FileAttrs::default(),
    );
    entry.copyright = Some(Arc::from("(C) Cabin"));
    entry.artist = Some(Arc::from("演示歌手"));
    entry.album = Some(Arc::from("演示专辑"));
    entry.duration = 205 * 10_000_000;

    assert_eq!(column_label(ColumnId::Copyright), "版权");
    assert_eq!(column_label(ColumnId::Artist), "艺术家");
    assert_eq!(column_label(ColumnId::Album), "专辑");
    assert_eq!(column_label(ColumnId::Duration), "时长");
    assert_eq!(column_label(ColumnId::OriginalLocation), "原位置");
    assert_eq!(column_label(ColumnId::DateDeleted), "删除日期");
    assert_eq!(sort_key_for(ColumnId::Artist), Some(SortKey::Artist));
    assert_eq!(sort_key_for(ColumnId::Duration), Some(SortKey::Duration));
    assert_eq!(
        sort_key_for(ColumnId::OriginalLocation),
        Some(SortKey::OriginalLocation)
    );
    assert_eq!(
        sort_key_for(ColumnId::DateDeleted),
        Some(SortKey::DateDeleted)
    );

    assert_eq!(filter_bucket(ColumnId::Artist, &entry, false, 0), "演示歌手");
    assert_eq!(filter_bucket(ColumnId::Duration, &entry, false, 0), "00:03:25");
    let blank = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\media\b.txt"))),
        "b.txt",
        Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\media")))),
        FileAttrs::default(),
    );
    assert_eq!(filter_bucket(ColumnId::Copyright, &blank, false, 0), "无版权");
    assert_eq!(filter_bucket(ColumnId::Album, &blank, false, 0), "无专辑");
    assert_eq!(filter_bucket(ColumnId::Duration, &blank, false, 0), "无时长");
    entry.original_location = Some(Arc::from(r"D:\回收\a.mp3"));
    assert_eq!(
        filter_bucket(ColumnId::OriginalLocation, &entry, false, 0),
        r"D:\回收\a.mp3"
    );
    assert_eq!(
        filter_bucket(ColumnId::OriginalLocation, &blank, false, 0),
        "无原位置"
    );
    // 没有删除日期的项单独归「未知」，不会混进「很久以前」。
    assert_eq!(filter_bucket(ColumnId::DateDeleted, &blank, false, 0), "未知");
    assert_eq!(group_order(SortKey::Artist, &blank, false, 0).1, "无艺术家");
    assert_eq!(group_order(SortKey::Duration, &blank, false, 0).1, "无时长");
    assert_eq!(blank.duration, 0, "默认没有时长");
    assert_eq!(blank.mtime, FileTime::ZERO);
}

/// 备注 / 主题列：取值只能从 Shell 属性存储读到，四处登记与原生菜单边界一起守住。
#[test]
fn comment_and_subject_columns_read_shell_properties() {
    use cabin_core::entry::{Entry, FileAttrs};
    use std::sync::Arc;

    let make = |name: &str| {
        let path = format!(r"C:\doc\{name}");
        Entry::new(
            EntryId::from_path(Path::new(&path)),
            name,
            Arc::new(EntryId::from_path(Path::new(r"C:\doc"))),
            FileAttrs::default(),
        )
    };
    let mut entry = make("a.docx");
    entry.comments = Some(Arc::from("首轮评审"));
    entry.subject = Some(Arc::from("季度汇报"));
    let blank = make("b.txt");

    assert_eq!(column_label(ColumnId::Comments), "备注");
    assert_eq!(column_label(ColumnId::Subject), "主题");
    assert_eq!(sort_key_for(ColumnId::Comments), Some(SortKey::Comments));
    assert_eq!(sort_key_for(ColumnId::Subject), Some(SortKey::Subject));
    assert_eq!(
        SortKey::Comments.default_direction(),
        SortDirection::Ascending
    );
    assert_eq!(SortKey::Subject.default_direction(), SortDirection::Ascending);

    assert_eq!(
        filter_bucket(ColumnId::Comments, &entry, false, 0),
        "首轮评审"
    );
    assert_eq!(
        filter_bucket(ColumnId::Subject, &entry, false, 0),
        "季度汇报"
    );
    // 没写过的文件各自归入「无备注 / 无主题」，不会并进空桶。
    assert_eq!(filter_bucket(ColumnId::Comments, &blank, false, 0), "无备注");
    assert_eq!(filter_bucket(ColumnId::Subject, &blank, false, 0), "无主题");
    assert_eq!(group_order(SortKey::Comments, &blank, false, 0).1, "无备注");
    assert_eq!(group_order(SortKey::Subject, &blank, false, 0).1, "无主题");
    assert_eq!(filter_rank(ColumnId::Comments, "首轮评审"), 0);
    assert_eq!(filter_rank(ColumnId::Subject, "季度汇报"), 0);

    // 列可见或按它排序时才读属性存储：这两列没有本机快路径可取。
    assert!(super::properties::scan_needed(
        ViewMode::Details,
        &ColumnSet::from_order([ColumnId::Comments]),
        SortKey::Name,
        None
    ));
    assert!(super::properties::scan_needed(
        ViewMode::Details,
        &ColumnSet::default(),
        SortKey::Subject,
        None
    ));
    // 排序菜单仍是原生八项，也不进「更多…」。
    assert!(!SortKey::more_keys(FolderKind::Files, false).contains(&SortKey::Comments));
    assert!(!SortKey::more_keys(FolderKind::Files, false).contains(&SortKey::Subject));
}

/// 图库月份：拍摄日期优先，没有就退回修改时间，都读不到归「未知」。
#[test]
fn gallery_month_prefers_date_taken_and_falls_back_to_mtime() {
    use cabin_core::entry::{Entry, FileAttrs, FileTime};
    use std::sync::Arc;

    let time = |seconds: u64| {
        FileTime::from_system_time(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds),
        )
    };
    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\Pictures\a.jpg"))),
        "a.jpg",
        Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\Pictures")))),
        FileAttrs::default(),
    );
    entry.mtime = time(1_710_493_200); // 2024-03-15
    entry.date_taken = time(1_705_276_800); // 2024-01-15
    assert_eq!(gallery_month_order(&entry).1, "2024年1月");
    entry.date_taken = FileTime::ZERO;
    assert_eq!(gallery_month_order(&entry).1, "2024年3月");
    entry.mtime = FileTime::ZERO;
    assert_eq!(gallery_month_order(&entry).1, "未知");
}

/// 列头自动列宽：空列表至少覆盖表头文字，内容更长时按内容撑开。
#[test]
fn autofit_width_covers_header_and_content() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win10);
    let row = |kind: &str| Row {
        kind: kind.into(),
        ..Row::empty()
    };

    let empty = autofit_width(&[], ColumnId::Type, &tokens);
    // 表头按实际文本测量（`measure_text_width`），不再是字符数估算。
    let header = cabin_ui_kit::measure_text_width(
        tr(column_label(ColumnId::Type)),
        tokens.details_header_font_size,
        &tokens,
    ) + (tokens.icon_gap + tokens.icon_gap / 1.5) * 2.0;
    assert!((empty - header).abs() < 0.001);

    let long = autofit_width(&[row("文本文本文本文本文本")], ColumnId::Type, &tokens);
    assert!(long > empty);
    assert!(long <= ColumnWidths::MAX);
    assert!(autofit_width(&[row("a")], ColumnId::Size, &tokens) >= ColumnWidths::MIN);
}

/// Win11 观感下：列头留着常驻筛选箭头与拖动手柄，沿用自 Win10 的窄列宽不能把标题截掉。
#[test]
fn win11_column_widths_keep_header_and_size_values_visible() {
    let win11 = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win11);
    let win10 = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win10);
    for column in [ColumnId::Name, ColumnId::DateModified, ColumnId::Type, ColumnId::Size] {
        let header = tr(column_label(column));
        let label = measure_text_width(header, win11.details_header_font_size, &win11);
        let room = column_min_width(column, &win11) - column_header_padding(&win11);
        assert!(room >= label - 1e-9, "{column:?} 列标题仍会被截断");
    }
    // 19045 上从 Win10 观感沿用下来的 71.2 DIP「大小」列：标题与 130 KB 都要完整显示。
    let size_min = column_min_width(ColumnId::Size, &win11);
    assert!(size_min > 71.2);
    let cell_room = size_min - win11.details_column_padding * 2.0;
    assert!(cell_room >= measure_text_width("130 KB", win11.file_font_size, &win11));
    // Win10 仍保持原生那种可以拖得比标题更窄的窄列行为。
    assert_eq!(column_min_width(ColumnId::Size, &win10), ColumnWidths::MIN);
    // 双击自适应要按表头 / 单元格各自的内边距算，不能再把 Win11 列头截掉。
    let rows = [Row { size: "130 KB".into(), ..Row::empty() }];
    let fitted = autofit_width(&rows, ColumnId::Size, &win11);
    let header_room = fitted - column_header_padding(&win11);
    assert!(header_room >= measure_text_width(tr("大小"), win11.details_header_font_size, &win11) - 1e-9);
    let content_room = fitted - win11.details_column_padding * 2.0;
    assert!(content_room >= measure_text_width("130 KB", win11.file_font_size, &win11));
}

/// 标记 / 作者 / 标题列：单元格取各自的文本，筛选与分组在空值时给出中文兜底。
#[test]
fn property_columns_render_their_text_and_bucket_empty_values() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win11);
    let row = |tags: &str, authors: &str, title: &str| Row {
        tags: tags.into(),
        authors: authors.into(),
        title: title.into(),
        ..Row::empty()
    };
    let empty = autofit_width(&[row("", "", "")], ColumnId::Tags, &tokens);
    let long = autofit_width(&[row("非常重要的报告标记", "", "")], ColumnId::Tags, &tokens);
    assert!(long > empty, "标记列宽度应随文本增长");
    assert!(autofit_width(&[row("", "", "一个比较长的文档标题")], ColumnId::Title, &tokens) > empty);
    assert_eq!(column_label(ColumnId::Tags), "标记");
    assert_eq!(column_label(ColumnId::Authors), "作者");
    assert_eq!(column_label(ColumnId::Title), "标题");

    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\work\a.txt"))),
        "a.txt",
        Arc::new(EntryId::from_path(Path::new(r"C:\work"))),
        cabin_core::FileAttrs::default(),
    );
    entry.tags = Some(Arc::from("报告"));
    assert_eq!(filter_bucket(ColumnId::Tags, &entry, false, 0), "报告");
    entry.tags = None;
    assert_eq!(filter_bucket(ColumnId::Tags, &entry, false, 0), "无标记");
    assert_eq!(group_order(SortKey::Authors, &entry, false, 0).1, "无作者");
    entry.title = Some(Arc::from("季度总结"));
    assert_eq!(filter_bucket(ColumnId::Title, &entry, false, 0), "季度总结");
    entry.title = None;
    assert_eq!(group_order(SortKey::Title, &entry, false, 0).1, "无标题");
}

/// 拍摄日期列：列头文案、宽度随文本增长，筛选 / 分组走日期桶，没有属性时落到「未知」。
#[test]
fn date_taken_column_uses_date_buckets() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win11);
    let row = |taken: &str| Row {
        taken: taken.into(),
        ..Row::empty()
    };
    let empty = autofit_width(&[row("")], ColumnId::DateTaken, &tokens);
    let long = autofit_width(&[row("2026/12/12 15:04")], ColumnId::DateTaken, &tokens);
    assert!(long > empty, "拍摄日期列宽度应随文本增长");
    assert_eq!(column_label(ColumnId::DateTaken), "拍摄日期");

    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\pics\a.jpg"))),
        "a.jpg",
        Arc::new(EntryId::from_path(Path::new(r"C:\pics"))),
        cabin_core::FileAttrs::default(),
    );
    assert_eq!(
        filter_bucket(ColumnId::DateTaken, &entry, false, 0),
        "未知",
        "没有拍摄日期不能显示成 1601 年"
    );
    assert_eq!(group_order(SortKey::DateTaken, &entry, false, 0).1, "未知");
    entry.date_taken = cabin_core::FileTime::ZERO;
    assert_eq!(filter_rank(ColumnId::DateTaken, "未知"), 8);
}

/// 评级列：星形文本、列头文案与筛选桶；未评级留空并单独成组。
#[test]
fn rating_column_shows_stars_and_keeps_unrated_separate() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win11);
    let row = |rating: &str| Row {
        rating: rating.into(),
        ..Row::empty()
    };
    let empty = autofit_width(&[row("")], ColumnId::Rating, &tokens);
    let long = autofit_width(&[row("★★★★★")], ColumnId::Rating, &tokens);
    assert!(long > empty, "评级列宽度应容纳五颗星");
    assert_eq!(column_label(ColumnId::Rating), "评级");
    assert_eq!(crate::format::rating(0), "");
    assert_eq!(crate::format::rating(3), "★★★☆☆");

    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\pics\a.jpg"))),
        "a.jpg",
        Arc::new(EntryId::from_path(Path::new(r"C:\pics"))),
        cabin_core::FileAttrs::default(),
    );
    entry.rating = 4;
    assert_eq!(filter_bucket(ColumnId::Rating, &entry, false, 0), "4 星");
    assert_eq!(group_order(SortKey::Rating, &entry, false, 0).0, 1, "5 星在前");
    entry.rating = 0;
    assert_eq!(filter_bucket(ColumnId::Rating, &entry, false, 0), "无评级");
    assert_eq!(group_order(SortKey::Rating, &entry, false, 0).0, 6, "未评级最后");
    assert_eq!(filter_rank(ColumnId::Rating, "无评级"), 5);
}

/// 列筛选的显示文本与条件键是两条通道：桶标签可以翻译，条件键必须保持中文规范值。
///
/// 翻译只发生在
/// `show_column_filter` 生成菜单项的那一刻，菜单回读时按下标取回原始键。
#[test]
fn filter_display_labels_translate_but_condition_keys_stay_canonical() {
    use cabin_core::i18n::{Lang, has_english, tr_in};

    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\pics\a.jpg"))),
        "a.jpg",
        Arc::new(EntryId::from_path(Path::new(r"C:\pics"))),
        cabin_core::FileAttrs::READONLY | cabin_core::FileAttrs::HIDDEN,
    );
    entry.rating = 4;

    // 条件键仍是中文规范值；中文界面下显示文本与键相同。
    assert_eq!(filter_bucket(ColumnId::Rating, &entry, false, 0), "4 星");
    assert_eq!(display_filter_label(ColumnId::Rating, "4 星"), "4 星");
    assert_eq!(
        display_filter_label(ColumnId::Attributes, "只读、隐藏"),
        "只读、隐藏"
    );

    // 固定标签都有英文；属性组合串按词元翻译，分隔符也随语言。
    for label in [
        "5 星",
        "4 星",
        "3 星",
        "2 星",
        "1 星",
        "普通",
        "只读",
        "隐藏",
        "存档",
        "链接",
        "仅联机可用",
        "内容尚未就绪",
        "部分内容在此设备上可用",
        "在此设备上可用",
        "已请求始终保留，等待就绪",
        "始终在此设备上可用",
    ] {
        assert!(has_english(label), "{label} 缺英文译文");
    }
    assert_eq!(tr_in(Lang::English, "只读"), "Read-only");
    assert_eq!(tr_in(Lang::English, "、"), ", ");
    assert_eq!(
        tr_in(Lang::English, "在此设备上可用"),
        "Available on this device"
    );

    // 用户数据与 Shell 文本原样显示，不进词典。
    assert_eq!(display_filter_label(ColumnId::Tags, "工作"), "工作");
    assert_eq!(
        display_filter_label(ColumnId::Path, r"C:\pics"),
        r"C:\pics"
    );

    // 英文界面：兜底桶（无标记 / 无作者 / 无备注 …）必须跟着翻译，
    // 否则整块筛选菜单在英文下露中文；用户数据仍然原样保留。
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Tags, "无标记"),
        "No tags"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Comments, "无备注"),
        "No comments"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Authors, "无作者"),
        "No authors"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Tags, "工作"),
        "工作",
        "标记文本本身是用户数据，不能被翻译"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Attributes, "只读、隐藏"),
        "Read-only, Hidden"
    );

    // 英文的整句拼装：组合串走同一份实现，不能只翻词元、留下中文分隔符或词序。
    assert_eq!(
        cabin_core::entry::attributes_display_text_in(Lang::English, "只读、隐藏"),
        "Read-only, Hidden"
    );
    assert_eq!(
        cabin_core::entry::attributes_display_text_in(Lang::Chinese, "只读、隐藏"),
        "只读、隐藏"
    );
}

/// 类型列的条件键用中文规范值：显示语言变化只改显示，不改键。
#[test]
fn type_filter_keys_stay_canonical_when_display_language_changes() {
    use cabin_core::i18n::Lang;

    let mut folder = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\pics"))),
        "pics",
        Arc::new(EntryId::from_path(Path::new(r"C:\"))),
        cabin_core::FileAttrs::default(),
    );
    folder.is_dir = true;
    let file = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\pics\a.JPG"))),
        "a.JPG",
        Arc::new(EntryId::from_path(Path::new(r"C:\pics"))),
        cabin_core::FileAttrs::default(),
    );

    // 条件键：中文规范值，`filter_bucket` 不读全局语言。
    assert_eq!(filter_bucket(ColumnId::Type, &folder, false, 0), "文件夹");
    assert_eq!(filter_bucket(ColumnId::Type, &file, false, 0), "JPG 文件");

    // 显示才翻译：扩展名走 `{} 文件` 模板，目录走整串。
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Type, "JPG 文件"),
        "JPG file"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Type, "文件夹"),
        "Folder"
    );
    assert_eq!(
        display_filter_label_in(Lang::Chinese, ColumnId::Type, "JPG 文件"),
        "JPG 文件"
    );

    // 用户数据即便与属性词同形也不能被翻译。
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Tags, "只读"),
        "只读"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Authors, "隐藏"),
        "隐藏"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Title, "普通"),
        "普通"
    );
    assert_eq!(
        display_filter_label_in(Lang::English, ColumnId::Path, "只读"),
        "只读"
    );
}

/// 属性读取的触发条件：详细信息里可见属性列，或按属性键排序 / 分组。
#[test]
fn property_scan_follows_property_columns_and_sort_keys() {
    let standard = cabin_core::ColumnSet::standard();
    assert!(!super::properties::scan_needed(
        ViewMode::Details,
        &standard,
        SortKey::Name,
        None
    ));
    let with_rating = cabin_core::ColumnSet::from_order([ColumnId::Name, ColumnId::Rating]);
    assert!(super::properties::scan_needed(
        ViewMode::Details,
        &with_rating,
        SortKey::Name,
        None
    ));
    // 图标视图不画属性列，但按拍摄日期排序时顺序仍依赖属性值。
    assert!(super::properties::scan_needed(
        ViewMode::LargeIcons,
        &standard,
        SortKey::DateTaken,
        None
    ));
    // 分组键是属性时同理。
    assert!(super::properties::scan_needed(
        ViewMode::List,
        &standard,
        SortKey::Name,
        Some(SortKey::Tags)
    ));
    // 普通列 + 普通排序不读。
    assert!(!super::properties::scan_needed(
        ViewMode::List,
        &standard,
        SortKey::Size,
        Some(SortKey::Type)
    ));
}

/// 分组标签：字母按 8 个一组、数字单独一桶、中文按首字。
#[test]
fn name_group_buckets_match_explorer() {
    assert_eq!(name_group("alpha.txt"), "A - H");
    assert_eq!(name_group("Item.txt"), "I - P");
    assert_eq!(name_group("Zeta.txt"), "Q - Z");
    assert_eq!(name_group("7-zip.7z"), "0 - 9");
    // 中文不能落到"其他"里：原生按首字分桶。
    assert_eq!(name_group("报告.docx"), "报");
    assert_eq!(name_group(""), "其他");
}

#[test]
fn size_and_date_groups_cover_the_ranges() {
    assert_eq!(size_group(0, false), "空");
    assert_eq!(size_group(1, false), "微小 (0 - 16 KB)");
    assert_eq!(size_group(1024 * 1024, false), "中 (1 - 16 MB)");
    assert!(size_group(8 * 1024 * 1024 * 1024, false).starts_with("特大"));
    assert_eq!(size_group(0, true), "文件夹");

    let now = 20_000;
    let label = |days_ago: i64| {
        // 直接构造"距今 N 天"的 FileTime：先取 UNIX 纪元，再加天数。
        let secs = (now - days_ago) * 86_400;
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs as u64);
        date_group(cabin_core::FileTime::from_system_time(time), now)
    };
    assert_eq!(label(0), "今天");
    assert_eq!(label(1), "昨天");
    assert_eq!(label(3), "本周早些时候");
    assert_eq!(label(10), "上周");
    assert_eq!(label(20), "本月早些时候");
    assert_eq!(label(45), "上个月");
    assert_eq!(label(200), "今年早些时候");
    assert_eq!(label(400), "很久以前");
}

/// 分组标题行：带计数、不参与选中。
#[test]
fn group_header_row_is_display_only() {
    let header = Row::group_header("文档", 3, false);
    assert_eq!(header.name.as_ref(), "文档 (3)");
    assert!(header.group.is_some());
    assert!(!header.collapsed);
    assert!(!header.selected && !header.focused && !header.editing);
}

/// 分组布局：同组条目连续、组间按档位排、组内保持进入顺序。
///
/// 关键回归：按名称排 + 按类型分组时，同一个类型不能再被切成多段。
#[test]
fn group_layout_keeps_each_group_in_one_piece() {
    let labels = vec![
        (0, "A - H".to_string()),
        (0, "A - H".to_string()),
        (5, "特大 (> 128 MB)".to_string()),
        (0, "A - H".to_string()),
    ];
    let slots = group_layout(&labels, false, &HashSet::new());
    let headers: Vec<&str> = slots
        .iter()
        .filter_map(|slot| match slot {
            GroupSlot::Header { label, .. } => Some(label.as_str()),
            GroupSlot::Entry(_) => None,
        })
        .collect();
    // 组名升序在前、档位大的在后，且每个标题只出现一次。
    assert_eq!(headers, vec!["A - H", "特大 (> 128 MB)"]);
    // 组内顺序保持进入时的顺序（0,1,2），不是按标签重排。
    let entries: Vec<usize> = slots
        .iter()
        .filter_map(|slot| match slot {
            GroupSlot::Entry(index) => Some(*index),
            GroupSlot::Header { .. } => None,
        })
        .collect();
    assert_eq!(entries, vec![0, 1, 3, 2]);
    // 计数是组内条目总数，不是"当前可见行数"。
    assert!(matches!(
        slots[0],
        GroupSlot::Header { count: 3, .. }
    ));
}

/// 降序排序时组间顺序整体倒过来，组内顺序不动。
#[test]
fn group_layout_flips_group_order_only() {
    let labels = vec![
        (0, "A".to_string()),
        (0, "B".to_string()),
        (1, "小".to_string()),
        (1, "小".to_string()),
    ];
    let slots = group_layout(&labels, true, &HashSet::new());
    let headers: Vec<&str> = slots
        .iter()
        .filter_map(|slot| match slot {
            GroupSlot::Header { label, .. } => Some(label.as_str()),
            GroupSlot::Entry(_) => None,
        })
        .collect();
    assert_eq!(headers, vec!["小", "B", "A"]);
    let entries: Vec<usize> = slots
        .iter()
        .filter_map(|slot| match slot {
            GroupSlot::Entry(index) => Some(*index),
            GroupSlot::Header { .. } => None,
        })
        .collect();
    // 组内仍是 2,3（没有被整体倒序带成 3,2）；组间倒置只搬整段。
    assert_eq!(entries, vec![2, 3, 1, 0]);
}

/// 折叠的组只留标题，计数仍是全量。
#[test]
fn collapsed_group_hides_entries_but_keeps_count() {
    let labels = vec![
        (0, "A".to_string()),
        (0, "A".to_string()),
        (0, "B".to_string()),
    ];
    let collapsed: HashSet<String> = ["A".to_string()].into_iter().collect();
    let slots = group_layout(&labels, false, &collapsed);
    // 标题 A（折叠）+ 标题 B + B 的一条条目。
    assert_eq!(slots.len(), 3);
    assert!(matches!(
        slots[0],
        GroupSlot::Header {
            count: 2,
            collapsed: true,
            ..
        }
    ));
    // 折叠组之后的标题与条目仍然连着，下标不错位。
    assert!(matches!(
        slots[1],
        GroupSlot::Header {
            count: 1,
            collapsed: false,
            ..
        }
    ));
    assert_eq!(slots[2], GroupSlot::Entry(2));
}

/// 盘符位图判定：路径首字母不在位图里就算离线。
#[test]
fn drive_presence_reads_the_letter_bit() {
    let mask = 1 << 2 | 1 << 4; // C: 与 E:
    assert!(drive_present(Path::new("C://Users"), mask));
    assert!(drive_present(Path::new("e://"), mask));
    assert!(!drive_present(Path::new(r"D://"), mask));
    // UNC 路径没有盘符，不判断。
    assert!(drive_present(Path::new(r"\\server\share"), mask));
}

/// 列表视图的分列行数：视口越高行越多，且永不为 0。
#[test]
fn list_rows_per_column_scales_with_viewport() {
    let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win10);
    assert!(list_rows_per_column(0, &tokens) >= 1);
    assert!(list_rows_per_column(40, &tokens) > list_rows_per_column(20, &tokens));
    // 26 行详细信息视口 ≈ 17 行列表（(26*22+24)/34）
    assert_eq!(list_rows_per_column(26, &tokens), 17);
}

#[test]
fn compact_list_columns_preserve_column_major_indices() {
    let columns = (0..3).map(|column| compact_list_range(column, 4, 10)).collect::<Vec<_>>();
    assert_eq!(columns, vec![0..4, 4..8, 8..10]);
    for (column, rows) in columns.into_iter().enumerate() {
        assert!(rows.into_iter().all(|row| row / 4 == column));
    }
    assert_eq!(compact_list_range(3, 4, 10), 10..10);
}

/// 端到端：真实目录 → 枚举 → 去重取图标 → PNG。
///
/// 这条路径不碰 Reactor，所以能在测试里跑。它证明的是"图标真的能进到行里"，
/// 而不是"窗口看起来对"——后者只能人看。
#[test]
fn load_task_produces_icons_for_a_real_directory() {
    let Some(dir) = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
    else {
        println!("跳过：没有 SystemRoot");
        return;
    };

    let Msg::Loaded {
        entries,
        icon_requests,
        error,
        ..
    } = load_directory(dir, None, 1, &CancelToken::new())
    else {
        panic!("首次加载不该是别的消息");
    };

    assert!(error.is_none(), "枚举失败：{error:?}");
    assert!(!entries.is_empty(), "目录不该为空");
    let task = IconTask {
        shell: ShellHost::spawn().expect("启动 Shell 图标线程"),
        icons: Arc::new(Mutex::new(IconCache::default())),
        icon_px: 32,
    };
    let icons = task.run(icon_requests.clone(), || false);
    assert!(!icons.is_empty(), "一个图标都没取到");
    // 去重要真的生效：C:/Windows 下几千个文件，扩展名远少于此。
    assert!(
        icons.len() < entries.len(),
        "图标数 {} 不少于条目数 {}，去重没生效",
        icons.len(),
        entries.len()
    );
    for (key, icon) in icons.iter_shared() {
        assert_eq!(
            &icon.png[..8],
            b"\x89PNG\r\n\x1a\n",
            "{key:?} 的字节不是 PNG"
        );
        // `CachedIcon` 只留 PNG；尺寸从 IHDR 读（与 `cabin-thumbs` 的用例同一口径）。
        assert_eq!(&icon.png[16..20], &32u32.to_be_bytes());
        assert_eq!(&icon.png[20..24], &32u32.to_be_bytes());
    }

    // 第二次跑同一目录应当全部命中缓存，不再走 Shell。
    let before = task.lock().stats();
    let _ = task.run(icon_requests, || false);
    let after = task.lock().stats();
    assert_eq!(after.hits, before.hits, "第二次不该再有未命中的取图");
}

/// 会话恢复只收还在的本地目录；活动标签被跳过时退回第一个（模型要求一定有活动标签）。
#[test]
fn resume_skips_missing_directories_and_falls_back_to_first() {
    let existing = std::env::temp_dir();
    let missing = existing.join("cabin-no-such-dir-5c1a");
    let session = Session::new(vec![missing, existing.clone()], 1);

    let (tabs, active) = resumable(&session);
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs[0].0, existing);
    assert_eq!(active, Some(0));
}

/// 视图必须跟着自己的目录一起被过滤：跳过一个失效目录后，视图不能整体错位一格。
#[test]
fn resume_views_stay_aligned_with_the_surviving_dirs() {
    let existing = std::env::temp_dir();
    let missing = existing.join("cabin-no-such-dir-77fd");
    let mut session = Session::new(vec![missing, existing.clone()], 1);
    session.views = vec![
        Some(cabin_core::session::TabView {
            mode: ViewMode::List,
            sort: SortKey::Size,
            direction: SortDirection::Descending,
        }),
        None,
    ];

    let (tabs, active) = resumable(&session);
    assert_eq!(tabs.len(), 1);
    assert_eq!(active, Some(0));
    assert_eq!(tabs[0].0, existing);
    assert_eq!(tabs[0].1, None, "被跳过目录的视图不能挪给下一个标签");
}

#[test]
fn resume_keeps_the_original_active_tab() {
    let first = std::env::temp_dir();
    let session = Session::new(vec![first.clone()], 0);
    let (tabs, active) = resumable(&session);
    assert_eq!(tabs.len(), 1);
    assert_eq!(active, Some(0));

    // 空会话不恢复任何标签，也不给出越界的活动下标。
    let (tabs, active) = resumable(&Session::default());
    assert!(tabs.is_empty());
    assert_eq!(active, None);
}

#[test]
fn session_snapshot_remaps_mixed_tabs_and_preserves_local_views() {
    let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
    let first = PathBuf::from("C:/a");
    let last = PathBuf::from("C:/b");
    core.open_tab(EntryId::from_path(Arc::from(first.as_path())), "a");
    core.set_view_mode(ViewMode::List);
    core.open_tab(EntryId::ThisPc, "此电脑");
    core.open_tab(EntryId::from_path(Arc::from(last.as_path())), "b");
    core.set_view_mode(ViewMode::LargeIcons);

    let snapshot = session_snapshot(&core, None);
    assert_eq!(snapshot.paths, [first, last]);
    assert_eq!(snapshot.active, 1);
    assert_eq!(snapshot.view(0).map(|view| view.mode), Some(ViewMode::List));
    assert_eq!(
        snapshot.view(1).map(|view| view.mode),
        Some(ViewMode::LargeIcons)
    );

    let _ = core.switch_tab(1);
    assert_eq!(session_snapshot(&core, None).active, 0);

    let mut virtual_only = AppCore::new(ThemeFamily::Win11, Settings::default());
    virtual_only.open_tab(EntryId::ThisPc, "此电脑");
    assert!(session_snapshot(&virtual_only, None).is_empty());
}

#[test]
fn restored_window_startup_keeps_active_view_and_placement_together() {
    let first = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let active = std::env::temp_dir();
    let missing = active.join("cabin-no-such-dir-dc17");
    let active_view = cabin_core::session::TabView {
        mode: ViewMode::LargeIcons,
        sort: SortKey::Size,
        direction: SortDirection::Descending,
    };
    let placement = WindowPlacement {
        x: 100,
        y: 120,
        width: 1024,
        height: 768,
        maximized: false,
    };
    let session = Session::new(vec![first.clone(), missing.clone(), active.clone()], 2)
        .with_views(vec![None, None, Some(active_view)])
        .with_placement(Some(placement));

    let startup = Startup::from_session(session).expect("仍有目录可恢复");
    assert_eq!(startup.placement, Some(placement));
    let (tabs, index) = resumable(startup.session.as_ref().expect("窗口携带自己的会话"));
    assert_eq!(tabs, [(first, None), (active, Some(active_view))]);
    assert_eq!(index, Some(1));
    assert!(Startup::from_session(Session::new(vec![missing], 0)).is_none());
}

/// 撤销与重做必须是同一动作的两个方向：撤销改名 y→x，重做就必须 x→y。
#[test]
fn rename_undo_and_redo_move_in_opposite_directions() {
    let action = UndoAction::Rename {
        dir: PathBuf::from("C:/a"),
        from: "x.txt".to_string(),
        to: "y.txt".to_string(),
    };

    match inverse_op(&action) {
        FileOp::Rename { item, new_name } => {
            assert_eq!(item.as_path(), Some(Path::new("C:/a/y.txt")));
            assert_eq!(new_name, "x.txt");
        }
        other => panic!("撤销重命名应该是重命名，实际是 {other:?}"),
    }
    match forward_op(&action) {
        FileOp::Rename { item, new_name } => {
            assert_eq!(item.as_path(), Some(Path::new("C:/a/x.txt")));
            assert_eq!(new_name, "y.txt");
        }
        other => panic!("重做重命名应该是重命名，实际是 {other:?}"),
    }
}

/// 复制能被重做，前提是记录里带着源目录：撤销删副本，重做从源目录再复制。
#[test]
fn copy_action_undo_deletes_the_copy_and_redo_copies_again() {
    let action = UndoAction::Copy {
        from: PathBuf::from("C:/a"),
        to: PathBuf::from("C:/b"),
        names: vec!["f.txt".to_string()],
    };

    match inverse_op(&action) {
        FileOp::Delete { items, permanent } => {
            assert!(!permanent, "撤销复制应当进回收站");
            assert_eq!(items[0].as_path(), Some(Path::new("C:/b/f.txt")));
        }
        other => panic!("撤销复制应该是删除，实际是 {other:?}"),
    }
    match forward_op(&action) {
        FileOp::Copy { items, dest, .. } => {
            assert_eq!(items[0].as_path(), Some(Path::new("C:/a/f.txt")));
            assert_eq!(dest.as_path(), Some(Path::new("C:/b")));
        }
        other => panic!("重做复制应该是复制，实际是 {other:?}"),
    }
}

/// 原生 `Ctrl+Shift+Enter` 只对可执行程序与快捷方式生效。
#[test]
fn admin_run_only_accepts_executables_and_shortcuts() {
    assert!(is_admin_runnable(Path::new("C:/a/setup.EXE")));
    assert!(is_admin_runnable(Path::new("C:/a/run.bat")));
    assert!(is_admin_runnable(Path::new("C:/a/tool.lnk")));
    // PowerShell 等可执行脚本与程序同一口径。
    assert!(is_admin_runnable(Path::new("C:/a/deploy.ps1")));
    assert!(is_admin_runnable(Path::new("C:/a/script.vbs")));
    assert!(!is_admin_runnable(Path::new("C:/a/readme.txt")));
    assert!(!is_admin_runnable(Path::new("C:/a/folder")));
}

/// 新建文件夹的撤销方向：撤销移进回收站（可再找回），重做在原目录再建同名空目录。
#[test]
fn new_folder_undo_deletes_the_folder_and_redo_creates_it_again() {
    let action = UndoAction::CreateFolder {
        parent: PathBuf::from("C:/a"),
        name: "新建文件夹".to_string(),
    };

    match inverse_op(&action) {
        FileOp::Delete { items, permanent } => {
            assert!(!permanent, "撤销新建应当进回收站");
            assert_eq!(items[0].as_path(), Some(Path::new("C:/a/新建文件夹")));
        }
        other => panic!("撤销新建文件夹应该是删除，实际是 {other:?}"),
    }
    match forward_op(&action) {
        FileOp::NewFolder { parent, name } => {
            assert_eq!(parent.as_path(), Some(Path::new("C:/a")));
            assert_eq!(name, "新建文件夹");
        }
        other => panic!("重做新建文件夹应该是新建，实际是 {other:?}"),
    }
}

/// 删除的撤销方向：撤销是「从回收站找回原路径」，重做是「把找回来的再删一次」。
#[test]
fn delete_undo_restores_original_paths_and_redo_deletes_again() {
    let action = UndoAction::Delete {
        items: vec![PathBuf::from("C:/a/one.txt"), PathBuf::from("C:/a/two.txt")],
    };

    match inverse_op(&action) {
        FileOp::RestoreDeleted { items } => {
            assert_eq!(items[0].as_path(), Some(Path::new("C:/a/one.txt")));
            assert_eq!(items[1].as_path(), Some(Path::new("C:/a/two.txt")));
        }
        other => panic!("撤销删除应该是回收站还原，实际是 {other:?}"),
    }
    match forward_op(&action) {
        FileOp::Delete { items, permanent } => {
            assert!(!permanent, "重做删除仍应进回收站");
            assert_eq!(items[0].as_path(), Some(Path::new("C:/a/one.txt")));
        }
        other => panic!("重做删除应该是删除，实际是 {other:?}"),
    }
}

/// 虚拟位置没有可回填的原路径，删除不记撤销（记了只会让 Ctrl+Z 空跑）。
#[test]
fn delete_undo_requires_local_paths() {
    let local = vec![EntryId::from_path(Arc::from(Path::new("C:/a/one.txt")))];
    assert!(matches!(delete_undo(&local), Some(UndoAction::Delete { .. })));
    assert!(delete_undo(&[EntryId::ThisPc]).is_none());
    assert!(delete_undo(&[]).is_none());
    // 网络共享没有回收站：不记撤销，免得 Ctrl+Z 空跑。
    let network = vec![EntryId::from_path(Arc::from(Path::new(
        "//server/share/a.txt",
    )))];
    assert!(delete_undo(&network).is_none());
}

/// 撤销删除前必须发现"原位置已被占用"：否则 Shell 会静默覆盖同名文件。
#[test]
fn replay_conflicts_list_occupied_paths() {
    let dir = std::env::temp_dir().join(format!("cabin-undo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("临时目录应能创建");
    let file = dir.join("occupied.txt");
    std::fs::write(&file, b"new").expect("临时文件应能写入");

    let conflict = UndoAction::Delete {
        items: vec![file.clone(), dir.join("gone.txt")],
    };
    assert_eq!(replay_conflicts(&conflict, false), vec![file.clone()]);

    let clear = UndoAction::Delete {
        items: vec![dir.join("gone.txt")],
    };
    assert!(replay_conflicts(&clear, false).is_empty());
    // 其它动作不受这条检查影响。
    assert!(replay_conflicts(&UndoAction::Delete { items: vec![] }, false).is_empty());

    std::fs::remove_dir_all(&dir).expect("临时目录应能清理");
}

/// issue #2：撤销移动、重做移动 / 复制同样会静默覆盖同名项，必须先查目标位置。
#[test]
fn replay_conflicts_cover_moves_and_copies() {
    let dir = std::env::temp_dir().join(format!("cabin-undo-replay-{}", std::process::id()));
    let from = dir.join("from");
    let to = dir.join("to");
    std::fs::create_dir_all(&from).expect("临时目录应能创建");
    std::fs::create_dir_all(&to).expect("临时目录应能创建");
    let name = "note.txt".to_string();
    let moved = UndoAction::Move {
        from: from.clone(),
        to: to.clone(),
        names: vec![name.clone()],
    };
    let copied = UndoAction::Copy {
        from: from.clone(),
        to: to.clone(),
        names: vec![name.clone()],
    };

    // 什么都没占：撤销移动、重做移动 / 复制都不该拦。
    assert!(replay_conflicts(&moved, false).is_empty());
    assert!(replay_conflicts(&moved, true).is_empty());
    assert!(replay_conflicts(&copied, true).is_empty());

    // 原位置又被占住：撤销移动要问（移回会把新文件冲掉）。
    std::fs::write(from.join(&name), b"newer").expect("临时文件应能写入");
    assert_eq!(replay_conflicts(&moved, false), vec![from.join(&name)]);

    // 目标位置已有同名项：重做移动 / 复制都要问。
    std::fs::write(to.join(&name), b"newer").expect("临时文件应能写入");
    assert_eq!(replay_conflicts(&moved, true), vec![to.join(&name)]);
    assert_eq!(replay_conflicts(&copied, true), vec![to.join(&name)]);
    // 撤销复制是删副本，不存在覆盖。
    assert!(replay_conflicts(&copied, false).is_empty());

    // 清理失败不算测试失败：刚写的临时文件可能还被外部句柄（病毒扫描）占着。
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「跳过」时只还原不冲突的项；重做记录也必须跟着收窄，否则 `Ctrl+Y` 会去删
/// 那些**从未被还原**的路径——那里现在是用户自己的同名文件。
#[test]
fn skipping_conflicts_narrows_the_undo_action() {
    let occupied = PathBuf::from("C:/a/occupied.txt");
    let action = UndoAction::Delete {
        items: vec![occupied.clone(), PathBuf::from("C:/a/free.txt")],
    };

    let remaining = without_conflicts(&action, std::slice::from_ref(&occupied));
    assert_eq!(
        remaining,
        UndoAction::Delete {
            items: vec![PathBuf::from("C:/a/free.txt")],
        }
    );

    // 全冲突时没有可还原的项，交给调用方把动作放回栈里。
    let none = without_conflicts(&action, &[occupied, PathBuf::from("C:/a/free.txt")]);
    assert_eq!(none, UndoAction::Delete { items: vec![] });
}

/// 「跳过」对移动 / 复制同样按名字收窄：撤销查 `from`，重做查 `to`。
#[test]
fn skipping_conflicts_narrows_a_move_and_a_copy() {
    let from = PathBuf::from("C:/a");
    let to = PathBuf::from("C:/b");
    let names = vec!["occupied.txt".to_string(), "free.txt".to_string()];
    let expected = vec!["free.txt".to_string()];

    let moved = UndoAction::Move {
        from: from.clone(),
        to: to.clone(),
        names: names.clone(),
    };
    assert_eq!(
        without_conflicts(&moved, &[from.join("occupied.txt")]),
        UndoAction::Move {
            from: from.clone(),
            to: to.clone(),
            names: expected.clone(),
        },
        "撤销移动的冲突在原目录"
    );
    assert_eq!(
        without_conflicts(&moved, &[to.join("occupied.txt")]),
        UndoAction::Move {
            from: from.clone(),
            to: to.clone(),
            names: expected.clone(),
        },
        "重做移动的冲突在目标目录"
    );

    let copied = UndoAction::Copy {
        from: from.clone(),
        to: to.clone(),
        names,
    };
    assert_eq!(
        without_conflicts(&copied, &[to.join("occupied.txt")]),
        UndoAction::Copy {
            from,
            to,
            names: expected,
        },
        "重做复制的冲突在目标目录"
    );
}

/// 「保留两者」时 Shell 会把副本改名成 `名字 (2).ext`：撤销记录必须换成实际名字，
/// 否则 `Ctrl+Z` 会去删一个不存在的项，还报「撤销失败」。
#[test]
fn collision_variants_are_recognised_by_name_shape() {
    assert!(is_collision_variant("报告.docx", "报告 (2).docx"));
    assert!(is_collision_variant("report.tar.gz", "report.tar (13).gz"));
    assert!(is_collision_variant("folder", "folder (2)"), "文件夹没有扩展名");
    assert!(is_collision_variant("A.TXT", "a (2).txt"), "大小写不敏感");

    // 不同主干 / 括号里不是数字 / 后缀不对，都不算副本。
    assert!(!is_collision_variant("报告.docx", "报告副本.docx"));
    assert!(!is_collision_variant("报告.docx", "报告 (二).docx"));
    assert!(!is_collision_variant("报告.docx", "报告 (2).pdf"));
    assert!(!is_collision_variant("报告.docx", "其它 (2).docx"));
}

#[test]
fn copying_into_the_source_folder_only_tracks_new_names() {
    let file = EntryId::from(Path::new(r"C:\test\demo.txt"));
    let folder = EntryId::from(Path::new(r"\\?\C:\TEST\"));
    let other = EntryId::from(Path::new(r"C:\elsewhere"));
    let items = [file];
    assert!(preserve_copy_source(ClipMode::Copy, &items, &folder));
    assert!(!preserve_copy_source(ClipMode::Cut, &items, &folder));
    assert!(!preserve_copy_source(ClipMode::Copy, &items, &other));
    let before = ["demo.txt".to_owned()];
    assert_eq!(resolve_collision_names(&before, &before, &before), None);
    let after = ["demo.txt".to_owned(), "demo (2).txt".to_owned()];
    assert_eq!(resolve_collision_names(&before, &after, &before), Some(vec!["demo (2).txt".to_owned()]));
}

/// 用「操作前 / 操作后的目录名字」差集认出这次新建了哪些项，并按源顺序对回去。
#[test]
fn new_names_are_matched_back_to_their_sources() {
    let before = vec!["报告.docx".to_string(), "keep.txt".to_string()];
    let after = vec![
        "报告.docx".to_string(),
        "报告 (2).docx".to_string(),
        "keep.txt".to_string(),
        "新文件.txt".to_string(),
    ];
    let sources = vec!["报告.docx".to_string(), "新文件.txt".to_string()];
    assert_eq!(
        resolve_collision_names(&before, &after, &sources),
        Some(vec!["报告 (2).docx".to_string(), "新文件.txt".to_string()])
    );

    // 认不出副本（Shell 用了别的改名规则）：整条撤销宁可不记。
    let sources = vec!["报告.docx".to_string()];
    assert_eq!(
        resolve_collision_names(&before, &after, &sources),
        Some(vec!["报告 (2).docx".to_string()]),
        "原名还在，但差集里只剩副本，应当对到副本上"
    );
    // 目标目录里新出现的是完全不相干的名字：认不出，返回 `None`。
    assert_eq!(
        resolve_collision_names(&before, &["别的 (2).docx".to_string()], &sources),
        None
    );
}

/// 修正过的名字要写回同一种动作（复制 / 移动），其它动作原样返回。
#[test]
fn reconciled_names_replace_the_action_names() {
    let copy = UndoAction::Copy {
        from: PathBuf::from("C:/src"),
        to: PathBuf::from("C:/dst"),
        names: vec!["a.txt".into()],
    };
    assert_eq!(
        with_names(&copy, vec!["a (2).txt".into()]),
        UndoAction::Copy {
            from: PathBuf::from("C:/src"),
            to: PathBuf::from("C:/dst"),
            names: vec!["a (2).txt".into()],
        }
    );
    let delete = UndoAction::Delete {
        items: vec![PathBuf::from("C:/a")],
    };
    assert_eq!(with_names(&delete, vec!["x".into()]), delete);
    assert!(undo_names(&delete).is_empty());
}

/// 导航行的无障碍名称：固定项必须带「已固定」后缀，普通项就是标签本身。
#[test]
fn nav_rows_announce_pinned_state() {
    assert_eq!(nav_automation_name("下载", false), "下载");
    assert_eq!(nav_automation_name("下载", true), "下载，已固定到快速访问");
    // 标签里的标点不能被吃掉（拼接方式以后改了要在断言里体现）。
    assert_eq!(nav_automation_name("此电脑", false), "此电脑");
}

/// 无障碍名称按原生顺序拼：文件名、类型、大小、修改日期；选中态附在末尾。
#[test]
fn row_automation_name_reads_name_kind_size_date() {
    let row = Row {
        name: "报告.docx".into(),
        kind: "Microsoft Word 文档".into(),
        size: "12 KB".into(),
        date: "2026/11/20 10:00".into(),
        ..Row::empty()
    };
    assert_eq!(
        row_automation_name(&row),
        "报告.docx，Microsoft Word 文档，12 KB，2026/11/20 10:00"
    );
    let selected = Row {
        selected: true,
        ..row
    };
    assert!(row_automation_name(&selected).ends_with("，已选择"));
}

/// 位置播报从 1 起数，N / M 都进帮助文本；这是试验性无障碍改动（见 README 已知限制）。
#[test]
fn row_help_text_counts_items_from_one() {
    assert_eq!(row_help_text((0, 42)), "列表项，第 1 项，共 42 项");
    assert_eq!(row_help_text((41, 42)), "列表项，第 42 项，共 42 项");

    // 英文模板单独断言：只测中文就发现不了「位置塞进错的占位符」这类拼接错误。
    let english = row_help_text_in(cabin_core::i18n::Lang::English, (0, 42));
    assert_eq!(english, "List item, 1 of 42");
    assert!(
        !english.contains("第") && !english.contains("共"),
        "英文模板里不该留中文：{english}"
    );
}

/// `file_operation_notice` 收的是词典键：调用方先 `tr` 一遍会让这里的翻译落空。
#[test]
fn file_operation_notice_translates_its_action_key() {
    assert_eq!(
        file_operation_notice("复制", &PortError::Cancelled),
        "已取消复制"
    );
    assert!(
        file_operation_notice("移动", &PortError::Cancelled).starts_with("已取消"),
        "取消文案要带上动作"
    );
}

/// 行外观只写外观字段：名称 / 日期 / 身份等数据必须原样保留。
///
/// 这是「数据 / 外观分离」的契约：缓存的行数据在渲染时被克隆一份填外观，
/// 一旦这里改到数据字段，悬停一次就会把别的行内容也改掉。
#[test]
fn row_visual_state_only_touches_appearance() {
    let file = EntryId::from_path(Arc::from(Path::new(r"C:\x\a.txt")));
    let dir = EntryId::from_path(Arc::from(Path::new(r"C:\x\sub")));
    let mut selection = SelectionModel::new();
    selection.set_single(1);
    let clipboard =
        cabin_core::ClipboardContent::new(cabin_core::ClipMode::Cut, vec![file.clone()]);
    let state = RowVisualState::new(
        selection,
        Some(1),
        Some((1, file.clone())),
        clipboard,
        Some(dir.clone()),
    );

    let mut row = Row {
        name: "a.txt".into(),
        date: "2026/11/20 10:00".into(),
        id: Some(file.clone()),
        ..Row::empty()
    };
    state.apply(1, &mut row);
    assert!(row.selected && row.focused && row.hovered && row.editing && row.cut);
    assert!(!row.drop_hovered, "文件不是拖入目标");
    assert_eq!(row.name.as_ref(), "a.txt");
    assert_eq!(row.date.as_ref(), "2026/11/20 10:00");
    assert_eq!(row.id.as_ref(), Some(&file));

    // 目录行：拖动经过它时高亮；它不是选中项，其余外观保持假。
    let mut folder = Row {
        name: "sub".into(),
        id: Some(dir.clone()),
        dest: Some(dir.clone()),
        ..Row::empty()
    };
    state.apply(7, &mut folder);
    assert!(folder.drop_hovered);
    assert!(!folder.selected && !folder.focused && !folder.hovered);
    assert!(!folder.editing && !folder.cut);

    // 分组标题没有身份：外观全部保持中性，折叠态属于标题自身。
    let mut header = Row::group_header("文档", 3, true);
    state.apply(0, &mut header);
    assert!(!header.selected && !header.focused && !header.hovered);
    assert!(!header.editing && !header.cut && !header.drop_hovered);
    assert!(header.collapsed);
}

/// 命令行 / 单实例传文件：打开所在目录并选中。先验证"路径 → 目标目录 + 待选文件"的计划。
#[test]
fn launch_plan_groups_files_by_parent_and_drops_missing_paths() {
    let dir = std::env::temp_dir().join(format!("cabin-launch-{}", std::process::id()));
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("临时目录应能创建");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, b"a").expect("写临时文件");
    std::fs::write(&b, b"b").expect("写临时文件");

    let plan = launch_plan(&cabin_core::cli::OpenRequest {
        paths: vec![
            dir.clone(),
            a.clone(),
            b.clone(),
            sub.clone(),
            dir.join("missing.txt"),
        ],
        select: Vec::new(),
    });
    assert_eq!(plan.len(), 2);
    assert_eq!(plan[0].dir, dir);
    assert_eq!(plan[0].files, vec![a.clone(), b.clone()]);
    assert_eq!(plan[1].dir, sub);
    assert!(plan[1].files.is_empty());

    // 只给文件时，目标是父目录。
    let only_file = launch_plan(&cabin_core::cli::OpenRequest {
        paths: vec![plan[0].files[0].clone()],
        select: Vec::new(),
    });
    assert_eq!(only_file.len(), 1);
    assert_eq!(only_file[0].dir, plan[0].dir);

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// `/select,` 是「选中」而不是「进入」：目录目标也落在父目录里被选中。
#[test]
fn select_targets_open_the_parent_even_when_the_target_is_a_directory() {
    let dir = std::env::temp_dir().join(format!("cabin-select-{}", std::process::id()));
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("临时目录应能创建");
    let file = dir.join("a.txt");
    std::fs::write(&file, b"a").expect("写临时文件");

    let plan = launch_plan(&cabin_core::cli::OpenRequest {
        paths: Vec::new(),
        select: vec![file.clone(), sub.clone()],
    });
    // 两个目标同一个父目录：合成一张列表，两项都选中。
    assert_eq!(plan.len(), 1);
    assert_eq!(plan[0].dir, dir);
    assert_eq!(plan[0].files, vec![file, sub]);

    std::fs::remove_dir_all(&dir).expect("清理临时目录");
}

/// 多目标的打开规则：有标签条时全进当前窗口的标签，没有时第一个进当前窗口、
/// 其余各开一个窗口（与原生一致）。
#[test]
fn multiple_launch_targets_share_or_split_windows_by_profile() {
    let plan = vec![
        LaunchTarget { dir: PathBuf::from(r"C:\a"), files: Vec::new() },
        LaunchTarget { dir: PathBuf::from(r"C:\b"), files: vec![PathBuf::from(r"C:\b\x.txt")] },
    ];
    let (targets, extra) = launch_window_targets(&plan, true);
    assert_eq!(targets.len(), 2);
    assert!(extra.is_empty());
    let (targets, extra) = launch_window_targets(&plan, false);
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].dir, PathBuf::from(r"C:\a"));
    assert_eq!(extra.len(), 1);
    assert_eq!(extra[0].dir, PathBuf::from(r"C:\b"));
    // 另开窗口的请求带着原来的待选文件（/select, 或命令行传文件）。
    let request = launch_target_request(&extra[0]);
    assert_eq!(request.paths, vec![PathBuf::from(r"C:\b")]);
    assert_eq!(request.select, vec![PathBuf::from(r"C:\b\x.txt")]);
    // 单个目标没有取舍，也不该另开窗口。
    let (_, extra) = launch_window_targets(&plan[..1], false);
    assert!(extra.is_empty());
}

/// 加载完成后按路径找回条目下标（忽略大小写），找不到的跳过。
#[test]
fn reveal_indices_match_paths_ignoring_case() {
    let dir = PathBuf::from("C:/fixture");
    let entry = |name: &str| {
        Arc::new(Entry::new(
            EntryId::from_path(Arc::from(dir.join(name).as_path())),
            name,
            Arc::new(EntryId::ThisPc),
            FileAttrs(0),
        ))
    };
    let entries = vec![entry("a.txt"), entry("b.txt")];
    let hits = reveal_indices(
        &entries,
        &[dir.join("B.TXT"), dir.join("missing.txt"), dir.join("a.txt")],
    );
    assert_eq!(hits, vec![1, 0]);
}

/// 图标网格的分段：标题另起一段，折叠组只剩标题，条目下标保持原序。
#[test]
fn icon_sections_split_at_headers_and_skip_collapsed_entries() {
    let slots = vec![
        GroupSlot::Header {
            label: "文档".into(),
            count: 2,
            collapsed: false,
        },
        GroupSlot::Entry(0),
        GroupSlot::Entry(1),
        GroupSlot::Header {
            label: "图片".into(),
            count: 2,
            collapsed: true,
        },
        GroupSlot::Header {
            label: "音乐".into(),
            count: 1,
            collapsed: false,
        },
        GroupSlot::Entry(2),
    ];
    let sections = icon_sections(&slots, 3);
    assert_eq!(sections.len(), 3);
    assert_eq!(sections[0].entries, vec![0, 1]);
    assert!(sections[1].entries.is_empty(), "折叠组不画条目");
    assert_eq!(
        sections[1].header.as_ref().map(|header| header.2),
        Some(true)
    );
    assert_eq!(sections[2].entries, vec![2]);

    // 没有分组时是一整段。
    let plain = icon_sections(&[], 3);
    assert_eq!(plain.len(), 1);
    assert!(plain[0].header.is_none());
    assert_eq!(plain[0].entries, vec![0, 1, 2]);
    assert!(icon_sections(&[], 0)[0].entries.is_empty());
}

/// 列头复选框三态：空列表 / 无选中 → 无，部分 → 横线，全选 → 勾。
#[test]
fn header_checkbox_state_covers_all_three_phases() {
    assert_eq!(header_check_state(0, 0), HeaderCheck::None);
    assert_eq!(header_check_state(0, 12), HeaderCheck::None);
    assert_eq!(header_check_state(3, 12), HeaderCheck::Partial);
    assert_eq!(header_check_state(12, 12), HeaderCheck::All);
}

/// 图标网格的列数只由可用宽度与格子边长决定，且至少要留一格。
#[test]
fn icon_grid_columns_fit_the_available_width() {
    assert_eq!(icon_columns(800.0, 100.0), 8);
    assert_eq!(icon_columns(899.0, 100.0), 8);
    assert_eq!(icon_columns(99.0, 100.0), 1);
    // 退化输入（窗口还没测量 / token 为 0）也必须能排出一格，不能除零。
    assert_eq!(icon_columns(0.0, 100.0), 1);
    assert_eq!(icon_columns(800.0, 0.0), 1);
    assert_eq!(icon_columns(f64::INFINITY, 100.0), 1);
}

#[test]
fn common_parent_rejects_items_from_different_folders() {
    let same = vec![PathBuf::from("C:/a/1.txt"), PathBuf::from("C:/a/2.txt")];
    assert_eq!(common_parent(&same), Some(PathBuf::from("C:/a")));

    let mixed = vec![PathBuf::from("C:/a/1.txt"), PathBuf::from("C:/b/2.txt")];
    assert_eq!(common_parent(&mixed), None);
}

/// 相关性排序：分数优先，同分按名字；名字比较忽略大小写。
#[test]
fn search_hits_sort_by_score_then_name() {
    let hit = |name: &str, score: i32| -> (i32, Arc<Entry>) {
        let path = PathBuf::from(format!("C:/a/{name}"));
        let entry = Entry::new(
            EntryId::from_path(Arc::from(path.as_path())),
            name,
            Arc::new(EntryId::from_path(Arc::from(Path::new("C:/a")))),
            FileAttrs::default(),
        );
        (score, Arc::new(entry))
    };

    let mut hits = [hit("beta.txt", 10), hit("alpha.txt", 10), hit("best.txt", 300)];
    sort_search_hits(&mut hits);
    let names: Vec<&str> = hits.iter().map(|(_, entry)| entry.name.as_ref()).collect();
    assert_eq!(names, vec!["best.txt", "alpha.txt", "beta.txt"]);
}

/// 分批追加的命中归并后必须与一次性全排的顺序一致（含大小写与非 ASCII 名字）。
#[test]
fn appended_search_hits_merge_to_the_same_order_as_a_full_sort() {
    let hit = |name: &str, score: i32| -> (i32, Arc<Entry>) {
        let path = PathBuf::from(format!("C:/a/{name}"));
        let entry = Entry::new(
            EntryId::from_path(Arc::from(path.as_path())),
            name,
            Arc::new(EntryId::from_path(Arc::from(Path::new("C:/a")))),
            FileAttrs::default(),
        );
        (score, Arc::new(entry))
    };
    let chunks: [Vec<(&str, i32)>; 3] = [
        vec![("Beta.txt", 10), ("alpha.txt", 10), ("Äpfel.txt", 50)],
        vec![("best.txt", 300), ("report-2.txt", 300), ("Zeta.txt", 50)],
        vec![("报告.txt", 300), ("a.txt", 50), ("report.txt", 50)],
    ];

    let mut incremental: Vec<(i32, Arc<Entry>)> = Vec::new();
    let mut sorted = 0usize;
    for chunk in chunks {
        incremental.extend(chunk.into_iter().map(|(name, score)| hit(name, score)));
        let mut before = incremental.clone();
        sort_search_hits(&mut before);
        sort_appended_search_hits(&mut incremental, &mut sorted);
        assert_eq!(sorted, incremental.len());
        let merged_names: Vec<&str> = incremental.iter().map(|(_, e)| e.name.as_ref()).collect();
        let full_names: Vec<&str> = before.iter().map(|(_, e)| e.name.as_ref()).collect();
        assert_eq!(merged_names, full_names, "每批归并后的顺序都应与全量排序一致");
    }

    // 同分时忽略大小写按名字：alpha 在 Beta 前（不能按原始字节把大写排前面）。
    let names: Vec<&str> = incremental.iter().map(|(_, e)| e.name.as_ref()).collect();
    let alpha = names.iter().position(|name| *name == "alpha.txt").expect("alpha");
    let beta = names.iter().position(|name| *name == "Beta.txt").expect("Beta");
    assert!(alpha < beta, "{names:?}");
}

#[test]
fn disk_wide_search_roots_are_drive_roots() {
    let roots = local_search_roots();
    assert!(!roots.is_empty(), "至少应当有一个本地盘");
    for root in roots {
        let text = root.to_string_lossy().to_string();
        assert_eq!(text.len(), 3, "盘根形如 C:////，实际是 {text}");
        assert!(text.ends_with(":\\"));
    }
}

#[test]
fn search_scope_defaults_to_the_current_folder() {
    assert_eq!(SearchScope::default(), SearchScope::CurrentFolder);
    assert_ne!(
        SearchScope::CurrentFolder.label(),
        SearchScope::AllDrives.label()
    );
}

#[test]
fn search_hides_folder_results_by_default() {
    let state = SearchState::new();
    assert_eq!(state.scope, SearchScope::CurrentFolder);
    assert!(!state.show_folders);
}

#[test]
fn search_summary_reports_scan_count() {
    let empty = SearchStats {
        scanned: 42,
        matched: 0,
        cancelled: false,
    };
    assert_eq!(
        search_summary("abc", 0, empty, SearchScope::CurrentFolder),
        "没有找到与「abc」匹配的项目（已扫描 42 项）"
    );

    let some = SearchStats {
        scanned: 7,
        matched: 3,
        cancelled: false,
    };
    assert_eq!(
        search_summary("abc", 3, some, SearchScope::CurrentFolder),
        "「abc」：3 个项目（已扫描 7 项）"
    );
    // 全盘范围要把范围写出来：搜一个文件夹和搜整机是完全不同的代价。
    assert_eq!(
        search_summary("abc", 3, some, SearchScope::AllDrives),
        "「abc」：3 个项目（已扫描 7 项，范围：所有磁盘）"
    );
}

/// 行内重命名只选主干：隐藏扩展名时打字不该把后缀一起换掉。
///
/// 单位是 UTF-16 单元（`SelectionLength` 的口径），中文一个字算 1。
#[test]
fn inline_rename_selects_the_stem_when_the_extension_is_hidden() {
    assert_eq!(rename_selection_len("report.docx", true), 6, "只选 report");
    assert_eq!(rename_selection_len("report.docx", false), 11, "显示全名即整段");
    assert_eq!(rename_selection_len("报告.docx", true), 2, "中文按 UTF-16 数");
    assert_eq!(rename_selection_len("报告.docx", false), 7, "2 字 + 点 + 4 字母");
    // 点开头没有扩展名、多个点只剥最后一段——与 `display_stem` 同一套规则。
    assert_eq!(rename_selection_len(".gitignore", true), 10);
    assert_eq!(rename_selection_len("a.b.c", true), 3);
    assert_eq!(rename_selection_len("noext", true), 5);
}

/// 列头拖动排序的落点按被拖列中心换算；宽度不等的列也要落在正确的列上。
#[test]
fn column_reorder_target_follows_the_dragged_center() {
    let widths = [200.0, 100.0, 80.0, 60.0];
    // 不动：仍在原列。
    assert_eq!(ColumnReorder::target_for(&widths, 1, 0.0), 1);
    // 向右拖过下一列的左边界：中心进入第 2 列。
    assert_eq!(ColumnReorder::target_for(&widths, 1, 100.0), 2);
    // 向左拖过名称列的右边界。
    assert_eq!(ColumnReorder::target_for(&widths, 2, -150.0), 0);
    // 拖出末尾夹在最后一列。
    assert_eq!(ColumnReorder::target_for(&widths, 0, 10_000.0), 3);
    assert_eq!(ColumnReorder::target_for(&[], 0, 10.0), 0);
}

/// 地址栏回车：压缩包必须留在 Cabin 内按目录浏览，其他路径才进入文件/目录探测。
#[test]
fn address_enter_keeps_archives_in_app_and_probes_other_paths() {
    assert_eq!(
        address_local_route(Path::new(r"C:\temp\a.zip")),
        AddressLocalRoute::BrowseArchive
    );
    assert_eq!(
        address_local_route(Path::new(r"C:\temp\a.7z")),
        AddressLocalRoute::BrowseArchive
    );
    assert_eq!(
        address_local_route(Path::new(r"C:\temp\a.txt")),
        AddressLocalRoute::Probe
    );
    assert_eq!(
        address_local_route(Path::new(r"C:\temp\folder")),
        AddressLocalRoute::Probe
    );
    assert_eq!(
        address_local_route(Path::new(r"C:\")),
        AddressLocalRoute::Probe
    );
}

/// 网络补全只按 UNC 的最后一段匹配：服务器层匹配服务器名，共享层匹配共享名。
#[test]
fn network_suggestions_match_the_last_unc_component() {
    let servers = [
        cabin_fs_win::PathCompletion {
            path: PathBuf::from(r"\\SERVER-A"),
            is_dir: true,
        },
        cabin_fs_win::PathCompletion {
            path: PathBuf::from(r"\\SERVER-B"),
            is_dir: true,
        },
    ];
    let found = filter_network_suggestions(&servers, "ser", 10);
    assert_eq!(found.len(), 2);
    // 前缀忽略大小写；不匹配时为空。
    assert_eq!(filter_network_suggestions(&servers, "SERVER-B", 10).len(), 1);
    assert!(filter_network_suggestions(&servers, "other", 10).is_empty());

    let shares = [
        cabin_fs_win::PathCompletion {
            path: PathBuf::from(r"\\SERVER-A\Public"),
            is_dir: true,
        },
        cabin_fs_win::PathCompletion {
            path: PathBuf::from(r"\\SERVER-A\Users"),
            is_dir: true,
        },
    ];
    let matched: Vec<String> = filter_network_suggestions(&shares, "u", 10)
        .into_iter()
        .map(|entry| entry.path.to_string_lossy().into_owned())
        .collect();
    assert_eq!(matched, vec![r"\\SERVER-A\Users"]);
    // 上限生效。
    assert_eq!(filter_network_suggestions(&servers, "", 1).len(), 1);
}

/// 「网络」命名空间按 Shell 解析名识别，而不是靠页面标题或 PIDL 字节。
#[test]
fn network_group_uses_device_type_and_counts_computers_separately() {
    let entries = ["计算机", "打印机", "计算机"].map(|category| {
        Entry::new(EntryId::Network, "device.local", Arc::new(EntryId::Network), FileAttrs::DIRECTORY)
            .with_network_device(cabin_core::entry::NetworkDevice {
                category: category.into(), server: None, webpage: None,
            })
    });
    let labels: Vec<_> = entries.iter().map(|entry| group_order(SortKey::Type, entry, false, 0)).collect();
    let slots = group_layout(&labels, false, &HashSet::from(["计算机".to_string()]));
    assert!(slots.iter().any(|slot| matches!(slot,
        GroupSlot::Header { label, count: 2, collapsed: true } if label == "计算机")));
    assert!(slots.iter().any(|slot| matches!(slot, GroupSlot::Entry(1))));
    assert_eq!(slots.len(), 3);
    assert_eq!(filter_bucket(ColumnId::Type, &entries[1], false, 0), "打印机");
    assert_eq!(collect_icon_requests(entries.iter()).len(), 2);
    assert_eq!(display_name(&entries[1], false), "device.local");
}

#[test]
fn network_namespace_address_is_recognised() {
    assert!(is_network_address(Some(
        "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}"
    )));
    assert!(is_network_address(Some(
        "::{f02c1a0d-be21-4350-88b0-7367fc96ef3c}"
    )));
    assert!(!is_network_address(Some(r"C:\")));
    assert!(!is_network_address(Some("shell:RecycleBinFolder")));
    assert!(!is_network_address(None));
}

#[test]
fn sharing_and_cloud_columns_agree_on_labels_groups_and_scan_policy() {
    use cabin_core::entry::{CloudState, Entry, FileAttrs};
    let mut entry = Entry::new(
        EntryId::from_path(Arc::from(Path::new(r"C:\sync\a.txt"))),
        "a.txt",
        Arc::new(EntryId::from_path(Arc::from(Path::new(r"C:\sync")))),
        FileAttrs::REPARSE_POINT,
    );
    assert_eq!(filter_bucket(ColumnId::Status, &entry, false, 0), "未知");
    assert_eq!(filter_bucket(ColumnId::Shared, &entry, false, 0), "未知");
    entry.cloud = Some(CloudState::OnlineOnly);
    entry.sharing.status = Some("已共享");
    entry.sharing.shared_with = Some(Arc::from("甲; 乙"));
    for (column, key, label, bucket, scan) in [
        (ColumnId::Shared, SortKey::Shared, "共享", "已共享", true),
        (ColumnId::SharedWith, SortKey::SharedWith, "共享对象", "甲; 乙", true),
        (ColumnId::Status, SortKey::Status, "状态", "仅联机可用", false),
    ] {
        assert_eq!(column_label(column), label);
        assert_eq!(sort_key_for(column), Some(key));
        assert_eq!(filter_bucket(column, &entry, false, 0), bucket);
        assert_eq!(group_order(key, &entry, false, 0).1, bucket);
        let columns = cabin_core::ColumnSet::from_order([ColumnId::Name, column]);
        assert_eq!(super::properties::scan_needed(ViewMode::Details, &columns, SortKey::Name, None), scan);
        assert_eq!(super::properties::scan_needed(ViewMode::LargeIcons, &columns, key, None), scan);
    }
}

#[cfg(test)]
mod language_tests {
    use super::*;

    #[test]
    fn follow_system_is_pinned_to_chinese_in_tests() {
        let mut settings = Settings::default();
        assert_eq!(settings.language, Language::FollowSystem);
        assert_eq!(super::resolve_ui_language(&settings), Lang::Chinese);

        settings.language = Language::English;
        assert_eq!(super::resolve_ui_language(&settings), Lang::English);

        settings.language = Language::Chinese;
        assert_eq!(super::resolve_ui_language(&settings), Lang::Chinese);
    }

    #[test]
    fn english_dictionary_covers_the_chrome_labels() {
        // 抽查最显眼的几组：命令、列名、视图、设置。漏一条就会在英文界面里露出中文。
        for label in [
            CommandId::NewFolder.label(),
            CommandId::Paste.label(),
            SortKey::DateModified.label(),
            ViewMode::Details.label(),
            TextSize::Large.label(),
        ] {
            assert!(
                cabin_core::i18n::has_english(label),
                "{label} 没有英文译文"
            );
        }
    }
}

/// 列头在窗口失焦时要变淡，但不能淡到看不清：原生也是"压一档"而不是变灰底。
#[test]
fn inactive_column_header_text_is_lighter_but_still_readable() {
    use cabin_core::view_mode::ThemeFamily;
    use cabin_ui_kit::ColorScheme;
    let distance = |a: cabin_ui_kit::Rgba, b: cabin_ui_kit::Rgba| -> i32 {
        (a.r as i32 - b.r as i32).abs()
            + (a.g as i32 - b.g as i32).abs()
            + (a.b as i32 - b.b as i32).abs()
    };
    for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
        for scheme in [ColorScheme::Light, ColorScheme::Dark] {
            let tokens = cabin_ui_kit::Tokens::for_family_scheme(family, scheme);
            let active = header_text_color(false, &tokens);
            let inactive = header_text_color(true, &tokens);
            assert_eq!(active, tokens.palette.text_secondary);
            assert_ne!(active, inactive, "{family:?}/{scheme:?} 失焦应当变淡");
            // 压向底色：与底色的距离必须缩小，否则就是"变亮"而不是"变淡"。
            assert!(
                distance(inactive, tokens.palette.list) < distance(active, tokens.palette.list),
                "{family:?}/{scheme:?} 失焦列头反而更跳"
            );
            // 压在 0–255 的通道上仍有足够反差（与 `tokens` 里的文字对比度门槛同量级）。
            assert!(
                distance(inactive, tokens.palette.list) > 90,
                "{family:?}/{scheme:?} 失焦列头与底色太接近"
            );
        }
    }
}

/// 「显示所有文件夹」镜像：开关关着、或枚举失败（空列表）时必须退回固定五项。
#[test]
fn desktop_mirror_needs_both_the_toggle_and_a_non_empty_namespace() {
    assert!(!ExplorerView::desktop_mirror_active(false, 5));
    assert!(!ExplorerView::desktop_mirror_active(true, 0));
    assert!(ExplorerView::desktop_mirror_active(true, 5));
}

/// 桌面镜像行的图标键：真实目录沿用路径键，命名空间项走「desktop:+GUID」，
/// 两种写法（`::{…}` / `shell:::{…}`）必须落到同一个键上，否则图标缓存会分裂、剪枝会丢图。
#[test]
fn desktop_place_keys_match_the_icon_cache_conventions() {
    use cabin_core::ports::DesktopPlace;
    let id = |path: &str| cabin_core::EntryId::from_path(std::path::Path::new(path));
    let folder = DesktopPlace {
        name: "用户".into(),
        path: Some(std::path::PathBuf::from("C://Users//me")),
        namespace: None,
        location: id("C://Users//me"),
        cloud: cabin_core::cloud::CloudTraits::LOCAL,
    };
    assert_eq!(
        ExplorerView::desktop_place_key(&folder),
        ExplorerView::nav_key(std::path::Path::new("C://Users//me"))
    );

    let namespace = |text: &str| DesktopPlace {
        name: "控制面板".into(),
        path: None,
        namespace: Some(text.to_string()),
        location: id("C://"),
        cloud: cabin_core::cloud::CloudTraits::LOCAL,
    };
    let short = ExplorerView::desktop_place_key(&namespace("::{21EC2020-3AEA-1069-A2DD-08002B30309D}"));
    let long = ExplorerView::desktop_place_key(&namespace("shell:::{21ec2020-3aea-1069-a2dd-08002b30309d}"));
    assert_eq!(short, long);
    assert_eq!(short, "desktop:21ec2020-3aea-1069-a2dd-08002b30309d");
    // 没有路径也没有解析名的项不该产出空键以外的任何东西（调用方会跳过它）。
    let empty = DesktopPlace {
        name: "坏项".into(),
        path: None,
        namespace: None,
        location: id("C://"),
        cloud: cabin_core::cloud::CloudTraits::LOCAL,
    };
    assert!(ExplorerView::desktop_place_key(&empty).is_empty());
}

/// SRCH-5：预算档位与搜索范围的组合只有六种，写死在调用点就只能靠人工确认。
#[test]
fn local_scan_budget_follows_the_scope_and_the_configured_level() {
    use cabin_core::ScanBudgetLevel;

    let folder = scan_budget(SearchScope::CurrentFolder, ScanBudgetLevel::Standard);
    assert_eq!(folder.files, 4_000);
    assert_eq!(folder.bytes, 96 * 1024 * 1024);
    assert_eq!(folder.time.as_secs(), 5);
    // 「仅当前文件夹」与「当前文件夹及子文件夹」共用同一份预算：递归与否是范围，
    // 不是读多少文件的许可。
    let only = scan_budget(SearchScope::CurrentFolderOnly, ScanBudgetLevel::Standard);
    assert_eq!(only.files, folder.files);
    // 全盘范围永远拿抽样档，否则一遍遍历就可能落在整卷上。
    let drives = scan_budget(SearchScope::AllDrives, ScanBudgetLevel::Standard);
    assert_eq!(drives.files, 800);
    assert!(drives.files < folder.files);
    // 改档位后同一个范围要真的换值。
    let generous = scan_budget(SearchScope::CurrentFolder, ScanBudgetLevel::Generous);
    assert!(generous.files > folder.files);
}

/// 查重结果勾选副本：只删候选不删保留项，删除计划能直接接上回收站撤销记录。
#[test]
fn duplicate_delete_plan_skips_keep_and_maps_to_recycle_bin_undo() {
    use super::dedupe::duplicate_delete_plan;
    use cabin_dedupe::{DeletionSelection, DuplicateFile, DuplicateGroup, ScanReport};

    let file = |path: &str, len: u64| DuplicateFile {
        path: PathBuf::from(path),
        len,
    };
    let report = ScanReport {
        root: PathBuf::from("C:/dup"),
        groups: vec![DuplicateGroup {
            size: 12,
            keep: file("C:/dup/keep.txt", 12),
            duplicates: vec![
                file("C:/dup/a.txt", 12),
                file("C:/dup/b.txt", 12),
            ],
        }],
        ..Default::default()
    };
    let mut selection = DeletionSelection::new();
    assert!(duplicate_delete_plan(&selection, &report).is_none());
    // 保留项不能勾选，报告外的路径也不行。
    assert!(!selection.set(&report, Path::new("C:/dup/keep.txt"), true));
    assert!(!selection.set(&report, Path::new("C:/dup/other.txt"), true));
    assert!(duplicate_delete_plan(&selection, &report).is_none());

    assert!(selection.set(&report, Path::new("C:/dup/a.txt"), true));
    let (paths, bytes) = duplicate_delete_plan(&selection, &report).expect("勾选后应有删除计划");
    assert_eq!(paths, vec![PathBuf::from("C:/dup/a.txt")]);
    assert_eq!(bytes, 12);
    let items: Vec<EntryId> = paths
        .iter()
        .map(|path| EntryId::from_path(Arc::from(path.as_path())))
        .collect();
    assert!(
        matches!(delete_undo(&items), Some(UndoAction::Delete { items: undone }) if undone == paths),
        "本地磁盘上的查重删除应能记撤销（走回收站还原）"
    );
}

/// 查重结果的「跳过」说明：链接 / 云占位符 / 不可读在前，扫描期间变化的文件在后；
/// 数量为 0 的项不出现。
#[test]
fn duplicate_skip_lines_report_unreadable_and_changed_files() {
    use super::dedupe::duplicate_skip_lines;
    use cabin_dedupe::{ScanReport, ScanStats};

    let empty = ScanReport::default();
    assert!(duplicate_skip_lines(&empty).is_empty());

    let report = ScanReport {
        stats: ScanStats {
            skipped_links: 1,
            skipped_cloud: 2,
            skipped_unreadable: 3,
            changed_during_scan: 4,
            ..Default::default()
        },
        ..Default::default()
    };
    let lines = duplicate_skip_lines(&report);
    assert_eq!(lines.len(), 2, "两类跳过各一行：{lines:?}");
    assert!(lines[0].contains('6'), "6 = 1 + 2 + 3：{lines:?}");
    assert!(lines[1].contains('4'), "{lines:?}");

    // 只有扫描期间变化时也要单独说一句（UI 文案）。
    let changed_only = ScanReport {
        stats: ScanStats { changed_during_scan: 1, ..Default::default() },
        ..Default::default()
    };
    assert_eq!(duplicate_skip_lines(&changed_only).len(), 1);
}

/// 查重结果分页：每页 20 组，展开一组后该组全部候选都可见，收起恢复折叠。
#[test]
fn duplicate_result_windows_page_groups_and_expand_rows() {
    use super::dedupe::{group_window, row_window, DUPLICATE_GROUP_PAGE, DUPLICATE_ROW_PAGE};

    assert_eq!(group_window(8, 20), (8, 0), "不足一页时全显示且无剩余");
    assert_eq!(group_window(45, 20), (20, 25));
    assert_eq!(group_window(45, 40), (40, 5));
    assert_eq!(group_window(45, 80), (45, 0), "翻过头也夹到总数");

    assert_eq!(DUPLICATE_GROUP_PAGE, 20);
    assert_eq!(row_window(0, false), (0, 0));
    assert_eq!(row_window(3, false), (3, 0));
    assert_eq!(row_window(12, false), (DUPLICATE_ROW_PAGE, 7));
    assert_eq!(row_window(12, true), (12, 0), "展开后不再折叠");
}

/// 双击时间窗跟随 `cabin-shell-win` 的系统值，不再写死 500。
#[test]
fn double_click_window_follows_the_system_setting() {
    assert_eq!(
        double_click_window_ms(),
        u128::from(cabin_shell_win::double_click_time_ms()),
    );
    assert!(double_click_window_ms() > 0, "0 会让双击永远不成立");
}

/// Win10 上下文页签：从图片目录退出来之后，状态必须先回退到「主页」，
/// 选中 .exe 才能重新出现「应用程序工具」。回写缺失时守卫不成立（第二个断言）。
#[test]
fn settled_ribbon_tab_lets_app_tools_appear_after_leaving_pictures() {
    assert_eq!(
        manage_ribbon_target(
            false,
            true,
            RibbonTab::Home,
            FolderKind::Files,
            None,
            false,
            true,
        ),
        Some(RibbonTab::ApplicationTools),
        "页签回写后从 Home 起点能切到应用程序工具"
    );
    assert_eq!(
        manage_ribbon_target(
            false,
            true,
            RibbonTab::Pictures,
            FolderKind::Files,
            None,
            false,
            true,
        ),
        None,
        "仍停在 Pictures 时守卫不成立——这正是失效路径"
    );
}

/// 批量属性修改的撤销 / 重做映射为同一组变更，方向由 `redo` 标明。
#[test]
fn attribute_undo_round_trips_through_set_attributes_op() {
    use cabin_core::entry::FileAttrs;
    let changes = vec![cabin_core::undo::AttributeChange {
        path: PathBuf::from("C:/a/one.txt"),
        before: FileAttrs(FileAttrs::ARCHIVE.0 | FileAttrs::HIDDEN.0),
        after: FileAttrs(FileAttrs::ARCHIVE.0 | FileAttrs::READONLY.0),
    }];
    let action = UndoAction::Attributes {
        changes: changes.clone(),
    };
    match inverse_op(&action) {
        FileOp::SetAttributes {
            changes: mapped,
            redo,
        } => {
            assert!(!redo, "撤销写回修改前的属性状态");
            assert_eq!(mapped, changes);
        }
        other => panic!("属性撤销应为 SetAttributes，实际是 {other:?}"),
    }
    match forward_op(&action) {
        FileOp::SetAttributes {
            changes: mapped,
            redo,
        } => {
            assert!(redo, "重做写回修改后的属性状态");
            assert_eq!(mapped, changes);
        }
        other => panic!("属性重做应为 SetAttributes，实际是 {other:?}"),
    }
}

/// Win10「查看 → 导航窗格 ▾」：勾选导航窗格 ‖ 展开到打开的文件夹 / 显示所有文件夹 / 显示库。
#[test]
fn win10_navigation_pane_dropdown_matches_native_order() {
    use crate::menu::MenuMark;
    let settings = cabin_core::Settings {
        nav_pane: true,
        nav_expand: true,
        nav_all_folders: false,
        nav_libraries: true,
        ..cabin_core::Settings::default()
    };
    let rows = ExplorerView::win10_nav_dropdown_rows(&settings);
    let shown: Vec<(&str, Option<MenuMark>)> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Item(item) => (
                item.label.as_str(),
                (item.mark != MenuMark::None).then_some(item.mark),
            ),
            MenuRow::Separator => ("—", None),
        })
        .collect();
    assert_eq!(
        shown,
        vec![
            ("导航窗格", Some(MenuMark::Check)),
            ("—", None),
            ("展开到打开的文件夹", Some(MenuMark::Check)),
            ("显示所有文件夹", None),
            ("显示库", Some(MenuMark::Check)),
        ]
    );
}

/// Win10「删除 ▾」：回收 / 永久删除 ‖ 显示回收确认；回收站里「回收」置灰、确认开关带勾。
#[test]
fn win10_delete_dropdown_separates_recycle_permanent_and_confirmation() {
    use crate::menu::MenuMark;
    let rows = ExplorerView::delete_dropdown_rows(false, true, true);
    assert_eq!(rows.len(), 4);
    let MenuRow::Item(recycle) = &rows[0] else { panic!("首项应是「回收」") };
    assert_eq!(recycle.label, "回收");
    assert_eq!(recycle.command, Some(MenuCommand::Delete));
    assert!(recycle.enabled);
    let MenuRow::Item(permanent) = &rows[1] else { panic!("第二项应是「永久删除」") };
    assert_eq!(permanent.label, "永久删除");
    assert_eq!(
        permanent.command,
        Some(MenuCommand::BarAction("delete_permanent"))
    );
    assert!(permanent.enabled);
    assert!(matches!(&rows[2], MenuRow::Separator));
    let MenuRow::Item(confirm) = &rows[3] else { panic!("末项应是「显示回收确认」") };
    assert_eq!(confirm.label, "显示回收确认");
    assert_eq!(
        confirm.command,
        Some(MenuCommand::BarAction("toggle_delete_confirm"))
    );
    assert_eq!(confirm.mark, MenuMark::None);

    let in_recycle_bin = ExplorerView::delete_dropdown_rows(true, true, false);
    let MenuRow::Item(recycle) = &in_recycle_bin[0] else { panic!() };
    assert!(!recycle.enabled, "回收站里没有回收目标");
    let MenuRow::Item(confirm) = &in_recycle_bin[3] else { panic!() };
    assert_eq!(confirm.mark, MenuMark::Check);
}

/// Win10「重命名 ▾」：主体就地重命名，箭头菜单里给批量重命名。
#[test]
fn win10_rename_dropdown_holds_batch_rename() {
    let rows = ExplorerView::rename_dropdown_rows(false, true);
    assert_eq!(rows.len(), 2);
    let MenuRow::Item(rename) = &rows[0] else { panic!() };
    assert_eq!(rename.label, "重命名");
    assert_eq!(rename.command, Some(MenuCommand::Rename));
    assert!(!rename.enabled, "多选 / 不可写时主命令照样置灰");
    let MenuRow::Item(batch) = &rows[1] else { panic!() };
    assert_eq!(batch.label, "批量重命名");
    assert_eq!(
        batch.command,
        Some(MenuCommand::BarAction("batch_rename"))
    );
    assert!(batch.enabled);
}

/// Win10「更多 ▾」：Win11 命令栏 / 观感里的工具与组件，且查重入口不丢。
#[test]
fn win10_more_dropdown_lists_win11_only_tools_and_components() {
    use crate::menu::MenuMark;
    let rows = ExplorerView::more_dropdown_rows(true, false, true);
    let shown: Vec<(&str, bool)> = rows
        .iter()
        .map(|row| match row {
            MenuRow::Item(item) => (item.label.as_str(), item.enabled),
            MenuRow::Separator => ("—", true),
        })
        .collect();
    assert_eq!(
        shown,
        vec![
            ("查找重复文件", true),
            ("文件哈希", false),
            ("数据流", true),
            ("工作区", true),
            ("活动时间线", true),
            ("—", true),
            ("图库", true),
            ("紧凑视图", true),
            ("—", true),
            ("键盘快捷方式", true),
            ("设置", true),
        ]
    );
    let MenuRow::Item(compact) = &rows[7] else { panic!() };
    assert_eq!(compact.mark, MenuMark::Check);
    let MenuRow::Item(gallery) = &rows[6] else { panic!() };
    assert_eq!(gallery.command, Some(MenuCommand::BarAction("gallery")));
}

/// Win10 功能区的下拉交给系统弹出菜单：勾选 / 置灰 / 分隔线原样透传，不套 Win11 自绘样式。
#[test]
fn win10_ribbon_dropdowns_map_to_native_menu_entries() {
    use cabin_shell_win::PopupMenuEntry;

    let delete = ExplorerView::classic_menu_entries(&ExplorerView::delete_dropdown_rows(true, true, false));
    assert_eq!(
        delete,
        vec![
            PopupMenuEntry::Item {
                label: "回收".to_owned(),
                checked: false,
                enabled: false,
            },
            PopupMenuEntry::Item {
                label: "永久删除".to_owned(),
                checked: false,
                enabled: true,
            },
            PopupMenuEntry::Separator,
            PopupMenuEntry::Item {
                label: "显示回收确认".to_owned(),
                checked: true,
                enabled: true,
            },
        ]
    );

    let more = ExplorerView::classic_menu_entries(&ExplorerView::more_dropdown_rows(true, false, true));
    assert!(matches!(
        &more[0],
        PopupMenuEntry::Item { label, checked: false, enabled: true } if label == "查找重复文件"
    ));
    assert!(matches!(
        &more[1],
        PopupMenuEntry::Item { label, enabled: false, .. } if label == "文件哈希"
    ));
    assert!(matches!(&more[5], PopupMenuEntry::Separator));
    assert!(matches!(
        &more[7],
        PopupMenuEntry::Item { label, checked: true, enabled: true } if label == "紧凑视图"
    ));
}

/// 原生 24H2 主页固定三枚胶囊；账号共享数据未接入时「已共享」显示空态而不是隐藏入口。
#[test]
fn home_filters_keep_the_native_three_pills() {
    use super::view::home_filters;
    assert_eq!(
        home_filters(),
        &[
            HomeFilter::Recent,
            HomeFilter::Favorites,
            HomeFilter::Shared
        ]
    );
}

/// 固定到「开始」菜单只接受文件夹、程序与快捷方式；普通文件与目录外的项目不提供入口。
#[test]
fn start_menu_pin_accepts_only_folders_programs_and_shortcuts() {
    use super::tools::is_start_pinnable;
    assert!(is_start_pinnable(Path::new("C:/a/tool.exe"), false));
    assert!(is_start_pinnable(Path::new("C:/a/tool.lnk"), false));
    assert!(
        is_start_pinnable(Path::new("C:/a/docs"), true),
        "文件夹按 is_dir 判定，不看扩展名"
    );
    assert!(!is_start_pinnable(Path::new("C:/a/notes.txt"), false));
    assert!(!is_start_pinnable(Path::new("C:/a/pic.png"), false));
    assert!(!is_start_pinnable(Path::new("C:/a/noext"), false));
}
