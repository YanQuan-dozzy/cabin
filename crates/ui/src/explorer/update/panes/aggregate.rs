use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn prepare_aggregate_page(&mut self) {
        // 聚合页不使用目录快照，旧搜索和在途枚举也不能覆盖它。
        self.cancel_gallery_scan();
        self.gallery_root = None;
        if self.search.is_some() {
            self.clear_search_state();
        }
        self.menu = None;
        self.notice = None;
        self.address_editing = false;
        self.clear_address_suggestions();
        self.install_column_filters(ColumnFilters::default());
        self.pending_selection = None;
        // 聚合页没有 Shell 父位置，上一处虚拟目录的「上一级」不能留到这里。
        self.virtual_parent = None;
        self.virtual_address = None;
        self.virtual_crumbs.clear();
        self.core.selection.clear();
        self.core.type_ahead_reset();
        self.this_pc_selected = None;
        self.this_pc_hover = None;
        self.this_pc_last_press = None;
        // 聚合页没有可监听的文件系统目录。
        self.watch = None;
        self.reveal_nav = false;
        self.bump_revision();
        self.loading = false;
        self.displayed_location = None;
        self.core.apply_snapshot(Vec::new());
    }
}
