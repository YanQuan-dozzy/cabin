use super::*;

impl ExplorerView {
    /// 「此电脑」命名空间里的第三方网盘快捷方式。
    ///
    /// 百度网盘、夸克网盘这类客户端把自己注册进 `MyComputer` 命名空间，枚举出来是
    /// `Device` 类却带一个普通目录路径（`D:\baidunetdisk`、`D:\quark-cloud-drive`），
    /// 双击只会拉起客户端。它们既不是驱动器，也不是 Win10 此电脑里的用户文件夹
    /// （那些是 `Folder` 类）；Win10 观感把它们挡掉，避免在 Win11 机器上切到 Win10
    /// 观感时「此电脑」导航树和页面里多出网盘入口。
    pub(in crate::explorer) fn is_this_pc_cloud_shortcut(place: &ThisPcPlace) -> bool {
        place.kind == ThisPcKind::Device
            && place.location.as_path().is_some_and(|path| !is_drive_root(path))
    }

    /// 这个网盘快捷方式在当前观感 / 设置下是否隐藏。
    ///
    /// Win10 观感本来就不列这类入口；Win11 观感默认像原生一样显示，但设置勾了
    /// 「隐藏云存储位置」时同样收起——它们被系统登记成「设备 + 普通目录路径」，
    /// 没有 CfAPI / 存储提供方属性，只能靠这条判定补上。
    pub(in crate::explorer) fn hidden_this_pc_cloud_shortcut(
        place: &ThisPcPlace,
        win11: bool,
        hide_cloud: bool,
    ) -> bool {
        Self::is_this_pc_cloud_shortcut(place) && (!win11 || hide_cloud)
    }

    /// 导航窗格 / 此电脑页 / 地址栏下拉共用的此电脑可见子项。
    pub(in crate::explorer) fn this_pc_visible_places(&self) -> impl Iterator<Item = &ThisPcPlace> + '_ {
        let win11 = self.theme.tokens.family.is_win11();
        let hide_cloud = self.core.settings.hide_cloud_locations;
        self.this_pc_places.iter().filter(move |place| {
            !self.cloud_hidden(place.cloud)
                && !Self::hidden_this_pc_cloud_shortcut(place, win11, hide_cloud)
        })
    }

    pub(in crate::explorer) fn this_pc_drive_for(&self, location: &EntryId) -> Option<&DriveInfo> {
        let path = location.as_path()?;
        self.this_pc_visible_drives()
            .find(|drive| same_path(path, &drive.path))
    }

    /// 此电脑页要画的盘符：云存储盘被设置隐藏时不再列出，命令也不能再选中它。
    pub(in crate::explorer) fn this_pc_visible_drives(&self) -> impl Iterator<Item = &DriveInfo> + '_ {
        self.drives
            .iter()
            .filter(|drive| !self.cloud_hidden(drive.cloud))
    }

    pub(in crate::explorer) fn selected_this_pc_location(&self) -> Option<EntryId> {
        self.this_pc_selected.as_ref()
            .filter(|location| self.this_pc_item_present(location))
            .cloned()
    }

    pub(in crate::explorer) fn this_pc_item_present(&self, location: &EntryId) -> bool {
        self.is_this_pc() && !self.core.is_searching()
            && (self.this_pc_drive_for(location).is_some()
                || self.this_pc_visible_places().any(|place| &place.location == location))
    }

    pub(in crate::explorer) fn focus_this_pc_item(&self) -> bool {
        if !self.is_this_pc() || self.core.is_searching() {
            return false;
        }
        let rows = self.focus_area.this_pc_rows.borrow();
        let target = self.this_pc_selected.as_ref().and_then(|id| rows.get(id))
            .or_else(|| self.focus_area.this_pc_first.borrow().as_ref().and_then(|id| rows.get(id)))
            .cloned();
        drop(rows);
        target.is_some_and(|target| target.request_keyboard_focus())
    }

    pub(in crate::explorer) fn selected_this_pc_drive(&self) -> Option<&DriveInfo> {
        self.this_pc_drive_for(&self.selected_this_pc_location()?)
    }

    pub(in crate::explorer) fn selected_this_pc_media_server(&self) -> Option<EntryId> {
        let selected = self.selected_this_pc_location()?;
        self.this_pc_places
            .iter()
            .find(|place| place.location == selected && place.can_disconnect_media)
            .map(|place| place.icon_location.clone())
    }

    pub(in crate::explorer) fn selected_this_pc_name(&self) -> Option<String> {
        let selected = self.selected_this_pc_location()?;
        if let Some(drive) = self.this_pc_drive_for(&selected) {
            Some(self.this_pc_drive_label(drive))
        } else {
            self.this_pc_places
                .iter()
                .find(|place| place.location == selected)
                .map(|place| place.name.clone())
        }
    }

    pub(in crate::explorer) fn this_pc_drive_label(&self, drive: &DriveInfo) -> String {
        self.this_pc_places
            .iter()
            .find(|place| {
                place
                    .location
                    .as_path()
                    .is_some_and(|path| same_path(path, &drive.path))
            })
            .map_or_else(|| drive.display_name(), |place| place.name.clone())
    }

    pub(in crate::explorer) fn this_pc_namespace_devices(&self) -> impl Iterator<Item = &ThisPcPlace> + '_ {
        self.this_pc_visible_places().filter(|place| {
            place.kind == ThisPcKind::Device
                && self.this_pc_drive_for(&place.location).is_none()
        })
    }

    pub(in crate::explorer) fn this_pc_item_count(&self) -> usize {
        self.this_pc_visible_places()
            .filter(|place| place.kind == ThisPcKind::Folder)
            .count()
            + self.this_pc_namespace_devices().count()
            + self.this_pc_visible_drives().count()
    }
}
