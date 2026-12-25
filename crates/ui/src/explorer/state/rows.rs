use super::*;

/// 一行的**不可变快照**。
///
/// 为什么要拷出来：`VirtualSource` 的视图闭包必须 `'static`，不能借用 `&self`。
/// 每次 `view()` 重建一次；M1 之后改成"数据层持有快照 + 按需失效"，避免 10 万项时
/// 每次重绘都格式化一遍。
#[derive(Clone, Debug)]
pub(in crate::explorer) struct Row {
    /// 文本字段用 `Arc<str>`：行数据按内容版本缓存，每帧只克隆这些引用（不重新格式化、
    /// 也不重新分配字符串）。见 `ExplorerView::row_data`。
    pub(in crate::explorer) name: Arc<str>,
    /// `Some(文案)` 表示这是一行分组标题（不是条目）。标题行只画文字，
    /// 不参与选中、不响应双击。
    pub(in crate::explorer) group: Option<String>,
    pub(in crate::explorer) date: Arc<str>,
    /// 创建日期（`ColumnId::DateCreated`）。非本地位置可能拿不到，留空。
    pub(in crate::explorer) created: Arc<str>,
    /// 访问日期（`ColumnId::DateAccessed`）。虚拟位置没有该时间，留空。
    pub(in crate::explorer) accessed: Arc<str>,
    /// 文件属性文本（`ColumnId::Attributes`）。由内存里的 `FileAttrs` 直接拼，不经 Shell。
    pub(in crate::explorer) attributes: Arc<str>,
    pub(in crate::explorer) kind: Arc<str>,
    pub(in crate::explorer) size: Arc<str>,
    /// 所在目录（搜索结果里一定有；普通目录里手动打开「路径」列时也有）。
    pub(in crate::explorer) path: Arc<str>,
    /// 系统「标记」/「作者」/「标题」/「拍摄日期」列。目录枚举不读属性，列可见时由 Shell 批量回填。
    pub(in crate::explorer) tags: Arc<str>,
    pub(in crate::explorer) authors: Arc<str>,
    pub(in crate::explorer) title: Arc<str>,
    /// 拍摄日期。没有该属性时为空串（`FileTime::ZERO` 不是 1601 年）。
    pub(in crate::explorer) taken: Arc<str>,
    /// 评级（★ 文本）。未评级留空。
    pub(in crate::explorer) rating: Arc<str>,
    /// 系统「版权」/「艺术家」/「专辑」/「时长」列。与上面的属性列同样按需回填。
    pub(in crate::explorer) copyright: Arc<str>,
    pub(in crate::explorer) artist: Arc<str>,
    pub(in crate::explorer) album: Arc<str>,
    /// 时长文本（时:分:秒）。没有该属性时为空串。
    pub(in crate::explorer) duration: Arc<str>,
    /// 系统「备注」/「主题」列（`PKEY_Comment` / `PKEY_Subject`）。按需回填，未读到为空串。
    pub(in crate::explorer) comments: Arc<str>,
    pub(in crate::explorer) subject: Arc<str>,
    /// 追加属性列（VIEW-2）的展示文本与排序键，按列 id 排序。缺项按空串显示。
    pub(in crate::explorer) extras: Vec<(ColumnId, cabin_core::columns::ExtraValue)>,
    /// 回收站「原位置」列。普通目录里为空串。
    pub(in crate::explorer) origin: Arc<str>,
    /// 回收站「删除日期」列。没有该属性时为空串。
    pub(in crate::explorer) deleted: Arc<str>,
    pub(in crate::explorer) sharing: cabin_core::entry::SharingInfo,
    pub(in crate::explorer) cloud: Option<cabin_core::entry::CloudState>,
    /// 这一行对应的条目身份；分组标题行为 `None`。
    ///
    /// 外观（剪切置灰、行内改名）按身份判定，不能只靠行号：分组后视觉行号与
    /// 条目下标不相等。
    pub(in crate::explorer) id: Option<EntryId>,
    pub(in crate::explorer) selected: bool,
    /// 键盘/鼠标最后到达的行；只有这一行画完整焦点边框。
    pub(in crate::explorer) focused: bool,
    pub(in crate::explorer) hovered: bool,
    /// 正在就地重命名。编辑时隐藏选中色带，名称列换成编辑框。
    pub(in crate::explorer) editing: bool,
    /// 分组的标题行处于折叠态（只对 `group.is_some()` 的行有意义）。
    pub(in crate::explorer) collapsed: bool,
    /// 已剪切、等待粘贴：文字置灰。
    pub(in crate::explorer) cut: bool,
    /// 拖放目标高亮：拖动经过这一行、且它是目录时才亮。
    pub(in crate::explorer) drop_hovered: bool,
    /// 拖入的落点：目录这里是它自己，文件 / 分组标题是 `None`。
    ///
    /// 只有 `Some` 的行会挂 drop target；拖到文件上让事件冒泡到列表背景，
    /// 结果就是"落到当前目录"——与原生一致。
    pub(in crate::explorer) dest: Option<EntryId>,
    /// 已编码的 PNG。`Arc` 让同一张图被 60 行共享，不必每行拷一份字节。
    pub(in crate::explorer) icon: Option<Arc<[u8]>>,
}

