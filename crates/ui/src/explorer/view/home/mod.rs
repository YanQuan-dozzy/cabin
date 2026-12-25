//! 「主页 / 快速访问」中的文件夹、收藏、最近文件和系统推荐。
use cabin_ui_kit::resources::scrollbar_visibility;

use super::super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::explorer) enum HomeItemKind {
    Folder,
    Favorite,
    Recent,
}

/// Win11 主页的三枚胶囊：顺序与原生 24H2 一致。
///
/// 账号共享列表尚未接入，但原生在没有数据时也保留「已共享」入口，点开显示空态；
/// 隐藏它反而少了一个原生入口（2026-12-16 修正）。
pub(in crate::explorer) fn home_filters() -> &'static [HomeFilter] {
    &[HomeFilter::Recent, HomeFilter::Favorites, HomeFilter::Shared]
}

mod helpers;
mod page;
mod sections;
mod table;
mod tiles;

pub(in crate::explorer) use helpers::*;

#[cfg(test)]
mod tests {
    use super::{home_location_text, home_tile_layout, quick_location_text};
    use std::path::{Path, PathBuf};

    #[test]
    fn only_fluent_home_content_uses_full_width_folder_rows() {
        use super::{ViewMode, quick_access_layout};
        use cabin_core::ThemeFamily;
        use cabin_ui_kit::Tokens;

        let fluent = Tokens::for_family(ThemeFamily::Win11);
        let classic = Tokens::for_family(ThemeFamily::Win10);
        for width in [150.0, 1000.0] {
            assert_eq!(quick_access_layout(width, ViewMode::Content, &fluent), (1, width, true));
            assert_eq!(quick_access_layout(width, ViewMode::Content, &classic),
                quick_access_layout(width, ViewMode::Tiles, &classic));
        }
        assert_eq!(quick_access_layout(1000.0, ViewMode::Tiles, &fluent),
            (3, fluent.home_tile_width, false));
        assert!(fluent.with_compact_layout().home_tile_height < fluent.home_tile_height);
    }

