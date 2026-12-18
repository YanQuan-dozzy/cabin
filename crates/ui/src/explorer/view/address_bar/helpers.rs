use super::*;

pub(in crate::explorer) fn search_placeholder(scope: SearchScope, title: &str, width: f64, font_size: f64) -> String {
    let (full, compact) = match scope {
        SearchScope::CurrentFolder | SearchScope::CurrentFolderOnly => (
            tr_args("在 {title} 中搜索", &[("title", title)]),
            tr_args("搜索 {title}", &[("title", title)]),
        ),
        SearchScope::AllDrives => (tr("在所有磁盘中搜索").to_string(), tr("搜索所有磁盘").to_string()),
    };
    [
        full,
        compact,
        tr_fill("搜索{}", &[scope.label()]),
        tr("搜索").to_string(),
    ]
    .into_iter()
    .find(|text| estimate_text_width(text, font_size) <= width)
    .unwrap_or_default()
}

/// 默认贴在地址框下方。矮窗口里若上方更宽裕，就向上展开并避开编辑框。
pub(in crate::explorer) fn suggestion_panel_bounds(
    anchor: (f64, f64),
    width: f64,
    count: usize,
    viewport: (f64, f64),
    tokens: &cabin_ui_kit::Tokens,
) -> (f64, f64, f64, f64) {
    let margin = tokens.menu_anchor_margin;
    let desired = tokens.menu_item_height * count as f64
        + (tokens.menu_padding + tokens.hairline_width) * 2.0;
    let (width, below) = crate::menu::fit_panel((width, desired), viewport, Some(anchor.1), tokens);
    let top = (anchor.1 - tokens.address_box_height - margin).min(viewport.1 - margin);
    let above = (top - margin).max(0.0).min(desired);
    let x = anchor.0.clamp(margin, (viewport.0 - width - margin).max(margin));
    if above > below {
        (x, top - above, width, above)
    } else {
        (x, anchor.1, width, below)
    }
}

/// 补全面板的宽度：按最长路径估算，夹在菜单的 min / max 之间（与右键菜单同一把尺子）。
pub(in crate::explorer) fn address_suggestion_width(
    items: &[cabin_fs_win::PathCompletion],
    tokens: &cabin_ui_kit::Tokens,
) -> f64 {
    let widest = items
        .iter()
        .map(|item| {
            crate::menu::text_width(&item.path.to_string_lossy(), tokens.menu_font_size, tokens)
        })
        .fold(0.0, f64::max);
    (widest
        + 2.0
        + tokens.menu_item_padding
        + tokens.menu_item_padding.max(tokens.scroll_overlay_gutter())
        + tokens.menu_padding * 2.0
        + tokens.hairline_width * 2.0)
        .clamp(tokens.menu_min_width, tokens.menu_max_width)
}

impl ExplorerView {
    pub(in crate::explorer) fn address_fields_width(&self) -> f64 {
        let tokens = self.theme.tokens;
        self.viewport_width
            - self.address_box_left()
            - tokens.address_search_gap
            - tokens.address_leading
    }

    /// 地址框也要留出点击空白进入编辑态的位置，窄窗下两框共同让出空间。
    pub(in crate::explorer) fn address_search_width(&self) -> f64 {
        let tokens = self.theme.tokens;
        let fields_width = self.address_fields_width();
        (fields_width / 2.0)
            .max(tokens.address_box_height)
            .min(tokens.search_width)
            .min(fields_width.max(0.0))
    }

    /// 窄窗先缩导航按钮之间的留白，再缩输入框，按钮的点击面积不变。
    pub(in crate::explorer) fn address_nav_spacing(&self) -> f64 {
        let tokens = self.theme.tokens;
        if !tokens.family.is_win11() {
            return tokens.address_nav_spacing;
        }
        // 四个导航按钮后有四段留白。以五个输入框高度为两个输入框保留可用宽度，
        // 让位置图标、历史和搜索范围之外还能看到输入文字。
        let fixed_width = 2.0 * tokens.address_leading
            + 4.0 * tokens.address_arrow_size
            + tokens.address_search_gap
            + 5.0 * tokens.address_box_height;
        tokens
            .address_nav_spacing
            .min(((self.viewport_width - fixed_width) / 4.0).max(0.0))
    }

    /// 地址框及补全弹层从同一个位置起排。
    pub(in crate::explorer) fn address_box_left(&self) -> f64 {
        let tokens = self.theme.tokens;
        let arrows = if tokens.command_area == CommandArea::CommandBar {
            4.0
        } else {
            3.0
        };
        tokens.address_leading + arrows * (tokens.address_arrow_size + self.address_nav_spacing())
    }