/// 分组视图里的一个视觉行。
///
/// `Entry(i)` 里的 `i` 是**条目下标**（`visible_entries` 里的位置），不是视觉行号：
/// 插了标题行之后两者不再相等，所有点击 / 悬停 / 拖放都要经过这层换算。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum GroupSlot {
    Header {
        label: String,
        count: usize,
        collapsed: bool,
    },
    Entry(usize),
}

/// 分组布局依赖的内容与设置。悬停、选中和图标变化只需重绘可见行。
pub(in crate::explorer) struct GroupSlotsKey {
    pub(in crate::explorer) entries_epoch: u64,
    pub(in crate::explorer) group_by: SortKey,
    pub(in crate::explorer) show_ext: bool,
    pub(in crate::explorer) today: i64,
    pub(in crate::explorer) descending: bool,
    pub(in crate::explorer) collapsed: HashSet<String>,
}

/// 分组后的可见选区和反查索引。折叠组中的条目没有视觉行。
#[derive(Default)]
pub(in crate::explorer) struct GroupVisible {
    pub(in crate::explorer) order: Vec<usize>,
    by_entry: Vec<Option<(usize, usize)>>,
}

impl GroupVisible {
    pub(in crate::explorer) fn from_slots(slots: &[GroupSlot], entry_count: usize) -> Self {
        let mut by_entry = vec![None; entry_count];
        let mut order = Vec::with_capacity(entry_count.min(slots.len()));
        for (visual, slot) in slots.iter().enumerate() {
            if let GroupSlot::Entry(entry) = slot {
                by_entry[*entry] = Some((visual, order.len()));
                order.push(*entry);
            }
        }
        Self { order, by_entry }
    }

    pub(in crate::explorer) fn visual_at(&self, entry: usize) -> Option<usize> {
        self.by_entry.get(entry).copied().flatten().map(|(visual, _)| visual)
    }

    pub(in crate::explorer) fn rank_of(&self, entry: usize) -> Option<usize> {
        self.by_entry.get(entry).copied().flatten().map(|(_, rank)| rank)
    }

    /// 位置播报用的 `(条目序号, 条目总数)`：只数可见条目，组标题不占号。
    ///
    /// 未分组时这份表是空的，调用方退回「视觉行号即条目下标」；折叠组里的条目没有
    /// 视觉行，也就没有序号（它们本来就不会被绘出来）。
    pub(in crate::explorer) fn position_of_entry(&self, entry: usize) -> Option<(usize, usize)> {
        self.rank_of(entry).map(|rank| (rank, self.order.len()))
    }
}

/// 视觉行对应的条目下标：组标题返回 `None`，未分组时视觉行号就是条目下标。
///
/// 分组后视觉行号与条目下标不再相等，点击 / 悬停 / 位置播报都要经过这层换算。
pub(in crate::explorer) fn entry_index_at(groups: &[GroupSlot], entries: usize, visual: usize) -> Option<usize> {
    match groups.get(visual) {
        Some(GroupSlot::Entry(index)) => Some(*index),
        None if groups.is_empty() => (visual < entries).then_some(visual),
        _ => None,
    }
}

