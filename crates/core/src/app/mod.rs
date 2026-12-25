//! AppCore：把标签、选择、排序、设置缝成一个可测的门面。
//!
//! 视图层只跟这个类型打交道，不直接碰端口。这样 UI 换掉（Reactor → 裸 WinRT）时，
//! 这里一行都不用改。

use crate::i18n::{tr, tr_fill};
use std::collections::HashMap;
use std::sync::Arc;

use crate::clipboard::{ClipMode, ClipboardContent};
use crate::command::{CommandContext, CommandId, CommandState};
use crate::entry::{Entry, FileAttrs, FileTime};
use crate::folder_view::FolderView;
use crate::folder_kind::{FolderKind, is_application_name, is_picture_name};
use crate::id::EntryId;
use crate::preview::MediaKind;
use crate::reconcile::{name_eq, name_key, DeltaStats, SnapshotDelta};
use crate::selection::SelectionModel;
use crate::settings::Settings;
use crate::sort::{compare_entries, sort_entries, FolderOrder, NameOrder, NaturalOrder, SortSpec};
use crate::tab::{Tab, TabCloseScope, TabId, TabManager, TabStatus};
use crate::typeahead::{TypeAhead, find_prefix};
use crate::activity::ActivityLog;
use crate::undo::{UndoAction, UndoStack};
use crate::view_mode::{ThemeFamily, ViewMode};

/// 状态栏文案段落。大小保留字节数，由视图按当前显示格式转换。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusSegments {
    pub total: String,
    pub selected: Option<String>,
    pub size: Option<u64>,
}

/// 视图注入的列筛选谓词。
///
/// 分组桶的文案（「A - H」「昨天」「JPG 文件」）属于视图：它们依赖显示名规则、
/// 相对日期和中文标签。核心只认"这一项是否留下"，这样 `refilter` 仍是唯一的
/// 过滤入口，选择模型的下标不会与可见行错位。
pub trait EntryFilter: Send + Sync {
    fn matches(&self, entry: &Entry) -> bool;
}

const NETWORK_VIEW_KEY: &str = "shell:NetworkPlacesFolder";
/// 「此电脑」聚合页的视图档位单独记一条：原生默认平铺，而普通目录常是详细信息，
/// 从目录点进此电脑时不能把目录的档位带过来。
const THIS_PC_VIEW_KEY: &str = "shell:MyComputerFolder";

pub struct AppCore {
    pub tabs: TabManager,
    pub selection: SelectionModel,
    pub settings: Settings,
    /// 「剪切板里有什么」的语义副本。系统剪贴板由 `cabin-shell-win` 负责，
    /// 这里只服务于命令可用性与粘贴目标计算，两者在每次操作后同步。
    pub clipboard: Option<ClipboardContent>,
    /// Shell 已确认可以接收粘贴的虚拟目录。其他命令仍使用各自的权限判断。
    virtual_paste_target: Option<EntryId>,
    /// 已过滤 + 已排序的可见项。选择模型的索引指向这里。
    ///
    /// 用 `Arc<Entry>` 而不是 `Entry`：本层要同时持有"全量集合"与"可见集合"两份，
    /// `Entry` 刻意不实现 `Clone`（一项只应有一份），共享靠 `Arc`。
    entries: Arc<Vec<Arc<Entry>>>,
    /// 原始项（未过滤），保留以便切换"显示隐藏文件"时不用重扫目录。
    all_entries: Arc<Vec<Arc<Entry>>>,
    pub family: ThemeFamily,
    names: Box<dyn NameOrder>,
    /// 当前目录的上下文类型（普通 / 图片 / 回收站 / 此电脑）。随快照与标签切换重算，
    /// 避免 UI 每帧遍历全部项判断"是不是图片文件夹"。
    folder_kind: FolderKind,
    /// 可撤销操作栈（重命名 / 移动 / 复制）。删除不进栈，见 `undo` 模块说明。
    undo: UndoStack,
    /// 本应用自己发起的可撤销变更，按时间倒序（B7）。与撤销栈同源，但只增不改。
    pub activity: ActivityLog,
    /// 当前列里装的是搜索结果，而不是某个目录的快照。
    ///
    /// 默认顺序是**相关性**；用户点列头之后 `search_sorted` 置真，改由排序列决定顺序，
    /// 直到下一次全新搜索（`begin_search`）再回到相关性。
    searching: bool,
    /// 搜索结果是否已经由用户显式选择了排序列。
    search_sorted: bool,
    /// 上一份搜索结果之后属性回填改写过条目（替换了 `Arc<Entry>`）。
    ///
    /// 增量归并靠「旧快照的 `Arc` 是新快照的子序列」认出新命中；属性回填换了新 `Arc` 会
    /// 破坏这个前提，所以置真后下一份快照退回一次完整重建，随后清零。
    search_view_patched: bool,
    /// 列筛选（列头右侧箭头）。`None` 表示不过滤；由视图提供谓词，见 [`EntryFilter`]。
    filter: Option<Box<dyn EntryFilter>>,
    /// 即时筛选栏（B8）。`None` 表示没有筛选。
    ///
    /// 与 `filter` 分开保存：列筛选来自列头、即时筛选来自输入框，两者叠加生效；
    /// 即时筛选**之前**的可见项数，给筛选栏显示「命中 / 总数」。
    ///
    /// 键入定位的前缀缓冲（原生按首字母跳转）。
    type_ahead: TypeAhead,
    /// 可见集合的内容版本。每次 `entries` 被重建或清空都 +1。
    ///
    /// 视图层用它判断"行数据（名称 / 日期 / 大小 / 图标）还能不能复用"：
    /// 选中、悬停、改名这些只改外观的操作不碰它，所以不必每帧重新格式化全部行。
    entries_epoch: u64,
}

impl std::fmt::Debug for AppCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppCore")
            .field("tabs", &self.tabs)
            .field("selection", &self.selection)
            .field("entries", &self.entries.len())
            .field("family", &self.family)
            .finish_non_exhaustive()
    }
}

/// 回收站枚举不提供的基本属性。缺失字段不能抹掉先前已读到的值。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecycleDetails {
    pub size: Option<u64>,
    pub modified: Option<FileTime>,
    pub item_type: Option<Arc<str>>,
}

/// 一批属性回填：条目身份 + Shell 读到的展示文本与拍摄日期。
///
/// 用命名结构体而不是元组：属性列还会增加，调用点按字段写比数位置清楚。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryPropertyPatch {
    pub id: EntryId,
    pub tags: Option<Arc<str>>,
    pub authors: Option<Arc<str>>,
    pub title: Option<Arc<str>>,
    pub date_taken: FileTime,
    /// 星数（0 = 未评级）。
    pub rating: u8,
    pub copyright: Option<Arc<str>>,
    pub artist: Option<Arc<str>>,
    pub album: Option<Arc<str>>,
    /// 媒体时长（100ns）。0 = 没有该属性。
    pub duration: u64,
    /// 系统「备注」（`PKEY_Comment`）。
    pub comments: Option<Arc<str>>,
    /// 系统「主题」（`PKEY_Subject`）。
    pub subject: Option<Arc<str>>,
    /// 回收站项的原始位置（`System.Recycle.DeletedFrom`）。
    pub original_location: Option<Arc<str>>,
    /// 回收站项的删除时间（`System.Recycle.DateDeleted`）。
    pub date_deleted: FileTime,
    pub recycle: Option<RecycleDetails>,
    /// 追加属性列的展示文本与排序键（见 `Entry::extras`）。
    pub extras: Vec<(crate::settings::ColumnId, crate::columns::ExtraValue)>,
    pub sharing: crate::entry::SharingInfo,
}

impl AppCore {
    pub fn new(family: ThemeFamily, settings: Settings) -> Self {
        Self {
            tabs: TabManager::new(),
            selection: SelectionModel::new(),
            settings,
            clipboard: None,
            virtual_paste_target: None,
            entries: Arc::default(),
            all_entries: Arc::default(),
            family,
            names: Box::new(NaturalOrder),
            folder_kind: FolderKind::Files,
            undo: UndoStack::new(),
            activity: ActivityLog::new(),
            searching: false,
            search_sorted: false,
            search_view_patched: false,
            filter: None,
            type_ahead: TypeAhead::new(),
            entries_epoch: 0,
        }
    }

    /// 可见集合的内容版本。只随 `entries` 重建 / 清空变化，见 [`Self::entries_epoch`]。
    pub fn entries_epoch(&self) -> u64 {
        self.entries_epoch
    }

    /// 注入平台提供的名称比较器（Windows 上是 `StrCmpLogicalW`）。
    pub fn with_name_order(mut self, order: Box<dyn NameOrder>) -> Self {
        self.names = order;
        self
    }

    pub fn visible_entries(&self) -> &[Arc<Entry>] {
        &self.entries
    }

    /// 共享当前结果顺序，让虚拟视图的行模板只在行进入视口时读取元数据。
    pub fn visible_entries_snapshot(&self) -> Arc<Vec<Arc<Entry>>> {
        Arc::clone(&self.entries)
    }

