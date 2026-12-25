use super::*;

/// 紧凑按钮的模板会从行高里再扣掉上下内边距，导致第二行路径或图钉被裁切。
/// 把透明按钮放在内容上方，只让它负责点击、焦点和无障碍调用。
pub(in crate::explorer) fn home_action(label: &str, open: Callback<()>, tokens: &cabin_ui_kit::Tokens) -> Button {
    let transparent = Color::transparent();
    let radius = CornerRadius::uniform(tokens.corner_radius);
    let outline = if tokens.high_contrast { color(tokens.palette.focus) } else { transparent };
    Button::new()
        .automation_name(label)
        .background(transparent)
        .resource_overrides(
            quiet_button_overrides(tokens)
                .set("ButtonBackgroundPointerOver", transparent)
                .set("ButtonBackgroundPressed", transparent)
                .set("ButtonBorderBrushPointerOver", outline)
                .set("ButtonBorderBrushPressed", outline)
                .set("ControlCornerRadius", radius)
                .set("ButtonCornerRadius", radius),
        )
        .min_width(0.0)
        .min_height(0.0)
        .horizontal_alignment(HorizontalAlignment::Stretch)
        .vertical_alignment(VerticalAlignment::Stretch)
        .on_click(open)
}

/// 快速访问与推荐项的图标和文字直接参与测量，按钮覆盖整张卡片。
pub(in crate::explorer) fn home_icon_and_lines(
    icon: View,
    edge: f64,
    lines: Vec<View>,
    label: &str,
    open: Callback<()>,
    tokens: &cabin_ui_kit::Tokens,
) -> Grid {
    Grid::new().children((
        Grid::new()
            .margin(Thickness::xy(tokens.icon_gap, tokens.hairline_width))
            .columns([GridLength::Pixel(edge), GridLength::STAR])
            .column_spacing(tokens.icon_gap)
            .children((
                Border::new().vertical_alignment(VerticalAlignment::Center).content(icon),
                StackPanel::new()
                    .grid_column(1)
                    .orientation(Orientation::Vertical)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children(lines),
            )),
        home_action(label, open, tokens),
    ))
}

/// 标题和数据行共用列宽。窄窗时按比例收窄辅助列，宽窗时把余量全部留给名称和位置。
pub(in crate::explorer) fn home_table_grid(tokens: &cabin_ui_kit::Tokens) -> Grid {
    let capped = |width| GridLength::Star(width).max(width);
    Grid::new()
        .margin(Thickness::xy(tokens.icon_gap, 0.0))
        .columns([
            GridLength::Pixel(tokens.details_row_icon_size),
            GridLength::Star(tokens.home_tile_width),
            capped(tokens.col_date_width),
            capped(tokens.home_account_width),
            capped(tokens.home_activity_width),
        ])
        .column_spacing(tokens.icon_gap)
}

pub(in crate::explorer) fn home_file_row_win11(
    icon: View,
    label: &str,
    location: &str,
    date: &str,
    open: Callback<()>,
    tokens: &cabin_ui_kit::Tokens,
) -> Grid {
    let text = |value: &str, size, ink| {
        TextBlock::new()
            .text(value)
            .font_size(size)
            .foreground(color(ink))
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
    };
    let secondary = |value: &str| text(value, tokens.font_size_secondary, tokens.palette.text_secondary);
    let mut lines: Vec<View> = vec![text(label, tokens.font_size_ui, tokens.palette.text_primary).into()];
    if !location.is_empty() {
        lines.push(secondary(location).into());
    }
    let cells = home_table_grid(tokens).children((
        Border::new().vertical_alignment(VerticalAlignment::Center).content(icon),
        StackPanel::new()
            .grid_column(1)
            .orientation(Orientation::Vertical)
            .margin(Thickness::xy(0.0, tokens.hairline_width))
            .vertical_alignment(VerticalAlignment::Center)
            .children(lines),
        secondary(date).grid_column(2).vertical_alignment(VerticalAlignment::Center),
    ));
    // 紧凑视图只收掉多余留白，两行文字所需高度由 WinUI 实际测量。
    Grid::new()
        .min_height(tokens.list_row_height)
        .children((cells, home_action(label, open, tokens)))
}

pub(in crate::explorer) fn recent_file_row_win10(
    icon: View,
    label: &str,
    location: &str,
    open: Callback<()>,
    tokens: &cabin_ui_kit::Tokens,
) -> Grid {
    let text = |value: &str, ink| {
        TextBlock::new()
            .text(value)
            .font_size(tokens.tile_font_size)
            .foreground(color(ink))
            .vertical_alignment(VerticalAlignment::Center)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
    };
    let button = home_action(&format!("{label}，{location}"), open, tokens).grid_column_span(3);
    Grid::new()
        .min_height(tokens.home_recent_height)
        .columns([
            GridLength::Pixel(tokens.home_recent_icon_size),
            GridLength::Star(0.46),
            GridLength::Star(0.54),
        ])
        .column_spacing(tokens.icon_gap)
        .children((
            icon,
            text(label, tokens.palette.text_primary).grid_column(1),
            text(location, tokens.palette.text_secondary).grid_column(2),
            button,
        ))
}

/// 主页内容行占满可用宽度，Win10 的快速访问始终沿用固定宽度的卡片。
pub(super) fn quick_access_layout(
    available: f64,
    mode: ViewMode,
    tokens: &cabin_ui_kit::Tokens,
) -> (usize, f64, bool) {
    if tokens.family.is_win11() && mode == ViewMode::Content {
        (1, available, true)
    } else {
        let (columns, width) = home_tile_layout(available, tokens);
        (columns, width, false)
    }
}