    /// 补全面板的锚点：地址框左下角下方。
    ///
    /// Win10 的地址栏在功能区和可选的快速访问工具栏下方。
    pub(in crate::explorer) fn address_suggestion_anchor(&self) -> (f64, f64) {
        let tokens = self.theme.tokens;
        let title_bar = self.visible_title_bar_height();
        let address_row_top = if tokens.command_area == CommandArea::CommandBar {
            title_bar
        } else {
            // 全屏时命令区与 QAT 高度都是 0，这里不用再单独判断。
            title_bar + self.command_area_height() + self.qat_row_height()
        };
        // 地址框在 `toolbar_height` 行里垂直居中，所以底边 = 行顶 + (行高 + 框高) / 2。
        let y = address_row_top
            + (tokens.toolbar_height + tokens.address_box_height) / 2.0
            + tokens.menu_anchor_margin / 2.0;
        (self.address_box_left(), y)
    }
}

/// 面包屑一段的落点。本地目录有文件系统路径；「此电脑」是命名空间节点，没有。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum TrailTarget {
    ThisPc,
    Path(PathBuf),
}

/// 地址栏上的一段：显示文案 + 点击去向。
#[derive(Clone, Debug)]
pub(in crate::explorer) struct TrailCrumb {
    pub(in crate::explorer) label: String,
    pub(in crate::explorer) target: TrailTarget,
}

impl TrailCrumb {
    pub(in crate::explorer) fn entry(&self) -> EntryId {
        match &self.target {
            TrailTarget::ThisPc => EntryId::ThisPc,
            TrailTarget::Path(path) => EntryId::from_path(Arc::from(path.as_path())),
        }
    }
}

/// 把 WSL 面包屑的点击目标统一重建在已解析的根下面。
///
/// `\\wsl$\Ubuntu\etc` 与 `\\wsl.localhost\Ubuntu\etc` 指向同一个位置，但根段必须点得回
/// `self.wsl.root`（`\\wsl.localhost` 才被 Shell 当成发行版列表）；WSL 各段的文案就是路径
/// 分量，所以直接用文案重建。
pub(in crate::explorer) fn retarget_wsl_crumbs(crumbs: &mut [breadcrumb::Crumb], root: &Path) {
    let Some((first, rest)) = crumbs.split_first_mut() else {
        return;
    };
    let names: Vec<String> = rest.iter().map(|crumb| crumb.label.clone()).collect();
    first.path = root.to_path_buf();
    let mut current = root.to_path_buf();
    for (crumb, name) in rest.iter_mut().zip(names) {
        current.push(name);
        crumb.path = current.clone();
    }
}

/// 盘符路径（`C:\…`）前面补「此电脑」。UNC 的根在原生里属于「网络」，不补。
pub(in crate::explorer) fn is_drive_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix))
            if matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            )
    )
}

// 先收起左端祖先，保留当前位置。预算包含已收起路径的菜单按钮。
pub(in crate::explorer) fn first_visible_crumb(
    crumbs: &[TrailCrumb],
    budget: f64,
    tokens: &cabin_ui_kit::Tokens,
) -> usize {
    if crumbs.len() <= 1 {
        return 0;
    }
    let segment_width = |crumb: &TrailCrumb| {
        estimate_text_width(&crumb.label, tokens.address_font_size)
            + tokens.icon_gap * 2.0
            + tokens.address_crumb_chevron_width
    };
    let mut visible_width = crumbs.iter().map(segment_width).sum::<f64>();
    if visible_width <= budget {
        return 0;
    }
    for (index, crumb) in crumbs[..crumbs.len() - 1].iter().enumerate() {
        visible_width -= segment_width(crumb);
        if visible_width + tokens.address_arrow_size <= budget {
            return index + 1;
        }
    }
    crumbs.len() - 1
}

/// 面包屑的横向容器。
///
/// `Hidden` 而不是 `Auto`：48px 的行里塞一根滚动条很丑，但内容仍然可滚动
/// （触摸板横向滑动 / Shift+滚轮）。
pub(in crate::explorer) fn crumb_scroller(items: Vec<View>) -> View {
    ScrollViewer::new()
        .horizontal_scroll_bar_visibility(ScrollBarVisibility::Hidden)
        .vertical_scroll_bar_visibility(ScrollBarVisibility::Disabled)
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(0.0)
                .children(items),
        )
        .into()
}

