use super::*;

/// 索引状态的刷新节拍。建立中才续，建完自动停。
const INDEX_STATUS_TICK_MS: u64 = 600;

impl ExplorerView {
    /// 每块盘的索引状态。设置页与搜索选项共用这一个来源。
    ///
    /// 只读：不建索引、不扫盘。判断「这块卷适不适用索引」用的是盘符列表里已经读到的
    /// 文件系统名，不再单独问系统——设置页每帧都会调一次。
    pub(in crate::explorer) fn index_status_rows(&self) -> Vec<VolumeStatusRow> {
        let host = IndexHost::shared();
        self.drives
            .iter()
            .map(|drive| {
                let status = host.status(&drive.path);
                let built_at = status
                    .built_at
                    .map(|time| format::timestamp(cabin_core::FileTime::from_system_time(time)))
                    .unwrap_or_default();
                let applies = search_index::index_applies(
                    drive.filesystem.as_deref(),
                    drive.is_search_scope(),
                );
                search_index::status_row(
                    drive.path.clone(),
                    drive.display_name(),
                    status,
                    applies,
                    &built_at,
                )
            })
            .collect()
    }

    /// 重建一块卷的索引。已经有一轮在建时直接拒绝：宿主只有一条线程，
    /// 两次整卷扫描叠在一起只会让用户等两遍。
    pub(in crate::explorer) fn rebuild_index(
        &mut self,
        root: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        if IndexHost::shared().rebuild(vec![root]) {
            self.notice = Some(tr("正在重建索引…").to_string());
            self.schedule_index_status_tick(context);
        } else {
            self.notice = Some(tr("已经有一轮索引在建立，请等它结束").to_string());
        }
    }

    /// 建立中时按节拍重绘，让「建立中 / 就绪」自己变过来；没有待办就不续拍。
    pub(in crate::explorer) fn schedule_index_status_tick(
        &mut self,
        context: &ComponentContext<Self>,
    ) {
        // 刚入队的补建还没被工作线程取走时 `is_building()` 仍是假；用宿主的待办标记
        // 判断，否则「重建」点下去后界面不会自己刷新到「建立中 / 就绪」。
        if !IndexHost::shared().has_pending_work() {
            self.index_status_timer = None;
            return;
        }
        // 已经有一拍在等：让它照常回来，别每点一次「重建」就多装一个定时器。
        if self.index_status_timer.is_some() {
            return;
        }
        self.index_status_timer = Some(context.set_timeout(
            std::time::Duration::from_millis(INDEX_STATUS_TICK_MS),
            Msg::IndexStatusTick,
        ));
    }

    /// 当前搜索范围落在被排除目录里时的提示（没有就不提示）。
    ///
    /// 「所有磁盘」没有单一目录可问，交给设置页的通用说明。
    pub(in crate::explorer) fn search_scope_exclusion(&self, state: &SearchState) -> String {
        if state.scope == SearchScope::AllDrives {
            return String::new();
        }
        let path = state.root_override.clone().or_else(|| self.current_path());
        path.map(|path| search_index::exclusion_notice(&path))
            .unwrap_or_default()
    }
}
