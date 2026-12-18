//! 排序键、分组布局与筛选分桶：纯函数，不碰视图。
//!
//! 从 `explorer::mod` 机械切出，行为不变。
use std::ops::Range;

use super::*;

/// 今天距 1970-01-01 的天数。日期分组只需要"隔了几天"，不需要时区精确到小时。
pub(super) fn today_days() -> i64 {
    #[allow(clippy::cast_possible_wrap)]
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| (elapsed.as_secs() / 86_400) as i64)
        .unwrap_or(0)
}

/// 旧的分段测试用同一套条带布局还原组内条目，保留原有分组契约。
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct IconSection {
    /// `(标签, 组内条目数, 是否折叠)`。
    pub(super) header: Option<(String, usize, bool)>,
    /// 段内条目的下标（`visible_entries` 的位置）。
    pub(super) entries: Vec<usize>,
}

#[cfg(test)]
pub(super) fn icon_sections(slots: &[GroupSlot], total: usize) -> Vec<IconSection> {
    let layout = IconStripLayout::new(Arc::new(slots.to_vec()), total, 1, 0);
    layout.sections.iter().map(|section| {
        let header = section.header.and_then(|index| match &slots[index] {
            GroupSlot::Header { label, count, collapsed } => {
                Some((label.clone(), *count, *collapsed))
            }
            GroupSlot::Entry(_) => None,
        });
        IconSection {
            header,
            entries: section.cells.clone().filter_map(|visual| layout.entry_at(visual)).collect(),
        }
    }).collect()
}

/// 虚拟列表的一项是一个组标题，或者一排图标格子。
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum IconStrip {
    Header(usize),
    Cells(Range<usize>),
}

#[derive(Debug)]
struct IconStripSection {
    header: Option<usize>,
    cells: Range<usize>,
    first_strip: usize,
    first_cell_row: usize,
}

impl IconStripSection {
    fn start(&self) -> usize {
        self.header.unwrap_or(self.cells.start)
    }
}

/// 每组只保存一个槽位区间，换列时也不会复制整目录的条目下标。
#[derive(Debug)]
pub(super) struct IconStripLayout {
    pub(super) slots: Arc<Vec<GroupSlot>>,
    pub(super) columns: usize,
    pub(super) total_entries: usize,
    pub(super) revision: u64,
    sections: Vec<IconStripSection>,
    strips: usize,
    cell_rows: usize,
}

impl IconStripLayout {
    /// 用与实现条带相同的网格和组高度命中项目，避开标题和已折叠的组。
    pub(super) fn entries_in_rect(
        &self,
        [left, top, right, bottom]: [f64; 4],
        [width, height]: [f64; 2],
        header_height: f64,
    ) -> Vec<usize> {
        use super::interaction::intersecting_bands;

        let first_y = |section: &IconStripSection| {
            let headers = section.first_strip - section.first_cell_row + usize::from(section.header.is_some());
            section.first_cell_row as f64 * height + headers as f64 * header_height
        };
        let after_section = |section: &IconStripSection| {
            first_y(section) + section.cells.len().div_ceil(self.columns) as f64 * height
        };
        let start = self.sections.partition_point(|section| after_section(section) < top);
        let columns = intersecting_bands(left, right, width, width, self.columns);
        let mut hits = Vec::new();
        for section in self.sections[start..].iter().take_while(|section| first_y(section) <= bottom) {
            let y = first_y(section);
            let rows = section.cells.len().div_ceil(self.columns);
            for row in intersecting_bands(top - y, bottom - y, height, height, rows) {
                let cells = self.cells_in_row(section, row);
                for column in columns.clone().take_while(|column| *column < cells.len()) {
                    if let Some(index) = self.entry_at(cells.start + column) {
                        hits.push(index);
                    }
                }
            }
        }
        hits
    }

    pub(super) fn new(
        slots: Arc<Vec<GroupSlot>>,
        total_entries: usize,
        columns: usize,
        revision: u64,
    ) -> Self {
        let mut layout = Self {
            slots,
            columns: columns.max(1),
            total_entries,
            revision,
            sections: Vec::new(),
            strips: 0,
            cell_rows: 0,
        };
        if layout.slots.is_empty() {
            layout.push_section(None, 0..total_entries);
            return layout;
        }

        let mut start = 0;
        while start < layout.slots.len() {
            let (header, cells) = match &layout.slots[start] {
                GroupSlot::Header { count, collapsed, .. } => {
                    let begin = start + 1;
                    // 分组投影里的展开标题后正好跟着 count 个连续条目，折叠时只留标题。
                    let count = if *collapsed { 0 } else { *count };
                    let end = begin.saturating_add(count).min(layout.slots.len());
                    (Some(start), begin..end)
                }
                GroupSlot::Entry(_) => {
                    let end = layout.slots[start..].iter()
                        .position(|slot| matches!(slot, GroupSlot::Header { .. }))
                        .map_or(layout.slots.len(), |offset| start + offset);
                    (None, start..end)
                }
            };
            start = cells.end;
            layout.push_section(header, cells);
        }
        layout
    }

