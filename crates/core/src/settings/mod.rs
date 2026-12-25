//! 用户设置与持久化。
//!
//! 文件格式是**行式 `key=value`**（`%LOCALAPPDATA%\Cabin\settings.txt`），不引 serde：
//! 需要持久化的字段只有十几项，手写解析的确定性更高，坏行也不会让整份设置作废。
//! 键使用稳定英文名，而不是中文标签——改文案不会让旧设置失效。

use std::collections::{BTreeSet, HashSet};

use crate::columns::ColumnSet;
use crate::command::QatCommand;
use crate::folder_view::FolderViews;
use crate::i18n::{Language, tr};
use crate::recent::RecentPlaces;
use crate::scan_budget::ScanBudgetLevel;
use crate::sort::{FolderOrder, SortDirection, SortKey, SortSpec};
use crate::view_mode::{ThemeFamily, ViewMode};

/// 设置文件的头一行。只有 v2 及以后写出的文件里 `folders_first` / `folder_order` 才可信。
///
/// v1 时代这个值不是用户开关，而是每次落盘时从当前标签的排序描述里反写出来的：
/// 进过一次图库（它把排序写成「拍摄日期降序、文件夹不优先」）就会把全局值改成
/// `0`，之后所有目录都变成文件与文件夹混排。读 v1 文件时忽略这一条，让升级后的
/// 第一屏回到默认的「文件夹优先」（用户仍可在设置里再关掉，那时写的就是 v2）。
const FILE_HEADER: &str = "# Cabin settings v2";
/// 窗口位置与大小（物理像素，与 `GetWindowPlacement` 的 `rcNormalPosition` 一致）。
///
/// 为什么存物理像素而不是 DIP：这是 Win32 的原生单位，多显示器 / 混合 DPI 下
/// `SetWindowPlacement` 直接吃这个矩形；DIP 换算依赖"当前窗口在哪个显示器"，
/// 而恢复位置时窗口还没落位，算不出正确的缩放。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// 关闭时是否最大化；最小化一律按普通恢复，避免下次启动直接看不见。
    pub maximized: bool,
}

