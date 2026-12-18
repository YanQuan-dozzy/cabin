//! 导航窗格的分组、目录树和导航行。
use cabin_ui_kit::resources::scrollbar_visibility;

use super::super::*;

/// 小键盘加 / 减号：原生导航树的展开 / 折叠键（主键区 `+` 仍是字符，不接管）。
const VK_NUMPAD_ADD: VirtualKey = VirtualKey(0x6B);
const VK_NUMPAD_SUBTRACT: VirtualKey = VirtualKey(0x6D);

mod helpers;
mod rows;
mod tree;

pub(in crate::explorer) use helpers::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn forced_fluent_tokens() -> cabin_ui_kit::Tokens {
        let profile = cabin_ui_kit::ThemeProfile::from_build(19_045).expect("Win10 22H2");
        let settings = cabin_core::Settings {
            profile: cabin_core::ProfileChoice::ForceWin11,
            ..Default::default()
        };
        cabin_ui_kit::Theme::with_system_scheme(profile, &settings, false).tokens
    }

    #[test]
    fn fluent_on_win10_reserves_label_space_even_in_deep_branches() {
        let t = forced_fluent_tokens();
        let layout = |width, depth, pinned| {
            let m = nav_row_layout(&t, width, t.nav_indent + depth * t.nav_child_indent, pinned);
            let label = width - t.row_inset - t.scroll_overlay_gutter() - 2.0 * t.hairline_width
                - m.left - t.nav_chevron_size - t.nav_icon_size - m.gap - m.pin - m.end;
            assert_eq!(m.label_width, label);
            (m.left, label)
        };
        let (root, _) = layout(t.nav_min_width, 0.0, false);
        let (drive, drive_label) = layout(t.nav_min_width, 1.0, false);
        let (child, child_label) = layout(t.nav_min_width, 2.0, false);
        assert!(root < drive && drive < child);
        assert!(drive_label >= estimate_text_width("本地磁盘 (C:)", t.nav_font_size));
        assert!(child_label >= estimate_text_width("Windows", t.nav_font_size));
        assert!(layout(t.nav_width, 2.0, false).1 >= estimate_text_width("Program Files (x86)", t.nav_font_size));
        assert!(layout(t.nav_min_width, 40.0, false).1 >= 6.0 * t.nav_font_size);
        assert!(layout(138.0, 40.0, true).1 >= 3.0 * t.nav_font_size);
    }

    #[test]
    fn fluent_on_win10_allows_unbroken_folder_names_to_wrap_without_ellipsis() {
        use windows_reactor::test::{Mutation, PropertyId, PropertyValue, RecordingAdapter, Runtime};
        let tokens = forced_fluent_tokens().with_text_scale(1.3);
        let mut adapter = RecordingAdapter::new();
        adapter.record_batches(true);
        let mut runtime = Runtime::new(adapter);
        runtime.update(nav_label("VeryLongFolderNameWithoutSpaces", color(tokens.palette.text_primary), &tokens));
        let properties: Vec<_> = runtime.adapter().batches().iter().flatten()
            .filter_map(|change| match change {
                Mutation::SetProperties { set, .. } => Some(set.iter()),
                _ => None,
            })
            .flatten()
            .collect();
        let value = |id| properties.iter().find(|prop| prop.id == id).map(|prop| &prop.value);
        assert!(matches!(value(PropertyId::TextWrapping), Some(PropertyValue::Enum { variant: "Wrap", .. })));
        assert!(matches!(value(PropertyId::TextTrimming), Some(PropertyValue::Enum { variant: "None", .. })));
        assert_eq!(value(PropertyId::MaxLines), Some(&PropertyValue::I32(0)));
    }

    #[test]
    fn nav_display_caps_at_two_lines_and_falls_back_to_one_with_ellipsis() {
        use windows_reactor::test::{Mutation, PropertyId, PropertyValue, RecordingAdapter, Runtime};
        let tokens = forced_fluent_tokens();
        let name = "VeryLongFolderNameWithoutSpaces";
        for (width, lines, wrap, trim) in [
            (150.0, 2, "Wrap", "None"),
            (56.0, 1, "NoWrap", "CharacterEllipsis"),
        ] {
            let mut adapter = RecordingAdapter::new();
            adapter.record_batches(true);
            let mut runtime = Runtime::new(adapter);
            runtime.update(nav_display_label(name, color(tokens.palette.text_primary), &tokens, width));
            let properties: Vec<_> = runtime.adapter().batches().iter().flatten()
                .filter_map(|change| match change {
                    Mutation::SetProperties { set, .. } => Some(set.iter()),
                    _ => None,
                })
                .flatten()
                .collect();
            let value = |id| properties.iter().find(|prop| prop.id == id).map(|prop| &prop.value);
            assert_eq!(value(PropertyId::MaxLines), Some(&PropertyValue::I32(lines)));
            assert!(matches!(value(PropertyId::TextWrapping), Some(PropertyValue::Enum { variant, .. }) if *variant == wrap));
            assert!(matches!(value(PropertyId::TextTrimming), Some(PropertyValue::Enum { variant, .. }) if *variant == trim));
        }
    }

    #[test]
    fn nav_hover_is_distinct_and_preserves_selection_and_drag_targets() {
        use cabin_ui_kit::{ColorScheme, Tokens};
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            for scheme in [ColorScheme::Light, ColorScheme::Dark] {
                let tokens = Tokens::for_family_scheme(family, scheme);
                let selected = color(tokens.palette.nav_selected);
                let (normal, over) = nav_row_background(&tokens, false, false);
                assert_eq!(normal, Color::transparent());
                assert_ne!(over, selected);
                assert_ne!(over, color(tokens.palette.nav_surface));
                assert_eq!(nav_row_background(&tokens, false, true), (over, over));
                for drag in [false, true] {
                    assert_eq!(nav_row_background(&tokens, true, drag), (selected, selected));
                }
            }
        }
    }

    fn focus_rows(depths: &[usize]) -> Vec<NavFocusRow> {
        depths
            .iter()
            .map(|&depth| NavFocusRow {
                depth,
                target: ElementRef::new(),
            })
            .collect()
    }

    #[test]
    fn nav_keyboard_menu_matches_the_right_click_target() {
        let folder = Path::new(r"C:\Folder");
        assert_eq!(
            nav_menu_target(Some(folder), false, false),
            NavMenuTarget::Folder(folder)
        );
        assert_eq!(
            nav_menu_target(None, false, false),
            NavMenuTarget::ThisPc
        );
        // 主页与「库 / 网络」命名空间没有可复用的右键菜单。
        assert_eq!(
            nav_menu_target(None, false, true),
            NavMenuTarget::None
        );
        assert_eq!(
            nav_menu_target(None, true, false),
            NavMenuTarget::None
        );
    }

    #[test]
    fn nav_tree_moves_through_visible_rows_without_wrapping() {
        let rows = focus_rows(&[0, 1, 1, 0]);
        assert_eq!(nav_key_action(&rows, 0, None, VirtualKey::UP), None);
        assert_eq!(nav_key_action(&rows, 3, None, VirtualKey::DOWN), None);
        assert_eq!(
            nav_key_action(&rows, 1, None, VirtualKey::DOWN),
            Some(NavKeyAction::Focus(2))
        );
        assert_eq!(
            nav_key_action(&rows, 2, None, VirtualKey::UP),
            Some(NavKeyAction::Focus(1))
        );
        assert_eq!(
            nav_key_action(&rows, 2, None, VirtualKey::HOME),
            Some(NavKeyAction::Focus(0))
        );
        assert_eq!(
            nav_key_action(&rows, 1, None, VirtualKey::END),
            Some(NavKeyAction::Focus(3))
        );
    }

    #[test]
    fn nav_tree_toggles_branches_or_moves_to_visible_parent_and_child() {
        let rows = focus_rows(&[0, 1, 1, 2, 0, 0]);
        assert_eq!(
            nav_key_action(&rows, 0, Some(true), VirtualKey::RIGHT),
            Some(NavKeyAction::Focus(1))
        );
        assert_eq!(
            nav_key_action(&rows, 0, Some(true), VirtualKey::LEFT),
            Some(NavKeyAction::Toggle)
        );
        assert_eq!(
            nav_key_action(&rows, 1, Some(false), VirtualKey::RIGHT),
            Some(NavKeyAction::Toggle)
        );
        assert_eq!(
            nav_key_action(&rows, 2, Some(false), VirtualKey::LEFT),
            Some(NavKeyAction::Focus(0))
        );
        assert_eq!(
            nav_key_action(&rows, 3, None, VirtualKey::LEFT),
            Some(NavKeyAction::Focus(2))
        );
        // 已展开但正在加载或没有子目录时，右键不能跳到下一组。
        assert_eq!(nav_key_action(&rows, 4, Some(true), VirtualKey::RIGHT), None);
        assert_eq!(nav_key_action(&rows, 4, None, VirtualKey::LEFT), None);
        // 小键盘 + / − 与 → / ← 等价：折叠时 + 展开，展开时 − 折叠，折叠时 − 退回父项。
        assert_eq!(
            nav_key_action(&rows, 1, Some(false), VK_NUMPAD_ADD),
            Some(NavKeyAction::Toggle)
        );
        assert_eq!(nav_key_action(&rows, 0, Some(true), VK_NUMPAD_ADD), None);
        assert_eq!(
            nav_key_action(&rows, 0, Some(true), VK_NUMPAD_SUBTRACT),
            Some(NavKeyAction::Toggle)
        );
        assert_eq!(
            nav_key_action(&rows, 2, Some(false), VK_NUMPAD_SUBTRACT),
            Some(NavKeyAction::Focus(0))
        );
    }

    #[test]
    fn nav_tree_row_identity_distinguishes_the_same_path_in_multiple_branches() {
        let path = r"c:\users\cabin\documents";
        let pinned_here = NavBranch::QuickAccess(path, true).row_key(path);
        let pinned_ancestor = NavBranch::QuickAccess(r"c:\users\cabin", true).row_key(path);
        let this_pc = NavBranch::ThisPc(path).row_key(path);
        let drive_ancestor = NavBranch::ThisPc(r"c:\").row_key(path);
        assert_ne!(pinned_here, pinned_ancestor);
        assert_ne!(pinned_here, this_pc);
        assert_ne!(this_pc, drive_ancestor);
    }

    #[test]
    fn win11_this_pc_tree_lists_only_drives() {
        // 云盘把自己注册进「此电脑」命名空间，但带的是普通目录路径，不能被当成盘符。
        let cloud = Path::new(r"D:\baidunetdisk");
        assert!(!nav_this_pc_child_visible(true, Some(cloud)));
        // Win10 观感保留此电脑下的用户文件夹，行为不变。
        assert!(nav_this_pc_child_visible(false, Some(cloud)));
        assert!(nav_this_pc_child_visible(true, Some(Path::new(r"C:\"))));
        // 手机 / 相机这类命名空间设备没有文件系统路径。
        assert!(nav_this_pc_child_visible(true, None));
    }

    #[test]
    fn libraries_namespace_matches_fixed_row_and_desktop_mirror() {
        // 固定行与桌面镜像给的是同一个命名空间的两种写法。
        assert!(libraries_namespace("shell:Libraries"));
        assert!(libraries_namespace("::{031E4825-7B94-4DC3-B131-E946B44C8DD5}"));
        assert!(libraries_namespace("shell:::{031e4825-7b94-4dc3-b131-e946b44c8dd5}"));
        // 控制面板 / 网络不能被当成库。
        assert!(!libraries_namespace("::{21EC2020-3AEA-1069-A2DD-08002B30309D}"));
        assert!(!libraries_namespace("shell:NetworkPlacesFolder"));
    }

    #[test]
    fn library_rows_require_a_name_and_an_absolute_path() {
        // Shell 偶尔给出没有默认保存位置的库（位置全在已拔出的可移动盘上）：
        // 那种行画出来点了没反应，必须在建行前就滤掉。
        // 绝对路径按平台取：`/me/...` 在 Windows 上没有盘符，会被当成相对路径一并滤掉。
        let (docs, music) = if cfg!(windows) {
            (
                PathBuf::from(r"C:\Users\me\Documents"),
                PathBuf::from(r"C:\Users\me\Music"),
            )
        } else {
            (PathBuf::from("/me/Documents"), PathBuf::from("/me/Music"))
        };
        let places = vec![
            LibraryPlace { name: "文档".into(), path: docs.clone() },
            LibraryPlace { name: String::new(), path: music },
            LibraryPlace { name: "脱机库".into(), path: PathBuf::from("relative/dir") },
        ];
        let rows = library_child_rows(&places);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, "文档");
        assert_eq!(rows[0].1, docs.as_path());
    }

    #[test]
    fn drive_root_detection_matches_volume_roots_only() {
        assert!(is_drive_root(Path::new(r"C:\")));
        assert!(is_drive_root(Path::new(r"\\?\D:\")));
        assert!(!is_drive_root(Path::new(r"D:\baidunetdisk")));
        assert!(!is_drive_root(Path::new(r"C:\Users")));
        assert!(!is_drive_root(Path::new(r"\\server\share")));
    }
}
