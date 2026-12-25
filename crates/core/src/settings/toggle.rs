use super::*;

/// 设置窗口里的开关项。
///
/// 枚举放 core、映射也放 core：UI 只负责画一行「标签 + 开/关」，
/// "哪一项对应哪个字段"有单测兜着，不会在视图层写错。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Checkboxes,
    KnownExtensions,
    Hidden,
    System,
    /// 紧凑视图：压缩文件区的行距与图标格子留白。
    Compact,
    /// 日期只显示年月日（不显示时:分）。
    DateOnly,
    /// 详细信息列的大小按量级自动换算成 MB / GB（关闭则全部用整数 KB）。
    AutoSizeUnits,
    RestoreTabs,
    /// 「查看 → 窗格」三项。设置窗口里单独成组，与菜单开关读写同一批字段。
    NavPane,
    NavAllFolders,
    NavLibraries,
    NavExpand,
    /// 隐藏云存储位置（OneDrive / 第三方云盘）的入口。
    HideCloud,
    /// 在资源管理器右键菜单里加入 / 移除 Cabin（写当前用户注册表）。
    ExplorerMenu,
    MenuText,
    MenuSendTo,
    MenuShortcut,
    MenuPrint,
    MenuPropertiesLast,
    /// Win11 样式下把系统菜单项一步内联（关掉则保留「显示更多选项」）。
    MenuOneStep,
    RestoreSpecial,
    RestoreSearches,
    PreviewPane,
    DetailsPane,
    /// 搜索时允许子序列（模糊）匹配。
    FuzzySearch,
}

impl Settings {
    /// 读某个开关当前的值。
    pub fn toggle(&self, toggle: Toggle) -> bool {
        match toggle {
            Toggle::Checkboxes => self.checkboxes,
            Toggle::KnownExtensions => self.show_known_extensions,
            Toggle::Hidden => self.show_hidden,
            Toggle::System => self.show_system,
            Toggle::Compact => self.compact,
            Toggle::DateOnly => self.date_only,
            Toggle::AutoSizeUnits => self.auto_size_units,
            Toggle::RestoreTabs => self.restore_tabs_on_start,
            Toggle::NavPane => self.nav_pane,
            Toggle::NavAllFolders => self.nav_all_folders,
            Toggle::NavLibraries => self.nav_libraries,
            Toggle::NavExpand => self.nav_expand,
            Toggle::HideCloud => self.hide_cloud_locations,
            Toggle::ExplorerMenu => self.explorer_context_menu,
            Toggle::MenuText => self.menu_text,
            Toggle::MenuSendTo => self.menu_send_to,
            Toggle::MenuShortcut => self.menu_shortcut,
            Toggle::MenuPrint => self.menu_print,
            Toggle::MenuPropertiesLast => self.menu_properties_last,
            Toggle::MenuOneStep => self.menu_one_step,
            Toggle::RestoreSpecial => self.restore_special,
            Toggle::RestoreSearches => self.restore_searches,
            Toggle::PreviewPane => self.preview_pane,
            Toggle::DetailsPane => self.details_pane,
            Toggle::FuzzySearch => self.fuzzy_search,
        }
    }

    /// 写某个开关。
    pub fn set_toggle(&mut self, toggle: Toggle, value: bool) {
        match toggle {
            Toggle::Checkboxes => self.checkboxes = value,
            Toggle::KnownExtensions => self.show_known_extensions = value,
            Toggle::Hidden => self.show_hidden = value,
            Toggle::System => self.show_system = value,
            Toggle::Compact => self.compact = value,
            Toggle::DateOnly => self.date_only = value,
            Toggle::AutoSizeUnits => self.auto_size_units = value,
            Toggle::RestoreTabs => self.restore_tabs_on_start = value,
            Toggle::NavPane => self.nav_pane = value,
            Toggle::NavAllFolders => self.nav_all_folders = value,
            Toggle::NavLibraries => self.nav_libraries = value,
            Toggle::NavExpand => self.nav_expand = value,
            Toggle::HideCloud => self.hide_cloud_locations = value,
            Toggle::ExplorerMenu => self.explorer_context_menu = value,
            Toggle::MenuText => self.menu_text = value,
            Toggle::MenuSendTo => self.menu_send_to = value,
            Toggle::MenuShortcut => self.menu_shortcut = value,
            Toggle::MenuPrint => self.menu_print = value,
            Toggle::MenuPropertiesLast => self.menu_properties_last = value,
            Toggle::MenuOneStep => self.menu_one_step = value,
            Toggle::RestoreSpecial => self.restore_special = value,
            Toggle::RestoreSearches => self.restore_searches = value,
            Toggle::PreviewPane => self.preview_pane = value,
            Toggle::DetailsPane => self.details_pane = value,
            Toggle::FuzzySearch => self.fuzzy_search = value,
        }
    }
}