impl WindowPlacement {
    /// 宽高要落在合理范围，且左右 / 上下坐标不能溢出 `i32`。
    ///
    /// 溢出检查不是洁癖：Reactor 的 `initial_placement` 会对越界断言失败，
    /// 手改坏设置文件不该让程序起不来。
    pub fn is_valid(self) -> bool {
        (200..=20_000).contains(&self.width)
            && (150..=20_000).contains(&self.height)
            && self.x.checked_add(self.width).is_some()
            && self.y.checked_add(self.height).is_some()
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub profile: ProfileChoice,
    /// 亮色 / 深色主题。
    pub theme: ThemeChoice,
    /// 界面语言。「跟随系统」时由 UI 层探测系统语言后解析成实际语言。
    pub language: Language,
    /// 界面字号档位。作用于 token 里的所有字号，以及承载文字的行高 / 控件高度。
    pub text_size: TextSize,
    /// 显示已知扩展名（Explorer 默认**不显示**，所以默认 false）。
    pub show_known_extensions: bool,
    pub show_hidden: bool,
    pub show_system: bool,
    /// 行首显示项目复选框（选中即勾选）。
    pub checkboxes: bool,
    /// 显示回收确认：删除到回收站前先弹确认框（原生「删除 ▾ → 显示回收确认」）。
    ///
    /// 默认关：与原生一致，直接移入回收站；打开后主按钮与「回收」菜单项都先问一句。
    pub delete_confirm: bool,
    /// 紧凑视图：压缩文件区的行距与图标格子留白（原生「查看 → 显示 → 紧凑视图」）。
    /// 与「文件夹选项 → 查看 → 减少项目之间的空间」语义相同，都是全局开关。
    pub compact: bool,
    /// 日期列 / 详情 / 属性里的时间只显示年月日，不显示时:分。
    pub date_only: bool,
    /// 详细信息列的大小按量级自动换算成 MB / GB；关闭则全部用整数 KB。
    ///
    /// 默认开：达到 1 MB / 1 GB 后显示「1.00 MB」「1.50 GB」，不再把大文件写成
    /// 一串 KB 数字。小文件（不足 1 MB）始终沿用整数 KB 向上取整。
    pub auto_size_units: bool,
    /// 文件夹与文件的相对位置（文件夹优先 / 文件优先 / 混合）。
    ///
    /// 全局显示设置，不跟着标签或目录视图走（原生也是全局开关）。
    pub folder_order: FolderOrder,
    /// 新标签页的初始视图。
    pub default_view: ViewMode,
    pub default_sort: SortSpec,
    /// 启动时恢复上次的标签页（M1）。
    pub restore_tabs_on_start: bool,
    /// 预览窗格 / 详细信息窗格（M2）。
    pub preview_pane: bool,
    /// 导航窗格是否显示（「查看 → 窗格 → 导航窗格」）。
    pub nav_pane: bool,
    /// 显示所有文件夹。
    pub nav_all_folders: bool,
    /// 显示库。
    pub nav_libraries: bool,
    /// 展开到打开的文件夹。
    pub nav_expand: bool,
    /// 隐藏云存储位置（OneDrive / 第三方云盘 / 同步盘）的入口。
    ///
    /// 默认关：与 Explorer 一致，装着 OneDrive 就显示 OneDrive。打开后只去掉导航窗格、
    /// 此电脑、快速访问与列卷菜单里的入口，不卸载、不阻止地址栏直接打开。
    pub hide_cloud_locations: bool,
    /// Win11「此电脑」独有的容量排序与设备分组。
    pub this_pc_order: crate::this_pc::ThisPcOrder,
    /// 是否在资源管理器右键菜单里加入 Cabin（写入当前用户注册表项）。
    ///
    /// 设置文件里只记最近一次请求的状态，实际是否已注册以注册表为准：
    /// 打开设置页时按真实状态回显，点「确定」才安装 / 移除（不改 HKLM，不需要管理员）。
    pub explorer_context_menu: bool,
    /// 将顶部图标显示为文字行。
    pub menu_text: bool,
    /// 显示“发送到”。
    pub menu_send_to: bool,
    /// 显示“创建快捷方式”。
    pub menu_shortcut: bool,
    /// 显示“打印”。
    pub menu_print: bool,
    /// 将“属性”移到底部。
    pub menu_properties_last: bool,
    /// 右键菜单样式。默认 Win11；Win10 沿用经典系统菜单，没有自绘层。
    pub menu_style: MenuStyle,
    /// Win11 样式下把系统菜单项一步内联进自绘菜单，不再显示「显示更多选项」。
    ///
    /// 默认关：升级后保持原来的两步，避免右键菜单行为突变。枚举失败或扩展一项都不提供时
    /// 仍退回两步（见 `menu_overlay` 的 `system_rows`）。
    pub menu_one_step: bool,
    /// Win11 自绘右键菜单里被用户隐藏的内置项。默认空（全部显示）。
    pub menu_hidden_items: BTreeSet<MenuItemId>,
    /// 被隐藏的系统 / 第三方扩展项（按 `visibility_key` 归一化后的显示文案）。
    ///
    /// 默认空：扩展项由 Shell 枚举，名称只有运行时才知道，用显示文案而不是 CLSID / 命令号
    /// 作为键，用户换一个软件版本或重新注册扩展后同名的项仍然保持隐藏。
    pub menu_hidden_extensions: BTreeSet<String>,
    /// 同时恢复此电脑、图库和回收站。
    pub restore_special: bool,
    /// 启动时重新执行已恢复标签的查询。默认不把查询写入会话。
    pub restore_searches: bool,
    /// 上次拖动设置的导航窗格宽度（DIP）。未拖动时使用观感默认宽度。
    pub nav_pane_width: Option<f64>,
    /// 预览和详细信息共用的自定义右窗格宽度（DIP）。
    pub side_pane_width: Option<f64>,
    /// 详细信息视图里显示哪些列、按什么顺序。
    ///
    /// 名称列固定显示且永远在第一位（原生列菜单里「名称」也是置灰的）；
    /// 其余列可以在列菜单或「选择详细信息」里勾选、上下移动——隐藏列只影响显示，
    /// 不改变排序键。「路径」列在搜索结果里一定出现，与这里无关。
    pub column_set: ColumnSet,
    pub details_pane: bool,
    /// 快速访问工具栏上的命令，按显示顺序。空列表只剩一个「自定义」下拉。
    pub qat: Vec<QatCommand>,
    /// 快速访问工具栏是否显示在 Win10 功能区下方。
    pub qat_below_ribbon: bool,
    /// 「查看 → 分组依据」。`None` 表示不分组。
    ///
    /// 分组与排序共用 `SortKey`（原生也是这四项），但两者独立：可以按名称排、
    /// 按类型分组。
    pub group_by: Option<SortKey>,
    /// 列宽（用户拖动结果）。作为"没有按文件夹记录时的兜底"。
    pub columns: ColumnWidths,
    /// 按文件夹记住的视图模式 / 排序 / 分组 / 列宽。最近使用的前排，最多 128 条。
    pub folder_views: FolderViews,
    /// 最近访问的文件夹（「历史记录」），最新的在前，最多 12 条。
    pub recent: RecentPlaces,
    /// 最近打开的文件（主页「最近使用的文件」），最新的在前，最多 20 条。
    /// 只记本地路径：虚拟位置重启后不一定还能打开。
    pub recent_files: RecentPlaces,
    /// 上次退出时的窗口位置 / 大小；第一次启动为 `None`（用默认居中尺寸）。
    pub window: Option<WindowPlacement>,
    /// 搜索框里字面找不到时退回**子序列**匹配（`rpt` 也能找到 `report.txt`）。
    ///
    /// 默认关：原生 Explorer 只做子串匹配，放宽之后的命中会让"找一个具体文件"
    /// 的列表变长。想用的人自己打开（设置窗口「搜索」组）。
    pub fuzzy_search: bool,
    /// 内容搜索在「索引没收录的位置」上做本地回退扫描时的预算档位（SRCH-5）。
    ///
    /// 默认档与写死时期的常量一致；只影响回退扫描读多少文件，不影响索引查询。
    pub content_scan_budget: ScanBudgetLevel,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            profile: ProfileChoice::default(),
            theme: ThemeChoice::default(),
            language: Language::default(),
            text_size: TextSize::default(),
            show_known_extensions: false,
            show_hidden: false,
            show_system: false,
            checkboxes: false,
            delete_confirm: false,
            compact: false,
            date_only: false,
            auto_size_units: true,
            folder_order: FolderOrder::FoldersFirst,
            default_view: ViewMode::Details,
            default_sort: SortSpec::default(),
            restore_tabs_on_start: true,
            preview_pane: false,
            nav_pane: true,
            nav_all_folders: false,
            nav_libraries: false,
            nav_expand: true,
            hide_cloud_locations: false,
            this_pc_order: Default::default(),
            explorer_context_menu: false,
            menu_text: false,
            menu_send_to: true,
            menu_shortcut: false,
            menu_print: false,
            menu_properties_last: false,
            menu_style: MenuStyle::Win11,
            menu_one_step: false,
            menu_hidden_items: BTreeSet::new(),
            menu_hidden_extensions: BTreeSet::new(),
            restore_special: false,
            restore_searches: false,
            nav_pane_width: None,
            side_pane_width: None,
            column_set: ColumnSet::standard(),
            details_pane: false,
            // 与原生 Win10 的出厂状态一致：新建文件夹 / 撤销 / 重做 / 查看。
            qat: vec![
                QatCommand::NewFolder,
                QatCommand::Undo,
                QatCommand::Redo,
                QatCommand::View,
            ],
            qat_below_ribbon: false,
            group_by: None,
            columns: ColumnWidths::default(),
            folder_views: FolderViews::new(),
            recent: RecentPlaces::new(),
            recent_files: RecentPlaces::with_limit(crate::recent::MAX_RECENT_FILES),
            window: None,
            fuzzy_search: false,
            content_scan_budget: ScanBudgetLevel::default(),
        }
    }
}

