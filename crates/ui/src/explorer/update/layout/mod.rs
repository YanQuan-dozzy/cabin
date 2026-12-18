//! 布局：视图切换、排序、分组、选择、列宽、键盘。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use cabin_ui_kit::tokens::PaneWidth;

use super::super::*;

/// 列头拖动排序的启动阈值（DIP）。小于它视为点击，用来区分"排序"与"调顺序"。
const COLUMN_DRAG_THRESHOLD: f64 = 4.0;

/// 回收站在按文件夹视图里的合成键。取它的 Shell 解析名（GUID），
/// 与任何本地路径都不会冲突，也不必给 `FolderViews` 加一套虚拟位置分支。
pub(in crate::explorer) const RECYCLE_VIEW_KEY: &str =
    "::{645FF040-5081-101B-9F08-00AA002F954E}";

impl ExplorerView {
    pub(in crate::explorer) fn update_layout(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            // 明确的无操作：不支持的点击不能落到导航 / 排序等分支上。
            Msg::Noop => {}
            Msg::Key {
                key,
                modifiers,
                page_rows,
            } => self.handle_key(key, modifiers, page_rows, context),
            Msg::Resized(size) => {
                if self.viewport_width != size.width || self.viewport_height != size.height {
                    self.end_marquee();
                }
                let details_widths = (self.listing_view_mode() == ViewMode::Details)
                    .then(|| self.name_column_width());
                // 命令区（Win10 Ribbon / Win11 命令栏）与地址栏各占一段，都要扣掉。
                self.viewport_width = size.width;
                self.viewport_height = size.height;
                if self.search_results_cards() || details_widths.is_some_and(|old| old != self.name_column_width()) {
                    // 已实现的虚拟行也要使用新的列宽，才能继续和表头对齐。
                    self.bump_rows();
                }
                // 窗口变了，弹层的锚点与夹取范围都失效；下次右键重新算。
                self.menu = None;
                // 窗口宽度变了，标签条的宽度（以及它挖给客户区的那一条）要跟着重算。
                self.sync_qat_hit_area();
                self.recompute_viewport_rows();
                // 缩放窗口也算位置变化：统一在去抖后落盘。
                self.remember_placement(context);
            }
            Msg::SortBy(key) => {
                self.core.toggle_sort(key);
                self.remember_folder_view();
                self.bump_rows();
                self.persist_settings();
                // 按属性键排序时要读属性：图标视图里列不显示，顺序仍依赖值。
                self.schedule_property_scan(context);
            }
            Msg::SelectAll => {
                self.select_all_listed_entries();
                self.bump_rows();
            }
            Msg::ToggleAll => {
                self.toggle_all_listed();
                self.bump_rows();
                self.sync_preview(context);
            }
            Msg::SelectNone => {
                self.core.selection.clear();
                self.bump_rows();
                self.sync_preview(context);
            }
            Msg::InvertSelection => {
                if self.grouped_rows() {
                    let selection = &mut self.core.selection;
                    let indices: Vec<_> = self.group_visible.order.iter().copied()
                        .filter(|index| !selection.contains(*index)).collect();
                    selection.select_many(indices, false);
                } else {
                    self.core.selection.invert(self.core.len());
                }
                self.bump_rows();
                self.sync_preview(context);
            }
            Msg::ToggleView(toggle) => {
                let settings = &mut self.core.settings;
                match toggle {
                    ViewToggle::Checkboxes => settings.checkboxes = !settings.checkboxes,
                    ViewToggle::Extensions => {
                        settings.show_known_extensions = !settings.show_known_extensions;
                    }
                    ViewToggle::Hidden => settings.show_hidden = !settings.show_hidden,
                    ViewToggle::System => settings.show_system = !settings.show_system,
                    ViewToggle::Compact => settings.compact = !settings.compact,
                }
                // 隐藏 / 系统文件会改变可见集合；复选框 / 扩展名只需重绘。
                if matches!(toggle, ViewToggle::Hidden | ViewToggle::System) {
                    if self.search_preferences_changed() {
                        self.refresh_search(context);
                    } else {
                        self.core.refilter();
                    }
                }
                // 紧凑视图改的是 token 里的行高：先按新设置重建主题，再重排一屏行数，
                // 否则 PageUp/PageDown 与列表分列还在用旧行高。
                if toggle == ViewToggle::Compact {
                    self.theme = Theme::from_profile(self.theme.profile, &self.core.settings);
                }
                self.bump_rows();
                self.recompute_viewport_rows();
                self.persist_settings();
                self.sync_preview(context);
            }
            Msg::SetView(mode) => self.switch_view(mode, context),
            Msg::ColumnResizeStart { column, window_x } => {
                // 列宽手柄与列头拖动不会同时进行；上一轮若被中断先收掉。
                self.column_reorder = None;
                // 0.108 没有双击事件，按「同一条手柄在双击时间窗内再次按下」判定。
                let now = Instant::now();
                let double = matches!(
                    self.column_last_press,
                    Some((last, at))
                        if last == column
                            && now.duration_since(at).as_millis() < double_click_window_ms()
                );
                self.column_last_press = Some((column, now));
                if double {
                    self.column_last_press = None;
                    self.autofit_column(column);
                    return;
                }
                self.column_drag = Some(ColumnDrag {
                    column,
                    start_x: window_x,
                    start_width: self.effective_column_width(column),
                });
            }
            Msg::ColumnResizeMove { window_x } => {
                if let Some(drag) = self.column_drag {
                    let width = drag.start_width + (window_x - drag.start_x);
                    self.core.settings.columns.set(drag.column, width);
                }
            }
            Msg::ColumnResizeEnd => {
                if self.column_drag.take().is_some() {
                    // 指针被手柄捕获后可能停在表头外，收不到 exit；不清会留下浅蓝高亮。
                    self.header_hover = None;
                    // 拖动过程中只更新表头；松手时再重建行，避免每个像素都重建整屏。
                    self.remember_folder_view();
                    self.bump_rows();
                    self.persist_settings();
                }
            }
            Msg::ColumnPress { column, window_x, checkbox } => {
                self.column_reorder = None;
                if checkbox {
                    // 名称列的全选框：与原生一样只切全选，不改变排序。
                    self.toggle_all_listed();
                    self.bump_rows();
                    self.sync_preview(context);
                    return;
                }
                // 名称列固定第一、搜索结果自动补的路径列不在列集合里：
                // 这两种列不能拖动排序，按下时仍按点击立即排序。
                let reorderable = column != ColumnId::Name
                    && self.core.settings.column_set.contains(column);
                if reorderable {
                    let source = self
                        .visible_columns()
                        .iter()
                        .position(|candidate| *candidate == column)
                        .unwrap_or(0);
                    self.column_reorder = Some(ColumnReorder {
                        source: column,
                        start_x: window_x,
                        moved: false,
                        target: source,
                    });
                    self.header_hover = Some(column);
                    return;
                }
                if let Some(key) = sort_key_for(column) {
                    self.core.toggle_sort(key);
                    self.remember_folder_view();
                    self.bump_rows();
                    self.persist_settings();
                    self.schedule_property_scan(context);
                }
            }
            Msg::ColumnDragMove { window_x } => {
                let Some(state) = self.column_reorder else {
                    return;
                };
                let delta = window_x - state.start_x;
                if !state.moved && delta.abs() < COLUMN_DRAG_THRESHOLD {
                    return;
                }
                let columns = self.visible_columns();
                let widths: Vec<f64> = columns
                    .iter()
                    .map(|column| self.effective_column_width(*column))
                    .collect();
                let source = columns
                    .iter()
                    .position(|column| *column == state.source)
                    .unwrap_or(0);
                let target = ColumnReorder::target_for(&widths, source, delta).max(1);
                if let Some(current) = self.column_reorder.as_mut() {
                    current.moved = true;
                    current.target = target.min(widths.len().saturating_sub(1));
                }
            }
            Msg::ColumnDragEnd => {
                let Some(state) = self.column_reorder.take() else {
                    return;
                };
                self.header_hover = None;
                if !state.moved {
                    // 没越过拖动阈值：这次按下就是一次普通列头点击。
                    if let Some(key) = sort_key_for(state.source) {
                        self.core.toggle_sort(key);
                        self.remember_folder_view();
                        self.bump_rows();
                        self.persist_settings();
                        self.schedule_property_scan(context);
                    }
                    return;
                }
                if self.core.settings.column_set.move_to(state.source, state.target) {
                    self.prune_hidden_column_filters();
                    self.remember_folder_view();
                    self.persist_settings();
                    self.bump_rows();
                }
            }
            Msg::ColumnDragCancel => {
                self.column_reorder = None;
                self.header_hover = None;
            }
            Msg::HeaderHover { column, inside } => {
                // 从 A 列移到 B 列时 exit(A) 可能在 enter(B) 之后到达；只清"仍是自己"的悬停。
                let next = if inside {
                    Some(column)
                } else if self.header_hover == Some(column) {
                    None
                } else {
                    self.header_hover
                };
                if self.header_hover != next {
                    self.header_hover = next;
                }
            }
            Msg::ColumnFilter(column) => self.show_column_filter(column),
            Msg::RibbonTab(tab) => {
                self.ribbon_tab = tab;
                // 换页签后旧按钮已不在可视树里，残留在状态里会让新页签同名按钮一出现就高亮。
                self.ribbon_hover = None;
                self.ribbon_pressed = None;
                // 折叠态下点页签 = 展开（原生行为）：命令组都不在，点了没有任何反馈，
                // 用户只能再去找右上角的箭头。
                self.set_command_area_collapsed(false);
            }
            Msg::CommandAreaCollapsed(collapsed) => self.set_command_area_collapsed(collapsed),
            Msg::RibbonHover { key, inside } => {
                if inside {
                    if self.ribbon_hover.as_deref() != Some(key.as_str()) {
                        self.ribbon_hover = Some(key);
                    }
                } else if self.ribbon_hover.as_deref() == Some(key.as_str()) {
                    self.ribbon_hover = None;
                    // 按住后移出按钮：原生也结束按下态，不然高亮会卡到下次点击。
                    if self.ribbon_pressed.as_deref() == Some(key.as_str()) {
                        self.ribbon_pressed = None;
                    }
                }
            }
            Msg::RibbonPressed(key) => self.ribbon_pressed = key,
            Msg::OpenSelected => {
                if let Some(location) = self.selected_this_pc_location() {
                    self.open_location(location, context);
                } else if let Some(index) = self.core.selection.primary() {
                    self.open(index, context);
                }
            }
            Msg::GridPressed {
                index,
                modifiers,
                window_x,
                window_y,
                checkbox,
            } => {
                // 与行上按下同一套语义：记坐标挡住冒泡、作废旧手势、按修饰键决定选择方式。
                self.row_press_at = Some((window_x, window_y));
                self.core.type_ahead_reset();
                self.drag.clear();
                self.end_marquee();
                // 点在自己那个改名框里：光标定位 / 拉选区，不打断编辑，也不重选。
                if std::mem::take(&mut self.press_in_rename_box) {
                    return;
                }
                if index >= self.core.len() {
                    return;
                }
                self.press_item(index, index, (window_x, window_y), modifiers, checkbox, context);
            }
            Msg::GridMiddle { index } => self.middle_open(index, context),
            Msg::GridHover { index, inside } => {
                if self.marquee.is_some() {
                    return;
                }
                if inside {
                    if index < self.core.len() && self.row_hover != Some(index) {
                        self.row_hover = Some(index);
                        self.track_item_info_tip(context);
                        self.bump_rows();
                    }
                } else if self.row_hover == Some(index) {
                    self.row_hover = None;
                    self.item_info_tip.clear();
                    self.bump_rows();
                }
            }
            Msg::AutoFitColumns => self.autofit_columns(),
            Msg::HideSelected => self.hide_selected(context),
            Msg::Notice(text) => self.notice = Some(text),
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_layout 收到不属于本域的消息"),
        }
    }
}

mod actions_rows;
mod keyboard;
mod metrics;
mod panes_columns;
mod view_mode;


/// 中键点击要执行的动作。抽成纯函数，便于单测钉住「文件夹才开新容器」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum MiddleAction {
    /// Win11 有标签条：在新标签里打开。
    NewTab,
    /// Win10 观感没有标签条：开新窗口。
    NewWindow,
    /// 文件：用默认程序打开。
    OpenFile,
    /// 没有可用的开法（无标签条且虚拟文件夹没有本地路径）。
    Ignore,
}

pub(in crate::explorer) fn middle_action(
    is_dir: bool,
    tabs_visible: bool,
    has_path: bool,
) -> MiddleAction {
    if !is_dir {
        return MiddleAction::OpenFile;
    }
    if tabs_visible {
        MiddleAction::NewTab
    } else if has_path {
        MiddleAction::NewWindow
    } else {
        MiddleAction::Ignore
    }
}
