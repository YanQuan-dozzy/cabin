use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn recycle_actions_enabled(&self) -> bool {
        self.core.is_recycle_bin() && !self.loading && self.error.is_none()
            && !self.core.all_entries().is_empty()
    }

    /// 还原范围由按钮生成时的选区决定，不能在处理消息时把消失的选区扩大为全部。
    pub(in crate::explorer) fn restore_from_recycle(&mut self, all: bool, context: &ComponentContext<Self>) {
        if !self.recycle_actions_enabled() {
            return;
        }
        let items = self.core.recycle_restore_targets(all);
        if items.is_empty() {
            self.notice = Some(tr("先选择要还原的项目").to_string());
            return;
        }
        if all {
            self.dialog = Some(DialogState {
                kind: DialogKind::RestoreAll { items },
                draft: String::new(),
            });
        } else {
            self.restore_recycle_items(items, context);
        }
    }

    pub(super) fn restore_recycle_items(&mut self, items: Vec<EntryId>, context: &ComponentContext<Self>) {
        if !self.recycle_actions_enabled() {
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法还原").to_string());
            return;
        };
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            Msg::RecycleRestored(host.restore_from_recycle_with_owner(owner, &items))
        });
    }
    pub(in crate::explorer) fn begin_empty_recycle_bin(&mut self) {
        if !self.recycle_actions_enabled() {
            return;
        }
        let count = self.core.all_entries().len();
        self.dialog = Some(DialogState {
            kind: DialogKind::EmptyRecycleBin { count },
            draft: String::new(),
        });
    }
    pub(in crate::explorer) fn empty_recycle_bin(&mut self, context: &ComponentContext<Self>) {
        if !self.recycle_actions_enabled() {
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法清空回收站").to_string());
            return;
        };
        context.spawn_background(move |_| {
            let error = host
                .empty_recycle_bin()
                .err()
                .map(|error| tr_args("清空回收站失败：{error}", &[("error", &error.to_string())]));
            Msg::OpDone {
                refresh: true,
                clear_clipboard: false,
                error,
                undo: None,
            }
        });
    }
    /// 图片工具「设为背景」：把选中的图片交给 `SPI_SETDESKWALLPAPER`。
    pub(in crate::explorer) fn set_wallpaper(&mut self, context: &ComponentContext<Self>) {
        let path = self
            .core
            .single_selected()
            .and_then(|entry| entry.id.as_path().map(Path::to_path_buf));
        let Some(path) = path else {
            self.notice = Some(tr("设为背景需要选中一张本地图片").to_string());
            return;
        };
        self.pending_notice = Some(tr("已设为桌面背景").to_string());
        // 系统会立刻重画桌面，这一步本身很快，但仍然放到后台，避免桌面壁纸解码拖住 UI。
        context.spawn_background(move |_| {
            let error = cabin_shell_win::set_wallpaper(&path)
                .err()
                .map(|error| tr_args("设为背景失败：{error}", &[("error", &error.to_string())]));
            Msg::OpDone {
                refresh: false,
                clear_clipboard: false,
                error,
                undo: None,
            }
        });
    }
    /// 「隐藏所选项目」：给选中项加隐藏位。当前没开「显示隐藏项」时，它们会立刻消失。
    pub(in crate::explorer) fn hide_selected(&mut self, context: &ComponentContext<Self>) {
        let items = self.core.selected_ids();
        if items.is_empty() {
            self.notice = Some(tr("先选择要隐藏的项目").to_string());
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法隐藏").to_string());
            return;
        };
        let count = items.len();
        self.pending_notice = Some(tr_args("已隐藏 {count} 个项目", &[("count", &count.to_string())]));
        context.spawn_background(move |_| {
            let error = host
                .set_hidden(&items, true)
                .err()
                .map(|error| tr_args("隐藏失败：{error}", &[("error", &error.to_string())]));
            Msg::OpDone {
                refresh: true,
                clear_clipboard: false,
                error,
                undo: None,
            }
        });
    }
}
