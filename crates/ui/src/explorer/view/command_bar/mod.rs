//! Win11 命令栏、窄窗口排布和标题栏快捷区。
use cabin_ui_kit::{CommandIcon, Tokens, command_icon};

use super::super::*;
use crate::menu::{MenuCommand, MenuRow};
use cabin_core::search_index::{VolumeIndexState, VolumeStatusRow, state_label};

const WALLPAPER_LABEL: &str = "设为背景";
const SEARCH_OPTIONS_LABEL: &str = "搜索选项";
const CLOSE_SEARCH_LABEL: &str = "关闭搜索";
/// 原生命令栏的悬停提示文案（截图里的「排序和分组选项。」）。
const SORT_TIP: &str = "排序和分组选项。";
const VIEW_TIP: &str = "更改视图。";
const MORE_TIP: &str = "更多选项。";
const PREVIEW_TIP: &str = "预览窗格";
const DETAILS_TIP: &str = "详细信息窗格";
const SEARCH_FILTER_MENUS: [(&str, &str, SearchFilterGroup); 4] = [
    ("date", "修改日期", SearchFilterGroup::Date),
    ("kind", "类型", SearchFilterGroup::Kind),
    ("size", "大小", SearchFilterGroup::Size),
    ("property", "其他属性", SearchFilterGroup::Property),
];

/// 搜索状态下命令栏的两个按钮（原生：「搜索选项 ▾」「✕ 关闭搜索」）。
///
/// 宽度与是否带文字一起算出来，`command_bar_layout` 用同一份结果给分档和
/// 右侧窗格开关预留宽度——分开算会让「预览」被挤出右边界。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::explorer) struct SearchControls {
    width: f64,
    label_options: bool,
    label_close: bool,
}

pub(in crate::explorer) struct CommandBarLayout {
    density: CommandBarDensity,
    available: f64,
    details_active: bool,
    primary_has_label: bool,
    primary_width: f64,
    right_width: f64,
    show_wallpaper: bool,
    wallpaper_in_more: bool,
    /// 主页命令栏是否带「筛选器」下拉（Win11 主页专属，搜索态隐藏）。
    home_filter: bool,
    search: Option<SearchControls>,
}

mod bar;
mod helpers;
mod options;

pub(in crate::explorer) use helpers::*;
pub(in crate::explorer::view) use helpers::command_button;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_options_keep_scope_and_filter_actions_distinct() {
        assert!(matches!(
            search_options_action("folder", false),
            Some(Msg::SearchSetScope(SearchScope::CurrentFolderOnly))
        ));
        assert!(matches!(
            search_options_action("tree", false),
            Some(Msg::SearchSetScope(SearchScope::CurrentFolder))
        ));
        assert!(matches!(
            search_options_action("drives", false),
            Some(Msg::SearchSetScope(SearchScope::AllDrives))
        ));
        assert!(matches!(
            search_options_action("date-3", false),
            Some(Msg::SearchSetFilter(SearchFilterGroup::Date, 3))
        ));
        assert!(matches!(
            search_options_action("refine", true),
            Some(Msg::SearchRefine(false))
        ));
        assert!(search_options_action("kind-invalid", false).is_none());
    }
}