    #[test]
    fn recent_file_content_is_measured_outside_the_button_template() {
        use super::{Callback, Image, recent_file_row_win10};
        use windows_reactor::test::{ObjectType, RecordingAdapter, RelationId, Runtime};

        let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win10);
        let mut runtime = Runtime::new(RecordingAdapter::new());
        runtime.update(recent_file_row_win10(
            Image::new().into(),
            "package.png",
            r"新加卷 (E:)\项目",
            Callback::new(|()| {}),
            &tokens,
        ));
        let graph = runtime.graph();
        let row = graph.root().expect("最近文件行");
        let cells = graph.children(row, RelationId::Children).expect("文件行内容");
        let kinds: Vec<_> = cells.iter().filter_map(|&cell| graph.kind(cell)).collect();
        assert_eq!(kinds, [
            ObjectType::Image, ObjectType::TextBlock, ObjectType::TextBlock, ObjectType::Button,
        ]);
        assert_eq!(graph.child(cells[3], RelationId::Content), None);
    }

    #[test]
    fn fluent_recent_and_favorite_rows_measure_both_labels_even_in_compact_view() {
        use super::{Callback, Image, home_file_row_win11};
        use windows_reactor::test::{Mutation, ObjectType, PropertyId, RecordingAdapter, RelationId, Runtime};

        let base = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win11);
        for tokens in [base, base.with_text_scale(1.3).with_compact_layout()] {
            for date in ["2026/12/14 17:34", ""] {
                let mut adapter = RecordingAdapter::new();
                adapter.record_batches(true);
                let mut runtime = Runtime::new(adapter);
                runtime.update(home_file_row_win11(
                    Image::new().into(),
                    "package.png",
                    r"新加卷 (E:)\项目\gallery",
                    date,
                    Callback::new(|()| {}),
                    &tokens,
                ));
                let graph = runtime.graph();
                let row = graph.root().expect("主页文件行");
                let children = |id| graph.children(id, RelationId::Children).expect("布局子项");
                let [cells, button] = children(row) else { panic!("内容与按钮应独立测量") };
                assert_eq!(graph.kind(*button), Some(ObjectType::Button));
                assert_eq!(graph.child(*button, RelationId::Content), None);
                let labels = children(*cells)[1];
                assert_eq!(children(labels).len(), 2);
                let fixed = runtime.adapter().batches().iter().flatten().any(|change| {
                    matches!(change, Mutation::SetProperties { object, set, .. }
                        if [row, *cells, labels].contains(object)
                            && set.iter().any(|property| property.id == PropertyId::Height))
                });
                assert!(!fixed, "放大字号时文字应能撑高整行");
            }
        }
    }

    #[test]
    fn folder_tiles_measure_the_pin_outside_the_button_on_both_profiles() {
        use super::{Callback, FontIcon, Image, TextBlock, home_icon_and_lines};
        use cabin_core::ThemeFamily;
        use windows_reactor::test::{ObjectType, RecordingAdapter, RelationId, Runtime};

        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = cabin_ui_kit::Tokens::for_family(family).with_text_scale(1.3);
            let mut runtime = Runtime::new(RecordingAdapter::new());
            runtime.update(home_icon_and_lines(
                Image::new().into(),
                tokens.home_icon_size,
                vec![
                    TextBlock::new().text("桌面").into(),
                    TextBlock::new().text("位置").into(),
                    FontIcon::new().into(),
                ],
                "桌面",
                Callback::new(|()| {}),
                &tokens,
            ));
            let graph = runtime.graph();
            let children = |id| graph.children(id, RelationId::Children).expect("卡片子项");
            let [cells, button] = children(graph.root().expect("卡片")) else { panic!("卡片与按钮分层") };
            assert_eq!(graph.kind(*button), Some(ObjectType::Button));
            assert_eq!(graph.child(*button, RelationId::Content), None);
            let lines = children(children(*cells)[1]);
            assert_eq!(lines.len(), 3);
            assert_eq!(graph.kind(lines[2]), Some(ObjectType::FontIcon));
        }
    }

    #[test]
    fn quick_access_fits_four_tiles_and_keeps_the_fluent_home_limit() {
        use cabin_core::ThemeFamily;
        use cabin_ui_kit::Tokens;
        let classic = Tokens::for_family(ThemeFamily::Win10);
        let fluent = Tokens::for_family(ThemeFamily::Win11);
        assert_eq!(home_tile_layout(1000.0, &classic), (4, 222.0));
        assert_eq!(home_tile_layout(900.0, &classic).0, 3);
        assert_eq!(home_tile_layout(150.0, &classic), (1, 150.0));
        assert_eq!(home_tile_layout(1400.0, &fluent).0, 3);
        assert!(classic.home_recent_height >= classic.home_recent_icon_size);
    }

    #[test]
    fn quick_access_uses_shell_parents_for_folders_drives_and_recent_files() {
        let location = |path: &str| quick_location_text(
            Path::new(path),
            [(Path::new(r"E:\Redirected\Desktop"), "桌面")].into_iter(),
            [(Path::new(r"E:\"), "新加卷 (E:)".to_string())].into_iter(),
        );
        assert_eq!(location(r"E:\"), "此电脑");
        assert_eq!(location(r"E:\Redirected\Desktop"), "此电脑");
        assert_eq!(location(r"e:\redirected\Desktop\报告.pdf"), r"此电脑\桌面");
        assert_eq!(location(r"E:\projects"), "新加卷 (E:)");
        assert_eq!(location(r"E:\projects\tools\a.ps1"), r"新加卷 (E:)\projects\tools");
        assert_eq!(location(r"E:\Redirected\Desktop2\a.txt"), r"新加卷 (E:)\Redirected\Desktop2");
        assert_eq!(location(r"\\server\share\dir\a.txt"), r"\\server\share\dir");
    }

    fn known(name: &str, root: &str) -> (PathBuf, String) {
        (PathBuf::from(root), name.to_string())
    }

    #[test]
    fn known_folders_show_local_storage_and_files_show_their_subfolder() {
        let known = [known("文档", r"C:\Users\me\Documents")];
        let drives = [(PathBuf::from(r"C:\"), "本地磁盘 (C:)".to_string())];
        assert_eq!(
            home_location_text(Path::new(r"C:\Users\me\Documents"), &drives, &known, None),
            "本地存储"
        );
        assert_eq!(
            home_location_text(Path::new(r"C:\Users\me\Documents\报告.docx"), &drives, &known, None),
            "文档"
        );
    }

    #[test]
    fn folders_on_other_drives_use_volume_label_and_parent_path() {
        let drives = [(PathBuf::from(r"F:\"), "移动盘 (F:)".to_string())];
        assert_eq!(
            home_location_text(Path::new(r"F:\projects\Skyforce-window"), &drives, &[], None),
            "移动盘 (F:)\\projects"
        );
        assert_eq!(
            home_location_text(Path::new(r"F:\projects"), &drives, &[], None),
            "移动盘 (F:)"
        );
        assert_eq!(
            home_location_text(Path::new(r"\\server\share\a"), &drives, &[], None),
            "网络"
        );
    }

    #[test]
    fn profile_folders_fall_back_to_local_storage_without_shell_names() {
        let profile = Path::new(r"C:\Users\me");
        // Shell 没枚举「此电脑」的用户文件夹时，仍应把配置目录下的目录说成「本地存储」。
        assert_eq!(
            home_location_text(Path::new(r"C:\Users\me\Desktop"), &[], &[], Some(profile)),
            "本地存储"
        );
        assert_eq!(
            home_location_text(
                Path::new(r"C:\Users\me\Documents\报告.docx"),
                &[],
                &[],
                Some(profile)
            ),
            "本地存储\\Documents"
        );
    }
}
