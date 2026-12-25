use super::*;

/// 搜索状态下两个按钮的宽度与文字档位。
///
/// 原生在常规宽度下都带文字；放不下时收成纯图标，图标也放不下就让位给「…」
/// （`…` 菜单里本来就有「关闭搜索」与搜索相关的查看项）。
pub(in crate::explorer) fn search_controls_layout(available: f64, tokens: &Tokens) -> Option<SearchControls> {
    let options_label = command_bar_label_width(SEARCH_OPTIONS_LABEL, true, tokens);
    let close_label = command_bar_label_width(CLOSE_SEARCH_LABEL, false, tokens);
    let preview = command_bar_label_width("预览", false, tokens);
    if available
        >= command_bar_left_width(CommandBarDensity::Full, false, tokens)
            + options_label
            + close_label
            + tokens.icon_gap * 2.0
            + preview
    {
        return Some(SearchControls {
            width: options_label + close_label + tokens.icon_gap,
            label_options: true,
            label_close: true,
        });
    }
    let icons = tokens.command_button_width * 2.0 + tokens.icon_gap;
    let density = CommandBarDensity::for_width(available - icons - tokens.icon_gap, false, tokens);
    (density != CommandBarDensity::Overflow).then_some(SearchControls {
        width: icons,
        label_options: false,
        label_close: false,
    })
}

/// 索引状态子菜单的内容与可重建的卷。
///
/// 明细行全部是不可点的状态行（原生菜单也是这么表达「只读信息」）；
/// 能重建的卷各给一条命令，索引正在建立的卷给一条「取消重建」。
/// 返回的第二项与 `rebuild-<index>` 的下标一一对应。
pub(in crate::explorer) fn index_status_menu(rows: &[VolumeStatusRow], notice: &str) -> (Vec<MenuItem>, Vec<PathBuf>) {
    let mut items = Vec::new();
    let mut targets = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        items.push(MenuItem::disabled(
            format!("index-row-{index}"),
            tr_args(
                "{volume} · {state}",
                &[("volume", &row.volume), ("state", tr(state_label(row.state)))],
            ),
        ));
        if !row.detail.is_empty() {
            items.push(MenuItem::disabled(
                format!("index-detail-{index}"),
                row.detail.clone(),
            ));
        }
        if row.state == VolumeIndexState::Building {
            items.push(MenuItem::separator("index-cancel-divider"));
            items.push(MenuItem::item("index-cancel", tr("取消重建")));
        }
    }
    if !notice.is_empty() {
        items.push(MenuItem::separator("index-notice-divider"));
        items.push(MenuItem::disabled("index-notice", notice.to_string()));
    }
    if rows.iter().any(|row| row.can_rebuild) {
        items.push(MenuItem::separator("index-rebuild-divider"));
        for row in rows.iter().filter(|row| row.can_rebuild) {
            items.push(MenuItem::item(
                format!("rebuild-{}", targets.len()),
                tr_args("重建 {volume} 的索引", &[("volume", &row.volume)]),
            ));
            targets.push(row.root.clone());
        }
    }
    items.push(MenuItem::separator("index-settings-divider"));
    items.push(MenuItem::item("index-settings", crate::menu::menu_label("设置…")));
    (items, targets)
}

pub(in crate::explorer) fn search_option_label(label: &str, checked: bool) -> String {
    if checked { format!("✓ {label}") } else { label.to_string() }
}

pub(in crate::explorer) fn search_option(key: &'static str, label: &str, checked: bool, enabled: bool) -> MenuItem {
    let label = search_option_label(label, checked);
    if enabled { MenuItem::item(key, label) } else { MenuItem::disabled(key, label) }
}

pub(in crate::explorer) fn search_options_action(key: &str, refine: bool) -> Option<Msg> {
    Some(match key {
        "folder" => Msg::SearchSetScope(SearchScope::CurrentFolderOnly),
        "tree" => Msg::SearchSetScope(SearchScope::CurrentFolder),
        "drives" => Msg::SearchSetScope(SearchScope::AllDrives),
        "choose" => Msg::SearchPickFolder,
        "contents" => Msg::SearchToggleContents,
        "show-folders" => Msg::SearchShowFolders,
        "refine" => Msg::SearchRefine(!refine),
        "relevance" => Msg::SearchRelevance,
        "close" => Msg::SearchCancel,
        _ => {
            let (key, choice) = key.split_once('-')?;
            let (_, _, group) = SEARCH_FILTER_MENUS.iter().find(|(name, _, _)| *name == key)?;
            Msg::SearchSetFilter(*group, choice.parse().ok()?)
        }
    })
}

pub(in crate::explorer::view) fn command_button(tokens: &cabin_ui_kit::Tokens) -> Button {
    // Subtle 模板自己的内边距会另算一次，导致实际占宽超过窄窗口算法的预算。
    Button::new()
        .style(ButtonStyle::Subtle)
        .resource_overrides(ResourceOverrides::new().set("ButtonPadding", Thickness::uniform(0.0)))
        .min_width(0.0)
        .min_height(0.0)
        .height(tokens.command_button_height)
        .horizontal_content_alignment(HorizontalAlignment::Center)
        .vertical_content_alignment(VerticalAlignment::Center)
}

