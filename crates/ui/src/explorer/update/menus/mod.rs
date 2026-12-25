//! 菜单：右键菜单、导航菜单、列头菜单、溢出菜单。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use cabin_shell_win::{
    QatMenuChoice, RibbonMenuChoice, RibbonMenuTarget, qat_menu, ribbon_context_menu,
};

use super::super::*;
use crate::menu::{MenuCommand, MenuRow};

/// 列筛选菜单的桶：(规范键列表, 各桶的显示文本与是否勾选)。
pub(in crate::explorer) type ColumnFilterEntries = (Vec<String>, Vec<(String, bool)>);

impl ExplorerView {
    pub(in crate::explorer) fn update_menus(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::RowContext {
                index,
                window_x,
                window_y,
                extended,
            } => {
                // 右键同样会冒泡到背景：记下坐标，免得背景再弹一次文件夹菜单。
                self.row_press_at = Some((window_x, window_y));
                self.drag.clear();
                let inside_box = std::mem::take(&mut self.press_in_rename_box);
                if self.rename.is_some() && !inside_box {
                    // 右键点了别处：先放弃改名（和左键、Esc 一致），再弹菜单。
                    self.rename = None;
                    self.bump_rows();
                }
                // 标题行没有条目可操作。
                let Some(index) = self.entry_at(index) else {
                    return;
                };
                self.core.selection.context_click(index);
                self.bump_rows();
                self.sync_preview(context);
                self.wait_for_right_gesture((window_x, window_y), extended, context);
            }
            Msg::GridContext {
                index,
                window_x,
                window_y,
                extended,
            } => {
                // 右键会冒泡到网格背景：记下坐标，避免背景再弹一次文件夹菜单。
                self.row_press_at = Some((window_x, window_y));
                self.drag.clear();
                if index >= self.core.len() {
                    return;
                }
                self.core.selection.context_click(index);
                self.bump_rows();
                self.sync_preview(context);
                self.wait_for_right_gesture((window_x, window_y), extended, context);
            }
            Msg::RightGesture { generation, revision, items, origin, extended, action } => {
                if generation != self.right_press_generation || revision != self.revision
                    || self.core.selected_ids() != items || items.is_empty()
                {
                    return;
                }
                match action {
                    RightPress::Drag => self.drag_selection(cabin_shell_win::drag::DragButton::Right, context),
                    RightPress::Menu => self.open_pressed_item_menu(origin, extended, context),
                    RightPress::Cancel => {}
                }
            }
            Msg::RightDropChosen { items, dest, choice } => {
                use cabin_core::drag::RightDropAction::{Copy, Link, Move};
                match choice {
                    Ok(Some(Link)) => self.drop_shortcuts(items, dest, context),
                    Ok(Some(action @ (Copy | Move))) => {
                        let mode = if action == Move { ClipMode::Cut } else { ClipMode::Copy };
                        self.transfer_drop(items, dest, mode, context);
                    }
                    Ok(None) => {}
                    Err(error) => self.notice = Some(tr_args("无法打开拖放菜单：{error}", &[("error", &error.to_string())])),
                }
            }
            Msg::BackgroundMenuDone {
                tab,
                folder,
                network_root,
                outcome,
            } => {
                if self.is_menu_folder(&tab, &folder)
                    && self.core.is_network() == network_root
                    && (!network_root || self.core.selection.is_empty())
                {
                    self.apply_background_menu_outcome(outcome, context);
                }
            }
            Msg::MenuHover(index) => {
                // 移到面板外（None）不处理：那正是「指针移进子菜单」的第一步，不能收子菜单。
                if let Some(index) = index {
                    self.hover_menu(index, context);
                }
            }
            Msg::MenuHoverSettled(index) => self.settle_hover(index),
            Msg::MenuSubHover(index) => {
                if let Some(menu) = &mut self.menu {
                    menu.sub_hover = index;
                }
            }
            Msg::MenuPress(index) => {
                if let Some(menu) = &mut self.menu {
                    menu.pressed = Some(index);
                }
            }
            Msg::MenuSubPress(index) => {
                if let Some(menu) = &mut self.menu {
                    menu.sub_pressed = Some(index);
                }
            }
            Msg::MenuPick(index) => self.pick_menu(index, context),
            Msg::MenuSubPick(index) => self.pick_submenu(index, context),
            Msg::MenuClose => self.menu = None,
            Msg::MenuKey(key) => self.menu_key(key, context),
            Msg::ClassicItemMenuDone {
                tab,
                folder,
                items,
                outcome,
            } => {
                // 嵌套循环中排进来的事件可能已经换了目标，旧命令不能作用到新选择上。
                if self.is_menu_folder(&tab, &folder) && self.core.selected_ids() == items {
                    self.apply_item_menu_outcome(outcome, items, context);
                }
            }
            Msg::NetworkMenuDone { tab, items, outcome } => {
                if !self.core.is_network() || !self.is_menu_folder(&tab, &EntryId::Network)
                    || self.core.selected_ids() != items
                {
                    return;
                }
                match outcome {
                    Ok(Some(action)) => self.run_network_action(action, context),
                    Ok(None) => {}
                    Err(error) => self.notice = Some(tr_args("无法打开右键菜单：{error}", &[("error", &error.to_string())])),
                }
            }
            Msg::RibbonContext(command) => self.show_ribbon_context(command, false),
            Msg::QatContext(command) => self.show_ribbon_context(Some(command), true),
            Msg::QatMenu => self.show_qat_menu(),
            Msg::ViewMenu => self.show_view_menu(context),
            Msg::CommandMoreMenu => self.open_command_more(),
            Msg::DeleteMenu => {
                let rows = self.delete_menu_rows();
                self.show_ribbon_dropdown(rows, context);
            }
            Msg::RenameMenu => {
                let rows = self.rename_menu_rows();
                self.show_ribbon_dropdown(rows, context);
            }
            Msg::OrganizeMoreMenu => {
                let rows = self.organize_more_menu_rows();
                self.show_ribbon_dropdown(rows, context);
            }
            Msg::NavOptionsMenu => {
                let rows = Self::win10_nav_dropdown_rows(&self.core.settings);
                self.show_ribbon_dropdown(rows, context);
            }
            Msg::HomeTypeFilterMenu => self.open_dropdown(self.home_type_filter_rows()),
            Msg::NewItemIcons(icons) => self.new_item_icons = Some(icons),
            Msg::SendToIcons(icons) => {
                if !icons.is_empty() {
                    self.send_to_icons.extend(icons);
                    self.patch_send_to_icons();
                }
                // 运行期间 SendTo 目录可能多出新项；回来后再补一轮（已试过的路径不会重排）。
                self.load_send_to_icons(context);
            }
            Msg::ShellMenuPrepared {
                generation,
                target,
                entries,
                send_to,
                new_item_types,
            } => {
                // 附带的目录 / 注册表数据即使菜单已关也照常缓存，下一次右键少读一遍。
                if let Some(send_to) = send_to {
                    self.send_to = send_to;
                    self.load_send_to_icons(context);
                }
                if let Some(types) = new_item_types {
                    self.new_item_types = types;
                    self.load_new_item_icons(context);
                }
                // 即使菜单已经关了（用户点了「自定义菜单…」），也让对话框能列出刚发现的
                // 第三方扩展项，所以这一步必须放在下面那道轮次检查之前。
                if let Some(entries) = &entries {
                    self.remember_discovered_shell_items(entries);
                }
                if !self.menu.as_ref().is_some_and(|menu| menu.shell_load == Some(generation)) {
                    return;
                }
                if let Some(entries) = entries {
                    self.shell_entries = entries;
                    self.shell_menu_target = Some(target.clone());
                }
                let rows = match target {
                    ShellMenuTarget::Items(_) => self.item_menu_rows(),
                    ShellMenuTarget::Background(EntryId::Network) => {
                        if !self.is_network_background() {
                            self.menu = None;
                            return;
                        }
                        self.network_background_rows()
                    }
                    ShellMenuTarget::Background(_) => self.background_menu_rows(),
                    ShellMenuTarget::NavItem(item) => self.nav_menu_rows_for_target(&item),
                    ShellMenuTarget::NetworkComputer(item) => {
                        let Some((selected, path)) = self.network_computer().filter(|(id, _)| *id == item) else {
                            self.menu = None;
                            return;
                        };
                        self.network_menu_rows(&selected, &path)
                    }
                    ShellMenuTarget::ThisPcDrive(item) => {
                        if !self.is_current_drive_target(&item) {
                            self.menu = None;
                            return;
                        }
                        self.this_pc_drive_menu_rows(&item)
                    }
                };
                if let Some(menu) = &mut self.menu {
                    // 延迟到达的扩展不能让按下的「显示更多选项」在松手时变成另一项。
                    if menu.pressed.is_none() && menu.sub_pressed.is_none() && menu.rows != rows {
                        menu.set_rows(rows);
                    }
                }
            }
            Msg::ShellMenuDiscovered(entries) => {
                if let Some(entries) = entries {
                    self.remember_discovered_shell_items(&entries);
                }
            }
            Msg::BarMenu(key) => {
                // Win10 功能区下拉里的两项特殊动作：不进通用消息表，就地改状态 / 开确认框。
                match key.as_str() {
                    "delete_permanent" => {
                        self.begin_permanent_delete();
                        return;
                    }
                    "toggle_delete_confirm" => {
                        self.core.settings.delete_confirm = !self.core.settings.delete_confirm;
                        self.persist_settings();
                        return;
                    }
                    _ => {}
                }
                // 菜单只回键名：真正的语义还是走已有的消息，免得处理逻辑写两份。
                let next = match key.as_str() {
                    "gallery" => Msg::OpenLocation(EntryId::Gallery),
                    "workspaces" => Msg::OpenWorkspaces,
                    "activity" => Msg::OpenActivity,
                    "undo" => Msg::Undo,
                    "select_all" => Msg::SelectAll,
                    "select_none" => Msg::SelectNone,
                    "invert" => Msg::InvertSelection,
                    "copy_path" => Msg::CopyPath,
                    "properties" if self.core.selection.is_empty() && self.current_path().is_some() => {
                        self.folder_properties(context);
                        return;
                    }
                    "properties" => Msg::Properties,
                    "shortcuts" => Msg::Shortcuts,
                    "palette" => Msg::PaletteOpen,
                    // 「选项」= 系统的文件夹选项；「设置」= 本程序自己的设置页。
                    "folder_options" => Msg::OpenFolderOptions,
                    "cabin_settings" => Msg::OpenSettings,
                    // 命令栏右端不再有 `⌃ / ?`，这两个入口在「…」里。
                    "command_bar" => Msg::CommandAreaCollapsed(!self.command_area_collapsed),
                    "help" => Msg::OpenHelp,
                    // 收起命令栏或窗口变窄时，隐藏按钮从「…」继续走原来的消息。
                    "new" => Msg::NewItemMenu,
                    "cut" => Msg::Clip(ClipMode::Cut),
                    "copy" => Msg::Clip(ClipMode::Copy),
                    "paste" => Msg::Paste,
                    "sort" => Msg::SortMenu,
                    "view" => Msg::ViewMenu,
                    "rename" => Msg::Rename,
                    "batch_rename" => Msg::BatchRename,
                    "dedupe" => Msg::FindDuplicates,
                    "hashes" => Msg::OpenHashes,
                    "data_streams" => Msg::OpenDataStreams,
                    "share" => Msg::ShareRequested,
                    "delete" => Msg::Delete,
                    "restore_selected" => Msg::RestoreFromRecycle { all: false },
                    "restore_all" => Msg::RestoreFromRecycle { all: true },
                    "empty_recycle_bin" => Msg::EmptyRecycleBin,
                    "wallpaper" => Msg::SetWallpaper,
                    _ => return,
                };
                let _ = context.sender().send(next);
            }
            Msg::NavContext(Some(path)) => {
                let pinned = self.quick_access_is_pinned(&path);
                let can_remove = !pinned && self.quick_access_system_item(&path).is_some();
                if self.uses_overlay_menus() {
                    self.open_nav_folder_menu(path, can_remove, context);
                    return;
                }
                // 菜单必须在 UI 线程上弹：线程池线程没有可用的消息队列，
                // `TrackPopupMenuEx` 会立刻返回且什么都不显示。
                match nav_menu(self.hwnd, pinned, can_remove, self.tabs_visible()) {
                    Err(error) => self.notice = Some(tr_args("导航菜单失败：{error}", &[("error", &error.to_string())])),
                    Ok(None) => {}
                    Ok(Some(NavMenuChoice::Pin | NavMenuChoice::Unpin)) => {
                        self.toggle_pin_at(path, context);
                    }
                    Ok(Some(NavMenuChoice::Remove)) => {
                        self.remove_from_quick_access(&path);
                    }
                    Ok(Some(NavMenuChoice::NewTab)) => {
                        // 原生这两项都是「打开并切过去」：新标签在前台，旧标签保留。
                        self.open_tab_at(EntryId::from_path(Arc::from(path.as_path())), context);
                    }
                    Ok(Some(NavMenuChoice::NewWindow)) => {
                        self.open_new_window_at(Some(path), context);
                    }
                    Ok(Some(NavMenuChoice::Properties)) => {
                        self.open_nav_properties(path, context);
                    }
                }
            }
            Msg::NavItemMenuDone { item, outcome } => {
                self.apply_nav_item_menu_outcome(item, outcome, context);
            }
            Msg::NavProperties(path) => self.open_nav_properties(path, context),
            Msg::NavContext(None) => {}
            Msg::NavRecentContext(path) => {
                self.show_home_file_menu(path, true, context);
            }
            Msg::FileFavoriteContext(path) => {
                self.show_home_file_menu(path, false, context);
            }
            Msg::NavNetworkContext { extended } => {
                if self.uses_overlay_menus() && !extended {
                    self.open_network_navigation(context);
                } else {
                    self.classic_network_navigation(extended, context);
                }
            }
            Msg::NavNetworkMenuDone(outcome) => match outcome {
                Ok(Some(action)) => self.run_network_navigation(action, context),
                Ok(None) => {}
                Err(error) => self.notice = Some(tr_args("导航菜单失败：{error}", &[("error", &error.to_string())])),
            },
            Msg::NavThisPcContext => {
                let mapped = mapped_drives();
                if self.uses_overlay_menus() {
                    let rows = self.nav_this_pc_menu_rows(&mapped);
                    self.open_context_menu_here(rows);
                    return;
                }
                match this_pc_row_menu(self.hwnd, &mapped) {
                    Err(error) => self.notice = Some(tr_args("导航菜单失败：{error}", &[("error", &error.to_string())])),
                    Ok(None) => {}
                    Ok(Some(ThisPcRowChoice::Refresh)) => {
                        // 与 F5 同一条路径：重新枚举盘符、容量与「此电脑」页图标。
                        let _ = context.sender().send(Msg::Refresh);
                    }
                    Ok(Some(ThisPcRowChoice::SystemProperties)) => {
                        self.run_system_task(SystemTask::SystemProperties, context);
                    }
                    Ok(Some(ThisPcRowChoice::ComputerManagement)) => {
                        self.run_system_task(SystemTask::ComputerManagement, context);
                    }
                    Ok(Some(ThisPcRowChoice::MapDrive)) => {
                        self.begin_map_drive();
                    }
                    Ok(Some(ThisPcRowChoice::NetworkPlace)) => {
                        self.run_system_task(SystemTask::NetworkPlace, context);
                    }
                    Ok(Some(ThisPcRowChoice::Disconnect(drive))) => {
                        self.disconnect_drive(drive, context);
                    }
                }
            }
            Msg::QuickAccessUnpinned(result) => {
                self.notice = Some(match result {
                    Ok(()) => tr("已从快速访问取消固定").to_string(),
                    Err(error) => {
                        tracing::warn!(%error, "Shell 取消固定失败，已在 Cabin 内隐藏该项");
                        tr("已在 Cabin 中隐藏，系统取消固定失败").to_string()
                    }
                });
                self.load_quick_access(context);
            }
            Msg::NavMenuActionDone(error) => {
                if error.is_some() {
                    self.notice = error;
                }
            }
            Msg::ColumnContext { column } => {
                if self.uses_overlay_menus() {
                    let rows = self.column_menu_rows(column, true);
                    self.open_context_menu_here(rows);
                    return;
                }
                let state = self.column_menu_state();
                // 与导航菜单同理：必须在 UI 线程上弹，线程池线程没有消息队列。
                match column_menu(self.hwnd, state) {
                    Err(error) => self.notice = Some(tr_args("列头菜单失败：{error}", &[("error", &error.to_string())])),
                    Ok(None) => {}
                    Ok(Some(ColumnMenuChoice::AutoFit)) => self.autofit_column(column),
                    Ok(Some(ColumnMenuChoice::AutoFitAll)) => self.autofit_columns(),
                    Ok(Some(ColumnMenuChoice::Toggle(choice))) => self.toggle_column(choice, context),
                }
            }
            Msg::SortMenu => self.show_sort_menu(context),
            Msg::RecentMenu => self.show_recent_menu(context),
            Msg::AddressHistory => self.show_address_history(context),
            Msg::HistoryMenu {
                forward,
                window_x,
                window_y,
            } => self.show_history_menu(forward, (window_x, window_y), context),
            Msg::GroupMenu => self.show_group_menu(context),
            Msg::ColumnChooser => self.show_column_chooser(context),
            Msg::ColumnEdit(edit) => self.edit_columns(edit),
            Msg::TransferMenu(mode) => self.show_transfer_menu(mode, context),
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_menus 收到不属于本域的消息"),
        }
    }
}

mod columns;
mod commands;
mod context;
mod history;
mod ribbon;


/// 键盘唤起的菜单落在哪种目标上。
///
/// 有选中项时是条目菜单（原生对选中项弹右键菜单），没有选中项时是文件夹背景菜单——
/// 空目录里按 `Shift+F10` 也应该能新建 / 粘贴 / 刷新。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum KeyboardMenuTarget {
    Item,
    Background,
}

pub(in crate::explorer) fn keyboard_menu_target(selection_empty: bool) -> KeyboardMenuTarget {
    if selection_empty {
        KeyboardMenuTarget::Background
    } else {
        KeyboardMenuTarget::Item
    }
}
