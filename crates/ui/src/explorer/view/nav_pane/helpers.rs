use super::*;

#[derive(Clone, Copy)]
pub(in crate::explorer) enum NavBranch<'a> {
    QuickAccess(&'a str, bool),
    ThisPc(&'a str),
    OneDrive(&'a str),
    /// 「显示所有文件夹」镜像出来的桌面项（用户文件夹、同步根等真实目录）。
    Desktop(&'a str),
    /// WSL 的「Linux」节点下面的发行版。子项由快照给出，不是惰性枚举来的，
    /// 单独一个分支免得和同路径的其它分支撞行键。
    Wsl(&'a str),
    /// 「库」节点下面的库目录（默认保存位置）。行键加前缀，避免和快速访问里
    /// 固定了同一个目录的那一行撞键。
    Libraries,
    /// 网络发现的计算机可能同时固定在快速访问。
    Network,
}

impl NavBranch<'_> {
    pub(in crate::explorer) fn row_key(self, path: &str) -> String {
        // 同一路径可同时是固定项、另一个固定项的子目录或「此电脑」的后代。
        match self {
            Self::QuickAccess(root, _) => format!("quick-access:{root}|{path}"),
            Self::OneDrive(root) => format!("onedrive:{root}|{path}"),
            Self::ThisPc(root) => format!("this-pc:{root}|{path}"),
            Self::Desktop(root) => format!("desktop-nav:{root}|{path}"),
            Self::Wsl(root) => format!("linux-wsl:{root}|{path}"),
            Self::Libraries => format!("libraries:{path}"),
            Self::Network => format!("network:{path}"),
        }
    }
}

/// 「库」命名空间的 GUID（`shell:Libraries` 与桌面镜像里的 `::{…}` 都指它）。
pub(in crate::explorer) const LIBRARIES_NAMESPACE: &str = "031e4825-7b94-4dc3-b131-e946b44c8dd5";

/// 这个命名空间是不是「库」根。
///
/// 固定行给的是 `shell:Libraries`，「显示所有文件夹」的桌面镜像给的是 `::{GUID}`：
/// 两种写法都要认，否则同一个节点在两种开关状态下行为不一致。
pub(in crate::explorer) fn libraries_namespace(namespace: &str) -> bool {
    namespace.eq_ignore_ascii_case("shell:Libraries")
        || cabin_core::ports::normalize_namespace(namespace) == LIBRARIES_NAMESPACE
}

/// 「库」节点下的行：只保留有名字、有绝对路径的库。
///
/// 路径换成绝对路径才画：Shell 偶尔给出空的默认保存位置（库的位置全在已拔出的
/// 可移动盘上），画出来是一行点了没反应的条目。两个库指向同一个目录是合法配置，
/// 这里不合并——与原生一致，两行都显示。
pub(in crate::explorer) fn library_child_rows(places: &[LibraryPlace]) -> Vec<(&str, &Path)> {
    places
        .iter()
        .filter(|place| !place.name.is_empty() && place.path.is_absolute())
        .map(|place| (place.name.as_str(), place.path.as_path()))
        .collect()
}

pub(in crate::explorer) struct NavFocusRow {
    pub(in crate::explorer) depth: usize,
    pub(in crate::explorer) target: ElementRef<Border>,
}

pub(in crate::explorer) type NavFocusRows = Rc<RefCell<Vec<NavFocusRow>>>;

pub(in crate::explorer) struct NavRows {
    pub(in crate::explorer) pane_width: f64,
    pub(in crate::explorer) views: Vec<KeyedView>,
    pub(in crate::explorer) focus: NavFocusRows,
    pub(in crate::explorer) previous_refs: HashMap<String, ElementRef<Border>>,
    pub(in crate::explorer) visible_refs: HashMap<String, ElementRef<Border>>,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::explorer) enum NavKeyAction {
    Focus(usize),
    Toggle,
}

pub(in crate::explorer) struct NavRowLayout {
    pub(in crate::explorer) left: f64,
    pub(in crate::explorer) gap: f64,
    pub(in crate::explorer) end: f64,
    pub(in crate::explorer) pin: f64,
    pub(in crate::explorer) label_width: f64,
}

pub(in crate::explorer) fn nav_row_layout(
    tokens: &cabin_ui_kit::Tokens,
    width: f64,
    indent: f64,
    pinned: bool,
) -> NavRowLayout {
    let wrap = tokens.nav_wrap_labels;
    let gap = if wrap { tokens.icon_gap / 2.0 } else { tokens.icon_gap };
    let end = if tokens.family.is_win11() { gap } else { gap / 2.0 };
    let pin = if pinned { tokens.font_size_secondary + end } else { 0.0 };
    let mut left = (indent - tokens.nav_chevron_size).max(0.0);
    // 测量和绘制共用一份宽度，避免把图钉或滚动条占用的空间也算进文字列。
    let fixed = tokens.row_inset + tokens.scroll_overlay_gutter()
        + tokens.hairline_width * 2.0 + tokens.nav_chevron_size
        + tokens.nav_icon_size + gap + pin + end;
    let room = (width - fixed).max(0.0);
    if wrap {
        // 尽量留出七个全角字，同时保留目录层级。方向键仍按真实深度定位。
        let reserve = (tokens.nav_font_size * 7.0).min(room * 0.75);
        left = left.min(room - reserve);
    }
    NavRowLayout { left, gap, end, pin, label_width: (room - left).max(0.0) }
}

pub(in crate::explorer) fn nav_label(shown: &str, ink: Color, tokens: &cabin_ui_kit::Tokens) -> TextBlock {
    let label = TextBlock::new()
        .text(shown)
        .font_family(tokens.font_ui)
        .font_size(tokens.nav_font_size)
        .foreground(ink)
        .vertical_alignment(VerticalAlignment::Center);
    if tokens.nav_wrap_labels {
        // Wrap 也允许没有空格的长目录名在字符间折行。
        label.text_wrapping(TextWrapping::Wrap)
            .text_trimming(TextTrimming::None)
            .max_lines(0)
    } else {
        label.text_trimming(TextTrimming::CharacterEllipsis).max_lines(1)
    }
}

/// 按实际列宽决定最终显示方式。只设置 MaxLines(2) 会让超长名称在第二行截断。
pub(in crate::explorer) fn nav_display_label(
    shown: &str,
    ink: Color,
    tokens: &cabin_ui_kit::Tokens,
    width: f64,
) -> TextBlock {
    let label = nav_label(shown, ink, tokens);
    if !tokens.nav_wrap_labels {
        return label;
    }
    if cabin_ui_kit::nav_label_fits_two_lines(shown, width, tokens) {
        label.max_lines(2)
    } else {
        label.text_wrapping(TextWrapping::NoWrap)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
    }
}

pub(in crate::explorer) fn nav_row_background(
    tokens: &cabin_ui_kit::Tokens,
    selected: bool,
    drop_hovered: bool,
) -> (Color, Color) {
    let palette = tokens.palette;
    if selected {
        let fill = color(palette.nav_selected);
        return (fill, fill);
    }
    // Win11 深色和高对比度的菜单悬停色与导航选中色相同，不能把经过画成选中。
    let hover = color(if tokens.family.is_win11() && palette.menu_hover != palette.nav_selected {
        palette.menu_hover
    } else {
        palette.row_hover
    });
    (if drop_hovered { hover } else { Color::transparent() }, hover)
}

/// 导航行键盘菜单的目标，与右键分支一一对应。
///
/// 抽成纯映射：`Msg` 需要组件上下文，分支判断却只依赖行类型，单测可直接钉住
/// 「文件夹 / 此电脑 / 没有菜单」三种情况。
#[derive(Debug, PartialEq, Eq)]
pub(in crate::explorer) enum NavMenuTarget<'a> {
    Folder(&'a Path),
    ThisPc,
    None,
}

pub(in crate::explorer) fn nav_menu_target<'a>(
    target: Option<&'a Path>,
    namespace: bool,
    home: bool,
) -> NavMenuTarget<'a> {
    match target {
        Some(path) => NavMenuTarget::Folder(path),
        // 命名空间与主页没有可复用的右键菜单，保持无反应。
        None if !namespace && !home => NavMenuTarget::ThisPc,
        None => NavMenuTarget::None,
    }
}

/// Win11 观感的导航树里「此电脑」只列驱动器。
///
/// 百度网盘 / 夸克这类同步客户端会把自己注册进 `MyComputer` 命名空间，并带一个普通目录
/// 路径（如 `D:\baidunetdisk`）。原生 Win11 的导航树不把这类目录画在「此电脑」下面；
/// 没有文件系统路径的命名空间设备（手机、相机）仍要列出。
pub(in crate::explorer) fn nav_this_pc_child_visible(fluent: bool, path: Option<&Path>) -> bool {
    !fluent || path.is_none_or(is_drive_root)
}

/// 路径是否是盘根（`X:\`）。只有盘根才是导航树里的驱动器。
pub(in crate::explorer) fn is_drive_root(path: &Path) -> bool {
    let mut components = path.components();
    matches!(
        (components.next(), components.next(), components.next()),
        (Some(std::path::Component::Prefix(prefix)), Some(std::path::Component::RootDir), None)
            if matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            )
    )
}