/// 命令栏的悬停提示。
///
/// 原生把提示画在按钮**下方**（截图里「排序」下方那条「排序和分组选项。」）；
/// 默认的 `Top` 会盖住地址栏，所以这里固定 `Bottom`。
pub(in crate::explorer) fn command_bar_tooltip(view: View, text: &str) -> View {
    view.tooltip_with(Tooltip::text(tr(text)).placement(TooltipPlacement::Bottom))
}

/// 命令的工具提示：原生在这些纯图标按钮上带快捷键后缀。
pub(in crate::explorer) fn command_tip(command: CommandId) -> String {
    match command {
        CommandId::Cut => format!("{} (Ctrl+X)", tr("剪切")),
        CommandId::Copy => format!("{} (Ctrl+C)", tr("复制")),
        CommandId::Paste => format!("{} (Ctrl+V)", tr("粘贴")),
        CommandId::Rename => format!("{} (F2)", tr("重命名")),
        CommandId::Delete => format!("{} (Del)", tr("删除")),
        _ => tr(command.label()).to_string(),
    }
}

/// Win11 命令栏的纯图标按钮：40×32 命中区，`Subtle` 样式负责悬停底色。
pub(in crate::explorer) fn command_bar_icon(
    name: &str,
    tip: &str,
    icon: CommandIcon,
    enabled: bool,
    tokens: &cabin_ui_kit::Tokens,
    on_click: Callback<()>,
) -> View {
    command_bar_tooltip(
        command_button(tokens)
            .width(tokens.command_button_width)
            // 纯图标按钮：名称只能来自命令标签，Narrator 否则只会读"按钮"。
            .automation_name(tr(name))
            .content(command_icon(icon, enabled, tokens))
            .is_enabled(enabled)
            .on_click(on_click)
            .into(),
        tip,
    )
}

/// 命令栏随窗口宽度可用的排布。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum CommandBarDensity {
    /// 原生宽度：图标 + 文字 + 下拉角标。
    Full,
    /// 收掉文字：新建 / 排序 / 查看 只留图标。
    Icons,
    /// 只留「新建 + 剪切 / 复制 / 粘贴 + …」，其余命令进溢出菜单。
    Minimal,
    /// 左侧只留「更多」，供极窄窗口和手动折叠使用。
    Overflow,
}

/// 一个「图标 + 文字（+ 下拉角标）」按钮的估算宽度。
///
/// 按钮和分档都直接用这个宽度，避免系统模板的测量结果把「预览」挤出右边界。
pub(in crate::explorer) fn command_bar_label_width(label: &str, chevron: bool, tokens: &cabin_ui_kit::Tokens) -> f64 {
    // 测量译文宽度：英文标签比中文长，按原文量会把「View」挤成省略号。
    let label = tr(label);
    let mut width = tokens.command_label_padding * 2.0
        + tokens.command_icon_box
        + tokens.icon_gap / 2.0
        + estimate_text_width(label, tokens.command_label_font_size);
    if chevron {
        width += tokens.icon_gap / 2.0 + tokens.command_chevron_size;
    }
    width
}