impl Settings {
    /// 实际生效的视觉族。
    pub fn family(&self, detected: ThemeFamily) -> ThemeFamily {
        self.profile.resolve(detected)
    }

    /// 当前设置下某个属性的项目是否应该显示。
    pub fn is_entry_visible(&self, attrs: crate::entry::FileAttrs) -> bool {
        attrs.is_visible(self.show_hidden, self.show_system)
    }

    /// 某个内置右键项是否被隐藏。
    pub fn menu_item_hidden(&self, id: MenuItemId) -> bool {
        self.menu_hidden_items.contains(&id)
    }

    /// 设置某个内置右键项是否隐藏。
    pub fn set_menu_item_hidden(&mut self, id: MenuItemId, hidden: bool) {
        if hidden {
            self.menu_hidden_items.insert(id);
        } else {
            self.menu_hidden_items.remove(&id);
        }
    }

    /// 某个系统 / 第三方扩展项是否被隐藏（入参按 `visibility_key` 归一化）。
    pub fn menu_extension_hidden(&self, key: &str) -> bool {
        self.menu_hidden_extensions.contains(key)
    }

    /// 把菜单相关的设置恢复成出厂值（只动菜单，不改主题 / 列 / 搜索等其它设置）。
    pub fn reset_menu_defaults(&mut self) {
        let defaults = Self::default();
        self.menu_text = defaults.menu_text;
        self.menu_send_to = defaults.menu_send_to;
        self.menu_shortcut = defaults.menu_shortcut;
        self.menu_print = defaults.menu_print;
        self.menu_properties_last = defaults.menu_properties_last;
        self.menu_style = defaults.menu_style;
        self.menu_one_step = defaults.menu_one_step;
        self.menu_hidden_items = defaults.menu_hidden_items;
        self.menu_hidden_extensions = defaults.menu_hidden_extensions;
    }
}

mod choices;
mod columns;
mod io;
mod toggle;

pub use choices::*;
pub use columns::*;
pub use toggle::*;

fn bool_key(value: bool) -> &'static str {
    if value {
        "1"
    } else {
        "0"
    }
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Some(true),
        "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

fn parse_pane_width(value: &str) -> Option<f64> {
    value.parse::<f64>().ok().filter(|width| width.is_finite() && *width > 0.0)
}

fn set_column(columns: &mut ColumnWidths, column: ColumnId, value: &str) {
    if let Ok(width) = value.parse::<f64>() {
        columns.set(column, width);
    }
}

/// 列宽的设置键：`col_` + 列键。以下六个的历史键比列键短，必须保持不变。
fn width_key(column: ColumnId) -> String {
    let suffix = match column {
        ColumnId::DateModified => "date",
        ColumnId::DateCreated => "created",
        ColumnId::DateTaken => "taken",
        ColumnId::OriginalLocation => "origin",
        ColumnId::DateDeleted => "deleted",
        ColumnId::DateAccessed => "accessed",
        other => crate::columns::column_key(other),
    };
    format!("col_{suffix}")
}