    pub fn entry(&self, index: usize) -> Option<&Entry> {
        self.entries.get(index).map(Arc::as_ref)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

mod clipboard;
mod layout;
mod search;
mod selection;
mod snapshot;
mod state;
mod tabs;
mod undo;

/// 便捷构造：某属性的项目是否应当显示。
pub fn is_visible(attrs: FileAttrs, settings: &Settings) -> bool {
    settings.is_entry_visible(attrs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::FileTime;
    use std::path::Path;

    fn make(name: &str, is_dir: bool, hidden: bool) -> Entry {
        let attrs = if is_dir {
            FileAttrs(FileAttrs::DIRECTORY.0 | if hidden { FileAttrs::HIDDEN.0 } else { 0 })
        } else if hidden {
            FileAttrs::HIDDEN
        } else {
            FileAttrs::default()
        };
        let mut entry = Entry::new(
            EntryId::from_path(Path::new(name)),
            name,
            Arc::new(EntryId::from_path(Path::new("C:/"))),
            attrs,
        );
        entry.mtime = FileTime(0);
        entry
    }

    fn core() -> AppCore {
        let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
        core.open_tab(
            EntryId::from_path(Path::new("C:/test")),
            "test",
        );
        core
    }

    /// 文件夹与文件的相对位置是全局开关：标签上的排序副本（图库会写成「混合」）不能把它带跑。
    #[test]
    fn folders_first_follows_the_global_toggle_not_the_tab_view() {
        use crate::sort::{FolderOrder, SortDirection, SortKey};

        let mut core = core();
        assert_eq!(core.settings.folder_order, FolderOrder::FoldersFirst);
        // 图库进入时会把当前标签的排序改成「拍摄日期降序、文件与文件夹混排」。
        core.tabs.active_mut().unwrap().view.sort = SortSpec {
            key: SortKey::DateTaken,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::Mixed,
        };
        assert_eq!(
            core.sort_spec().folder_order,
            FolderOrder::FoldersFirst,
            "标签上的副本不能关掉全局的文件夹优先"
        );

        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("b_folder", true, false),
            make("c.txt", false, false),
        ]);
        let names: Vec<_> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name().to_string())
            .collect();
        assert_eq!(names, ["b_folder", "a.txt", "c.txt"]);

        // 设置里切到「混合」后立刻生效，不必重启。
        core.settings.folder_order = FolderOrder::Mixed;
        core.refilter();
        let names: Vec<_> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name().to_string())
            .collect();
        assert_eq!(names, ["a.txt", "b_folder", "c.txt"]);

