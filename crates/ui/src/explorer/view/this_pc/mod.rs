//! 「此电脑」的文件夹、Shell 设备和驱动器视图。
use cabin_core::sort::NameOrder;
use cabin_core::view_mode::ViewMode;

use super::rows;
use super::super::*;

mod cards;
mod helpers;
mod page;
mod query;
mod tiles;

pub(in crate::explorer) use helpers::*;

#[cfg(test)]
mod layout_tests {
    use super::*;

    fn this_pc_place(name: &str, location: EntryId, kind: ThisPcKind) -> ThisPcPlace {
        ThisPcPlace {
            name: name.to_string(),
            icon_location: location.clone(),
            location,
            kind,
            tile_description: None,
            can_disconnect_media: false,
            cloud: cabin_core::cloud::CloudTraits::LOCAL,
        }
    }

    /// 百度网盘 / 夸克网盘注册进「此电脑」的是带目录路径的 `Device` 快捷方式；
    /// Win10 观感要挡住它，同时保留普通用户文件夹、盘符和没有路径的命名空间设备。
    #[test]
    fn cloud_namespace_shortcuts_are_distinguished_from_user_folders_and_drives() {
        let path = |text: &str| EntryId::from(PathBuf::from(text));
        assert!(ExplorerView::is_this_pc_cloud_shortcut(&this_pc_place(
            "百度网盘", path(r"D:\baidunetdisk"), ThisPcKind::Device,
        )));
        assert!(ExplorerView::is_this_pc_cloud_shortcut(&this_pc_place(
            "夸克网盘", path(r"D:\quark-cloud-drive"), ThisPcKind::Device,
        )));
        assert!(!ExplorerView::is_this_pc_cloud_shortcut(&this_pc_place(
            "本地磁盘 (C:)", path(r"C:\"), ThisPcKind::Device,
        )));
        assert!(!ExplorerView::is_this_pc_cloud_shortcut(&this_pc_place(
            "文档", path(r"D:\Users\me\Documents"), ThisPcKind::Folder,
        )));
        assert!(!ExplorerView::is_this_pc_cloud_shortcut(&this_pc_place(
            "手机", EntryId::ThisPc, ThisPcKind::Device,
        )));
    }

    #[test]
    fn hide_cloud_also_hides_registered_cloud_shortcuts_in_win11_look() {
        let path = |text: &str| EntryId::from(PathBuf::from(text));
        let cloud = this_pc_place("百度网盘", path(r"D:\baidunetdisk"), ThisPcKind::Device);
        // Win11 观感默认与原生一致地显示；勾了「隐藏云存储位置」才收起。
        assert!(!ExplorerView::hidden_this_pc_cloud_shortcut(&cloud, true, false));
        assert!(ExplorerView::hidden_this_pc_cloud_shortcut(&cloud, true, true));
        // Win10 观感本来就不列这类入口。
        assert!(ExplorerView::hidden_this_pc_cloud_shortcut(&cloud, false, false));
        assert!(ExplorerView::hidden_this_pc_cloud_shortcut(&cloud, false, true));

        // 盘符、用户文件夹、没有路径的命名空间设备在任何组合下都保留。
        for place in [
            this_pc_place("本地磁盘 (C:)", path(r"C:\"), ThisPcKind::Device),
            this_pc_place("文档", path(r"D:\Users\me\Documents"), ThisPcKind::Folder),
            this_pc_place("手机", EntryId::ThisPc, ThisPcKind::Device),
        ] {
            for win11 in [false, true] {
                for hide_cloud in [false, true] {
                    assert!(
                        !ExplorerView::hidden_this_pc_cloud_shortcut(&place, win11, hide_cloud),
                        "{place:?} win11={win11} hide_cloud={hide_cloud} 被误藏",
                    );
                }
            }
        }
    }

    #[test]
    fn fluent_drive_tiles_wrap_at_full_column_boundaries() {
        let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win11);
        assert_eq!(drive_tile_layout(1360.0, &tokens), (4, 310.0));
        assert_eq!(drive_tile_layout(1264.0, &tokens), (4, 310.0));
        assert_eq!(drive_tile_layout(1263.0, &tokens), (3, 310.0));
        assert_eq!(drive_tile_layout(1600.0, &tokens), (5, 310.0));
        assert_eq!(drive_tile_layout(180.0, &tokens), (1, 180.0));
        let edge = this_pc_icon_edge(tokens.drive_tile_width, true, &tokens);
        assert_eq!(tokens.drive_bar_width + 2.0 * tokens.hairline_width
            + 3.0 * tokens.device_icon_gap + edge, tokens.drive_tile_width);
        assert!(tokens.drive_tile_bar_height > tokens.drive_bar_height);
    }

    /// 只有键盘导航的焦点才选中格子。鼠标按下时 WinUI 会把焦点落到容器里的第一个
    /// 可聚焦格子，若 Pointer 焦点也参与选中，单击磁盘会先选中首项并清掉双击计时。
    #[test]
    fn only_keyboard_focus_selects_a_this_pc_tile() {
        assert!(tiles::this_pc_focus_selects(ElementFocusState::Keyboard));
        assert!(!tiles::this_pc_focus_selects(ElementFocusState::Pointer));
        assert!(!tiles::this_pc_focus_selects(ElementFocusState::Programmatic));
        assert!(!tiles::this_pc_focus_selects(ElementFocusState::Unfocused));
    }

    #[test]
    fn room_width_splits_available_space_evenly() {
        // n 个格子平分「可用宽度减去 (n-1) 条间距」。
        assert_eq!(this_pc_room_width(320.0, 3, 10.0), 100.0);
        assert_eq!(this_pc_room_width(320.0, 4, 0.0), 80.0);
        // 窄窗口至少留 1 列，宽度不为负。
        assert_eq!(this_pc_room_width(20.0, 1, 10.0), 20.0);
        assert_eq!(this_pc_room_width(0.0, 3, 10.0), 0.0);
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;

    #[test]
    fn this_pc_keyboard_navigation_follows_visible_rows_and_clamps_columns() {
        // 文件夹组最后一行只有一格。下一组设备的第一行有四格。
        let rows = [3, 1, 4, 2];
        assert_eq!(this_pc_move(&rows, None, VirtualKey::DOWN), Some(0));
        assert_eq!(this_pc_move(&rows, Some(1), VirtualKey::END), Some(9));
        assert_eq!(this_pc_move(&rows, Some(9), VirtualKey::HOME), Some(0));
        assert_eq!(this_pc_move(&rows, Some(2), VirtualKey::DOWN), Some(3));
        assert_eq!(this_pc_move(&rows, Some(3), VirtualKey::DOWN), Some(4));
        assert_eq!(this_pc_move(&rows, Some(7), VirtualKey::DOWN), Some(9));
        assert_eq!(this_pc_move(&rows, Some(7), VirtualKey::UP), Some(3));
        assert_eq!(this_pc_move(&rows, Some(3), VirtualKey::RIGHT), Some(4));
        assert_eq!(this_pc_move(&rows, Some(0), VirtualKey::LEFT), None);
        assert_eq!(this_pc_move(&rows, Some(9), VirtualKey::DOWN), None);
        assert_eq!(this_pc_move(&[], None, VirtualKey::HOME), None);
    }

    #[test]
    fn this_pc_keyboard_shares_menu_keys_without_taking_window_shortcuts() {
        let action = this_pc_keyboard_action;
        let none = InputModifiers::NONE;
        let shift = InputModifiers::SHIFT;
        let alt = InputModifiers::ALT;
        let mut ctrl_shift = InputModifiers::CONTROL;
        ctrl_shift |= shift;
        assert_eq!(action(VK_APPS, none), Some(ThisPcKeyboardAction::Menu));
        assert_eq!(action(VK_APPS, shift), Some(ThisPcKeyboardAction::Menu));
        assert_eq!(action(VK_F10, shift), Some(ThisPcKeyboardAction::Menu));
        assert_eq!(action(VK_F10, none), None);
        assert_eq!(action(VK_F10, ctrl_shift), None);
        assert_eq!(action(VirtualKey::ENTER, none), Some(ThisPcKeyboardAction::Open));
        assert_eq!(action(VirtualKey::ESCAPE, none), Some(ThisPcKeyboardAction::Clear));
        assert_eq!(action(VirtualKey::ENTER, alt), None);
        assert_eq!(action(VirtualKey::LEFT, alt), None);
        assert_eq!(action(VirtualKey::TAB, none), None);
    }
}