/// `width_key` 的逆运算，兼容上面六个历史键名。
fn width_column_from_key(key: &str) -> Option<ColumnId> {
    match key {
        "date" => Some(ColumnId::DateModified),
        "created" => Some(ColumnId::DateCreated),
        "taken" => Some(ColumnId::DateTaken),
        "origin" => Some(ColumnId::OriginalLocation),
        "deleted" => Some(ColumnId::DateDeleted),
        "accessed" => Some(ColumnId::DateAccessed),
        other => crate::columns::column_from_key(other),
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn menu_one_step_defaults_off_and_survives_a_round_trip() {
        let mut settings = Settings::default();
        assert!(!settings.menu_one_step, "默认保持原来的两步");
        assert_eq!(settings.menu_style, MenuStyle::Win11);
        settings.set_toggle(Toggle::MenuOneStep, true);
        settings.menu_style = MenuStyle::Win10;
        let parsed = Settings::parse(&settings.serialize());
        assert!(parsed.menu_one_step);
        assert_eq!(parsed.menu_style, MenuStyle::Win10);
        assert_eq!(MenuStyle::parse("Win11"), Some(MenuStyle::Win11));
        assert_eq!(MenuStyle::parse("win10"), Some(MenuStyle::Win10));
        assert_eq!(MenuStyle::parse(""), None);
    }

    use super::*;

    #[test]
    fn follow_system_uses_detected() {
        let settings = Settings::default();
        assert_eq!(settings.family(ThemeFamily::Win10), ThemeFamily::Win10);
    }

    #[test]
    fn forced_profile_overrides_detection() {
        let settings = Settings {
            profile: ProfileChoice::ForceWin10,
            ..Settings::default()
        };
        assert_eq!(settings.family(ThemeFamily::Win11), ThemeFamily::Win10);
        let settings = Settings {
            profile: ProfileChoice::ForceWin11,
            ..Settings::default()
        };
        assert_eq!(settings.family(ThemeFamily::Win10), ThemeFamily::Win11);
    }

    #[test]
    fn explorer_defaults_hide_known_extensions() {
        assert!(!Settings::default().show_known_extensions);
    }

    #[test]
    fn settings_round_trip() {
        let mut settings = Settings {
            profile: ProfileChoice::ForceWin10,
            show_known_extensions: true,
            show_hidden: true,
            show_system: true,
            checkboxes: true,
            folder_order: FolderOrder::Mixed,
            default_view: ViewMode::LargeIcons,
            default_sort: SortSpec {
                key: SortKey::Size,
                direction: SortDirection::Descending,
                folder_order: FolderOrder::Mixed,
            },
            preview_pane: true,
            restore_tabs_on_start: false,
            ..Settings::default()
        };
        settings.nav_pane = false;
        settings.details_pane = true;
        settings.column_set.set_visible(ColumnId::Path, true);
        settings.column_set.set_visible(ColumnId::DateCreated, true);
        settings.columns.set(ColumnId::Name, 300.0);
        settings.columns.set(ColumnId::DateModified, 210.0);
        settings.columns.set(ColumnId::DateCreated, 190.0);
        settings.columns.set(ColumnId::Size, 77.0);
        settings.columns.set(ColumnId::Path, 240.0);
        settings.qat = vec![QatCommand::Delete, QatCommand::Refresh];
        settings.group_by = Some(SortKey::Type);
        settings.window = Some(WindowPlacement {
            x: -1200,
            y: 40,
            width: 1512,
            height: 918,
            maximized: true,
        });

        let parsed = Settings::parse(&settings.serialize());
        assert_eq!(parsed, settings);
    }

    #[test]
    fn column_visibility_round_trips() {
        let mut settings = Settings::default();
        assert!(
            settings.column_set.contains(ColumnId::DateModified)
                && settings.column_set.contains(ColumnId::Type)
                && settings.column_set.contains(ColumnId::Size)
        );
        assert!(!settings.column_set.contains(ColumnId::DateCreated));
        settings.column_set.set_visible(ColumnId::DateModified, false);
        settings.column_set.set_visible(ColumnId::Type, false);
        settings.column_set.set_visible(ColumnId::Size, false);
        settings.column_set.set_visible(ColumnId::DateCreated, true);

        let parsed = Settings::parse(&settings.serialize());
        assert!(!parsed.column_set.contains(ColumnId::DateModified));
        assert!(!parsed.column_set.contains(ColumnId::Type));
        assert!(!parsed.column_set.contains(ColumnId::Size));
        assert!(parsed.column_set.contains(ColumnId::DateCreated));
        // 名称列始终显示，没有对应开关。
        assert!(parsed.column_set.contains(ColumnId::Name));
        assert_eq!(parsed.column_set, settings.column_set);
    }

    /// 旧版本只写了 `datecol` / `typecol` / `sizecol` / `pathcol`，没有 `colorder`。
    /// 升级后这些勾选必须原样保留，不能因为新格式而全部回到出厂值。
    #[test]
    fn legacy_column_flags_still_apply() {
        let parsed = Settings::parse("datecol=0\ntypecol=0\npathcol=1\n");
        assert!(!parsed.column_set.contains(ColumnId::DateModified));
        assert!(!parsed.column_set.contains(ColumnId::Type));
        assert!(parsed.column_set.contains(ColumnId::Size), "没写 sizecol 保持默认开启");
        assert!(parsed.column_set.contains(ColumnId::Path));
        // 顺序仍是出厂顺序。
        assert_eq!(
            parsed.column_set.visible(),
            vec![ColumnId::Name, ColumnId::Size, ColumnId::Path]
        );
    }

    /// 新旧键同时存在时以 `colorder` 为准：新版本写文件时也会带上四个旧键（给降级用），
    /// 如果解析时让旧键覆盖，用户调过的列顺序每次启动都会被改回去。
    #[test]
    fn colorder_wins_over_legacy_flags() {
        let text = "datecol=1\ntypecol=1\nsizecol=1\npathcol=0\n\
                    colorder=name,size,date_created,type\n";
        let parsed = Settings::parse(text);
        assert_eq!(
            parsed.column_set.visible(),
            vec![
                ColumnId::Name,
                ColumnId::Size,
                ColumnId::DateCreated,
                ColumnId::Type
            ]
        );
        assert!(!parsed.column_set.contains(ColumnId::DateModified));
        assert!(!parsed.column_set.contains(ColumnId::Path));
    }

    /// 窗口位置：缺字段 / 坏尺寸要整体丢弃，不能把半个矩形拿来恢复。
    #[test]
    fn window_placement_requires_a_complete_valid_rect() {
        let complete = "window_x=100\nwindow_y=50\nwindow_w=1280\nwindow_h=800\nwindow_max=0\n";
        let parsed = Settings::parse(complete);
        assert_eq!(
            parsed.window,
            Some(WindowPlacement {
                x: 100,
                y: 50,
                width: 1280,
                height: 800,
                maximized: false,
            })
        );

        // 少一行高度：丢弃。
        assert_eq!(
            Settings::parse("window_x=100\nwindow_y=50\nwindow_w=1280\n").window,
            None
        );
        // 零宽 / 负高：丢弃。
        assert_eq!(
            Settings::parse("window_x=0\nwindow_y=0\nwindow_w=0\nwindow_h=800\n").window,
            None
        );
        // 宽度不像话：丢弃。
        assert_eq!(
            Settings::parse("window_x=0\nwindow_y=0\nwindow_w=99999\nwindow_h=800\n").window,
            None
        );
        // 坐标溢出：丢弃（Reactor 会对越界矩形断言失败）。
        assert_eq!(
            Settings::parse("window_x=2147483647\nwindow_y=0\nwindow_w=1280\nwindow_h=800\n").window,
            None
        );
        // 没有这些键的老设置文件：保持 None。
        assert_eq!(Settings::parse("preview=1\n").window, None);
    }

    /// 快速访问工具栏：顺序、未知键、清空三种情况都要能原样回来。
    #[test]
    fn qat_list_round_trips() {
        let mut settings = Settings::default();
        assert_eq!(
            settings.qat,
            vec![
                QatCommand::NewFolder,
                QatCommand::Undo,
                QatCommand::Redo,
                QatCommand::View
            ],
            "默认与 Win10 出厂一致"
        );
        settings.qat = vec![QatCommand::Refresh, QatCommand::NewFolder];
        assert_eq!(Settings::parse(&settings.serialize()).qat, settings.qat);

        // 未知键跳过，其余保持原顺序（不是按 ALL 的顺序重排）。
        let parsed = Settings::parse("qat=refresh,bogus,delete\n");
        assert_eq!(parsed.qat, vec![QatCommand::Refresh, QatCommand::Delete]);

        // 空值 = 用户删光了按钮，只剩「自定义」下拉。
        assert!(Settings::parse("qat=\n").qat.is_empty());
    }

    #[test]
    fn qat_preserves_ribbon_commands_and_toolbar_position() {
        let parsed = Settings::parse(
            "qat=copy,layout:content,layout:unknown,COMPRESS,layout:CONTENT,copy\nqat_below_ribbon=1\n",
        );
        assert_eq!(
            parsed.qat,
            vec![
                QatCommand::Copy,
                QatCommand::Layout(ViewMode::Content),
                QatCommand::Compress,
            ],
        );
        assert!(parsed.qat_below_ribbon);
        assert_eq!(Settings::parse(&parsed.serialize()), parsed);
        assert!(!Settings::parse("qat=refresh,delete\n").qat_below_ribbon);
    }

    #[test]
    fn toggles_map_to_the_right_fields() {
        // 每个开关都只动自己那一项，读写对称。列表即为设置窗口里的全部开关，
        // 新增一项必须同时加进来，否则这条测试就守不住「别动到别人的字段」。
        const ALL: [Toggle; 10] = [
            Toggle::Checkboxes,
            Toggle::KnownExtensions,
            Toggle::Hidden,
            Toggle::System,
            Toggle::RestoreTabs,
            Toggle::NavPane,
            Toggle::HideCloud,
            Toggle::PreviewPane,
            Toggle::DetailsPane,
            Toggle::FuzzySearch,
        ];
        for (field, toggle) in ALL.iter().copied().enumerate() {
            let mut settings = Settings::default();
            let before = settings.toggle(toggle);
            settings.set_toggle(toggle, !before);
            assert_ne!(
                settings.toggle(toggle),
                before,
                "{toggle:?} 没有写进自己的字段"
            );

            // 只改了它自己：其它开关保持默认值。
            for (other_field, other) in ALL.iter().copied().enumerate() {
                if other_field != field {
                    assert_eq!(
                        settings.toggle(other),
                        Settings::default().toggle(other),
                        "{toggle:?} 动到了 {other:?}"
                    );
                }
            }
        }
    }

    /// 「显示回收确认」默认关，且与其它开关一样能写入再读回。
    #[test]
    fn delete_confirm_defaults_off_and_round_trips() {
        let settings = Settings::default();
        assert!(!settings.delete_confirm, "默认直接移入回收站");
        let mut changed = settings.clone();
        changed.delete_confirm = true;
        let restored = Settings::parse(&changed.serialize());
        assert!(restored.delete_confirm);
    }

    /// 「恢复默认值」的语义要钉住：这些默认值是照着 Explorer 的出厂行为定的。
    #[test]
    fn defaults_match_explorer_out_of_the_box() {
        let settings = Settings::default();
        assert_eq!(settings.profile, ProfileChoice::FollowSystem);
        assert_eq!(settings.theme, ThemeChoice::FollowSystem);
        assert!(
            !settings.show_known_extensions,
            "Explorer 默认隐藏已知扩展名"
        );
        assert!(!settings.show_hidden, "默认不显示隐藏项");
        assert!(!settings.show_system, "默认不显示系统文件");
        assert!(!settings.checkboxes, "默认不显示项目复选框");
        assert!(!settings.compact, "原生默认不启用紧凑视图");
        assert!(
            !settings.fuzzy_search,
            "默认只做子串匹配（原生 Explorer 没有模糊搜索）"
        );
        assert_eq!(
            settings.folder_order,
            FolderOrder::FoldersFirst,
            "Explorer 默认文件夹排在文件前"
        );
        assert!(settings.restore_tabs_on_start, "默认恢复上次的标签");
        assert!(!settings.preview_pane, "预览窗格默认关闭");
        assert!(settings.nav_pane, "导航窗格默认显示");
        assert!(
            !settings.hide_cloud_locations,
            "默认不隐藏云存储位置（与系统 Explorer 一致）"
        );
        assert!(
            !settings.column_set.contains(ColumnId::Path),
            "路径列默认不显示（只在搜索结果里出现）"
        );
        assert!(
            !settings.column_set.contains(ColumnId::DateCreated),
            "创建日期列默认不显示（原生也要「添加到列」）"
        );
    }

    /// 紧凑视图是全局开关，与「查看 → 显示」和设置页共用同一个字段。
    #[test]
    fn compact_view_round_trips_through_the_settings_file() {
        let settings = Settings {
            compact: true,
            ..Settings::default()
        };
        assert!(settings.toggle(Toggle::Compact));
        assert!(Settings::parse(&settings.serialize()).compact);
        // 老文件没有这一行时保持默认（关闭），不会被误打开。
        assert!(!Settings::parse("# Cabin settings v2\nview=details\n").compact);

        let mut toggled = Settings::default();
        toggled.set_toggle(Toggle::Compact, true);
        assert!(toggled.compact);
        toggled.set_toggle(Toggle::Compact, false);
        assert!(!toggled.compact);
    }

    /// 资源管理器右键菜单开关：默认关，能落盘、读回、切换。
    #[test]
    fn explorer_context_menu_toggle_round_trips_through_the_settings_file() {
        let settings = Settings {
            explorer_context_menu: true,
            ..Settings::default()
        };
        assert!(settings.toggle(Toggle::ExplorerMenu));
        assert!(Settings::parse(&settings.serialize()).explorer_context_menu);
        // 老文件没有这一行时保持默认（未安装），不会替用户写注册表。
        assert!(!Settings::parse("# Cabin settings v2\nview=details\n").explorer_context_menu);

        let mut toggled = Settings::default();
        toggled.set_toggle(Toggle::ExplorerMenu, true);
        assert!(toggled.explorer_context_menu);
        toggled.set_toggle(Toggle::ExplorerMenu, false);
        assert!(!toggled.explorer_context_menu);
    }

    /// 日期只显示年月日：默认关，能落盘、读回、切换。
    #[test]
    fn date_only_round_trips_through_the_settings_file() {
        let settings = Settings {
            date_only: true,
            ..Settings::default()
        };
        assert!(settings.toggle(Toggle::DateOnly));
        assert!(Settings::parse(&settings.serialize()).date_only);
        // 老文件没有这一行时保持默认（完整日期+时间）。
        assert!(!Settings::parse("# Cabin settings v2\nview=details\n").date_only);

        let mut toggled = Settings::default();
        toggled.set_toggle(Toggle::DateOnly, true);
        assert!(toggled.date_only);
        toggled.set_toggle(Toggle::DateOnly, false);
        assert!(!toggled.date_only);
    }

    /// 大小自动换算单位：默认开，能落盘、读回、切换。
    #[test]
    fn auto_size_units_round_trips_through_the_settings_file() {
        let settings = Settings::default();
        assert!(settings.auto_size_units, "默认达到 MB / GB 后自动换算");
        assert!(settings.toggle(Toggle::AutoSizeUnits));

        let off = Settings {
            auto_size_units: false,
            ..Settings::default()
        };
        assert!(!off.toggle(Toggle::AutoSizeUnits));
        assert!(!Settings::parse(&off.serialize()).auto_size_units);
        // 老文件没有这一行时保持默认（自动换算）。
        assert!(Settings::parse("# Cabin settings v2\nview=details\n").auto_size_units);

        let mut toggled = Settings::default();
        toggled.set_toggle(Toggle::AutoSizeUnits, false);
        assert!(!toggled.auto_size_units);
        toggled.set_toggle(Toggle::AutoSizeUnits, true);
        assert!(toggled.auto_size_units);
    }

    /// v1 设置里的 `folders_first=0` 是旧实现反写出来的：读回时按默认的「文件夹优先」。
    #[test]
    fn legacy_settings_ignore_the_derived_folders_first() {
        let legacy = Settings::parse("# Cabin settings v1\nfolders_first=0\n");
        assert_eq!(legacy.folder_order, FolderOrder::FoldersFirst);
        assert_eq!(legacy.default_sort.folder_order, FolderOrder::FoldersFirst);

        // v2 起这是用户自己的开关，关掉就是「混合」（没有 `folder_order` 行时按它兜底）。
        let current = Settings::parse("# Cabin settings v2\nfolders_first=0\n");
        assert_eq!(current.folder_order, FolderOrder::Mixed);
        assert_eq!(current.default_sort.folder_order, FolderOrder::Mixed);
        let settings = Settings {
            folder_order: FolderOrder::Mixed,
            ..Settings::default()
        };
        let parsed = Settings::parse(&settings.serialize());
        assert_eq!(parsed.folder_order, FolderOrder::Mixed);
        // 旧版本读我们写出的文件时仍能看懂 `folders_first=0`。
        assert!(settings.serialize().contains("folders_first=0\n"));
    }

    /// 文件优先 / 混合两档都要能落盘并读回；`folder_order` 优先于旧的布尔行。
    #[test]
    fn folder_order_round_trips_all_three_states() {
        for order in FolderOrder::ALL {
            let settings = Settings {
                folder_order: order,
                ..Settings::default()
            };
            let parsed = Settings::parse(&settings.serialize());
            assert_eq!(parsed.folder_order, order, "{order:?} 没有读回");
            assert_eq!(parsed.default_sort.folder_order, order);
        }
        // 手改文件时 `folder_order` 比 `folders_first` 更具体，以后面的行为准。
        let manual = Settings::parse(
            "# Cabin settings v2\nfolders_first=1\nfolder_order=files\n",
        );
        assert_eq!(manual.folder_order, FolderOrder::FilesFirst);
        // 未知值忽略，保留前面布尔行给出的结果。
        let unknown = Settings::parse(
            "# Cabin settings v2\nfolders_first=0\nfolder_order=sideways\n",
        );
        assert_eq!(unknown.folder_order, FolderOrder::Mixed);
    }

    #[test]
    fn theme_choice_resolves_against_the_system_preference() {
        assert!(ThemeChoice::FollowSystem.is_dark(true));
        assert!(!ThemeChoice::FollowSystem.is_dark(false));
        assert!(ThemeChoice::Dark.is_dark(false), "强制深色不看系统");
        assert!(!ThemeChoice::Light.is_dark(true), "强制浅色不看系统");
        // 默认跟随系统，而不是硬编码浅色。
        assert_eq!(ThemeChoice::default(), ThemeChoice::FollowSystem);
    }

    #[test]
    fn theme_is_persisted_and_unknown_values_are_ignored() {
        let settings = Settings {
            theme: ThemeChoice::Dark,
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&settings.serialize()).theme, ThemeChoice::Dark);

        // 未知值保持默认（跟随系统），不会让整份设置作废。
        assert_eq!(
            Settings::parse("theme=sepia\n").theme,
            ThemeChoice::FollowSystem
        );
    }

    #[test]
    fn search_restore_requires_explicit_opt_in() {
        let mut settings = Settings::parse("restore=1\nrestore_special=1\nrestore_searches=bad");
        assert!(!settings.toggle(Toggle::RestoreSearches));
        settings.set_toggle(Toggle::RestoreSearches, true);
        assert!(Settings::parse(&settings.serialize()).restore_searches);
        settings.set_toggle(Toggle::RestoreSearches, false);
        assert!(!Settings::parse(&settings.serialize()).restore_searches);
    }

    #[test]
    fn restore_tabs_flag_is_persisted() {
        let mut settings = Settings::default();
        assert!(settings.restore_tabs_on_start, "默认应当恢复上次标签");
        settings.restore_tabs_on_start = false;
        let parsed = Settings::parse(&settings.serialize());
        assert!(!parsed.restore_tabs_on_start);
    }

    #[test]
    fn folder_views_survive_a_settings_round_trip() {
        use crate::folder_view::FolderView;
        use crate::view_mode::ViewMode;

        let mut settings = Settings::default();
        let mut columns = ColumnWidths::default();
        columns.set(ColumnId::Name, 360.0);
        columns.set(ColumnId::OriginalLocation, 260.0);
        columns.set(ColumnId::DateDeleted, 150.0);
        let mut column_set = crate::ColumnSet::standard();
        column_set.set_visible(ColumnId::DateCreated, true);
        column_set.set_visible(ColumnId::DateDeleted, true);
        let view = FolderView {
            mode: ViewMode::List,
            sort: SortSpec {
                key: SortKey::Size,
                direction: SortDirection::Descending,
                folder_order: FolderOrder::FoldersFirst,
            },
            group: Some(SortKey::Type),
            columns,
            column_set: Some(column_set),
        };
        settings.folder_views.remember(r"D://照片|2024", view.clone());

        let parsed = Settings::parse(&settings.serialize());
        assert_eq!(parsed.folder_views.len(), 1);
        assert_eq!(
            parsed.folder_views.get(r"d://照片|2024"),
            Some(&view),
            "路径、模式、排序、分组、列宽、列集合都要原样回来"
        );
    }

    #[test]
    fn recent_files_survive_a_settings_round_trip_with_their_own_key() {
        let mut settings = Settings::default();
        settings.recent_files.visit(r"E:\资料\报表.xlsx");
        settings.recent_files.visit(r"E:\a.txt");
        settings.recent.visit(r"E:\资料");

        let text = settings.serialize();
        assert!(text.contains("recentfile=E:\\a.txt"), "键名必须是 recentfile");
        assert!(text.contains("recent=E:\\资料"), "文件夹那份不能被混在一起");

        let parsed = Settings::parse(&text);
        assert_eq!(parsed.recent_files.list(), [r"E:\a.txt", r"E:\资料\报表.xlsx"]);
        assert_eq!(parsed.recent.list(), [r"E:\资料"]);
        assert_eq!(parsed.recent_files.limit(), crate::recent::MAX_RECENT_FILES);
    }

    #[test]
    fn recent_file_timestamps_round_trip_without_changing_legacy_entries() {
        use std::time::{Duration, UNIX_EPOCH};

        let mut settings = Settings::default();
        let before_epoch = UNIX_EPOCH - Duration::from_millis(42);
        let later = UNIX_EPOCH + Duration::new(1_000, 123_456_700);
        settings.recent_files.visit_at(r"C:\100%\事务.txt", before_epoch);
        settings.recent_files.visit(r"C:\legacy.txt");
        settings.recent_files.visit_at(r"D:\recent.txt", later);

        let text = settings.serialize();
        assert!(text.contains("recentfile=C:\\legacy.txt\n"));
        let parsed = Settings::parse(&text);
        assert_eq!(parsed.recent_files.list(), settings.recent_files.list());
        assert_eq!(
            parsed.recent_files.last_used(r"c:\100%\事务.txt"),
            Some(before_epoch)
        );
        assert_eq!(parsed.recent_files.last_used(r"D:\recent.txt"), Some(later));
        assert_eq!(parsed.recent_files.last_used(r"C:\legacy.txt"), None);
    }

    #[test]
    fn recent_file_timestamps_ignore_bad_values_and_unlisted_paths() {
        use std::time::{Duration, UNIX_EPOCH};

        // 元数据在路径之前也能恢复；时间不能自行引入路径。
        let settings = Settings::parse(
            "recentfiletime=3|700|C:\\recent.txt\n\
             recentfile=C:\\recent.txt\n\
             recentfile=C:\\bad.txt\n\
             recentfiletime=18446744073709551615|0|C:\\bad.txt\n\
             recentfiletime=1|1000000000|C:\\bad.txt\n\
             recentfiletime=NaN|0|C:\\bad.txt\n\
             recentfiletime=1|0|C:\\orphan.txt\n",
        );
        assert_eq!(settings.recent_files.len(), 2);
        assert_eq!(
            settings.recent_files.last_used(r"C:\recent.txt"),
            Some(UNIX_EPOCH + Duration::new(3, 700)),
        );
        assert_eq!(settings.recent_files.last_used(r"C:\bad.txt"), None);
        assert_eq!(settings.recent_files.last_used(r"C:\orphan.txt"), None);
    }

    #[test]
    fn hidden_menu_items_and_extensions_round_trip_and_reset() {
        let mut settings = Settings::default();
        assert!(settings.menu_hidden_items.is_empty());
        assert!(settings.menu_hidden_extensions.is_empty());
        assert!(!settings.menu_item_hidden(MenuItemId::Properties));

        settings.set_menu_item_hidden(MenuItemId::Properties, true);
        settings.set_menu_item_hidden(MenuItemId::Cut, true);
        settings.set_menu_item_hidden(MenuItemId::BackgroundNew, true);
        settings.menu_hidden_extensions.insert("winrar".to_string());
        settings.menu_hidden_extensions.insert("7-zip, alt".to_string());
        let parsed = Settings::parse(&settings.serialize());
        assert_eq!(parsed, settings);
        assert!(parsed.menu_item_hidden(MenuItemId::Properties));
        assert!(parsed.menu_extension_hidden("7-zip, alt"));
        // 未知键丢弃，其余照旧解析。
        let dirty = Settings::parse("menu_hidden_items=cut,nonsense,bg_new\n");
        assert_eq!(
            dirty.menu_hidden_items.iter().copied().collect::<Vec<_>>(),
            vec![
                MenuItemId::Cut,
                MenuItemId::BackgroundNew,
            ],
            "未知键不能阻止其它项解析"
        );

        // 恢复默认只动菜单字段。
        let mut changed = settings.clone();
        changed.theme = ThemeChoice::Dark;
        changed.show_hidden = true;
        changed.set_toggle(Toggle::MenuText, true);
        changed.menu_style = MenuStyle::Win10;
        changed.menu_one_step = true;
        changed.reset_menu_defaults();
        assert_eq!(changed.theme, ThemeChoice::Dark, "不能改主题");
        assert!(changed.show_hidden, "不能改显示开关");
        assert!(!changed.menu_text);
        assert!(changed.menu_send_to);
        assert_eq!(changed.menu_style, MenuStyle::Win11);
        assert!(!changed.menu_one_step);
        assert!(changed.menu_hidden_items.is_empty());
        assert!(changed.menu_hidden_extensions.is_empty());
    }

    #[test]
    fn menu_item_ids_are_unique_and_stable() {
        let mut keys: Vec<&str> = MenuItemId::ITEM_ALL
            .into_iter()
            .chain(MenuItemId::BACKGROUND_ALL)
            .map(MenuItemId::key)
            .collect();
        keys.sort_unstable();
        let count = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), count, "键名重复会让设置项互相覆盖");
        for id in MenuItemId::ITEM_ALL.into_iter().chain(MenuItemId::BACKGROUND_ALL) {
            assert_eq!(MenuItemId::from_key(id.key()), Some(id));
        }
        assert_eq!(MenuItemId::from_key(""), None);
    }

    #[test]
    fn parse_ignores_unknown_and_malformed_lines() {
        let text = "# comment\nnonsense\npreview=maybe\nview=bogus\ncol_date=abc\n";
        let settings = Settings::parse(text);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn pane_widths_round_trip_and_legacy_settings_use_automatic_widths() {
        let settings = Settings::parse("navpane_width=248.5\nsidepane_width=392\n");
        assert_eq!(settings.nav_pane_width, Some(248.5));
        assert_eq!(settings.side_pane_width, Some(392.0));
        assert_eq!(Settings::parse(&settings.serialize()), settings);

        let old = Settings::parse("navpane=1\npreview=1\n");
        assert_eq!((old.nav_pane_width, old.side_pane_width), (None, None));
        let bad = Settings::parse("navpane_width=NaN\nsidepane_width=-200\n");
        assert_eq!((bad.nav_pane_width, bad.side_pane_width), (None, None));
    }

    #[test]
    fn column_widths_clamp_and_report_auto() {
        let mut columns = ColumnWidths::default();
        assert_eq!(
            columns.effective(ColumnId::Type, 140.0),
            140.0,
            "0 表示用 token 默认值"
        );
        columns.set(ColumnId::Type, 10.0);
        assert_eq!(columns.get(ColumnId::Type), ColumnWidths::MIN);
        columns.set(ColumnId::Type, 5000.0);
        assert_eq!(columns.get(ColumnId::Type), ColumnWidths::MAX);
        columns.set(ColumnId::Type, f64::NAN);
        assert_eq!(columns.get(ColumnId::Type), ColumnWidths::MAX);
        columns.set(ColumnId::Type, 0.0);
        assert_eq!(columns.get(ColumnId::Type), ColumnWidths::AUTO);
    }
}