pub(in crate::explorer) fn nav_key_action(
    rows: &[NavFocusRow],
    index: usize,
    expanded: Option<bool>,
    key: VirtualKey,
) -> Option<NavKeyAction> {
    let depth = rows.get(index)?.depth;
    let target = match key {
        VirtualKey::UP => index.checked_sub(1),
        VirtualKey::DOWN => (index + 1 < rows.len()).then_some(index + 1),
        VirtualKey::HOME => Some(0),
        VirtualKey::END => Some(rows.len() - 1),
        // 小键盘 + / −：与 → / ← 的展开折叠语义一致。加号在已展开节点上不再深入，
        // 减号在已折叠节点上退回父项（原生导航树同样这么走）。
        VK_NUMPAD_ADD if expanded == Some(false) => return Some(NavKeyAction::Toggle),
        VK_NUMPAD_ADD => None,
        VK_NUMPAD_SUBTRACT if expanded == Some(true) => return Some(NavKeyAction::Toggle),
        VK_NUMPAD_SUBTRACT => (0..index).rev().find(|&i| rows[i].depth < depth),
        VirtualKey::LEFT if expanded == Some(true) => return Some(NavKeyAction::Toggle),
        VirtualKey::LEFT => (0..index).rev().find(|&i| rows[i].depth < depth),
        VirtualKey::RIGHT if expanded == Some(false) => return Some(NavKeyAction::Toggle),
        VirtualKey::RIGHT if expanded == Some(true) => rows
            .get(index + 1)
            .filter(|child| child.depth > depth)
            .map(|_| index + 1),
        _ => None,
    };
    target.filter(|&to| to != index).map(NavKeyAction::Focus)
}