/// 虚拟视图共享目录数据与分组布局，只在需要实现的条目上填入当前外观。
pub(in crate::explorer) struct RowProjection {
    pub(in crate::explorer) data: Arc<Vec<Row>>,
    pub(in crate::explorer) groups: Arc<Vec<GroupSlot>>,
    pub(in crate::explorer) visuals: RowVisualState,
    /// 当前分组键。只有 `Attributes` 的标题是「只读、隐藏」这类组合串，
    /// 需要按词元翻译；其余标题是已生成好的显示文本，不能再拆词。
    pub(in crate::explorer) group_by: Option<SortKey>,
}

impl RowProjection {
    pub(in crate::explorer) fn len(&self) -> usize {
        if self.groups.is_empty() { self.data.len() } else { self.groups.len() }
    }

    pub(in crate::explorer) fn paint(&self, visual: usize) -> Option<Row> {
        match self.groups.get(visual) {
            Some(GroupSlot::Header { label, count, collapsed }) => {
                // 组标签同时是折叠状态的键，翻译只发生在绘制这一刻。
                Some(Row::group_header(
                    &group_header_display_in(cabin_core::i18n::lang(), self.group_by, label),
                    *count,
                    *collapsed,
                ))
            }
            Some(GroupSlot::Entry(index)) => self.paint_entry(*index),
            None if self.groups.is_empty() => self.paint_entry(visual),
            None => None,
        }
    }

    pub(in crate::explorer) fn paint_entry(&self, index: usize) -> Option<Row> {
        let mut row = self.data.get(index)?.clone();
        self.visuals.apply(index, &mut row);
        Some(row)
    }

    /// 视觉行对应的条目下标；组标题返回 `None`。
    pub(in crate::explorer) fn entry_at(&self, visual: usize) -> Option<usize> {
        entry_index_at(&self.groups, self.data.len(), visual)
    }
}

/// 分组标题的显示文本：只有按「属性」分组时才拆属性词元翻译。
///
/// 按标记 / 作者 / 标题分组时，组名是用户数据（标记可能就叫「只读、隐藏」）；
/// 走 `attributes_display_text` 会把用户自己的文字当成属性组合串改掉。
pub(in crate::explorer) fn group_header_display_in(
    language: cabin_core::i18n::Lang,
    group_by: Option<SortKey>,
    label: &str,
) -> String {
    if group_by == Some(SortKey::Attributes) {
        cabin_core::entry::attributes_display_text_in(language, label)
    } else {
        cabin_core::i18n::tr_in(language, label).to_string()
    }
}

/// 导航窗格一行要显示的东西（路径为 `None` 表示「此电脑」这种虚拟节点）。
pub(in crate::explorer) struct NavItem<'a> {
    pub(in crate::explorer) label: &'a str,
    pub(in crate::explorer) path: Option<&'a Path>,
    /// 图标表键：路径小写或 `::thispc`；同时用作悬停键。
    pub(in crate::explorer) icon_key: &'a str,
    pub(in crate::explorer) indent: f64,
    pub(in crate::explorer) selected: bool,
    pub(in crate::explorer) pinned: bool,
    /// 是否显示展开箭头，以及当前是展开还是折叠。`None` 表示不画箭头。
    pub(in crate::explorer) chevron: Option<bool>,
    /// 箭头是否可用。快速访问项在两种观感下都是叶节点（不画箭头、不可展开）。
    pub(in crate::explorer) expandable: bool,
    /// 虚拟命名空间（`shell:NetworkPlacesFolder` 这类）；`path` 为 `None` 时使用。
    ///
    /// 拥有所有权：桌面镜像行用的是 Shell 返回的 `::{GUID}` 解析名，不是编译期常量。
    pub(in crate::explorer) namespace: Option<String>,
}

impl Row {
    /// 一行分组标题。`count` 是组内条目数，原生写作「文档 (12)」。
    pub(in crate::explorer) fn group_header(label: &str, count: usize, collapsed: bool) -> Self {
        let text = format!("{label} ({count})");
        Self {
            name: text.as_str().into(),
            group: Some(text),
            collapsed,
            ..Self::empty()
        }
    }