/// 命令栏左侧一排命令在某一档下的估算宽度。
///
/// 左侧子项依次为「新建 / 图标组 / 排序 / 查看 [/ 筛选器] / …」，段间是
/// `icon_gap * 1.5`，三处分隔线各 1px；纯图标组内部按
/// `command_button_spacing` 排。`home_filter` 只在 Win11 主页为真。
pub(in crate::explorer) fn command_bar_left_width(
    density: CommandBarDensity,
    home_filter: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> f64 {
    let button = tokens.command_button_width;
    let gap = tokens.icon_gap * 1.5;
    let separator = tokens.hairline_width;
    let icon_group = 6.0 * button + 5.0 * tokens.command_button_spacing;
    match density {
        CommandBarDensity::Full => {
            let mut labels = command_bar_label_width("新建", true, tokens)
                + command_bar_label_width("排序", true, tokens)
                + command_bar_label_width("查看", true, tokens);
            if home_filter {
                labels += command_bar_label_width("筛选器", true, tokens);
            }
            // 8 个子项（带筛选器 9 个）→ items - 1 段间距，3 处分隔线。
            let items = if home_filter { 9.0 } else { 8.0 };
            labels + icon_group + button + (items - 1.0) * gap + 3.0 * separator
        }
        // 新建 / 排序 / 查看 [/ 筛选器] / … 图标按钮，结构仍是 8 个子项（带筛选器 9 个）。
        CommandBarDensity::Icons => {
            let buttons = if home_filter { 5.0 } else { 4.0 };
            let items = if home_filter { 9.0 } else { 8.0 };
            buttons * button + icon_group + (items - 1.0) * gap + 3.0 * separator
        }
        CommandBarDensity::Minimal => {
            let icons = 3.0 * button + 2.0 * tokens.command_button_spacing;
            // 5 个子项（新建 / 分隔线 / 三图标 / 分隔线 / …）→ 4 段间距。
            2.0 * button + icons + 4.0 * gap + 2.0 * separator
        }
        CommandBarDensity::Overflow => button,
    }
}

/// 命令栏的「图标 + 文字（+ 下拉角标）」按钮。
pub(in crate::explorer) fn command_bar_label(
    label: &str,
    tip: &str,
    icon: CommandIcon,
    chevron: bool,
    enabled: bool,
    tokens: &cabin_ui_kit::Tokens,
    on_click: Callback<()>,
) -> View {
    command_bar_tooltip(
        command_bar_label_button(label, icon, chevron, enabled, tokens)
            .on_click(on_click)
            .into(),
        tip,
    )
}

pub(in crate::explorer) fn command_bar_label_button(
    label: &str,
    icon: CommandIcon,
    chevron: bool,
    enabled: bool,
    tokens: &cabin_ui_kit::Tokens,
) -> Button {
    let icon_frame = Border::new()
        .width(tokens.command_icon_box)
        .height(tokens.command_icon_box)
        .vertical_alignment(VerticalAlignment::Center)
        .content(command_icon(icon, enabled, tokens));
    let mut children: Vec<View> = vec![icon_frame.into()];
    let shown = tr(label);
    children.push(
        TextBlock::new()
            .text(shown)
            .font_size(tokens.command_label_font_size)
            .foreground(color(if enabled {
                tokens.palette.text_primary
            } else {
                tokens.palette.text_disabled
            }))
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
    );
    if chevron {
        children.push(command_icon(CommandIcon::ChevronDown, enabled, tokens));
    }
    command_button(tokens)
        .width(command_bar_label_width(label, chevron, tokens))
        .automation_name(shown)
        .is_enabled(enabled)
        .content(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(tokens.icon_gap / 2.0)
                .vertical_alignment(VerticalAlignment::Center)
                .children(children),
        )
}

/// 命令栏分组之间的 1px 竖线。
pub(in crate::explorer) fn command_bar_separator(tokens: &cabin_ui_kit::Tokens) -> View {
    Border::new()
        .width(tokens.hairline_width)
        .height(tokens.command_separator_height)
        .background(color(tokens.palette.divider))
        .vertical_alignment(VerticalAlignment::Center)
        .into()
}

/// 视图模式对应的 Ribbon 图标。原生每种尺寸都是独立位图；这里只有两族字形，
/// 图标网格类用四宫格、列表类用列表字形。
pub(in crate::explorer) fn layout_icon(mode: ViewMode) -> IconRef {
    match mode {
        ViewMode::List | ViewMode::Content | ViewMode::Details => IconRef::ListView,
        _ => IconRef::GridView,
    }
}

impl CommandBarDensity {
    /// 按客户区宽度选一档。
    ///
    /// 用和渲染同一套算式估算宽度（见 `command_bar_left_width`），不靠魔数阈值：
    /// 自绘 `StackPanel` 不会裁剪，排不下的按钮会直接画到右侧「预览」上。
    pub(in crate::explorer) fn for_width(
        width: f64,
        home_filter: bool,
        tokens: &cabin_ui_kit::Tokens,
    ) -> Self {
        Self::with_context(width, home_filter, None, tokens)
    }

    pub(super) fn with_context(
        width: f64,
        home_filter: bool,
        recycle: Option<RecycleActions>,
        tokens: &Tokens,
    ) -> Self {
        let available = (width - tokens.icon_gap * 2.0).max(0.0);
        let left = |density| command_bar_left_width(density, home_filter, tokens)
            + recycle.map_or(0.0, |actions| actions.extra_width(density, tokens));
        let right = command_bar_label_width(if recycle.is_some() { "详细信息" } else { "预览" }, false, tokens);
        if available >= left(Self::Full) + right {
            Self::Full
        } else if available >= left(Self::Icons) + right {
            Self::Icons
        } else if available >= left(Self::Minimal) + tokens.command_button_width {
            Self::Minimal
        } else {
            Self::Overflow
        }
    }

    pub(in crate::explorer) fn preview_has_label(self) -> bool {
        matches!(self, Self::Full | Self::Icons)
    }

    /// `available` 不含命令栏两侧留白。宽度为零时，预览开关由「更多」提供。
    pub(in crate::explorer) fn preview_width(
        self,
        available: f64,
        home_filter: bool,
        tokens: &cabin_ui_kit::Tokens,
    ) -> f64 {
        let width = if self.preview_has_label() {
            command_bar_label_width("预览", false, tokens)
        } else {
            tokens.command_button_width
        };
        if available >= command_bar_left_width(self, home_filter, tokens) + width {
            width
        } else {
            0.0
        }
    }
}