    fn push_section(&mut self, header: Option<usize>, cells: Range<usize>) {
        let rows = if cells.is_empty() { 0 } else { icon_strip_count(cells.len(), self.columns) };
        self.sections.push(IconStripSection {
            header,
            cells,
            first_strip: self.strips,
            first_cell_row: self.cell_rows,
        });
        self.strips += rows + usize::from(header.is_some());
        self.cell_rows += rows;
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.strips
    }

    pub(super) fn sections_len(&self) -> usize {
        self.sections.len()
    }

    /// 第 `index` 段的分组标题槽位（没有标题为 `None`）、格子槽位与行数。
    ///
    /// 分组渲染把每段拆成「标题 + 组内等高格子行」，避免标题与格子行混在同一条虚拟流里：
    /// WinUI `StackLayout` 按已实现项的平均高度估算总高度，32 / 179 两种高度混排会让
    /// 滚动条在底部反复重估而抖动；组内行等高后每个 repeater 的总高是确定的。
    pub(super) fn section_layout(
        &self,
        index: usize,
    ) -> Option<(Option<usize>, Range<usize>, usize)> {
        let section = self.sections.get(index)?;
        let rows = if section.cells.is_empty() {
            0
        } else {
            section.cells.len().div_ceil(self.columns)
        };
        Some((section.header, section.cells.clone(), rows))
    }

    /// 视觉格子 → `(段下标, 段内行号)`，供分组渲染时定位组内 repeater 的滚入项。
    pub(super) fn section_row_for_visual(&self, visual: usize) -> Option<(usize, usize)> {
        let index = self.sections.partition_point(|section| section.start() <= visual);
        let section_index = index.checked_sub(1)?;
        let section = self.sections.get(section_index)?;
        section
            .cells
            .contains(&visual)
            .then(|| (section_index, (visual - section.cells.start) / self.columns))
    }

    #[cfg(test)]
    pub(super) fn strip_at(&self, strip: usize) -> Option<IconStrip> {
        if strip >= self.strips {
            return None;
        }
        let section = self.sections.partition_point(|section| section.first_strip <= strip);
        let section = self.sections.get(section.checked_sub(1)?)?;
        let relative = strip - section.first_strip;
        if let Some(header) = section.header.filter(|_| relative == 0) {
            return Some(IconStrip::Header(header));
        }
        let row = relative - usize::from(section.header.is_some());
        Some(IconStrip::Cells(self.cells_in_row(section, row)))
    }