    pub(in crate::explorer) fn empty() -> Self {
        Self {
            name: "".into(),
            group: None,
            date: "".into(),
            created: "".into(),
            accessed: "".into(),
            attributes: "".into(),
            kind: "".into(),
            size: "".into(),
            path: "".into(),
            tags: "".into(),
            authors: "".into(),
            title: "".into(),
            taken: "".into(),
            rating: "".into(),
            copyright: "".into(),
            artist: "".into(),
            album: "".into(),
            duration: "".into(),
            comments: "".into(),
            subject: "".into(),
            extras: Vec::new(),
            origin: "".into(),
            deleted: "".into(),
            sharing: Default::default(),
            cloud: None,
            id: None,
            selected: false,
            focused: false,
            hovered: false,
            editing: false,
            collapsed: false,
            cut: false,
            drop_hovered: false,
            dest: None,
            icon: None,
        }
    }

    /// 追加属性列的单元格文本；没有该属性时为空串。
    pub(in crate::explorer) fn extra(&self, column: ColumnId) -> &str {
        self.extras
            .iter()
            .find(|(id, _)| *id == column)
            .map_or("", |(_, value)| value.text.as_ref())
    }
}

/// 一屏可用的图标快照。
///
/// 分两层存：没有系统角标的图标按 `IconKey`（类型 + 扩展名 + 像素）共享，一屏几十行
/// 只对应几次 Shell 往返；`overlaid` 是**每一项**的事实——带角标的图标（OneDrive 联机
/// 状态、共享标记），以及图标随目录变化的文件夹（自定义图标、WSL / OneDrive 角标）。
/// 只能按 `EntryId` 存，否则一张带云角标的 `.docx` 会发给同目录另一个本地 `.docx`，
/// 一个自定义了图标的文件夹也会让整个目录都变成那张图。
#[derive(Clone, Debug, Default)]
pub(in crate::explorer) struct LoadedIcons {
    shared: HashMap<IconKey, CachedIcon>,
    overlaid: HashMap<EntryId, CachedIcon>,
}

impl LoadedIcons {
    /// 行渲染取图：先看这一项自己有没有按项存的图，再退回按扩展名共享的那张。
    pub(in crate::explorer) fn get(&self, entry: &Entry) -> Option<&CachedIcon> {
        self.overlaid
            .get(&entry.id)
            .or_else(|| self.shared.get(&entry.icon_key))
            .or_else(|| self.shared.get(&entry.icon_key.shortcut_fallback()?))
    }

    pub(in crate::explorer) fn clear(&mut self) {
        self.shared.clear();
        self.overlaid.clear();
    }

    /// 合并另一批（网络发现 / 搜索结果分批回来时用）。
    pub(in crate::explorer) fn extend(&mut self, other: Self) {
        self.shared.extend(other.shared);
        self.overlaid.extend(other.overlaid);
    }

    pub(in crate::explorer) fn insert_shared(&mut self, key: IconKey, icon: CachedIcon) {
        self.shared.insert(key, icon);
    }

    pub(in crate::explorer) fn insert_overlaid(&mut self, id: EntryId, icon: CachedIcon) {
        self.overlaid.insert(id, icon);
    }

    #[cfg(test)]
    pub(in crate::explorer) fn is_empty(&self) -> bool {
        self.shared.is_empty() && self.overlaid.is_empty()
    }

    /// 拆成两层交给消息（`Msg` 是 crate 的公开类型，字段只能用公开类型）。
    pub(in crate::explorer) fn into_parts(
        self,
    ) -> (
        HashMap<IconKey, CachedIcon>,
        HashMap<EntryId, CachedIcon>,
    ) {
        (self.shared, self.overlaid)
    }

    pub(in crate::explorer) fn from_parts(
        shared: HashMap<IconKey, CachedIcon>,
        overlaid: HashMap<EntryId, CachedIcon>,
    ) -> Self {
        Self { shared, overlaid }
    }

    #[cfg(test)]
    pub(in crate::explorer) fn len(&self) -> usize {
        self.shared.len() + self.overlaid.len()
    }