#[cfg(test)]
mod alignment_settings_tests {
    use super::*;

    #[test]
    fn navigation_menu_and_session_switches_round_trip() {
        let mut settings = Settings::parse("navpane=1\n");
        assert!(!settings.nav_libraries && !settings.nav_all_folders && settings.nav_expand);
        assert!(!settings.restore_special && settings.menu_send_to && !settings.menu_text);
        for option in [
            Toggle::NavAllFolders,
            Toggle::NavLibraries,
            Toggle::NavExpand,
            Toggle::HideCloud,
            Toggle::MenuText,
            Toggle::MenuSendTo,
            Toggle::MenuShortcut,
            Toggle::MenuPrint,
            Toggle::MenuPropertiesLast,
            Toggle::RestoreSpecial,
        ] {
            settings.set_toggle(option, !settings.toggle(option));
        }
        assert_eq!(Settings::parse(&settings.serialize()), settings);
    }
}

#[cfg(test)]
mod language_and_text_size_tests {
    use super::*;

    #[test]
    fn language_and_text_size_round_trip() {
        let settings = Settings {
            language: Language::English,
            text_size: TextSize::ExtraLarge,
            ..Settings::default()
        };
        let text = settings.serialize();
        assert!(text.contains("language=en"));
        assert!(text.contains("textsize=extra_large"));
        assert_eq!(Settings::parse(&text), settings);
    }

    #[test]
    fn unknown_language_and_text_size_fall_back_to_defaults() {
        let settings = Settings::parse("language=kl\nversion_textsize=1\ntextsize=colossal\n");
        assert_eq!(settings.language, Language::FollowSystem);
        assert_eq!(settings.text_size, TextSize::Standard);
    }

    #[test]
    fn text_size_scales_are_ordered_and_have_display_labels() {
        let scales: Vec<f64> = TextSize::ALL.iter().map(|size| size.scale()).collect();
        assert!(scales.windows(2).all(|pair| pair[0] < pair[1]));
        for size in TextSize::ALL {
            assert!(!size.label().is_empty());
            assert!(size.percent() > 0);
        }
        assert_eq!(TextSize::Standard.scale(), 1.0);
    }
}