pub(in crate::explorer) fn nav_divider(tokens: &cabin_ui_kit::Tokens) -> View {
    let group_gap = Border::new().height(tokens.nav_group_gap);
    if tokens.family.is_win11() {
        group_gap
            .padding(Thickness::xy(tokens.icon_gap, 0.0))
            .content(
                Border::new()
                    .height(tokens.hairline_width)
                    .background(color(tokens.palette.divider))
                    .vertical_alignment(VerticalAlignment::Center),
            )
            .into()
    } else {
        group_gap.into()
    }
}

/// 导航行的无障碍名称：固定项要说清"已固定"，否则只看名字读不出那颗图钉。
pub(in crate::explorer) fn nav_automation_name(label: &str, pinned: bool) -> String {
    if pinned {
        tr_fill("{}，已固定到快速访问", &[label])
    } else {
        label.to_string()
    }
}

/// 自绘的纯图标点击区：比 `Button` 更可控，专治固定小尺寸下内容不渲染。
// 参数与内置控件模板一一对应；拆结构体只会让 7 个调用点更难读（与 `ribbon_button` 同）。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn icon_clickable(
    name: &str,
    glyph: &str,
    font_size: f64,
    foreground: cabin_ui_kit::Rgba,
    enabled: bool,
    edge: f64,
    on_press: Callback<PointerEventInfo>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    Border::new()
        .width(edge)
        .height(edge)
        // 纯图标控件：没有可读文本，Narrator 只能靠这个名称。
        .automation_name(tr(name))
        .on_pointer_pressed(on_press)
        .content(
            FontIcon::new()
                .glyph(glyph)
                .font_size(font_size)
                .foreground(color(if enabled {
                    foreground
                } else {
                    tokens.palette.text_disabled
                }))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
        )
        .into()
}