    /// 只遍历按扩展名共享的那一层（去重统计与测试用）。
    #[cfg(test)]
    pub(in crate::explorer) fn iter_shared(&self) -> impl Iterator<Item = (&IconKey, &CachedIcon)> {
        self.shared.iter()
    }
}

/// 行数据缓存的失效键。///
/// 只有这些输入变化时才重新格式化行；选中 / 悬停 / 改名都**不在**键里，
/// 它们由 [`RowVisualState`] 每帧现算。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) struct RowCacheKey {
    /// `AppCore::entries_epoch`：可见集合重建 / 清空。
    pub(in crate::explorer) entries: u64,
    /// 导航 revision：换目录 / 重新加载。
    pub(in crate::explorer) revision: u64,
    /// 图标 / 缩略图 / 显示设置的版本（见 `ExplorerView::bump_assets`）。
    pub(in crate::explorer) assets: u64,
    pub(in crate::explorer) show_extensions: bool,
    pub(in crate::explorer) show_created: bool,
    pub(in crate::explorer) show_accessed: bool,
    pub(in crate::explorer) show_attributes: bool,
    pub(in crate::explorer) show_path: bool,
    pub(in crate::explorer) compact_sizes: bool,
    /// 详细信息列的大小是否按量级自动换算单位（设置「大小列自动换算单位」）。
    pub(in crate::explorer) auto_size_units: bool,
    /// 「计算文件夹大小」覆盖值版本（见 `ExplorerView::folder_sizes_epoch`）。
    pub(in crate::explorer) folder_sizes: u64,
}

/// 行数据缓存：`key` 命中时直接复用 `rows`。
#[derive(Default)]
pub(in crate::explorer) struct RowCache {
    pub(in crate::explorer) key: Option<RowCacheKey>,
    pub(in crate::explorer) rows: Arc<Vec<Row>>,
    /// 条目版本、分组布局、扩展名显示设置、字号与据此估算的最长名称宽度。
    pub(in crate::explorer) compact_name_width: Option<((u64, u64, bool, u64), f64)>,
}

/// 每帧的行外观快照：选中、焦点、悬停、行内改名、剪切置灰、拖放高亮。
///
/// 与 [`Row`] 的数据字段分开保存。数据字段按「内容版本」缓存（`ExplorerView::row_data`），
/// 这些外观字段只随用户操作变化，渲染时按行号现算——悬停 / 选中 / 改名不再重新格式化
/// 整目录的名称、日期、大小与图标。
#[derive(Clone, Debug)]
pub(in crate::explorer) struct RowVisualState {
    selection: SelectionModel,
    hover: Option<usize>,
    /// 正在就地改名的条目：`(条目下标, 条目身份)`。
    rename: Option<(usize, EntryId)>,
    /// 剪贴板里的项。只有剪切模式会让行文字置灰。
    cut: Option<ClipboardContent>,
    /// 当前拖动经过的目录落点。
    drop_hover: Option<EntryId>,
}

impl RowVisualState {
    pub(in crate::explorer) fn new(
        selection: SelectionModel,
        hover: Option<usize>,
        rename: Option<(usize, EntryId)>,
        cut: Option<ClipboardContent>,
        drop_hover: Option<EntryId>,
    ) -> Self {
        Self {
            selection,
            hover,
            rename,
            cut,
            drop_hover,
        }
    }

    /// 把外观写到一行上。只碰外观字段，名称 / 日期 / 大小 / 图标 / 落点都不动。
    ///
    /// 分组标题没有身份（`id == None`），不参与选择与拖放，直接跳过。
    pub(in crate::explorer) fn apply(&self, index: usize, row: &mut Row) {
        let Some(item) = row.id.as_ref() else {
            return;
        };
        row.selected = self.selection.contains(index);
        row.focused = self.selection.focus() == Some(index);
        row.hovered = self.hover == Some(index);
        row.editing = self
            .rename
            .as_ref()
            .is_some_and(|(rename_index, rename_item)| {
                *rename_index == index && rename_item == item
            });
        row.cut = self
            .cut
            .as_ref()
            .is_some_and(|clipboard| clipboard.is_cut_item(item));
        row.drop_hovered = self
            .drop_hover
            .as_ref()
            .is_some_and(|dest| row.dest.as_ref() == Some(dest));
    }
}