    pub(super) fn entry_at(&self, visual: usize) -> Option<usize> {
        match self.slots.get(visual) {
            Some(GroupSlot::Entry(index)) => Some(*index),
            None if self.slots.is_empty() && visual < self.total_entries => Some(visual),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(super) fn strip_for_visual(&self, visual: usize) -> Option<usize> {
        let (section, offset) = self.cell_position(visual)?;
        Some(section.first_strip + usize::from(section.header.is_some()) + offset / self.columns)
    }

    fn cell_position(&self, visual: usize) -> Option<(&IconStripSection, usize)> {
        let index = self.sections.partition_point(|section| section.start() <= visual);
        let section = self.sections.get(index.checked_sub(1)?)?;
        section.cells.contains(&visual).then(|| (section, visual - section.cells.start))
    }

    fn cells_in_row(&self, section: &IconStripSection, row: usize) -> Range<usize> {
        let offset = icon_strip_range(row, self.columns, section.cells.len());
        (section.cells.start + offset.start)..(section.cells.start + offset.end)
    }

    fn cell_row(&self, row: usize) -> Option<Range<usize>> {
        if row >= self.cell_rows {
            return None;
        }
        let section = self.sections.partition_point(|section| section.first_cell_row <= row);
        let section = self.sections.get(section.checked_sub(1)?)?;
        Some(self.cells_in_row(section, row - section.first_cell_row))
    }

    /// 方向键沿真实格子导航；跨组跳过标题，目标行较短时落在最后一格。
    pub(super) fn navigation_target(
        &self,
        key: VirtualKey,
        current: Option<usize>,
        page_cell_rows: usize,
    ) -> Option<usize> {
        let last_row = self.cell_rows.checked_sub(1)?;
        match key {
            VirtualKey::HOME => return self.cell_row(0).map(|cells| cells.start),
            VirtualKey::END => return self.cell_row(last_row).map(|cells| cells.end - 1),
            VirtualKey::LEFT | VirtualKey::RIGHT | VirtualKey::UP | VirtualKey::DOWN
            | VirtualKey::PAGE_UP | VirtualKey::PAGE_DOWN => {}
            _ => return None,
        }
        let Some((section, offset)) = current.and_then(|visual| self.cell_position(visual)) else {
            return self.cell_row(0).map(|cells| cells.start);
        };
        let row = section.first_cell_row + offset / self.columns;
        let column = offset % self.columns;
        let cells = self.cell_row(row)?;
        let visual = cells.start + column;
        let target_row = match key {
            VirtualKey::LEFT => {
                return Some(if column > 0 {
                    visual - 1
                } else {
                    row.checked_sub(1).and_then(|row| self.cell_row(row))
                        .map_or(visual, |cells| cells.end - 1)
                });
            }
            VirtualKey::RIGHT => {
                return Some(if visual + 1 < cells.end {
                    visual + 1
                } else {
                    self.cell_row(row + 1).map_or(visual, |cells| cells.start)
                });
            }
            VirtualKey::UP => row.saturating_sub(1),
            VirtualKey::DOWN => (row + 1).min(last_row),
            VirtualKey::PAGE_UP => row.saturating_sub(page_cell_rows),
            VirtualKey::PAGE_DOWN => row.saturating_add(page_cell_rows).min(last_row),
            _ => return None,
        };
        self.cell_row(target_row).map(|cells| (cells.start + column).min(cells.end - 1))
    }
}

/// 图标网格按「一行格子 = 一条虚拟行」切分后的条带数。
pub(super) fn icon_strip_count(total: usize, columns: usize) -> usize {
    total.div_ceil(columns.max(1)).max(1)
}

/// 第 `strip` 条虚拟行覆盖的条目下标范围（越界时为空）。
pub(super) fn icon_strip_range(strip: usize, columns: usize, total: usize) -> Range<usize> {
    let columns = columns.max(1);
    let start = strip.saturating_mul(columns).min(total);
    start..start.saturating_add(columns).min(total)
}

/// 分组布局：把「每条条目属于哪个组」压成视觉行。
///
/// `labels` 与 `visible_entries` 一一对应（进来之前已经按当前排序方式排好），
/// 返回的 `Entry(i)` 指回同一个下标。组内顺序原样保留；组间按档位与组名排，
/// `descending` 只翻组间顺序——组内已经是排序结果，再翻一次就反了。
pub(super) fn group_layout(
    labels: &[(u8, String)],
    descending: bool,
    collapsed: &HashSet<String>,
) -> Vec<GroupSlot> {
    if labels.is_empty() {
        return Vec::new();
    }

    let mut groups: Vec<(u8, String)> = labels.to_vec();
    groups.sort();
    groups.dedup();
    if descending {
        groups.reverse();
    }
    let order: Vec<String> = groups.into_iter().map(|(_, label)| label).collect();
    let labels: Vec<String> = labels.iter().map(|(_, label)| label.clone()).collect();
    assemble_group_slots(&labels, &order, collapsed)
}

/// 图库的月份分组：拍摄日期优先，没有该属性时退回修改时间；都读不到归「未知」。
///
/// 序号 `i64::MIN` 让「未知」在时间倒序里排到最后。
pub(super) fn gallery_month_order(entry: &Entry) -> (i64, String) {
    let time = if entry.date_taken != FileTime::ZERO {
        entry.date_taken
    } else {
        entry.mtime
    };
    format::month(time).unwrap_or((i64::MIN, "未知".to_string()))
}

/// 图库分组布局：月份从新到旧，「未知」在最后。组内保持当前排序结果。
pub(super) fn gallery_group_layout(
    labels: &[(i64, String)],
    collapsed: &HashSet<String>,
) -> Vec<GroupSlot> {
    if labels.is_empty() {
        return Vec::new();
    }
    let mut groups: Vec<(i64, String)> = labels.to_vec();
    groups.sort();
    groups.dedup();
    // 时间倒序；`i64::MIN`（未知）在最后。
    groups.sort_by_key(|(id, _)| std::cmp::Reverse(*id));
    let order: Vec<String> = groups.into_iter().map(|(_, label)| label).collect();
    let labels: Vec<String> = labels.iter().map(|(_, label)| label.clone()).collect();
    assemble_group_slots(&labels, &order, collapsed)
}

/// 按给定的组顺序把条目切成「标题 + 连续条目」。
///
/// 稳定排序：同组条目维持进来时的顺序（排序已经做过，不能再重排）。
fn assemble_group_slots(
    labels: &[String],
    order: &[String],
    collapsed: &HashSet<String>,
) -> Vec<GroupSlot> {
    let ordinal: HashMap<&str, usize> = order
        .iter()
        .enumerate()
        .map(|(index, label)| (label.as_str(), index))
        .collect();

    let mut indices: Vec<usize> = (0..labels.len()).collect();
    indices.sort_by_key(|&index| ordinal.get(labels[index].as_str()).copied().unwrap_or(0));

    let mut slots: Vec<GroupSlot> = Vec::with_capacity(indices.len() + order.len());
    let mut position = 0;
    while position < indices.len() {
        let label = labels[indices[position]].clone();
        let start = position;
        while position < indices.len() && labels[indices[position]] == label {
            position += 1;
        }
        let is_collapsed = collapsed.contains(&label);
        slots.push(GroupSlot::Header {
            label,
            count: position - start,
            collapsed: is_collapsed,
        });
        if !is_collapsed {
            slots.extend(
                indices[start..position]
                    .iter()
                    .map(|&index| GroupSlot::Entry(index)),
            );
        }
    }
    slots
}

/// 一条条目的分组档位与标签。
///
/// 档位（第一个返回值）决定组的先后，而不是按标签排序：原生的大小组是
/// 「空 → 微小 → 小 → 中 → 大 → 特大」、日期组是「今天 → 很久以前」，
/// 这些顺序与字符串排序无关。名称与类型组没有固有次序，用同一个档位值，
/// 由组名升序决定先后。
pub(super) fn group_order(
    key: SortKey,
    entry: &Entry,
    show_extension: bool,
    now_days: i64,
) -> (u8, String) {
    match key {
        SortKey::Name => (0, name_group(&display_name(entry, show_extension))),
        SortKey::Type => {
            let label = format::entry_kind(entry);
            let rank = u8::from(entry.network.is_some() && label != "计算机");
            (rank, label)
        }
        SortKey::Size => (size_rank(entry.size, entry.is_dir), size_group(entry.size, entry.is_dir)),
        // 创建日期与修改日期用同一套日期桶，只是取的时间字段不同。
        SortKey::DateModified => (
            date_rank(entry.mtime, now_days),
            date_group(entry.mtime, now_days),
        ),
        SortKey::DateCreated => (
            date_rank(entry.ctime, now_days),
            date_group(entry.ctime, now_days),
        ),
        // 按路径分组就是"按所在文件夹分组"：搜索结果跨目录时最有用。
        // 「分组依据」菜单目前不提供这一项，这里只是让枚举保持完整。
        SortKey::Path => {
            let parent = entry
                .parent
                .as_path()
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            if parent.is_empty() {
                (0, "本地磁盘".to_string())
            } else {
                (0, parent)
            }
        }
        // 属性列：按展示文本分组，未读到时用"无标记 / 无作者 / 无标题"兜底。
        SortKey::Tags => (0, property_group(entry.tags.as_deref(), "无标记")),
        SortKey::Authors => (0, property_group(entry.authors.as_deref(), "无作者")),
        SortKey::Title => (0, property_group(entry.title.as_deref(), "无标题")),
        // 拍摄日期与修改日期共用日期桶；没有该属性的文件落到「未知」。
        SortKey::DateTaken => (
            date_rank(entry.date_taken, now_days),
            date_group(entry.date_taken, now_days),
        ),
        // 评级：5 星在前，未评级单独一档（与降序排序一致）。
        SortKey::Rating => (rating_rank(entry.rating), rating_group(entry.rating)),
        SortKey::Copyright => (0, property_group(entry.copyright.as_deref(), "无版权")),
        SortKey::Artist => (0, property_group(entry.artist.as_deref(), "无艺术家")),
        SortKey::Album => (0, property_group(entry.album.as_deref(), "无专辑")),
        // 时长按展示文本分组：没有该属性时单独一档。
        SortKey::Duration => (0, duration_group(entry.duration)),
        // 回收站列：原位置按所在目录分组，删除日期与修改日期共用日期桶。
        SortKey::OriginalLocation => (
            0,
            property_group(entry.original_location.as_deref(), "无原位置"),
        ),
        SortKey::Shared => (0, property_group(entry.sharing.status, "未知")),
        SortKey::SharedWith => (0, property_group(entry.sharing.shared_with.as_deref(), "未知")),
        SortKey::Status => (0, property_group(entry.cloud.map(|state| state.label()), "未知")),
        SortKey::DateDeleted => (
            date_rank(entry.date_deleted, now_days),
            date_group(entry.date_deleted, now_days),
        ),
        // 访问日期与修改日期共用日期桶，只是取 `atime`；虚拟位置没有值时落到「未知」。
        SortKey::DateAccessed => (
            date_rank(entry.atime, now_days),
            date_group(entry.atime, now_days),
        ),
        // 属性按展示文本分组（「普通」「只读、隐藏」这类），没有固有次序。
        SortKey::Attributes => (0, cabin_core::entry::attributes_text(entry.attrs)),
        // 备注 / 主题是文档属性文本，没写过的文件归入「无备注 / 无主题」。
        SortKey::Comments => (0, property_group(entry.comments.as_deref(), "无备注")),
        SortKey::Subject => (0, property_group(entry.subject.as_deref(), "无主题")),
        // 追加属性列按单元格展示文本分组；没有该属性的项落到「未指定」。
        SortKey::Extra(column) => (0, property_group(Some(entry.extra_text(column)), "未指定")),
    }
}

fn duration_group(duration: u64) -> String {
    let text = format::duration(duration);
    if text.is_empty() {
        "无时长".to_string()
    } else {
        text
    }
}

fn property_group(value: Option<&str>, empty: &str) -> String {
    value.filter(|text| !text.is_empty()).unwrap_or(empty).to_string()
}

/// 列头可排序的列 → 排序键。
pub(super) fn sort_key_for(column: ColumnId) -> Option<SortKey> {
    match column {
        ColumnId::Name => Some(SortKey::Name),
        ColumnId::DateModified => Some(SortKey::DateModified),
        ColumnId::DateCreated => Some(SortKey::DateCreated),
        ColumnId::Type => Some(SortKey::Type),
        ColumnId::Size => Some(SortKey::Size),
        // 路径列可排序：搜索结果与「添加到列 → 路径」都走这条。
        ColumnId::Path => Some(SortKey::Path),
        ColumnId::Tags => Some(SortKey::Tags),
        ColumnId::Authors => Some(SortKey::Authors),
        ColumnId::Title => Some(SortKey::Title),
        ColumnId::DateTaken => Some(SortKey::DateTaken),
        ColumnId::Rating => Some(SortKey::Rating),
        ColumnId::Copyright => Some(SortKey::Copyright),
        ColumnId::Artist => Some(SortKey::Artist),
        ColumnId::Album => Some(SortKey::Album),
        ColumnId::Duration => Some(SortKey::Duration),
        ColumnId::OriginalLocation => Some(SortKey::OriginalLocation),
        ColumnId::DateDeleted => Some(SortKey::DateDeleted),
        ColumnId::Shared => Some(SortKey::Shared),
        ColumnId::SharedWith => Some(SortKey::SharedWith),
        ColumnId::Status => Some(SortKey::Status),
        ColumnId::DateAccessed => Some(SortKey::DateAccessed),
        ColumnId::Attributes => Some(SortKey::Attributes),
        ColumnId::Comments => Some(SortKey::Comments),
        ColumnId::Subject => Some(SortKey::Subject),
        // 追加属性列（VIEW-2）：排序键随列 id 走，比较用 `columns::EXTRA_COLUMNS` 的定义。
        other if cabin_core::columns::extra_spec(other).is_some() => Some(SortKey::Extra(other)),
        _ => None,
    }
}

/// 列筛选的桶标签。
///
/// 名称列按原生的固定五桶（0-9 / A-H / I-P / Q-Z / 其他），不复用分组的
/// "每个汉字首字一组"，否则中文目录的筛选菜单会长到点不完。
pub(super) fn filter_bucket(column: ColumnId, entry: &Entry, show_extension: bool, now_days: i64) -> String {
    match column {
        ColumnId::Name => name_filter_bucket(&display_name(entry, show_extension)),
        ColumnId::DateModified => date_group(entry.mtime, now_days),
        ColumnId::DateCreated => date_group(entry.ctime, now_days),
        ColumnId::Type => format::entry_kind_text(entry),
        ColumnId::Size => size_group(entry.size, entry.is_dir),
        ColumnId::Path => entry
            .parent
            .as_path()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        ColumnId::Tags => property_group(entry.tags.as_deref(), "无标记"),
        ColumnId::Authors => property_group(entry.authors.as_deref(), "无作者"),
        ColumnId::Title => property_group(entry.title.as_deref(), "无标题"),
        ColumnId::DateTaken => date_group(entry.date_taken, now_days),
        ColumnId::Rating => rating_group(entry.rating),
        ColumnId::Copyright => property_group(entry.copyright.as_deref(), "无版权"),
        ColumnId::Artist => property_group(entry.artist.as_deref(), "无艺术家"),
        ColumnId::Album => property_group(entry.album.as_deref(), "无专辑"),
        ColumnId::Duration => duration_group(entry.duration),
        ColumnId::OriginalLocation => {
            property_group(entry.original_location.as_deref(), "无原位置")
        }
        ColumnId::Shared => property_group(entry.sharing.status, "未知"),
        ColumnId::SharedWith => property_group(entry.sharing.shared_with.as_deref(), "未知"),
        ColumnId::Status => property_group(entry.cloud.map(|state| state.label()), "未知"),
        ColumnId::DateDeleted => date_group(entry.date_deleted, now_days),
        ColumnId::DateAccessed => date_group(entry.atime, now_days),
        // 属性与「属性」对话框共用同一套词：桶就是那一串标记文案的本身。
        ColumnId::Attributes => cabin_core::entry::attributes_text(entry.attrs),
        ColumnId::Comments => property_group(entry.comments.as_deref(), "无备注"),
        ColumnId::Subject => property_group(entry.subject.as_deref(), "无主题"),
        // 追加属性列：桶就是已格式化的单元格文本。
        other => entry.extra_text(other).to_string(),
    }
}

/// 筛选桶的显示文本。
///
/// `filter_bucket` 的输出同时是条件键：排序、匹配、持久化与标签恢复都按中文规范值走，
/// 语言切换后旧条件还能对上。所以翻译只能发生在生成菜单项的这一刻，与分组标题
/// `RowProjection::paint` 的「键保持中文、绘制时 `tr`」是同一条通道。
pub(super) fn display_filter_label(column: ColumnId, label: &str) -> String {
    display_filter_label_in(cabin_core::i18n::lang(), column, label)
}

/// 兜底分支允许翻译的固定标签。
///
/// 只有这些「没读到属性」的占位词是产品文案；标记 / 作者 / 标题 / 目录名 / 原位置
/// 都是用户数据，即使恰好与词典词同形（标记就叫「只读」）也必须原样返回。
const FIXED_FILTER_LABELS: [&str; 11] = [
    "无标记",
    "无作者",
    "无标题",
    "无版权",
    "无艺术家",
    "无专辑",
    "无时长",
    "无原位置",
    "无备注",
    "无主题",
    "未知",
];

/// 指定语言版本：全局语言是进程级状态，并行测试里改它会互相干扰。
pub(super) fn display_filter_label_in(
    language: cabin_core::i18n::Lang,
    column: ColumnId,
    label: &str,
) -> String {
    use cabin_core::i18n::tr_in;
    match column {
        // 固定桶：日期 / 大小 / 名称字母段 / 评级 / 云状态。
        ColumnId::Name
        | ColumnId::DateModified
        | ColumnId::DateCreated
        | ColumnId::DateTaken
        | ColumnId::DateDeleted
        | ColumnId::DateAccessed
        | ColumnId::Size
        | ColumnId::Rating
        | ColumnId::Status => tr_in(language, label).to_string(),
        // 类型桶是「JPG 文件」这种模板串，按规范值拆扩展名再拼译文。
        ColumnId::Type => format::entry_kind_display_text_in(language, label),
        // 属性桶是「只读、隐藏」这种组合串，没有整串译文，按词元翻译。
        ColumnId::Attributes => cabin_core::entry::attributes_display_text_in(language, label),
        // 兜底只翻固定占位词；用户数据原样返回。
        _ if FIXED_FILTER_LABELS.contains(&label) => tr_in(language, label).to_string(),
        _ => label.to_string(),
    }
}

/// 属性列的组合串显示文本（「只读、隐藏」→ "Read-only, Hidden"）。
///
/// 实现下沉在 `cabin_core::entry::attributes_display_text`：属性列、分组标题、
/// 详细信息窗格、属性对话框四处共用同一份规则。`attribute_text` 的中文规范值
/// 仍是分组 / 筛选的身份。
pub(super) fn display_attributes(text: &str) -> String {
    cabin_core::entry::attributes_display_text(text)
}

/// 与 `filter_bucket` 一一对应的桶顺序；大小 / 日期有固有次序，不能按字符串排。
pub(super) const NAME_FILTER_BUCKETS: [&str; 5] = ["0 - 9", "A - H", "I - P", "Q - Z", "其他"];

pub(super) const DATE_FILTER_BUCKETS: [&str; 9] = [
    "今天",
    "昨天",
    "本周早些时候",
    "上周",
    "本月早些时候",
    "上个月",
    "今年早些时候",
    "很久以前",
    "未知",
];

pub(super) const SIZE_FILTER_BUCKETS: [&str; 7] = [
    "空",
    "微小 (0 - 16 KB)",
    "小 (16 KB - 1 MB)",
    "中 (1 - 16 MB)",
    "大 (16 - 128 MB)",
    "特大 (> 128 MB)",
    "文件夹",
];

/// 评级的筛选桶：星级从高到低，未评级单独一档。
pub(super) const RATING_FILTER_BUCKETS: [&str; 6] =
    ["5 星", "4 星", "3 星", "2 星", "1 星", "无评级"];

/// 评级的分组 / 筛选文案。超过五颗的坏值按五星显示。
pub(super) fn rating_group(stars: u8) -> String {
    match stars {
        0 => "无评级".to_string(),
        stars => format!("{} 星", stars.min(5)),
    }
}

/// 评级的组序：5 星在前，未评级最后。
pub(super) fn rating_rank(stars: u8) -> u8 {
    match stars {
        0 => 6,
        stars => 5 - stars.min(5),
    }
}

pub(super) fn name_filter_bucket(name: &str) -> String {
    let Some(first) = name.chars().next() else {
        return "其他".to_string();
    };
    let first = first.to_uppercase().next().unwrap_or(first);
    if first.is_ascii_digit() {
        return "0 - 9".to_string();
    }
    if first.is_ascii_alphabetic() {
        let bucket = ((first as u8 - b'A') / 8).min(2);
        let start = b'A' + bucket * 8;
        let end = if bucket == 2 { b'Z' } else { start + 7 };
        return format!("{} - {}", start as char, end as char);
    }
    "其他".to_string()
}

pub(super) fn filter_rank(column: ColumnId, label: &str) -> usize {
    let buckets: &[&str] = match column {
        ColumnId::Name => &NAME_FILTER_BUCKETS,
        ColumnId::DateModified => &DATE_FILTER_BUCKETS,
        ColumnId::DateCreated => &DATE_FILTER_BUCKETS,
        ColumnId::DateTaken => &DATE_FILTER_BUCKETS,
        ColumnId::DateDeleted => &DATE_FILTER_BUCKETS,
        ColumnId::DateAccessed => &DATE_FILTER_BUCKETS,
        ColumnId::Rating => &RATING_FILTER_BUCKETS,
        ColumnId::Size => &SIZE_FILTER_BUCKETS,
        // 类型 / 路径 / 属性列没有固有桶序，按标签字母序。
        ColumnId::Type
        | ColumnId::Path
        | ColumnId::Tags
        | ColumnId::Authors
        | ColumnId::Title
        | ColumnId::Copyright
        | ColumnId::Artist
        | ColumnId::Album
        | ColumnId::Duration
        | ColumnId::Shared
        | ColumnId::SharedWith
        | ColumnId::Status
        | ColumnId::Attributes
        | ColumnId::Comments
        | ColumnId::Subject
        | ColumnId::OriginalLocation => {
            return 0;
        }
        // 追加属性列同样没有固有桶序。
        _ => return 0,
    };
    buckets
        .iter()
        .position(|bucket| *bucket == label)
        .unwrap_or(buckets.len())
}

/// 名称分组：数字一桶、字母按 8 个一组、其它按首字（中文就这样按首字分）。
pub(super) fn name_group(name: &str) -> String {
    let Some(first) = name.chars().next() else {
        return "其他".to_string();
    };
    let first = first.to_uppercase().next().unwrap_or(first);
    if first.is_ascii_digit() {
        return "0 - 9".to_string();
    }
    if first.is_ascii_alphabetic() {
        // 26 个字母分三桶：A-H / I-P / Q-Z（原生就是这三段，最后一桶 10 个）。
        let bucket = ((first as u8 - b'A') / 8).min(2);
        let start = b'A' + bucket * 8;
        let end = if bucket == 2 { b'Z' } else { start + 7 };
        return format!("{} - {}", start as char, end as char);
    }
    first.to_string()
}

/// 大小的组序。标签由 `size_group` 按档位取，两者共用这一处边界，
/// 免得"档位"与"文案"各写一遍后对不上。
pub(super) fn size_rank(size: u64, is_dir: bool) -> u8 {
    if is_dir {
        return 6;
    }
    const KB: u64 = 1024;
    match size {
        0 => 0,
        _ if size <= 16 * KB => 1,
        // 上界取开区间：1 MB 整属于「中」而不是「小」，与标签的写法一致。
        _ if size < 1024 * KB => 2,
        _ if size < 16 * 1024 * KB => 3,
        _ if size < 128 * 1024 * KB => 4,
        _ => 5,
    }
}

/// 大小分组（与原生一致：空 / 微小 / 小 / 中 / 大 / 特大）。
pub(super) fn size_group(size: u64, is_dir: bool) -> String {
    match size_rank(size, is_dir) {
        0 => "空".to_string(),
        1 => "微小 (0 - 16 KB)".to_string(),
        2 => "小 (16 KB - 1 MB)".to_string(),
        3 => "中 (1 - 16 MB)".to_string(),
        4 => "大 (16 - 128 MB)".to_string(),
        5 => "特大 (> 128 MB)".to_string(),
        _ => "文件夹".to_string(),
    }
}

/// 距今多少天（负数 = 未来）。时间读不出来时返回 `None`。
pub(super) fn date_age_days(mtime: cabin_core::FileTime, now_days: i64) -> Option<i64> {
    // `FileTime::ZERO` 是「没拿到时间」，按未知处理：换算成 1601 年会把它塞进「很久以前」。
    if mtime == cabin_core::FileTime::ZERO {
        return None;
    }
    let system = mtime.to_system_time()?;
    #[allow(clippy::cast_possible_wrap)]
    let days = system
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| (elapsed.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    Some(now_days - days)
}

/// 日期组的先后。原生是 8 档，从「今天」一路排到「很久以前」。
pub(super) fn date_rank(mtime: cabin_core::FileTime, now_days: i64) -> u8 {
    match date_age_days(mtime, now_days) {
        None => 8,
        // 未来时间（时钟不同步、文件来自别处）也归到"今天"，不要造出一个空组。
        Some(age) => match age {
            i64::MIN..=0 => 0,
            1 => 1,
            2..=6 => 2,
            7..=13 => 3,
            14..=30 => 4,
            31..=60 => 5,
            61..=365 => 6,
            _ => 7,
        },
    }
}

/// 修改日期分组。档位与文案一一对应，共用 `date_rank` 的边界。
pub(super) fn date_group(mtime: cabin_core::FileTime, now_days: i64) -> String {
    match date_rank(mtime, now_days) {
        0 => "今天".to_string(),
        1 => "昨天".to_string(),
        2 => "本周早些时候".to_string(),
        3 => "上周".to_string(),
        4 => "本月早些时候".to_string(),
        5 => "上个月".to_string(),
        6 => "今年早些时候".to_string(),
        7 => "很久以前".to_string(),
        _ => "未知".to_string(),
    }
}

/// 列表里显示的名字。
///
/// 「隐藏已知扩展名」只对**注册过**的类型生效：`报告.docx` 显示 `报告`，
/// 但没装关联的 `data.xyz` 仍显示全名——这是 Explorer 的行为，也是判断
/// 「这个文件到底能不能双击打开」的唯一线索。
pub(super) fn display_name(entry: &Entry, show_extension: bool) -> String {
    if show_extension || entry.is_dir {
        return entry.name().to_string();
    }
    match entry.extension() {
        Some(ext) if cabin_shell_win::is_known_extension(ext) => {
            entry.display_name(false).to_string()
        }
        _ => entry.name().to_string(),
    }
}

#[cfg(test)]
mod icon_strip_tests {
    use super::*;

    fn grouped_layout(columns: usize) -> IconStripLayout {
        let header = |label: &str, count, collapsed| GroupSlot::Header {
            label: label.into(),
            count,
            collapsed,
        };
        IconStripLayout::new(
            Arc::new(vec![
                header("A", 4, false),
                GroupSlot::Entry(8),
                GroupSlot::Entry(2),
                GroupSlot::Entry(3),
                GroupSlot::Entry(7),
                header("B", 2, true),
                header("C", 2, false),
                GroupSlot::Entry(1),
                GroupSlot::Entry(9),
                header("D", 2, true),
            ]),
            10,
            columns,
            0,
        )
    }

    #[test]
    fn gallery_months_run_newest_first_and_unknown_last() {
        let labels = vec![
            (2024 * 12 + 1, "2024年2月".to_string()),
            (i64::MIN, "未知".to_string()),
            (2024 * 12 + 11, "2024年12月".to_string()),
            (2024 * 12, "2024年1月".to_string()),
        ];
        let slots = gallery_group_layout(&labels, &HashSet::new());
        let headers: Vec<&str> = slots
            .iter()
            .filter_map(|slot| match slot {
                GroupSlot::Header { label, .. } => Some(label.as_str()),
                GroupSlot::Entry(_) => None,
            })
            .collect();
        assert_eq!(headers, vec!["2024年12月", "2024年2月", "2024年1月", "未知"]);
    }

    #[test]
    fn grouped_icon_strips_preserve_headers_and_reflow_visible_entries() {
        let layout = grouped_layout(3);
        assert_eq!(
            (0..layout.len()).filter_map(|strip| layout.strip_at(strip)).collect::<Vec<_>>(),
            vec![
                IconStrip::Header(0),
                IconStrip::Cells(1..4),
                IconStrip::Cells(4..5),
                IconStrip::Header(5),
                IconStrip::Header(6),
                IconStrip::Cells(7..9),
                IconStrip::Header(9),
            ]
        );
        assert_eq!(layout.strip_for_visual(5), None);
        assert_eq!(layout.strip_for_visual(3), Some(1));
        assert_eq!(grouped_layout(2).strip_for_visual(3), Some(2));
        assert_eq!(layout.entry_at(3), Some(3));
        assert_eq!(layout.entry_at(7), Some(1));
    }

    #[test]
    fn grouped_sections_expose_header_rows_and_local_row_index() {
        let layout = grouped_layout(3);
        assert_eq!(layout.sections_len(), 4);
        let sections: Vec<_> = (0..layout.sections_len())
            .map(|index| layout.section_layout(index).expect("段应存在"))
            .collect();
        assert_eq!(
            sections,
            vec![
                (Some(0), 1..5, 2),
                (Some(5), 6..6, 0),
                (Some(6), 7..9, 1),
                (Some(9), 10..10, 0),
            ]
        );
        // 第 4 个条目在 A 段第 0 行，槽位 4 在同一段第 1 行；折叠组没有格子，仍能按段定位。
        assert_eq!(layout.section_row_for_visual(3), Some((0, 0)));
        assert_eq!(layout.section_row_for_visual(4), Some((0, 1)));
        assert_eq!(layout.section_row_for_visual(7), Some((2, 0)));
        assert_eq!(layout.section_row_for_visual(5), None);
    }

    #[test]
    fn grouped_icon_navigation_skips_headers_and_clamps_short_rows() {
        let layout = grouped_layout(3);
        let next = |key, visual| layout.navigation_target(key, visual, 2);
        assert_eq!(next(VirtualKey::DOWN, Some(3)), Some(4));
        assert_eq!(next(VirtualKey::DOWN, Some(4)), Some(7));
        assert_eq!(next(VirtualKey::UP, Some(8)), Some(4));
        assert_eq!(next(VirtualKey::RIGHT, Some(4)), Some(7));
        assert_eq!(next(VirtualKey::LEFT, Some(7)), Some(4));
        assert_eq!(next(VirtualKey::HOME, None), Some(1));
        assert_eq!(next(VirtualKey::END, None), Some(8));
        assert_eq!(next(VirtualKey::PAGE_DOWN, Some(2)), Some(8));
        assert_eq!(next(VirtualKey::PAGE_UP, Some(8)), Some(2));
    }

    #[test]
    fn large_icon_grids_keep_every_cell_addressable() {
        // 10 万项不分组：条带数 = ceil(n / 列数)，首尾与跨行格子都能反查回同一条带。
        let total = 100_000usize;
        let columns = 8usize;
        let layout = IconStripLayout::new(Arc::new(Vec::new()), total, columns, 1);
        assert_eq!(layout.len(), total.div_ceil(columns));
        for visual in [0, columns - 1, columns, 50_001, total - 1] {
            let strip = layout.strip_for_visual(visual).expect("格子应有条带");
            match layout.strip_at(strip) {
                Some(IconStrip::Cells(range)) => {
                    assert!(range.contains(&visual), "条带 {strip} 应包含第 {visual} 格");
                    assert_eq!(layout.entry_at(visual), Some(visual));
                }
                other => panic!("第 {strip} 条应是格子排：{other:?}"),
            }
        }
        // 20 组 × 每组 500 项、10 列：最后一组的最后一格仍能按视觉下标找回所在条带。
        let total = 10_000usize;
        let slots: Vec<GroupSlot> = (0..20)
            .flat_map(|group| {
                let mut slots = vec![GroupSlot::Header {
                    label: format!("组 {group}"),
                    count: 500,
                    collapsed: false,
                }];
                slots.extend((0..500).map(|index| GroupSlot::Entry(group * 500 + index)));
                slots
            })
            .collect();
        let layout = IconStripLayout::new(Arc::new(slots), total, 10, 2);
        let last_visual = layout.slots.len() - 1;
        assert_eq!(layout.entry_at(last_visual), Some(total - 1));
        let strip = layout.strip_for_visual(last_visual).expect("最后一项应可定位");
        match layout.strip_at(strip) {
            Some(IconStrip::Cells(range)) => assert!(range.contains(&last_visual)),
            other => panic!("最后一项应在格子排里：{other:?}"),
        }
    }
}
