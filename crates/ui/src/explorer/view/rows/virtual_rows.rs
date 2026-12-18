use super::*;

pub(in crate::explorer) enum VirtualRows {
    Listing {
        rows: RowProjection,
        entries: Arc<Vec<Arc<Entry>>>,
    },
    Search {
        entries: Arc<Vec<Arc<Entry>>>,
        groups: Arc<Vec<GroupSlot>>,
        format: RowCacheKey,
        icons: LoadedIcons,
        visuals: RowVisualState,
    },
}

impl VirtualRows {
    pub(in crate::explorer) fn len(&self) -> usize {
        match self {
            Self::Listing { rows, .. } => rows.len(),
            Self::Search { entries, groups, .. } if groups.is_empty() => entries.len(),
            Self::Search { groups, .. } => groups.len(),
        }
    }

    pub(in crate::explorer) fn key(&self, index: usize) -> Key {
        // 条目的 Arc 在排序和分组变化时保持身份。标题用奇数键，和条目地址分开。
        Key::from(self.entry(index).map_or(index * 2 + 1, |entry| Arc::as_ptr(entry) as usize))
    }

    pub(in crate::explorer) fn entry(&self, index: usize) -> Option<&Arc<Entry>> {
        let (entries, groups) = self.order();
        visible_entry_at(entries, groups, index)
    }

    pub(in crate::explorer) fn order(&self) -> (&Arc<Vec<Arc<Entry>>>, &Arc<Vec<GroupSlot>>) {
        match self {
            Self::Listing { rows, entries } => (entries, &rows.groups),
            Self::Search { entries, groups, .. } => (entries, groups),
        }
    }

    /// 视觉行的位置播报；组标题没有序号（`None`）。
    pub(in crate::explorer) fn position(&self, visual: usize, listed: &GroupVisible) -> Option<(usize, usize)> {
        let (entries, groups) = self.order();
        let entry = entry_index_at(groups, entries.len(), visual)?;
        Some(entry_position(listed, entries.len(), entry))
    }

    pub(in crate::explorer) fn key_set_revision(&self) -> u64 {
        let (entries, groups) = self.order();
        // 旧布局的闭包与新布局同时持有各自的 Arc，地址不会在比较时被复用。
        if groups.is_empty() { Arc::as_ptr(entries) as u64 } else { Arc::as_ptr(groups) as u64 }
    }

    pub(in crate::explorer) fn row(&self, index: usize) -> Row {
        match self {
            Self::Listing { rows, .. } => rows.paint(index).unwrap_or_else(Row::empty),
            Self::Search { entries, groups, format, icons, visuals } => {
                let entry_index = match groups.get(index) {
                    Some(GroupSlot::Header { label, count, collapsed }) => {
                        return Row::group_header(label, *count, *collapsed);
                    }
                    Some(GroupSlot::Entry(entry_index)) => *entry_index,
                    None => index,
                };
                let mut row = entries.get(entry_index).map_or_else(Row::empty, |entry| {
                    listing_row(entry, *format, icons)
                });
                visuals.apply(entry_index, &mut row);
                row
            }
        }
    }
}

pub(in crate::explorer) fn visible_entry_at<'a>(
    entries: &'a [Arc<Entry>],
    groups: &[GroupSlot],
    visual: usize,
) -> Option<&'a Arc<Entry>> {
    match groups.get(visual) {
        Some(GroupSlot::Entry(index)) => entries.get(*index),
        None if groups.is_empty() => entries.get(visual),
        _ => None,
    }
}

