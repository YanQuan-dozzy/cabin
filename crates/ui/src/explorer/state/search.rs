use super::*;

pub(in crate::explorer) trait SearchScopeView {
    fn label(self) -> &'static str;
}

impl SearchScopeView for SearchScope {
    fn label(self) -> &'static str {
        match self {
            Self::CurrentFolder => tr("当前文件夹"),
            Self::CurrentFolderOnly => tr("仅当前文件夹"),
            Self::AllDrives => tr("所有磁盘"),
        }
    }
}

/// 一次搜索的状态。
///
/// 搜索框**始终**是一个可编辑输入框（原生也是），所以"用户输入的文本"也归这里管，
/// 不能等到第一条结果回来才建状态。
#[derive(Clone, Debug)]
pub(in crate::explorer) struct SearchState {
    /// 搜索框里的文本（受控输入）。
    pub(in crate::explorer) draft: String,
    /// 当前列表对应的查询，编辑草稿时仍保留原结果的高亮。
    pub(in crate::explorer) active_query: String,
    /// 搜索范围：默认包含当前文件夹及其子文件夹。
    pub(in crate::explorer) scope: SearchScope,
    /// 「在以下位置再次搜索」和已保存的搜索可以指定不同的起点。
    pub(in crate::explorer) root_override: Option<PathBuf>,
    /// 功能区选择的筛选条件与输入框文本独立编辑。
    pub(in crate::explorer) filters: SearchFilters,
    /// 关闭上下文页签时恢复进入搜索前的页签。
    pub(in crate::explorer) previous_ribbon_tab: Option<RibbonTab>,
    /// 是否显示文件夹类型的命中。遍历范围不受影响。
    pub(in crate::explorer) show_folders: bool,
    /// 当前结果使用的显示和匹配设置。标签切回时以此判断快照是否仍然适用。
    pub(in crate::explorer) preferences: SearchPreferences,
    /// 搜索结果的独立视图；`Content` 是搜索专用的双行布局。
    pub(in crate::explorer) view_mode: ViewMode,
    /// 当前展示的结果，按相关性排列。
    pub(in crate::explorer) hits: SearchEntries,
    /// 上一轮搜索的命中，作为「在结果中搜索」的基线。
    ///
    /// `refine` 打开时 `hits` 是它的子集；关闭时从这里恢复。空表示还没有可用的基线。
    pub(in crate::explorer) base_hits: SearchEntries,
    /// 是否在上一轮结果里再过滤（而不是重新扫盘）。
    pub(in crate::explorer) refine: bool,
    /// `base_hits` 对应的查询文本。关掉 refine 时用它判断"草稿已经改过"，改过就整轮重搜。
    pub(in crate::explorer) base_query: String,
    /// 搜索任务正在后台运行，空结果区用它区分等待与无匹配。
    pub(in crate::explorer) running: bool,
    /// 当前轮次的取消令牌。新输入、退出搜索、导航都会取消它。
    pub(in crate::explorer) cancel: CancelToken,
}

/// 可直接交给后台再筛选的命中快照。
pub(in crate::explorer) type SearchEntries = Arc<Vec<Arc<Entry>>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::explorer) struct SearchPreferences {
    pub(in crate::explorer) hidden: bool,
    pub(in crate::explorer) system: bool,
    pub(in crate::explorer) fuzzy: bool,
}

impl From<&Settings> for SearchPreferences {
    fn from(settings: &Settings) -> Self {
        Self {
            hidden: settings.show_hidden,
            system: settings.show_system,
            fuzzy: settings.fuzzy_search,
        }
    }
}

/// 暂时离开标签时保留搜索结果，以及切回时是否需要继续一次未完成的查询。
#[derive(Clone, Debug)]
pub(in crate::explorer) struct SuspendedSearch {
    pub(in crate::explorer) state: SearchState,
    pub(in crate::explorer) scroll_position: Option<listing_scroll::SearchScrollPosition>,
    pub(in crate::explorer) showing_results: bool,
    pub(in crate::explorer) resume: bool,
    pub(in crate::explorer) sorted: bool,
    pub(in crate::explorer) columns: ColumnWidths,
    pub(in crate::explorer) column_filters: ColumnFilters,
    pub(in crate::explorer) group_by: Option<SortKey>,
    pub(in crate::explorer) notice: Option<String>,
    pub(in crate::explorer) selection: Vec<EntryId>,
    pub(in crate::explorer) virtual_parent: Option<EntryId>,
    pub(in crate::explorer) virtual_address: Option<String>,
    pub(in crate::explorer) virtual_crumbs: Vec<(String, EntryId)>,
}

impl SearchState {
    /// 重放只继承可序列化的条件，命中、取消令牌和二次筛选基线必须独立。
    pub(in crate::explorer) fn from_saved(saved: SavedSearch) -> Self {
        Self {
            draft: saved.query,
            scope: saved.scope,
            root_override: saved.root,
            show_folders: saved.show_folders,
            ..Self::new()
        }
    }

    pub(in crate::explorer) fn new() -> Self {
        Self {
            draft: String::new(),
            active_query: String::new(),
            scope: SearchScope::default(),
            root_override: None,
            filters: SearchFilters::default(),
            previous_ribbon_tab: None,
            show_folders: false,
            preferences: SearchPreferences::default(),
            view_mode: ViewMode::Content,
            hits: Arc::default(),
            base_hits: Arc::default(),
            refine: false,
            base_query: String::new(),
            running: false,
            cancel: CancelToken::new(),
        }
    }

    pub(in crate::explorer) fn suspended_copy(&self, debouncing: bool) -> (Self, bool) {
        let mut state = self.clone();
        let resume = state.running || debouncing;
        state.running = false;
        // 拖出标签的目标窗口会先启动，两个窗口的取消令牌必须独立。
        state.cancel = CancelToken::new();
        (state, resume)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::explorer) enum StartupTab {
    Location { location: EntryId, title: String },
    Detached(Box<TransferredTab>),
}

/// 拖出标签时在两个窗口间短暂共享同一份只读输入。
#[derive(Clone, Debug)]
pub(in crate::explorer) struct DetachedSearch(pub(in crate::explorer) Arc<SuspendedSearch>);

impl PartialEq for DetachedSearch {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
