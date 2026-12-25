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
const EMPTY_BIN: &str = "清空回收站";

/// 同一份选区决定按钮标题、宽度和点击目标，窄窗口的菜单也复用它。
#[derive(Clone, Copy, Debug)]
struct RecycleActions {
    all: bool,
    enabled: bool,
}

impl RecycleActions {
    fn restore_label(self) -> &'static str {
        if self.all { "还原所有项目" } else { "还原选定的项目" }
    }

    fn menu_rows(
        self,
        density: CommandBarDensity,
        properties: bool,
        item: impl Fn(bool, &'static str, &str, IconRef) -> MenuRow,
    ) -> Vec<MenuRow> {
        let mut rows = Vec::new();
        if density == CommandBarDensity::Overflow {
            rows.extend([
                item(self.enabled, "empty_recycle_bin", EMPTY_BIN, IconRef::Delete),
                item(
                    self.enabled,
                    if self.all { "restore_all" } else { "restore_selected" },
                    self.restore_label(),
                    IconRef::Undo,
                ),
                MenuRow::separator(),
            ]);
        }
        // 常规宽度下原生菜单只列这两项。属性依赖选区，选项打开系统文件夹选项。
        rows.extend([
            item(properties, "properties", "属性", IconRef::Repair),
            item(true, "folder_options", "选项", IconRef::Properties),
        ]);
        rows
    }

    fn extra_width(self, density: CommandBarDensity, tokens: &Tokens) -> f64 {
        let buttons = match density {
            CommandBarDensity::Full => {
                command_bar_label_width(EMPTY_BIN, false, tokens)
                    + command_bar_label_width(self.restore_label(), false, tokens)
            }
            CommandBarDensity::Icons | CommandBarDensity::Minimal => tokens.command_button_width * 2.0,
            CommandBarDensity::Overflow => return 0.0,
        };
        // 两个操作和末尾竖线各占一个组间距。
        buttons + tokens.hairline_width + tokens.icon_gap * 1.5 * 3.0
    }
}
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
    show_expand: bool,
    show_details: bool,
    recycle: Option<RecycleActions>,
    /// 「…」按钮右边缘。键盘唤起和鼠标点击应使用同一锚点。
    pub(in crate::explorer) more_right: f64,
    primary_has_label: bool,
    primary_width: f64,
    right_width: f64,
    show_wallpaper: bool,
    wallpaper_in_more: bool,
    /// 主页命令栏是否带「筛选器」下拉（Win11 主页专属，搜索态隐藏）。
    home_filter: bool,
    search: Option<SearchControls>,
}

impl CommandBarLayout {
    /// 主页「查看」后面只有筛选器、分隔线和更多。收进更多时直接以更多为锚点。
    pub(in crate::explorer) fn home_view_center(&self, tokens: &Tokens) -> f64 {
        let button = tokens.command_button_width;
        let (view, filter) = match self.density {
            CommandBarDensity::Full => (
                command_bar_label_width("查看", true, tokens),
                command_bar_label_width("筛选器", true, tokens),
            ),
            CommandBarDensity::Icons => (button, button),
            CommandBarDensity::Minimal | CommandBarDensity::Overflow => {
                return self.more_right - button / 2.0;
            }
        };
        self.more_right - button - tokens.hairline_width - filter
            - tokens.icon_gap * 1.5 * 3.0 - view / 2.0
    }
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
    fn recycle_bin_more_preserves_actions_only_when_the_bar_hides_them() {
        let tokens = Tokens::for_family(cabin_core::ThemeFamily::Win11).recycle_bin_command_bar();
        let all = RecycleActions { all: true, enabled: true };
        let density = |width| CommandBarDensity::with_context(width, false, Some(all), &tokens);
        assert_eq!(density(1600.0), CommandBarDensity::Full);
        assert_eq!(density(600.0), CommandBarDensity::Minimal);
        assert_eq!(density(320.0), CommandBarDensity::Overflow);
        assert_eq!(all.restore_label(), "还原所有项目");
        let item = |enabled, key, label: &str, _| {
            MenuRow::item(label, MenuCommand::BarAction(key)).enabled(enabled)
        };
        let rows = all.menu_rows(density(1600.0), false, item);
        let [MenuRow::Item(properties), MenuRow::Item(options)] = rows.as_slice() else {
            panic!("回收站常规宽度只显示属性和选项");
        };
        assert!(matches!(properties.command, Some(MenuCommand::BarAction("properties"))));
        assert!(!properties.enabled);
        assert!(matches!(options.command, Some(MenuCommand::BarAction("folder_options"))));
        assert!(options.enabled);
        let menu = tokens.recycle_bin_menu();
        assert_eq!(crate::menu::panel_size_within(&rows, &menu, menu.menu_max_width), (200.0, 88.0));
        let selection = RecycleActions { all: false, enabled: true };
        assert_eq!(selection.restore_label(), "还原选定的项目");
        let overflow = selection.menu_rows(density(320.0), true, item);
        let [MenuRow::Item(empty), MenuRow::Item(restore), MenuRow::Separator, MenuRow::Item(properties), _] =
            overflow.as_slice() else {
                panic!("窄窗口仍须保留清空和还原");
            };
        assert!(matches!(empty.command, Some(MenuCommand::BarAction("empty_recycle_bin"))));
        assert!(matches!(restore.command, Some(MenuCommand::BarAction("restore_selected"))));
        assert!(properties.enabled);
    }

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
