//! Win10 功能区的页签、命令分组与紧凑按钮。
use cabin_ui_kit::{RibbonIcon, ribbon_icon};

use super::super::*;


mod controls;
mod groups;
mod pointer;
mod ribbon_view;
mod tabs;
mod visual;

pub(in crate::explorer) use controls::{
    icon_button_quiet, quiet_button_overrides, ribbon_column, ribbon_group,
};
pub(in crate::explorer::view) use controls::ribbon_menu_button;
pub(in crate::explorer) use pointer::{with_pointer_click, PointerButton};
pub(in crate::explorer) use visual::{ribbon_button, RibbonButtonKind, RibbonVisual};

use controls::*;
use pointer::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn click_requires_release_of_the_initiating_button_and_pointer() {
        let click = PointerClick::default();
        let up = PointerEventInfo {
            pointer_id: 1,
            ..PointerEventInfo::default()
        };
        let right_down = PointerEventInfo {
            is_right_button_pressed: true,
            ..up
        };
        assert!(matches!(
            click.press(right_down),
            Some(PointerButton::Right)
        ));
        assert!(click.release(right_down).is_none());
        assert!(
            click
                .release(PointerEventInfo { pointer_id: 2, ..up })
                .is_none()
        );
        assert!(matches!(click.release(up), Some(PointerButton::Right)));
        assert!(click.release(up).is_none());

        let left_down = PointerEventInfo {
            is_left_button_pressed: true,
            ..up
        };
        assert!(matches!(click.press(left_down), Some(PointerButton::Left)));
        click.cancel();
        assert!(click.release(up).is_none());
        let _ = click.press(left_down);
        assert!(matches!(click.release(up), Some(PointerButton::Left)));
    }

    /// 「组织」组五个下拉按钮都用拆分按钮布局：漏掉移动到 / 复制到会让它们被 Button 模板压低。
    #[test]
    fn organize_group_dropdowns_share_the_split_button_layout() {
        for command in [
            QatCommand::MoveTo,
            QatCommand::CopyTo,
            QatCommand::Delete,
            QatCommand::Rename,
        ] {
            assert!(ribbon_splits_dropdown(command), "{command:?}");
        }
        assert!(ribbon_splits_dropdown(QatCommand::NavPane));
        assert!(!ribbon_splits_dropdown(QatCommand::Copy));
        assert!(!ribbon_splits_dropdown(QatCommand::Properties));
    }

    /// 拆分按钮的箭头命中区必须落在图标与标签之下、按钮高度之内。
    #[test]
    fn split_button_arrow_zone_sits_below_icon_and_label() {
        let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win10);
        let top = ribbon_split_arrow_top(&tokens);
        assert!(top > tokens.ribbon_icon_size, "箭头区不能盖住图标");
        assert!(top < tokens.ribbon_button_height, "按钮内必须留出箭头区");
        assert!(!ribbon_split_hits_arrow(top - 0.5, top));
        assert!(ribbon_split_hits_arrow(top, top));
        assert!(ribbon_split_hits_arrow(tokens.ribbon_button_height - 1.0, top));
    }

    /// 英文长标签只拆成两行且不拆单词；短标签与中文行为保持原样。
    #[test]
    fn english_ribbon_labels_wrap_to_two_balanced_lines() {
        let tokens = cabin_ui_kit::Tokens::for_family(cabin_core::ThemeFamily::Win10);
        let large = |label: &str| wrap_english_ribbon_label(label, RibbonButtonKind::Large, &tokens);
        let medium = |label: &str| wrap_english_ribbon_label(label, RibbonButtonKind::Medium, &tokens);

        assert_eq!(large("Navigation pane"), "Navigation\npane");
        assert_eq!(large("新文件夹"), "新文件夹", "无空格的单行标签不拆词");
        assert_eq!(large("Copy"), "Copy", "短标签保持一行");
        assert_eq!(
            large("Pin to Quick access").lines().count(),
            2,
            "长英文大按钮只拆两行"
        );
        assert_eq!(
            medium("Find duplicate files").lines().count(),
            2,
            "长英文中按钮只拆两行"
        );
        for label in ["Navigation pane", "Pin to Quick access", "Open file location", "Show folders"] {
            let wrapped = large(label);
            assert!(wrapped.lines().count() <= 2);
            assert_eq!(wrapped.replace('\n', " "), label, "拆行不能吞字或重排词序");
        }
        for label in ["Batch rename", "Find duplicate files", "Move to"] {
            let wrapped = medium(label);
            assert!(wrapped.lines().count() <= 2);
            assert_eq!(wrapped.replace('\n', " "), label);
        }
        // 中文路径仍走原有显式分词断点。
        assert_eq!(
            ribbon_label_display("固定到快速访问", RibbonButtonKind::Large, &tokens),
            "固定到\n快速访问"
        );
        assert_eq!(
            ribbon_label_display("导航窗格", RibbonButtonKind::Large, &tokens),
            "导航窗格"
        );
    }
}
