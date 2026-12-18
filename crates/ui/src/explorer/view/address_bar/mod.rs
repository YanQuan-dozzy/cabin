//! 地址导航、面包屑、补全与搜索框。
use super::command_bar::command_button;
use super::super::*;

mod bar;
mod crumbs;
mod editor;
mod helpers;
mod search;

pub(in crate::explorer) use helpers::*;

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::ThemeFamily;
    use cabin_ui_kit::Tokens;

    #[test]
    fn suggestions_fit_above_or_below_the_editor_in_short_windows() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = Tokens::for_family(family).with_text_scale(1.3);
            let margin = tokens.menu_anchor_margin;
            let (x, y, w, h) = suggestion_panel_bounds(
                (100.0, 80.0), 600.0, ADDRESS_SUGGEST_LIMIT, (400.0, 260.0), &tokens,
            );
            assert_eq!(x, margin);
            assert_eq!(x + w, 400.0 - margin);
            assert_eq!(y, 80.0);
            assert_eq!(y + h, 260.0 - margin);
            let (_, y, _, h) = suggestion_panel_bounds(
                (100.0, 230.0), 300.0, ADDRESS_SUGGEST_LIMIT, (400.0, 260.0), &tokens,
            );
            assert_eq!(y, margin);
            assert_eq!(y + h, 230.0 - tokens.address_box_height - margin);
        }
    }

    fn trail_for(path: &str) -> Vec<TrailCrumb> {
        let mut trail = vec![TrailCrumb {
            label: "此电脑".to_string(),
            target: TrailTarget::ThisPc,
        }];
        trail.extend(breadcrumb::breadcrumbs(Path::new(path)).into_iter().map(|crumb| {
            TrailCrumb {
                label: crumb.label,
                target: TrailTarget::Path(crumb.path),
            }
        }));
        trail
    }

    #[test]
    fn long_paths_hide_ancestors_before_the_current_folder() {
        let tokens = Tokens::for_family(ThemeFamily::Win11);
        let trail = trail_for(r"C:\开发资料\实际项目\当前目录");
        assert_eq!(trail.len(), 5);
        assert_eq!(first_visible_crumb(&trail, 700.0, &tokens), 0);
        // 收起顺序从左端开始，「此电脑」排第一，溢出菜单才能退回此电脑页。
        let first = first_visible_crumb(&trail, 140.0, &tokens);
        assert_eq!(first, 4);
        assert_eq!(trail[first].label, "当前目录");
        assert_eq!(trail[..first].first().map(|crumb| crumb.label.as_str()), Some("此电脑"));
        // 再窄也只保留当前目录那一段。
        assert_eq!(first_visible_crumb(&trail, 0.0, &tokens), 4);
    }

    #[test]
    fn this_pc_starts_only_drive_paths() {
        assert!(is_drive_path(Path::new(r"C:\")));
        assert!(is_drive_path(Path::new(r"C:\Users\user")));
        // UNC 的根在原生里挂在「网络」下，不补「此电脑」。
        assert!(!is_drive_path(Path::new(r"\\server\share\dir")));
    }

    #[test]
    fn wsl_crumbs_are_retargeted_to_the_resolved_root() {
        // 老别名 `\\wsl$` 的目标改挂到已解析的 `\\wsl.localhost` 上，「Linux」段才点得回发行版列表。
        let mut crumbs = breadcrumb::breadcrumbs(Path::new(r"\\wsl$\Ubuntu\etc"));
        retarget_wsl_crumbs(&mut crumbs, Path::new(r"\\wsl.localhost"));
        let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_str()).collect();
        assert_eq!(labels, ["Linux", "Ubuntu", "etc"]);
        assert_eq!(crumbs[0].path, PathBuf::from(r"\\wsl.localhost"));
        assert_eq!(crumbs[1].path, PathBuf::from(r"\\wsl.localhost\Ubuntu"));
        assert_eq!(crumbs[2].path, PathBuf::from(r"\\wsl.localhost\Ubuntu\etc"));
    }
}