pub(in crate::explorer) fn home_tile_layout(available: f64, tokens: &cabin_ui_kit::Tokens) -> (usize, f64) {
    let width = tokens.home_tile_width.min(available);
    let limit = if tokens.family.is_win11() { 3 } else { usize::MAX };
    (tile_columns(available, width, tokens.icon_gap, limit), width)
}

/// 先匹配已知文件夹，避免 C 盘吞掉「此电脑\桌面」；其它路径使用最近的可显示父级。
pub(in crate::explorer) fn quick_location_text<'a>(
    path: &Path,
    folders: impl Iterator<Item = (&'a Path, &'a str)>,
    drives: impl Iterator<Item = (&'a Path, String)>,
) -> String {
    let computer = tr("此电脑");
    if path.parent().is_none() && path.is_absolute() {
        return computer.to_string();
    }
    if let Some((root, name)) = folders
        .filter(|(root, _)| path_within(root, path))
        .max_by_key(|(root, _)| root.as_os_str().len())
    {
        return location_under(path, root, &format!("{computer}\\{name}"))
            .unwrap_or_else(|| computer.to_string());
    }
    drives.filter_map(|(root, name)| location_under(path, root, &name))
        .next()
        .or_else(|| path.parent().map(|parent| parent.to_string_lossy().into_owned()))
        .unwrap_or_default()
}

/// 主页位置描述的纯逻辑：已知文件夹 → 「本地存储」，其余按盘符 + 子目录拼。
pub(in crate::explorer) fn home_location_text(
    path: &Path,
    drives: &[(PathBuf, String)],
    known: &[(PathBuf, String)],
    profile: Option<&Path>,
) -> String {
    if known.iter().any(|(root, _)| same_folder(root, path)) {
        return tr("本地存储").to_string();
    }
    for (root, name) in known {
        if path_within(root, path) {
            if let Some(text) = location_under(path, root, name) {
                return text;
            }
        }
    }
    if let Some(profile) = profile {
        if path_within(profile, path) {
            if let Some(text) = location_under(path, profile, tr("本地存储")) {
                return text;
            }
            return tr("本地存储").to_string();
        }
    }
    for (root, name) in drives {
        if let Some(text) = location_under(path, root, name) {
            return text;
        }
    }
    if path.to_string_lossy().starts_with("\\\\") {
        // 断线的网络共享没有卷标可拼，原生也只显示「网络」。
        return tr("网络").to_string();
    }
    String::new()
}

/// `path` 在 `root` 下时，返回「root 的显示名 + 去掉文件名后的相对目录」。
pub(in crate::explorer) fn location_under(path: &Path, root: &Path, label: &str) -> Option<String> {
    let root = root.to_string_lossy();
    let root = root.trim_end_matches(['\\', '/']);
    let text = path.to_string_lossy();
    if !text.get(..root.len())?.eq_ignore_ascii_case(root) {
        return None;
    }
    let rest = text.get(root.len()..)?;
    if !(rest.is_empty() || rest.starts_with('\\') || rest.starts_with('/')) {
        return None;
    }
    let rest = rest.trim_start_matches(['\\', '/']);
    if rest.is_empty() {
        return None;
    }
    let parent = rest
        .rsplit_once(['\\', '/'])
        .map(|(parent, _)| parent)
        .filter(|parent| !parent.is_empty());
    Some(match parent {
        Some(parent) => format!("{label}\\{parent}"),
        None => label.to_string(),
    })
}

/// 快速访问的可折叠标题：箭头 + 文字（原生没有计数和右侧横线）。
pub(in crate::explorer) fn home_group_header(
    label: &str,
    collapsed: bool,
    glyph: char,
    on_press: Callback<PointerEventInfo>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    Border::new()
        .min_height(tokens.group_header_height)
        .automation_name(tr(label))
        .automation_help_text(if collapsed { tr("展开") } else { tr("折叠") })
        .background(Color::transparent())
        .on_pointer_pressed(on_press)
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(tokens.icon_gap * 3.0)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    FontIcon::new()
                        .glyph(glyph.to_string())
                        .font_size(tokens.font_size_secondary)
                        .foreground(color(tokens.palette.text_secondary))
                        .vertical_alignment(VerticalAlignment::Center),
                    TextBlock::new()
                        .text(tr(label))
                        .font_family(tokens.font_ui)
                        .font_size(tokens.home_group_font_size())
                        .font_weight(FontWeight::SEMI_BOLD)
                        .foreground(color(tokens.palette.text_primary))
                        .vertical_alignment(VerticalAlignment::Center),
                )),
        )
        .into()
}

pub(in crate::explorer) fn home_section(label: &str, content: View, tokens: &cabin_ui_kit::Tokens) -> View {
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .children((
            Border::new()
                .min_height(tokens.group_header_height)
                .padding(Thickness::xy(tokens.icon_gap, 0.0))
                .content(
                    TextBlock::new()
                        .text(tr(label))
                        .font_family(tokens.font_ui)
                        .font_size(tokens.this_pc_group_font_size)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .foreground(color(tokens.palette.text_primary))
                        .vertical_alignment(VerticalAlignment::Center),
                ),
            content,
        ))
        .into()
}