        // 再切到「文件优先」：文件整组在前，文件夹落到最后。
        core.settings.folder_order = FolderOrder::FilesFirst;
        core.refilter();
        let names: Vec<_> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name().to_string())
            .collect();
        assert_eq!(names, ["a.txt", "c.txt", "b_folder"]);
    }

    #[test]
    fn network_view_does_not_leak_into_server_or_local_folders() {
        use crate::sort::SortKey;
        let mut core = core();
        core.set_group_by(Some(SortKey::Size));
        core.set_view_mode(ViewMode::List);
        core.toggle_sort(SortKey::DateModified);
        let previous = core.sort_spec();
        core.tabs.active_mut().unwrap().navigate(EntryId::Network, "网络");
        assert_eq!(core.view_mode(), ViewMode::Tiles);
        assert_eq!(core.group_by(), Some(SortKey::Type));
        assert_eq!(core.sort_spec().key, SortKey::Name);
        core.set_view_mode(ViewMode::Details);
        core.set_group_by(None);
        core.toggle_sort(SortKey::Name);
        let network_sort = core.sort_spec();
        core.tabs.active_mut().unwrap().navigate(EntryId::from(Path::new(r"\\server")), "server");
        assert_eq!(core.view_mode(), ViewMode::List);
        assert_eq!(core.group_by(), Some(SortKey::Size));
        assert_eq!(core.sort_spec(), previous);
        core.tabs.active_mut().unwrap().go_back();
        assert_eq!(core.view_mode(), ViewMode::Details);
        assert_eq!(core.group_by(), None);
        assert_eq!(core.sort_spec(), network_sort);
    }

    #[test]
    fn this_pc_view_defaults_to_tiles_and_does_not_follow_folders() {
        let mut core = core();
        // 普通目录先选列表；切到此电脑应回到自己的平铺默认档，而不是跟着目录走。
        core.set_view_mode(ViewMode::List);
        core.tabs.active_mut().unwrap().navigate(EntryId::ThisPc, "此电脑");
        assert_eq!(core.view_mode(), ViewMode::Tiles);
        // 在此电脑里改档位后记住，离开再回来仍是它。
        core.set_view_mode(ViewMode::Details);
        assert_eq!(core.view_mode(), ViewMode::Details);
        core.tabs.active_mut().unwrap().navigate(EntryId::from(Path::new(r"C:\")), "C:");
        assert_eq!(core.view_mode(), ViewMode::List);
        core.tabs.active_mut().unwrap().go_back();
        assert_eq!(core.view_mode(), ViewMode::Details);
    }

    #[test]
    fn network_names_sort_literally_and_keep_shell_identity() {
        let mut core = core();
        core.open_tab(EntryId::Network, "网络");
        let devices = ["PC-2F", "pc-23", "PC-10"].into_iter().enumerate().map(|(i, name)| {
            Entry::new(
                EntryId::from_pidl(crate::Pidl::from_bytes(vec![3, 0, i as u8, 0, 0])),
                name, Arc::new(EntryId::Network), FileAttrs::DIRECTORY,
            ).with_network_device(crate::entry::NetworkDevice {
                category: "计算机".into(), server: Some(name.into()), webpage: None,
            })
        });
        core.apply_snapshot(devices.collect());
        let entries = core.visible_entries();
        assert_eq!(entries.iter().map(|entry| entry.name()).collect::<Vec<_>>(), ["PC-10", "pc-23", "PC-2F"]);
        assert_eq!(entries[0].navigation_target(), EntryId::from(Path::new(r"\\PC-10")));
        assert!(matches!(entries[0].id, EntryId::Pidl(_)));
        assert_eq!(entries[0].icon_key, entries[1].icon_key);
        assert_ne!(entries[0].icon_key, crate::IconKey::folder());
    }

    #[test]
    fn appearance_switch_updates_tab_commands_and_view_mode() {
        let mut core = core();
        core.family = ThemeFamily::Win10;
        core.set_view_mode(ViewMode::Content);
        assert_eq!(core.view_mode(), ViewMode::Content);
        assert!(!core.command_state(CommandId::NewTab).visible);

        core.family = ThemeFamily::Win11;
        // 26300 起 Win11 的查看菜单也有「内容」，切观感不再退回详细信息。
        assert_eq!(core.view_mode(), ViewMode::Content);
        assert!(core.command_state(CommandId::NewTab).visible);

        core.family = ThemeFamily::Win10;
        assert_eq!(core.view_mode(), ViewMode::Content);
    }

    #[test]
    fn appending_a_gallery_batch_keeps_selection_and_sorting() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("b.txt", false, false),
            make("d.txt", false, false),
        ]);
        let selected = core
            .visible_entries()
            .iter()
            .position(|entry| entry.name() == "b.txt")
            .expect("b.txt 可见");
        core.selection.set_single(selected);

        assert_eq!(
            core.append_snapshot(vec![
                make("c.txt", false, false),
                make("a.txt", false, false),
            ]),
            2
        );

        let names: Vec<String> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name().to_string())
            .collect();
        assert_eq!(names, ["a.txt", "b.txt", "c.txt", "d.txt"]);
        let focused = core
            .selection
            .primary()
            .and_then(|index| core.visible_entries().get(index))
            .map(|entry| entry.name().to_string());
        assert_eq!(focused.as_deref(), Some("b.txt"), "追加后选择仍应跟着原条目");
    }

    #[test]
    fn property_patch_resorts_by_tags_and_keeps_selection() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false), make("b.txt", false, false)]);
        core.toggle_sort(crate::sort::SortKey::Tags);
        let a = core
            .all_entries()
            .iter()
            .find(|entry| entry.name() == "a.txt")
            .map(|entry| entry.id.clone())
            .expect("a.txt");
        let b = core
            .all_entries()
            .iter()
            .find(|entry| entry.name() == "b.txt")
            .map(|entry| entry.id.clone())
            .expect("b.txt");
        let selected = core
            .visible_entries()
            .iter()
            .position(|entry| entry.name() == "a.txt")
            .expect("a.txt 可见");
        core.selection.set_single(selected);

        assert!(core.apply_entry_properties(&[
            EntryPropertyPatch {
                id: b.clone(),
                tags: Some(Arc::from("报告")),
                authors: None,
                title: None,
                date_taken: FileTime::ZERO,
                rating: 0,
                copyright: None,
                artist: None,
                album: None,
                duration: 0,
                comments: None,
                subject: None,
                original_location: None,
                date_deleted: FileTime::ZERO,
                recycle: None,
                extras: Vec::new(),
                sharing: Default::default(),
            },
            EntryPropertyPatch {
                id: a.clone(),
                tags: Some(Arc::from("演示")),
                authors: Some(Arc::from("张三")),
                title: Some(Arc::from("季度总结")),
                date_taken: FileTime::ZERO,
                rating: 0,
                copyright: None,
                artist: None,
                album: None,
                duration: 0,
                comments: None,
                subject: None,
                original_location: None,
                date_deleted: FileTime::ZERO,
                recycle: None,
                extras: Vec::new(),
                sharing: Default::default(),
            },
        ]));
        let names: Vec<&str> = core.visible_entries().iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec!["b.txt", "a.txt"], "报告 < 演示");
        let selected = core
            .selection
            .iter()
            .next()
            .and_then(|index| core.visible_entries().get(index))
            .map(|entry| entry.name());
        assert_eq!(selected, Some("a.txt"), "回填后仍选中同一项");

        // 值没变时不重复报告变化，避免无谓重建。
        assert!(!core.apply_entry_properties(&[
            EntryPropertyPatch {
                id: b,
                tags: Some(Arc::from("报告")),
                authors: None,
                title: None,
                date_taken: FileTime::ZERO,
                rating: 0,
                copyright: None,
                artist: None,
                album: None,
                duration: 0,
                comments: None,
                subject: None,
                original_location: None,
                date_deleted: FileTime::ZERO,
                recycle: None,
                extras: Vec::new(),
                sharing: Default::default(),
            },
            EntryPropertyPatch {
                id: a,
                tags: Some(Arc::from("演示")),
                authors: Some(Arc::from("张三")),
                title: Some(Arc::from("季度总结")),
                date_taken: FileTime::ZERO,
                rating: 0,
                copyright: None,
                artist: None,
                album: None,
                duration: 0,
                comments: None,
                subject: None,
                original_location: None,
                date_deleted: FileTime::ZERO,
                recycle: None,
                extras: Vec::new(),
                sharing: Default::default(),
            },
        ]));
    }

    #[test]
    fn switching_tabs_remembers_the_selection_by_identity() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("b.txt", false, false),
        ]);
        core.selection.set_single(1);
        // 新标签抢走活动态：旧标签必须记住 b.txt，新标签从空选择开始。
        core.open_tab(EntryId::from_path(Path::new("C:/other")), "other");
        assert!(
            core.remembered_selection().is_empty(),
            "刚打开的标签不该继承上一个标签的选择"
        );
        let first = core.tabs.tabs()[0].id.clone();
        let index = core
            .tabs
            .tabs()
            .iter()
            .position(|tab| tab.id == first)
            .expect("第一个标签还在");
        core.switch_tab(index);
        let remembered = core.remembered_selection();
        assert_eq!(remembered.len(), 1, "切回来应当还原一个选择");
        assert_eq!(
            remembered[0].as_path().and_then(Path::to_str),
            Some("b.txt"),
            "按身份记，而不是行号"
        );
    }

    #[test]
    fn switching_out_before_directory_load_keeps_the_remembered_selection() {
        let mut core = core();
        let entry = make("choose.txt", false, false);
        let id = entry.id.clone();
        core.apply_snapshot(vec![entry]);
        core.selection.set_single(0);
        core.open_tab(EntryId::from_path(Path::new("C:/other")), "other");
        core.switch_tab(0).unwrap();
        core.begin_directory_load(false);
        core.switch_tab(1).unwrap();
        core.switch_tab(0).unwrap();
        assert_eq!(core.remembered_selection(), vec![id]);
    }

    #[test]
    fn duplicating_a_background_tab_uses_its_location_and_opens_next_to_it() {
        let mut core = core();
        let source = core.tabs.active_id().expect("存在源标签");
        let location = EntryId::ThisPc;
        let tab = core.tabs.get_mut(&source).expect("存在源标签");
        tab.navigate(location.clone(), "此电脑");
        tab.view.mode = ViewMode::List;
        tab.view.sort.key = crate::sort::SortKey::Size;
        let old_active = core.open_tab(EntryId::Home, "主页");
        core.apply_snapshot(vec![make("selected.txt", false, false)]);
        core.selection.set_single(0);
        let selected = core.selected_ids();

        assert_eq!(core.duplicate_tab(&source), Some(location.clone()));

        let tabs = core.tabs.tabs();
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[0].id, source);
        assert!(tabs[0].history.can_go_back());
        let duplicate = &tabs[1];
        assert_ne!(duplicate.id, source);
        assert_eq!(core.tabs.active_id(), Some(duplicate.id.clone()));
        assert_eq!(duplicate.location, location);
        assert_eq!(duplicate.title, "此电脑");
        assert_eq!(duplicate.view.mode, ViewMode::List);
        assert_eq!(duplicate.view.sort.key, crate::sort::SortKey::Size);
        assert!(!duplicate.history.can_go_back());
        assert!(duplicate.selection.is_empty());
        assert_eq!(tabs[2].id, old_active);
        assert_eq!(tabs[2].selection, selected);
        assert!(core.is_empty());
    }

    #[test]
    fn transferred_tab_keeps_history_view_and_live_selection_under_a_new_id() {
        let mut source = core();
        let b = EntryId::from_path(Path::new("C:/b"));
        let c = EntryId::from_path(Path::new("C:/c"));
        let moved = source.open_tab(EntryId::ThisPc, "此电脑");
        let tab = source.tabs.get_mut(&moved).expect("拖出的标签存在");
        tab.navigate(b.clone(), "b");
        tab.navigate(c.clone(), "c");
        assert_eq!(tab.go_back(), Some(&b));
        tab.title = "b".to_string();
        tab.view.mode = ViewMode::List;
        tab.view.sort.key = crate::sort::SortKey::Size;
        tab.view.scroll_offset = [12.0, 42.0];
        source.apply_snapshot(vec![make("selected.txt", false, false)]);
        source.selection.set_single(0);

        let mut destination = core();
        let existing = destination.open_tab(EntryId::ThisPc, "此电脑");
        assert_eq!(existing, moved, "不同窗口最初可能使用同一个标签身份");
        let transfer = source.tab_for_transfer(&moved).expect("可读取标签状态");
        assert_eq!(source.tabs.active_id(), Some(moved.clone()));
        let received = destination.attach_tab(transfer);
        assert_ne!(existing, received);
        assert_eq!(destination.tabs.active_id(), Some(received.clone()));
        let tab = destination.tabs.get(&received).expect("已接收标签");
        assert_eq!(tab.location, b);
        assert_eq!(tab.title, "b");
        assert_eq!(tab.history.visited(2), vec![&EntryId::ThisPc, &c]);
        assert_eq!(tab.view.mode, ViewMode::List);
        assert_eq!(tab.view.sort.key, crate::sort::SortKey::Size);
        assert_eq!(tab.view.scroll_offset, [12.0, 42.0]);
        assert_eq!(tab.selection, source.selected_ids());
        let next = destination.open_tab(EntryId::ThisPc, "此电脑");
        assert_ne!(next, received);
    }

    #[test]
    fn receiving_a_tab_inserts_at_the_drop_point_and_remembers_the_destination_selection() {
        let source = core();
        let source_id = source.tabs.active_id().expect("存在来源标签");
        let tab = source.tab_for_transfer(&source_id).expect("可以转移来源标签");
        let mut destination = core();
        let left = destination.tabs.active_id().expect("存在左侧标签");
        let right = destination.open_tab(EntryId::Home, "主页");
        destination.apply_snapshot(vec![make("kept.txt", false, false)]);
        destination.selection.set_single(0);
        let selected = destination.selected_ids();

        let imported = destination.attach_tab_at(tab, 1);
        let order: Vec<_> = destination.tabs.tabs().iter().map(|tab| &tab.id).collect();
        assert_eq!(order, [&left, &imported, &right]);
        assert_eq!(destination.tabs.active_id(), Some(imported));
        assert_eq!(destination.tabs.get(&right).expect("保留原标签").selection, selected);
        assert_eq!(source.tabs.active_id(), Some(source_id));
    }

    #[test]
    fn removing_transferred_tabs_keeps_the_closed_stack_and_selects_the_neighbour() {
        let mut source = core();
        let left = source.tabs.active_id().expect("左侧标签存在");
        let closed = source.open_tab(EntryId::ThisPc, "已关闭");
        source.tabs.close(&closed);
        let moved = source.open_tab(EntryId::ThisPc, "拖出的标签");
        source.apply_snapshot(vec![make("remembered.txt", false, false)]);
        source.selection.set_single(0);
        let selection = source.selected_ids();
        let right = source.open_tab(EntryId::ThisPc, "右侧标签");
        assert!(source.switch_tab(1).is_some());
        source.begin_directory_load(false);
        let transfer = source.tab_for_transfer(&moved).expect("加载中的标签可拖出");
        assert_eq!(transfer.selection, selection);

        assert!(source.remove_transferred_tab(&moved));
        assert_eq!(source.tabs.active_id(), Some(right.clone()));
        assert!(!source.remove_transferred_tab(&moved));
        assert!(source.remove_transferred_tab(&right));
        assert_eq!(source.tabs.active_id(), Some(left.clone()));
        assert!(source.remove_transferred_tab(&left));
        assert!(source.tabs.active().is_none());
        assert!(source.tabs.is_empty());
        assert_eq!(source.tabs.closed_count(), 1);
        source.tabs.reopen_last().expect("仍可恢复原来的关闭记录");
        assert_eq!(source.tabs.active().map(|tab| tab.title.as_str()), Some("已关闭"));
    }

    #[test]
    fn hidden_entries_are_filtered_by_default() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("secret.txt", false, true),
            make("folder", true, false),
        ]);
        assert_eq!(core.visible_entries().len(), 2);
    }

    #[test]
    fn index_of_name_finds_the_new_item_ignoring_case() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("New folder", true, false),
            make("a.txt", false, false),
        ]);
        assert_eq!(core.index_of_name("new FOLDER"), Some(0));
        assert_eq!(core.index_of_name("a.txt"), Some(1));
        assert_eq!(core.index_of_name("missing"), None);
    }

    #[test]
    fn type_ahead_jumps_by_prefix_and_cycles_on_repeat() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("alpha.txt", false, false),
            make("beta.txt", false, false),
            make("bravo.txt", false, false),
        ]);

        // 第一次敲 b：跳到第一个 b 开头（beta）。
        assert!(core.type_ahead_push('b'));
        assert_eq!(core.selection.focus(), Some(1));
        // 再敲 b：同一个字符重复 = 循环到下一个 b（bravo）。
        assert!(core.type_ahead_push('b'));
        assert_eq!(core.selection.focus(), Some(2));
        // 循环回头。
        assert!(core.type_ahead_push('b'));
        assert_eq!(core.selection.focus(), Some(1));

        // 换前缀：从当前项开始找。
        core.type_ahead_reset();
        assert!(core.type_ahead_push('a'));
        assert_eq!(core.selection.focus(), Some(0));
        assert!(core.type_ahead_push('l'));
        assert_eq!(core.selection.focus(), Some(0), "al 仍然命中 alpha");

        // 没有匹配：选择不动，前缀留着让用户继续拼。
        core.type_ahead_reset();
        assert!(!core.type_ahead_push('z'));
        assert_eq!(core.selection.focus(), Some(0));
    }

    #[test]
    fn showing_hidden_reveals_them_without_rescan() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("secret.txt", false, true),
        ]);
        assert_eq!(core.visible_entries().len(), 1);
        core.settings.show_hidden = true;
        core.refilter();
        assert_eq!(core.visible_entries().len(), 2);
    }

    #[test]
    fn entry_filter_narrows_the_visible_set_and_clears_selection() {
        struct OnlyText;
        impl EntryFilter for OnlyText {
            fn matches(&self, entry: &Entry) -> bool {
                entry.name().ends_with(".txt")
            }
        }

        let mut core = core();
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("b.rs", false, false),
            make("c.txt", false, false),
        ]);
        core.selection.set_single(1);
        core.set_entry_filter(Some(Box::new(OnlyText)));
        let names: Vec<&str> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name())
            .collect();
        assert_eq!(names, vec!["a.txt", "c.txt"]);
        assert!(core.selection.is_empty(), "筛选后旧下标必须清掉");
        assert_eq!(core.all_entries().len(), 3, "原始集合仍完整");

        // 刷新目录不会偷偷把筛选丢掉：它和可见性过滤一样是 `refilter` 的一部分。
        core.refilter();
        assert_eq!(core.visible_entries().len(), 2);

        core.set_entry_filter(None);
        assert_eq!(core.visible_entries().len(), 3);
    }

    #[test]
    fn clearing_a_filter_restores_search_results_in_place() {
        struct OnlyText;
        impl EntryFilter for OnlyText {
            fn matches(&self, entry: &Entry) -> bool {
                entry.name().ends_with(".txt")
            }
        }

        let mut core = core();
        core.apply_search_results(vec![
            Arc::new(make("zeta.txt", false, false)),
            Arc::new(make("beta.rs", false, false)),
            Arc::new(make("alpha.txt", false, false)),
        ]);
        core.set_entry_filter(Some(Box::new(OnlyText)));
        let names = |core: &AppCore| -> Vec<String> {
            core.visible_entries()
                .iter()
                .map(|entry| entry.name().to_string())
                .collect()
        };
        assert_eq!(names(&core), vec!["zeta.txt", "alpha.txt"]);

        // 取消筛选要放回命中，且不能把相关性顺序改成名字顺序。
        core.set_entry_filter(None);
        assert_eq!(names(&core), vec!["zeta.txt", "beta.rs", "alpha.txt"]);
    }

    #[test]
    fn folders_sort_first_and_names_are_natural() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("file10.txt", false, false),
            make("file2.txt", false, false),
            make("zeta", true, false),
        ]);
        let names: Vec<&str> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name())
            .collect();
        assert_eq!(names, vec!["zeta", "file2.txt", "file10.txt"]);
    }

    #[test]
    fn selection_is_clamped_after_directory_shrinks() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a", false, false),
            make("b", false, false),
            make("c", false, false),
        ]);
        core.selection.select_all(3);
        core.apply_snapshot(vec![make("a", false, false)]);
        assert_eq!(core.selection.len(), 1);
    }

    #[test]
    fn directory_load_only_keeps_items_and_selection_for_the_same_location() {
        let mut core = core();
        core.apply_snapshot(vec![make("report.txt", false, false)]);
        core.selection.set_single(0);
        let previous_epoch = core.entries_epoch();

        core.begin_directory_load(true);
        assert_eq!(core.all_entries().len(), 1);
        assert_eq!(core.selection.primary(), Some(0));
        assert_eq!(core.entries_epoch(), previous_epoch);

        core.begin_directory_load(false);
        assert!(core.all_entries().is_empty());
        assert!(core.visible_entries().is_empty());
        assert_eq!(core.selection.primary(), None);
        assert_ne!(core.entries_epoch(), previous_epoch);
        assert!(matches!(core.tabs.active().map(|tab| &tab.status), Some(TabStatus::Loading)));
    }

    #[test]
    fn status_segments_keep_total_and_add_selection_details() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a", false, false).with_size(100),
            make("b", false, false).with_size(200),
        ]);
        assert_eq!(
            core.status_segments(),
            StatusSegments {
                total: "2 个项目".to_string(),
                selected: None,
                size: None,
            }
        );

        core.selection.set_single(0);
        assert_eq!(
            core.status_segments(),
            StatusSegments {
                total: "2 个项目".to_string(),
                selected: Some("选中 1 个项目".to_string()),
                size: Some(100),
            }
        );

        core.selection.select_all(2);
        assert_eq!(
            core.status_segments(),
            StatusSegments {
                total: "2 个项目".to_string(),
                selected: Some("已选择 2 个项目".to_string()),
                size: Some(300),
            }
        );
    }

    #[test]
    fn status_size_appears_only_for_file_only_selection_including_zero_bytes() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("folder", true, false).with_size(999),
            make("empty", false, false),
        ]);
        core.selection.set_single(0);
        assert_eq!(core.status_segments().size, None);

        core.selection.set_single(1);
        assert_eq!(core.status_segments().size, Some(0));

        core.selection.select_all(2);
        assert_eq!(core.status_segments().size, None);
    }

    #[test]
    fn command_state_follows_selection() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false)]);
        assert!(!core.command_state(CommandId::Rename).enabled);
        core.selection.set_single(0);
        assert!(core.command_state(CommandId::Rename).enabled);
    }

    #[test]
    fn recycle_restore_all_includes_filtered_items_but_never_search_hits() {
        struct OnlyA;
        impl EntryFilter for OnlyA {
            fn matches(&self, entry: &Entry) -> bool {
                entry.name() == "a"
            }
        }
        let mut core = core();
        core.open_tab(EntryId::RecycleBin, "回收站");
        let a = make("a", false, false);
        let b = make("b", false, false);
        let id = a.id.clone();
        core.apply_snapshot(vec![a, b]);
        core.set_entry_filter(Some(Box::new(OnlyA)));
        assert!(core.recycle_restore_targets(false).is_empty());
        core.selection.set_single(0);
        assert_eq!(core.recycle_restore_targets(false), [id]);
        assert_eq!(core.recycle_restore_targets(true).len(), 2);
        core.begin_search();
        assert!(core.recycle_restore_targets(true).is_empty());
    }

    #[test]
    fn recycle_properties_fill_numeric_columns_and_keep_selection_after_resort() {
        let mut core = core();
        core.open_tab(EntryId::RecycleBin, "回收站");
        let mut a = make("a", false, false);
        a.parent = Arc::new(EntryId::RecycleBin);
        let id = a.id.clone();
        core.apply_snapshot(vec![a, make("b", false, false)]);
        core.selection.set_single(0);
        core.toggle_sort(crate::sort::SortKey::Size);
        let mut patch = EntryPropertyPatch {
            id: id.clone(),
            tags: None,
            authors: None,
            title: None,
            date_taken: FileTime::ZERO,
            rating: 0,
            copyright: None,
            artist: None,
            album: None,
            duration: 0,
            comments: None,
            subject: None,
            original_location: Some(Arc::from("C:\\temp")),
            date_deleted: FileTime(400),
            recycle: Some(RecycleDetails {
                size: Some(2049),
                modified: Some(FileTime(300)),
                item_type: Some(Arc::from("文本文档")),
            }),
            extras: Vec::new(),
            sharing: Default::default(),
        };
        assert!(core.apply_entry_properties(std::slice::from_ref(&patch)));
        assert_eq!(core.selected_ids(), [id]);
        let entry = core.single_selected().expect("保留所选项");
        assert_eq!(entry.size, 2049);
        assert_eq!(entry.mtime, FileTime(300));
        assert_eq!(entry.shell_type.as_deref(), Some("文本文档"));
        assert_eq!(entry.date_deleted, FileTime(400));
        patch.recycle = Some(RecycleDetails::default());
        assert!(!core.apply_entry_properties(&[patch]));
    }

    /// 回收站不是可写位置，但「删除」在那里是永久删除：命令状态必须放行这一条。
    #[test]
    fn recycle_bin_enables_delete_but_not_new_or_cut() {
        let mut core = core();
        core.open_tab(EntryId::RecycleBin, "回收站");
        core.apply_snapshot(vec![make("a.txt", false, false)]);
        core.selection.set_single(0);
        assert_eq!(core.folder_kind(), FolderKind::RecycleBin);
        assert!(
            core.command_state(CommandId::Delete).enabled,
            "回收站里删除是永久删除，仍应可用"
        );
        assert!(!core.command_state(CommandId::NewFolder).enabled);
        assert!(!core.command_state(CommandId::Cut).enabled);
    }

    /// 压缩包 / MTP / 库这类 PIDL 位置：删除与剪切走 Shell，新建 / 改名没有可用通路。
    #[test]
    fn virtual_pidl_location_allows_delete_and_cut() {
        let mut core = core();
        let pidl = EntryId::from_pidl(crate::id::Pidl::from_bytes([0u8, 0, 0, 0].as_slice()));
        core.open_tab(pidl, "压缩包");
        core.apply_snapshot(vec![make("a.txt", false, false)]);
        core.selection.set_single(0);
        assert!(
            core.command_state(CommandId::Delete).enabled,
            "压缩包内删除走 Shell 的 IFileOperation，应当可用"
        );
        assert!(
            core.command_state(CommandId::Cut).enabled,
            "剪切后粘到别处等于把条目移出压缩包"
        );
        assert!(!core.command_state(CommandId::NewFolder).enabled);
        assert!(!core.command_state(CommandId::Rename).enabled);
    }

    #[test]
    fn gallery_is_virtual_so_new_and_paste_are_disabled() {
        let mut core = core();
        core.open_tab(EntryId::Gallery, "图库");
        assert_eq!(core.folder_kind(), FolderKind::Gallery);
        assert!(
            !core.command_state(CommandId::NewFolder).enabled,
            "图库没有可写入的目录，不能新建文件夹"
        );
        core.set_clipboard(
            ClipMode::Copy,
            vec![EntryId::from_path(std::path::Path::new("C:/a.txt"))],
        );
        assert!(
            !core.command_state(CommandId::Paste).enabled,
            "图库不是 Shell 文件夹，粘贴没有落点"
        );
    }

    #[test]
    fn paste_is_enabled_when_core_clipboard_has_files() {
        let mut core = core();
        assert!(!core.command_state(CommandId::Paste).enabled);
        let id = EntryId::from_path(std::path::Path::new("C:/test/a.txt"));
        core.set_clipboard(crate::clipboard::ClipMode::Copy, vec![id]);
        assert!(core.command_state(CommandId::Paste).enabled);
    }

    #[test]
    fn shell_can_enable_paste_for_only_the_confirmed_virtual_location() {
        let mut core = core();
        let target = EntryId::from_pidl(crate::id::Pidl::from_bytes([0u8, 0].as_slice()));
        core.open_tab(target.clone(), "可接收文件的 Shell 位置");
        core.set_clipboard(ClipMode::Copy, vec![EntryId::from(std::path::Path::new("C:/a.txt"))]);

        assert!(!core.command_state(CommandId::Paste).enabled);
        core.set_virtual_paste_target(Some(target));
        assert!(core.command_state(CommandId::Paste).enabled);
        assert!(!core.command_state(CommandId::NewFolder).enabled);

        core.open_tab(EntryId::Home, "主页");
        assert!(!core.command_state(CommandId::Paste).enabled);
    }

    #[test]
    fn rename_duplicate_check_ignores_the_item_itself() {
        let mut core = core();
        core.apply_snapshot(vec![make("alpha.txt", false, false), make("beta.txt", false, false)]);
        let alpha = core.entry(0).unwrap().id.clone();
        // 自己的名字不算冲突（只改大小写也要能提交）
        assert!(!core.has_other_name("ALPHA.TXT", &alpha));
        // 别人的名字算冲突
        assert!(core.has_other_name("beta.txt", &alpha));
    }

    #[test]
    fn closing_background_tab_keeps_active_entries() {
        let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
        core.open_tab(EntryId::from_path(Path::new("C:/a")), "a");
        core.open_tab(EntryId::from_path(Path::new("C:/b")), "b");
        core.apply_snapshot(vec![make("x", false, false)]);
        assert_eq!(core.len(), 1);

        // 关掉后台的 a：活动标签 b 的列表不能被清空
        assert!(core.close_tab(0).is_some());
        assert_eq!(core.len(), 1, "关后台标签不该清空活动标签的内容");
        assert_eq!(core.tabs.len(), 1);
    }

    #[test]
    fn closing_tab_groups_keeps_surviving_selection_until_active_tab_is_closed() {
        let mut core = core();
        let left = core.tabs.active_id().expect("存在左侧标签");
        let anchor = core.tabs.open_background(EntryId::Home, "主页");
        let near = core.tabs.open_background(EntryId::ThisPc, "前一标签");
        let far = core.tabs.open_background(EntryId::ThisPc, "末尾标签");
        core.apply_snapshot(vec![make("selected.txt", false, false)]);
        core.selection.set_single(0);
        let selected = core.selected_ids();

        assert!(core.close_tab_group(&anchor, TabCloseScope::Right));
        assert_eq!(core.tabs.len(), 2);
        assert_eq!(core.tabs.active_id(), Some(left));
        assert_eq!(core.selected_ids(), selected);
        assert_eq!(core.tabs.closed_count(), 2);
        assert!(!core.close_tab_group(&near, TabCloseScope::Others));
        assert!(!core.close_tab_group(&anchor, TabCloseScope::Right));

        let reopened = core.tabs.reopen_last().expect("可以恢复靠左的关闭项");
        assert_eq!(
            core.tabs.get(&reopened).map(|tab| tab.title.as_str()),
            Some("前一标签")
        );
        assert_ne!(reopened, near);
        core.apply_snapshot(vec![make("other.txt", false, false)]);
        core.selection.set_single(0);
        assert!(core.close_tab_group(&anchor, TabCloseScope::Others));
        assert_eq!(core.tabs.len(), 1);
        assert_eq!(core.tabs.active_id(), Some(anchor));
        assert!(core.tabs.get(&far).is_none());
        assert!(core.is_empty());
        assert!(core.selected_ids().is_empty());
    }

    #[test]
    fn folder_kind_follows_snapshot_contents() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a.jpg", false, false),
            make("b.png", false, false),
            make("sub", true, false),
            // 图片目录常带 desktop.ini；隐藏项不参与判定。
            make("desktop.ini", false, true),
        ]);
        assert_eq!(core.folder_kind(), FolderKind::Pictures);

        // 混进一个文本文件就不再是图片文件夹
        core.apply_snapshot(vec![make("a.jpg", false, false), make("notes.txt", false, false)]);
        assert_eq!(core.folder_kind(), FolderKind::Files);

        // 图片占多数时仍按图片文件夹处理（截图目录常带 README.md）。
        core.apply_snapshot(vec![
            make("a.jpg", false, false),
            make("b.png", false, false),
            make("README.md", false, false),
        ]);
        assert_eq!(core.folder_kind(), FolderKind::Pictures);
    }

    #[test]
    fn selection_is_applications_only_when_every_selected_item_is_a_program() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("run.bat", false, false),
            make("setup.exe", false, false),
            make("deploy.ps1", false, false),
            make("notes.txt", false, false),
            make("tool.lnk", false, false),
            make("apps", true, false),
        ]);
        assert!(!core.selection_is_applications());

        let bat = core.index_of_name("run.bat").unwrap();
        let exe = core.index_of_name("setup.exe").unwrap();
        let ps1 = core.index_of_name("deploy.ps1").unwrap();
        let txt = core.index_of_name("notes.txt").unwrap();
        let lnk = core.index_of_name("tool.lnk").unwrap();
        let dir = core.index_of_name("apps").unwrap();
        core.selection.set_single(bat);
        assert!(core.selection_is_applications());
        // 多个应用程序仍算应用程序工具，像原生一样多选照常出现。
        core.selection.toggle(exe);
        assert!(core.selection_is_applications());
        // PowerShell 脚本等可执行脚本同样属于应用程序工具。
        core.selection.toggle(ps1);
        assert!(core.selection_is_applications());
        // 混入普通文件、快捷方式或文件夹就不再出现。
        core.selection.toggle(txt);
        assert!(!core.selection_is_applications());
        core.selection.set_single(ps1);
        assert!(core.selection_is_applications());
        core.selection.set_single(lnk);
        assert!(!core.selection_is_applications());
        core.selection.set_single(dir);
        assert!(!core.selection_is_applications());

        // 搜索结果里不显示上下文页签入口。
        core.apply_search_results(vec![Arc::new(make("run.bat", false, false))]);
        core.selection.set_single(0);
        assert!(!core.selection_is_applications());
    }

    #[test]
    fn selection_is_pictures_only_when_every_selected_item_is_an_image_file() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a.jpg", false, false),
            make("b.png", false, false),
            make("notes.txt", false, false),
            make("album", true, false),
        ]);
        assert!(!core.selection_is_pictures());

        let a = core.index_of_name("a.jpg").unwrap();
        let b = core.index_of_name("b.png").unwrap();
        let txt = core.index_of_name("notes.txt").unwrap();
        let dir = core.index_of_name("album").unwrap();
        core.selection.set_single(a);
        assert!(core.selection_is_pictures());
        core.selection.toggle(b);
        assert!(core.selection_is_pictures());
        core.selection.toggle(txt);
        assert!(!core.selection_is_pictures());
        core.selection.set_single(dir);
        assert!(!core.selection_is_pictures());
    }

    #[test]
    fn picture_slideshow_plays_visible_or_selected_images_in_order() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("c.jpg", false, false),
            make("a.png", false, false),
            make("b.gif", false, false),
            make("sub", true, false),
            make("hidden.jpg", false, true),
        ]);
        let a = core.index_of_name("a.png").unwrap();
        let b = core.index_of_name("b.gif").unwrap();
        let c = core.index_of_name("c.jpg").unwrap();
        let a_id = core.entry(a).unwrap().id.clone();
        let b_id = core.entry(b).unwrap().id.clone();
        let c_id = core.entry(c).unwrap().id.clone();
        assert!(core.picture_slideshow_targets().is_empty());

        core.selection.set_single(c);
        assert_eq!(core.picture_slideshow_targets(), [a_id.clone(), b_id, c_id.clone()]);

        core.selection.toggle(a);
        assert_eq!(core.picture_slideshow_targets(), [a_id, c_id]);

        core.apply_search_results(vec![Arc::new(make("a.png", false, false))]);
        core.selection.set_single(0);
        assert!(core.picture_slideshow_targets().is_empty());
    }

    #[test]
    fn media_selection_requires_one_kind_of_playable_file() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("song.mp3", false, false),
            make("another.flac", false, false),
            make("clip.mp4", false, false),
            make("notes.txt", false, false),
            make("albums", true, false),
        ]);

        assert_eq!(core.media_selection(), None);

        let song = core.index_of_name("song.mp3").unwrap();
        core.selection.set_single(song);
        assert_eq!(core.media_selection(), Some(MediaKind::Audio));

        // 同为音乐可以多选。
        let flac = core.index_of_name("another.flac").unwrap();
        core.selection.toggle(flac);
        assert_eq!(core.media_selection(), Some(MediaKind::Audio));

        // 混进视频或普通文件就不再出现音乐 / 视频工具。
        let clip = core.index_of_name("clip.mp4").unwrap();
        core.selection.toggle(clip);
        assert_eq!(core.media_selection(), None);
        core.selection.set_single(clip);
        assert_eq!(core.media_selection(), Some(MediaKind::Video));

        let notes = core.index_of_name("notes.txt").unwrap();
        core.selection.toggle(notes);
        assert_eq!(core.media_selection(), None);

        let albums = core.index_of_name("albums").unwrap();
        core.selection.set_single(albums);
        assert_eq!(core.media_selection(), None);
    }

    #[test]
    fn play_all_targets_every_media_file_of_the_selected_kind_in_order() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("b.mp3", false, false),
            make("a.wav", false, false),
            make("clip.mp4", false, false),
            make("notes.txt", false, false),
            make("sub", true, false),
        ]);
        let audio: Vec<_> = ["a.wav", "b.mp3"]
            .iter()
            .map(|name| core.entry(core.index_of_name(name).unwrap()).unwrap().id.clone())
            .collect();
        assert_eq!(core.media_play_targets(MediaKind::Audio), audio);
        let video: Vec<_> = ["clip.mp4"]
            .iter()
            .map(|name| core.entry(core.index_of_name(name).unwrap()).unwrap().id.clone())
            .collect();
        assert_eq!(core.media_play_targets(MediaKind::Video), video);
    }

    /// 搜索结果的默认顺序是相关性；点列头之后按列排，退出搜索后仍按列排目录。
    #[test]
    fn search_results_use_relevance_until_a_column_is_chosen() {
        let mut core = core();
        core.apply_snapshot(vec![make("zzz.txt", false, false)]);

        // 传入顺序就是相关性顺序：故意与名称 / 大小顺序相反。
        core.apply_search_results(vec![
            Arc::new(make("zeta.txt", false, false).with_size(1)),
            Arc::new(make("alpha.txt", false, false).with_size(9)),
        ]);
        assert!(core.is_searching());
        let names = |core: &AppCore| -> Vec<String> {
            core.visible_entries()
                .iter()
                .map(|entry| entry.name().to_string())
                .collect()
        };
        assert_eq!(names(&core), vec!["zeta.txt", "alpha.txt"]);
        assert!(!core.search_sort_enabled(), "默认仍是相关性");

        // 点「大小」列头：搜索态也要真的重排（原生同款），默认方向是从大到小。
        core.toggle_sort(crate::sort::SortKey::Size);
        assert!(core.search_sort_enabled());
        assert_eq!(names(&core), vec!["alpha.txt", "zeta.txt"]);

        // 后续批次到达时不能把用户选的顺序冲掉。
        core.apply_search_results(vec![
            Arc::new(make("zeta.txt", false, false).with_size(1)),
            Arc::new(make("alpha.txt", false, false).with_size(9)),
            Arc::new(make("mid.txt", false, false).with_size(5)),
        ]);
        assert_eq!(names(&core), vec!["alpha.txt", "mid.txt", "zeta.txt"]);

        core.set_searching(false);
        core.refilter();
        assert_eq!(
            names(&core),
            vec!["alpha.txt", "mid.txt", "zeta.txt"],
            "退出搜索后沿用同一个排序列"
        );
    }

    /// 搜索范围菜单里的「按相关性排序」：改回相关性顺序，并报告是否真的改了。
    #[test]
    fn restoring_relevance_only_works_while_sorted_searching() {
        let mut core = core();
        // 不在搜索态：什么都不做。
        assert!(!core.restore_relevance());

        core.apply_search_results(vec![
            Arc::new(make("zeta.txt", false, false).with_size(1)),
            Arc::new(make("alpha.txt", false, false).with_size(9)),
        ]);
        // 搜索中但还没点列头：仍然是相关性，不算"改过"。
        assert!(!core.restore_relevance());

        core.toggle_sort(crate::sort::SortKey::Size);
        assert!(core.search_sort_enabled());
        assert!(core.restore_relevance());
        assert!(!core.search_sort_enabled());

        let names: Vec<&str> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name())
            .collect();
        assert_eq!(names, vec!["zeta.txt", "alpha.txt"], "回到传入顺序");
        // 再点一次没有变化。
        assert!(!core.restore_relevance());
    }

    /// 下一轮全新搜索不能继承上一轮的列排序，否则第一批结果就不是相关性顺序。
    #[test]
    fn a_new_search_returns_to_relevance_order() {
        let mut core = core();
        core.apply_search_results(vec![
            Arc::new(make("zeta.txt", false, false).with_size(1)),
            Arc::new(make("alpha.txt", false, false).with_size(9)),
        ]);
        core.toggle_sort(crate::sort::SortKey::Size);
        assert!(core.search_sort_enabled());

        core.begin_search();
        assert!(!core.search_sort_enabled());
        assert!(core.is_empty(), "开启新一轮时旧结果必须清掉");

        core.apply_search_results(vec![
            Arc::new(make("zeta.txt", false, false).with_size(1)),
            Arc::new(make("alpha.txt", false, false).with_size(9)),
        ]);
        let names: Vec<&str> = core
            .visible_entries()
            .iter()
            .map(|entry| entry.name())
            .collect();
        assert_eq!(names, vec!["zeta.txt", "alpha.txt"]);
    }

    /// 行数据缓存只该跟着内容版本失效：换目录 / 排序 / 过滤会让它变，
    /// 选中与悬停不变——否则"悬停不重算全表"就无从谈起。
    #[test]
    fn entries_epoch_tracks_content_changes_only() {
        let mut core = core();
        let start = core.entries_epoch();
        core.apply_snapshot(vec![make("a.txt", false, false), make("b.txt", false, false)]);
        let loaded = core.entries_epoch();
        assert!(loaded > start);

        core.selection.set_single(0);
        assert_eq!(core.entries_epoch(), loaded, "选中不是内容变化");

        core.toggle_sort(crate::sort::SortKey::Name);
        assert!(core.entries_epoch() > loaded, "排序会重排可见集合");

        let sorted = core.entries_epoch();
        core.set_entry_filter(None);
        assert!(core.entries_epoch() > sorted, "过滤会重建可见集合");
    }

    #[test]
    fn search_results_clear_the_stale_selection() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false), make("b.txt", false, false)]);
        core.selection.select_all(2);
        assert_eq!(core.selection.len(), 2);

        core.apply_search_results(vec![Arc::new(make("zeta.txt", false, false))]);
        assert_eq!(core.selection.len(), 0, "结果集换了，旧选中下标没有意义");
    }

    #[test]
    fn relevance_view_shares_the_background_search_snapshot() {
        let mut core = core();
        let hits = Arc::new(vec![
            Arc::new(make("zeta.txt", false, false)),
            Arc::new(make("alpha.txt", false, false)),
        ]);
        core.refresh_search_results(Arc::clone(&hits));
        assert!(Arc::ptr_eq(&hits, &core.visible_entries_snapshot()));

        core.toggle_sort(crate::sort::SortKey::Name);
        assert!(!Arc::ptr_eq(&hits, &core.visible_entries_snapshot()));
        assert!(core.restore_relevance());
        assert!(Arc::ptr_eq(&hits, &core.visible_entries_snapshot()));
    }

    #[test]
    fn changing_search_sort_preserves_the_selected_entry() {
        let mut core = core();
        let first = Arc::new(make("zeta.txt", false, false));
        let second = Arc::new(make("alpha.txt", false, false));
        core.apply_search_results(vec![Arc::clone(&first), second]);
        core.selection.set_single(0);

        core.set_sort(SortSpec {
            key: crate::sort::SortKey::Name,
            direction: crate::sort::SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        });
        assert_eq!(core.entry(0).map(Entry::name), Some("alpha.txt"));
        assert_eq!(core.selected_ids(), std::slice::from_ref(&first.id));
        assert!(core.restore_relevance());
        assert_eq!(core.entry(0).map(Entry::name), Some("zeta.txt"));
        assert_eq!(core.selected_ids(), std::slice::from_ref(&first.id));
    }

    /// 搜索结果刷新时旧项的 Arc 对象通常被新快照共享：按身份找回选中项，
    /// 即便它在相关性顺序里换了位置也不能丢。属性回填换掉 Arc 时仍按 EntryId 对齐。
    #[test]
    fn refreshing_search_results_keeps_selection_across_reorder() {
        let mut core = core();
        let first = Arc::new(make("zeta.txt", false, false));
        let second = Arc::new(make("alpha.txt", false, false));
        core.apply_search_results(vec![Arc::clone(&first), Arc::clone(&second)]);
        core.selection.set_single(1);

        let third = Arc::new(make("report.txt", false, false));
        let mut refreshed = vec![Arc::clone(&third), Arc::clone(&first), Arc::clone(&second)];
        core.refresh_search_results(Arc::new(refreshed.clone()));
        assert_eq!(core.selected_ids().as_slice(), std::slice::from_ref(&second.id));
        assert_eq!(core.selection.focus(), Some(2), "选中项跟着条目挪到新位置");

        // 属性回填后对象是新分配的 Arc：指针对不上，但身份仍能对齐。
        let patched = Arc::new(make("alpha.txt", false, false).with_size(42));
        refreshed[2] = Arc::clone(&patched);
        core.refresh_search_results(Arc::new(refreshed));
        assert_eq!(core.selected_ids().as_slice(), std::slice::from_ref(&second.id));
        assert_eq!(core.selection.focus(), Some(2));

        // 选中项确实消失时清掉，不能落到相邻项上。
        core.refresh_search_results(Arc::new(vec![Arc::clone(&third), Arc::clone(&first)]));
        assert!(core.selected_ids().is_empty());
    }

    #[test]
    fn search_selection_never_replaces_browse_selection_on_transfer_or_suspend() {
        let mut core = core();
        core.apply_snapshot(vec![make("original.txt", false, false)]);
        core.selection.set_single(0);
        core.remember_selection();
        let original = core.selected_ids();
        let id = core.tabs.active_id().unwrap();
        core.tabs.active_mut().unwrap().record_search(crate::saved_search::SavedSearch {
            query: "other".into(),
            scope: crate::saved_search::SearchScope::AllDrives,
            root: None,
            show_folders: false,
        });
        core.apply_search_results(vec![Arc::new(make("other.txt", false, false))]);
        core.selection.set_single(0);
        assert_eq!(core.tab_for_transfer(&id).unwrap().selection, original);
        core.set_searching(false);
        core.open_tab(EntryId::Home, "Home");
        assert_eq!(core.tabs.get(&id).unwrap().selection, original);
    }

    #[test]
    fn search_updates_keep_selection_when_a_better_hit_arrives() {
        let mut core = core();
        let initial = Arc::new(make("report.txt", false, false));
        core.apply_search_results(vec![Arc::clone(&initial)]);
        core.selection.select_all(1);

        let better = Arc::new(make("report.md", false, false));
        core.refresh_search_results(vec![better, Arc::clone(&initial)]);

        assert_eq!(core.selected_ids(), vec![initial.id.clone()]);
    }

    /// 带列筛选 / 列排序的搜索结果收到新快照时，只对新增命中筛选 / 排序再归并，
    /// 结果与完整重建一致，并且保留选区。
    #[test]
    fn sorted_and_filtered_search_snapshots_merge_incrementally() {
        struct StartsWithA;
        impl EntryFilter for StartsWithA {
            fn matches(&self, entry: &Entry) -> bool {
                entry.name().starts_with('a')
            }
        }

        let mut core = core();
        let alpha = Arc::new(make("alpha.txt", false, false));
        let zeta = Arc::new(make("zeta.txt", false, false));
        let report = Arc::new(make("report.txt", false, false));
        let apple = Arc::new(make("apple.txt", false, false));
        let beta = Arc::new(make("beta.txt", false, false));
        let avocado = Arc::new(make("avocado.txt", false, false));

        // 按列排序。
        core.begin_search();
        core.refresh_search_results(Arc::new(vec![Arc::clone(&zeta), Arc::clone(&alpha)]));
        core.set_sort(SortSpec {
            key: crate::sort::SortKey::Name,
            direction: crate::sort::SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        });
        assert_eq!(
            core.visible_entries().iter().map(|e| e.name()).collect::<Vec<_>>(),
            ["alpha.txt", "zeta.txt"]
        );
        core.selection.set_single(0);
        core.refresh_search_results(Arc::new(vec![
            Arc::clone(&report),
            Arc::clone(&zeta),
            Arc::clone(&alpha),
        ]));
        assert_eq!(
            core.visible_entries().iter().map(|e| e.name()).collect::<Vec<_>>(),
            ["alpha.txt", "report.txt", "zeta.txt"],
            "增量归并后应与按名称完整排序一致"
        );
        assert_eq!(
            core.selected_ids().as_slice(),
            std::slice::from_ref(&alpha.id),
            "归并后保留选中的条目"
        );

        // 相关性顺序 + 列筛选。
        core.begin_search();
        core.set_entry_filter(Some(Box::new(StartsWithA)));
        core.refresh_search_results(Arc::new(vec![
            Arc::clone(&zeta),
            Arc::clone(&alpha),
            Arc::clone(&apple),
        ]));
        assert_eq!(
            core.visible_entries().iter().map(|e| e.name()).collect::<Vec<_>>(),
            ["alpha.txt", "apple.txt"]
        );
        core.selection.set_single(1);
        core.refresh_search_results(Arc::new(vec![
            Arc::clone(&beta),
            Arc::clone(&zeta),
            Arc::clone(&alpha),
            Arc::clone(&apple),
            Arc::clone(&avocado),
        ]));
        assert_eq!(
            core.visible_entries().iter().map(|e| e.name()).collect::<Vec<_>>(),
            ["alpha.txt", "apple.txt", "avocado.txt"],
            "筛选下的新命中要按快照顺序归位，旧命中顺序不动"
        );
        assert_eq!(
            core.selected_ids().as_slice(),
            std::slice::from_ref(&apple.id),
            "筛选归并后保留选中的条目"
        );
    }

    #[test]
    fn a_directory_snapshot_ends_the_search_state() {
        let mut core = core();
        core.apply_search_results(vec![Arc::new(make("hit.txt", false, false))]);
        assert!(core.is_searching());

        // 目录快照进来：搜索态必须跟着结束。否则 `refilter` 会因为 `searching` 提前返回，
        // 留下"全量是目录、可见列表还是上一轮命中"的半截状态（隐藏项也不会被过滤）。
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("secret.txt", false, true),
        ]);
        assert!(!core.is_searching());
        assert_eq!(core.len(), 1, "隐藏项应当重新被过滤掉");
    }

    #[test]
    fn recycle_bin_location_wins_without_entries() {
        let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
        core.open_tab(
            EntryId::from_path(Path::new("C:/$Recycle.Bin/S-1-5-21")),
            "S-1-5-21",
        );
        assert_eq!(core.folder_kind(), FolderKind::RecycleBin);
    }

    // —— 增量对账（目录监听 / 后台补丁）——

    #[test]
    fn delta_adds_and_removes_without_rescanning() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false), make("b.txt", false, false)]);
        // 选中 b.txt（排序后下标 1）
        core.selection.set_single(1);
        assert_eq!(core.entry(1).unwrap().name(), "b.txt");

        let stats = core.apply_delta(SnapshotDelta {
            removed: vec!["a.txt".to_string()],
            upserted: vec![make("c.txt", false, false)],
        });
        assert_eq!(stats.removed, 1);
        assert_eq!(stats.added, 1);
        assert_eq!(stats.deselected, 0);
        let visible: Vec<&str> = core.visible_entries().iter().map(|entry| entry.name()).collect();
        assert_eq!(visible, vec!["b.txt", "c.txt"]);
        // 选择跟着项走：b.txt 从下标 1 挪到 0，选中的仍是它。
        assert_eq!(core.selection.primary(), Some(0));
        assert_eq!(core.entry(0).unwrap().name(), "b.txt");
    }

    #[test]
    fn delta_update_replaces_metadata_in_place() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false).with_size(10)]);
        core.selection.set_single(0);

        let stats = core.apply_delta(SnapshotDelta {
            removed: Vec::new(),
            upserted: vec![make("a.txt", false, false).with_size(99)],
        });
        assert_eq!(stats.updated, 1);
        assert_eq!(stats.added, 0);
        assert_eq!(core.len(), 1, "更新不能留下重复项");
        assert_eq!(core.entry(0).unwrap().size, 99);
        assert_eq!(core.selection.primary(), Some(0));
    }

    /// 监听补丁里的条目不带属性；替换时不能把视图已经回填的标记 / 作者 / 标题清掉。
    #[test]
    fn delta_update_keeps_shell_properties_read_by_the_view() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false)]);
        let id = core.entry(0).unwrap().id.clone();
        assert!(core.apply_entry_properties(&[EntryPropertyPatch {
            id,
            tags: Some(Arc::from("报告")),
            authors: Some(Arc::from("张三")),
            title: Some(Arc::from("季度总结")),
            date_taken: FileTime(132_000_000_000_000_000),
            rating: 4,
            copyright: Some(Arc::from("(C) Cabin")),
            artist: Some(Arc::from("演示歌手")),
            album: Some(Arc::from("演示专辑")),
            duration: 205 * 10_000_000,
            comments: Some(Arc::from("首轮评审")),
            subject: Some(Arc::from("季度汇报")),
            original_location: Some(Arc::from(r"D:\回收\a.txt")),
            date_deleted: FileTime(133_000_000_000_000_000),
            recycle: None,
            extras: vec![(
                crate::settings::ColumnId::CameraModel,
                crate::columns::ExtraValue::from_value(
                    crate::columns::ColumnValueKind::Text,
                    crate::columns::ColumnValue::Text("X-T5".into()),
                ),
            )],
            sharing: Default::default(),
        }]));

        core.apply_delta(SnapshotDelta {
            removed: Vec::new(),
            upserted: vec![make("a.txt", false, false).with_size(99)],
        });
        let entry = core.entry(0).unwrap();
        assert_eq!(entry.size, 99, "监听补丁带来的大小要生效");
        assert_eq!(entry.tags.as_deref(), Some("报告"));
        assert_eq!(entry.authors.as_deref(), Some("张三"));
        assert_eq!(entry.title.as_deref(), Some("季度总结"));
        assert_eq!(
            entry.date_taken,
            FileTime(132_000_000_000_000_000),
            "拍摄日期要跟着补丁一起保留"
        );
        assert_eq!(entry.rating, 4, "评级要跟着补丁一起保留");
        assert_eq!(
            entry.extra_text(crate::settings::ColumnId::CameraModel),
            "X-T5",
            "追加属性列要跟着补丁一起保留"
        );
        assert_eq!(entry.copyright.as_deref(), Some("(C) Cabin"));
        assert_eq!(entry.artist.as_deref(), Some("演示歌手"));
        assert_eq!(entry.album.as_deref(), Some("演示专辑"));
        assert_eq!(entry.duration, 205 * 10_000_000);
        assert_eq!(entry.comments.as_deref(), Some("首轮评审"));
        assert_eq!(entry.subject.as_deref(), Some("季度汇报"));
        assert_eq!(entry.original_location.as_deref(), Some(r"D:\回收\a.txt"));
        assert_eq!(
            entry.date_deleted,
            FileTime(133_000_000_000_000_000),
            "回收站属性也要跟着补丁一起保留"
        );
    }

    #[test]
    fn delta_matches_names_ignoring_case() {
        let mut core = core();
        core.apply_snapshot(vec![make("Report.TXT", false, false)]);
        // 监听报的是落盘拼写，可能和枚举时的大小写不同（只改大小写的改名）。
        let stats = core.apply_delta(SnapshotDelta {
            removed: vec!["report.txt".to_string()],
            upserted: Vec::new(),
        });
        assert_eq!(stats.removed, 1);
        assert!(core.is_empty());
    }

    #[test]
    fn delta_drops_selection_of_removed_items_only() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false), make("b.txt", false, false)]);
        core.selection.select_all(2);

        let stats = core.apply_delta(SnapshotDelta {
            removed: vec!["a.txt".to_string()],
            upserted: Vec::new(),
        });
        assert_eq!(stats.deselected, 1);
        assert_eq!(core.selection.len(), 1);
        assert_eq!(core.entry(core.selection.primary().unwrap()).unwrap().name(), "b.txt");
    }

    #[test]
    fn empty_delta_changes_nothing() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false)]);
        core.selection.set_single(0);
        let stats = core.apply_delta(SnapshotDelta::default());
        assert!(stats.is_empty());
        assert_eq!(core.selection.primary(), Some(0));
    }

    /// B8：即时筛选只收窄可见集合，命中数与总数都要能报出来。
    /// 筛选会改可见集合的下标，选中项按**身份**保留而不是按行号。
    /// 列筛选与即时筛选是两件事，谁都不该把对方顶掉。
    /// 搜索态同样叠加即时筛选（`apply_search_view` 这条通路）。
    #[test]
    fn refresh_keeps_selection_by_identity_not_index() {        let mut core = core();
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("b.txt", false, false),
            make("c.txt", false, false),
        ]);
        core.selection.set_single(1); // b.txt
        assert_eq!(core.entry(1).unwrap().name(), "b.txt");

        // 目录里多了一个名字更靠前的新项：b.txt 的下标被挤到 2。
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("b.txt", false, false),
            make("c.txt", false, false),
            make("0new.txt", false, false),
        ]);
        let primary = core.selection.primary().expect("刷新后选择应保留");
        assert_eq!(core.entry(primary).unwrap().name(), "b.txt");
    }

    /// 排序改的只是下标顺序，选择必须跟着**条目**走——否则紧接着的删除 / 剪切 /
    /// 改名会作用在排到旧下标上的另一个文件。
    #[test]
    fn sorting_keeps_selection_on_the_same_entry() {
        use crate::sort::SortKey;

        let mut core = core();
        core.apply_snapshot(vec![
            make("a.txt", false, false).with_size(1),
            make("z.txt", false, false).with_size(100),
        ]);
        assert_eq!(core.entry(1).unwrap().name(), "z.txt", "默认按名称升序");
        core.selection.set_single(1);

        // 「大小」列默认降序：z.txt 变成第 0 行。
        core.toggle_sort(SortKey::Size);
        let primary = core.selection.primary().expect("排序后选择应保留");
        assert_eq!(primary, 0);
        assert_eq!(core.entry(primary).unwrap().name(), "z.txt");
        assert_eq!(core.selection.focus(), Some(0), "焦点也要跟着条目走");
    }

    /// 显示开关让可见集合中间插进新项、下标整体后移，同样不能停在被否定的
    /// 旧下标语义上。
    #[test]
    fn showing_hidden_entries_keeps_selection_on_the_same_entry() {
        let mut core = core();
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("h.txt", false, true),
            make("z.txt", false, false),
        ]);
        assert_eq!(core.len(), 2, "隐藏项默认不显示");
        core.selection.set_single(1); // z.txt

        core.settings.show_hidden = true;
        core.refilter();
        let primary = core.selection.primary().expect("显示隐藏项后选择应保留");
        assert_eq!(primary, 2);
        assert_eq!(core.entry(primary).unwrap().name(), "z.txt");
    }

    /// 关掉显示开关后选中项本身消失：选择清空，而不是留下一个指向别人的下标。
    #[test]
    fn hiding_the_selected_entry_drops_the_selection() {
        let mut core = core();
        core.settings.show_hidden = true;
        core.apply_snapshot(vec![
            make("a.txt", false, false),
            make("h.txt", false, true),
        ]);
        core.selection.set_single(1); // h.txt

        core.settings.show_hidden = false;
        core.refilter();
        assert!(core.selection.is_empty());
        assert_eq!(core.selection.focus(), None);
    }

    /// NTFS 认为 `Ä.txt` 与 `ä.txt` 同名。ASCII-only 折叠漏判之后，Shell 会把用户
    /// 的输入静默改成 `ä (2).txt`，与「看到的和输入一致」的承诺相反。
    #[test]
    fn name_checks_fold_more_than_ascii() {
        let mut core = core();
        core.apply_snapshot(vec![make("Ä.txt", false, false)]);

        assert!(core.has_name("ä.txt"));
        assert_eq!(core.index_of_name("ä.txt"), Some(0));

        let own = core.entry(0).unwrap().id.clone();
        assert!(!core.has_other_name("ä.txt", &own), "不能把自己算成冲突");
        assert!(core.has_other_name(
            "ä.txt",
            &EntryId::from_path(Path::new("C:/test/other.txt"))
        ));
    }

    /// 索引表在一次批量里只用一份；同一批重复出现的名字必须仍然按「更新」处理，
    /// 不能因为查不到刚追加的项而多出一条重复行。
    #[test]
    fn delta_treats_a_repeated_name_in_one_batch_as_an_update() {
        let mut core = core();
        core.apply_snapshot(vec![make("a.txt", false, false).with_size(1)]);

        let stats = core.apply_delta(SnapshotDelta {
            removed: Vec::new(),
            upserted: vec![
                make("A.TXT", false, false).with_size(2),
                make("a.txt", false, false).with_size(3),
                make("b.txt", false, false),
                make("b.txt", false, false),
            ],
        });
        assert_eq!(stats.updated, 3);
        assert_eq!(stats.added, 1);
        let names: Vec<&str> = core.visible_entries().iter().map(|entry| entry.name()).collect();
        assert_eq!(names, vec!["a.txt", "b.txt"]);
        assert_eq!(core.entry(0).unwrap().size, 3);
    }
}
