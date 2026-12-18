//! 把列头所选的桶映射为核心列表使用的筛选谓词。

use super::*;

struct ListingColumnFilter(ColumnFilters);

impl EntryFilter for ListingColumnFilter {
    fn matches(&self, entry: &Entry) -> bool {
        self.0.iter().all(|(&column, criteria)| {
            criteria.labels.contains(&filter_bucket(
                column,
                entry,
                criteria.show_extension,
                criteria.today_days,
            ))
        })
    }
}

impl ExplorerView {
    /// 安装当前列表的筛选。加载时应先安装，再按条目身份恢复选择。
    pub(super) fn install_column_filters(&mut self, filters: ColumnFilters) {
        if self.column_filters != filters {
            let predicate: Option<Box<dyn EntryFilter>> = if filters.is_empty() {
                None
            } else {
                Some(Box::new(ListingColumnFilter(filters.clone())))
            };
            self.column_filters = filters;
            self.core.set_entry_filter(predicate);
            self.bump_rows();
        }
    }

    pub(super) fn restore_browse_column_filters(&mut self) {
        self.prune_hidden_browse_filters();
        let filters = self.core.tabs.active()
            .map_or_else(ColumnFilters::default, |tab| tab.view.column_filters.clone());
        self.install_column_filters(filters);
    }

    pub(super) fn set_column_filter(&mut self, column: ColumnId, criteria: ColumnFilterCriteria) {
        let mut filters = self.column_filters.clone();
        if criteria.labels.is_empty() {
            filters.remove(&column);
        } else {
            filters.insert(column, criteria);
        }
        self.install_column_filters(filters);
        self.notice = None;
        let browsing = !self.core.is_searching();
        if let Some(tab) = self.core.tabs.active_mut().filter(|_| browsing) {
            tab.view.column_filters.clone_from(&self.column_filters);
        }
    }

    /// 隐藏列会同时移除对应条件。搜索自动显示的路径列仍可用。
    pub(super) fn prune_hidden_column_filters(&mut self) {
        let columns = &self.core.settings.column_set;
        for tab in self.core.tabs.tabs_mut() {
            tab.view.column_filters.retain(|&column, _| columns.contains(column));
        }
        for snapshot in self.tab_searches.values_mut() {
            snapshot.column_filters.retain(|&column, _| columns.contains(column) || column == ColumnId::Path);
        }
        let searching = self.core.is_searching();
        let mut current = self.column_filters.clone();
        current.retain(|&column, _| columns.contains(column) || searching && column == ColumnId::Path);
        self.install_column_filters(current);
    }

    fn prune_hidden_browse_filters(&mut self) {
        let columns = &self.core.settings.column_set;
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.view.column_filters.retain(|&column, _| columns.contains(column));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::entry::FileAttrs;

    #[test]
    fn columns_combine_independently_and_all_selected_buckets_remain_available() {
        let make_entry = |name: &str, size| {
            Entry::new(EntryId::from(Path::new("C:\\docs").join(name)), name,
                Arc::new(EntryId::from(Path::new("C:\\docs"))), FileAttrs::default()).with_size(size)
        };
        let report = make_entry("report.txt", 1536);
        let blank_report = make_entry("empty.txt", 0);
        let archive = make_entry("record.zip", 1536);
        let matches = |column, entries: &[&Entry]| ColumnFilterCriteria {
            labels: entries.iter().map(|item| filter_bucket(column, item, true, 0)).collect(),
            today_days: 0,
            show_extension: true,
        };
        let mut rules = ListingColumnFilter(ColumnFilters::from([
            (ColumnId::Type, matches(ColumnId::Type, &[&report])),
            (ColumnId::Size, matches(ColumnId::Size, &[&report])),
        ]));
        assert!(rules.matches(&report));
        assert!(!rules.matches(&blank_report));
        assert!(!rules.matches(&archive));
        rules.0.insert(ColumnId::Size, matches(ColumnId::Size, &[&report, &blank_report]));
        assert!(rules.matches(&blank_report));
        rules.0.remove(&ColumnId::Type);
        assert!(rules.matches(&archive));
    }
}
