//! 从 `explorer::mod` 机械切出的视图/处理代码，行为不变。
use super::super::*;
use cabin_core::settings::MenuStyle;
use cabin_core::search_index::{state_label, VolumeIndexState, VolumeStatusRow};

/// 「设置」窗口的内容：只放本项目独有的设置（外观 / 视图 / 显示 / 窗格 / 搜索 /
/// 自定义菜单 / 行为）。
///
/// 系统的「文件夹选项」是**另一个组件**：那三页（常规 / 查看 / 搜索）由 Windows 自己画，
/// 入口走 `Msg::OpenFolderOptions`。两边不要互相仿制——仿出来的页签既追不上系统的改动，
/// 也容易让人以为这里的开关改的是 Explorer。
///
/// 用自绘「选项按钮」而不是原生控件：0.108 没有 `RadioButtons`，
/// 而这些行本来就要跟主题 token 走（深色与高对比度下一并生效）。
// 每个参数是设置窗口一个分区的独立输入（草稿、模式、勾选动作、当前目录条件……），
// 打包成结构体只是把同一组名字挪个地方。
#[allow(clippy::too_many_arguments)]
pub(in crate::explorer) fn settings_view(
    draft: &Settings,
    menu_only: bool,
    clear_thumbnails: bool,
    local_folder: bool,
    index_rows: &[VolumeStatusRow],
    discovered_shell_items: &[String],
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let sender = context.sender();
    let on_field = |field: SettingsField| {
        let payload = field.clone();
        sender.callback(move |_: PointerEventInfo| Msg::SettingsSet(payload.clone()))
    };
    // 开关整行可点：比两枚「开 / 关」文字按钮的命中区大得多，状态也用滑块一眼可读。
    let toggle_row = |label: &str, hint: Option<&str>, toggle: Toggle, on: bool| -> View {
        settings_switch_row(
            label,
            hint,
            on,
            on_field(SettingsField::Toggle(toggle, !on)),
            tokens,
        )
    };
    // 说明小字：跟在所属分组或动作后面，解释这条设置的边界。
    // 左右内缩与开关行一致（icon_gap），整页的文字列才对得齐。
    let note = |text: &str| -> View {
        Border::new()
            .padding(Thickness::new(tokens.icon_gap, 0.0, tokens.icon_gap, 0.0))
            .content(
                TextBlock::new()
                    .text(tr(text))
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::Wrap),
            )
            .into()
    };

    // 右键自定义只在「自定义菜单」对话框里出现（入口在自绘右键菜单自身，Win10 / Win11 观感通用）：
    // 设置页不再重复一遍，否则两处写同一批字段、用户改哪边都不确定。
    if menu_only {
        return menu_customize_view(draft, discovered_shell_items, tokens, context);
    }
    let index_status = index_status_views(index_rows, tokens, context);

    // 用 `Vec<View>` 而不是元组：设置项已经超过 16 个，元组式 `IntoViews` 到 16 就封顶了。
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(vec![
            settings_section("外观", tokens),
            settings_field(
                "外观风格",
                vec![
                    settings_chip(
                        "跟随系统",
                        draft.profile == ProfileChoice::FollowSystem,
                        on_field(SettingsField::Profile(ProfileChoice::FollowSystem)),
                        tokens,
                    ),
                    settings_chip(
                        "Windows 11",
                        draft.profile == ProfileChoice::ForceWin11,
                        on_field(SettingsField::Profile(ProfileChoice::ForceWin11)),
                        tokens,
                    ),
                    settings_chip(
                        "Windows 10",
                        draft.profile == ProfileChoice::ForceWin10,
                        on_field(SettingsField::Profile(ProfileChoice::ForceWin10)),
                        tokens,
                    ),
                ],
                tokens,
            ),
            settings_field(
                "外观主题",
                vec![
                    settings_chip(
                        "跟随系统",
                        draft.theme == ThemeChoice::FollowSystem,
                        on_field(SettingsField::Theme(ThemeChoice::FollowSystem)),
                        tokens,
                    ),
                    settings_chip(
                        "浅色",
                        draft.theme == ThemeChoice::Light,
                        on_field(SettingsField::Theme(ThemeChoice::Light)),
                        tokens,
                    ),
                    settings_chip(
                        "深色",
                        draft.theme == ThemeChoice::Dark,
                        on_field(SettingsField::Theme(ThemeChoice::Dark)),
                        tokens,
                    ),
                ],
                tokens,
            ),
            settings_field(
                "语言",
                Language::ALL
                    .iter()
                    .map(|choice| {
                        settings_chip(
                            choice.label(),
                            draft.language == *choice,
                            on_field(SettingsField::Language(*choice)),
                            tokens,
                        )
                    })
                    .collect(),
                tokens,
            ),
            settings_field(
                "字体大小",
                TextSize::ALL
                    .iter()
                    .map(|size| {
                        settings_chip(
                            &format!("{} ({}%)", size.label(), size.percent()),
                            draft.text_size == *size,
                            on_field(SettingsField::TextSize(*size)),
                            tokens,
                        )
                    })
                    .collect(),
                tokens,
            ),
            settings_section("视图", tokens),
            settings_field(
                "文件夹与文件的排列",
                cabin_core::sort::FolderOrder::ALL
                    .iter()
                    .map(|order| {
                        settings_chip(
                            order.label(),
                            draft.folder_order == *order,
                            on_field(SettingsField::FolderOrder(*order)),
                            tokens,
                        )
                    })
                    .collect(),
                tokens,
            ),
            if local_folder {
                settings_field(
                    "同类文件夹的列",
                    vec![
                        settings_chip("应用当前列", false, on_field(SettingsField::ApplyColumnTemplate), tokens),
                        settings_chip("重置模板", false, on_field(SettingsField::ResetColumnTemplate), tokens),
                    ],
                    tokens,
                )
            } else {
                Border::new().into()
            },
            settings_field(
                "列宽",
                vec![
                    settings_chip(
                        "恢复默认列宽",
                        false,
                        on_field(SettingsField::ResetColumns),
                        tokens,
                    ),
                    settings_chip(
                        "清除记住的文件夹视图",
                        false,
                        on_field(SettingsField::ClearFolderViews),
                        tokens,
                    ),
                ],
                tokens,
            ),
            settings_field(
                "缩略图缓存",
                vec![settings_chip(
                    "清空缩略图缓存",
                    clear_thumbnails,
                    on_field(SettingsField::ClearThumbnailCache),
                    tokens,
                )],
                tokens,
            ),
            note("勾选后点「确定」清空磁盘与内存里的缩略图和图标缓存，之后浏览时重新生成。"),
            settings_section("显示", tokens),
            toggle_row("项目复选框", None, Toggle::Checkboxes, draft.checkboxes),
            toggle_row(
                "文件扩展名",
                None,
                Toggle::KnownExtensions,
                draft.show_known_extensions,
            ),
            toggle_row("隐藏的项目", None, Toggle::Hidden, draft.show_hidden),
            toggle_row("系统文件", None, Toggle::System, draft.show_system),
            toggle_row("紧凑视图", None, Toggle::Compact, draft.compact),
            toggle_row("日期只显示年月日", None, Toggle::DateOnly, draft.date_only),
            toggle_row(
                "大小列自动换算单位",
                Some("达到 1 MB / 1 GB 后改用 MB / GB；关闭则全部用 KB"),
                Toggle::AutoSizeUnits,
                draft.auto_size_units,
            ),
            note("只改本程序列表，与系统「文件夹选项」互不影响。"),
            settings_section("窗格", tokens),
            toggle_row("导航窗格", None, Toggle::NavPane, draft.nav_pane),
            toggle_row("显示所有文件夹", None, Toggle::NavAllFolders, draft.nav_all_folders),
            toggle_row("显示库", None, Toggle::NavLibraries, draft.nav_libraries),
            toggle_row("展开到打开的文件夹", None, Toggle::NavExpand, draft.nav_expand),
            toggle_row("预览窗格", None, Toggle::PreviewPane, draft.preview_pane),
            toggle_row("详细信息窗格", None, Toggle::DetailsPane, draft.details_pane),
            toggle_row(
                "隐藏云存储位置",
                Some("隐藏导航窗格、此电脑和快速访问里的云盘入口；地址栏仍可打开。"),
                Toggle::HideCloud,
                draft.hide_cloud_locations,
            ),
            settings_section("搜索", tokens),
            toggle_row(
                "搜索时模糊匹配（输入 rpt 也能找到 report.txt）",
                None,
                Toggle::FuzzySearch,
                draft.fuzzy_search,
            ),
            // SRCH-5：内容搜索的本地回退预算。三档而不是数字输入框——扫描量是
            // 「多等一会儿 / 多读一点盘」的取舍，用户只需要可预期的工作点。
            // 档位名与代价分两行，三块等高并排，比较时视线不用在换行文字里找数字。
            settings_field(
                "内容搜索的回退扫描量",
                cabin_core::ScanBudgetLevel::ALL
                    .iter()
                    .map(|level| {
                        let budget = level.folder();
                        let detail = tr_args(
                            "{files} 个文件 / {size} / {seconds} 秒",
                            &[
                                ("files", &budget.files.to_string()),
                                ("size", &crate::format::size(budget.bytes, false)),
                                ("seconds", &budget.time.as_secs().to_string()),
                            ],
                        );
                        settings_option_card(
                            level.label(),
                            &detail,
                            draft.content_scan_budget == *level,
                            on_field(SettingsField::ScanBudget(*level)),
                            tokens,
                        )
                    })
                    .collect(),
                tokens,
            ),
            note("仅影响未收录索引位置的本地回退扫描上限；下次搜索生效。"),
            settings_section("搜索索引", tokens),
            note("索引跳过 node_modules、target、.git 等开发目录；其中的搜索退回磁盘遍历。"),
            Border::new()
                .padding(Thickness::new(tokens.icon_gap, 0.0, tokens.icon_gap, 0.0))
                .content(index_status)
                .into(),
            settings_section("资源管理器", tokens),
            toggle_row(
                "加入右键菜单",
                Some("在资源管理器的文件夹、驱动器与文件右键菜单里加入 Cabin；只写当前用户注册表项，随时可在这里关闭。"),
                Toggle::ExplorerMenu,
                draft.explorer_context_menu,
            ),
            note("Win11 的新版精简菜单会把静态项收进「显示更多选项」；「恢复默认值」会连同已注册的项一起移除。"),
            settings_section("行为", tokens),
            toggle_row(
                "启动时恢复标签",
                None,
                Toggle::RestoreTabs,
                draft.restore_tabs_on_start,
            ),
            toggle_row(
                "同时恢复此电脑、图库和回收站",
                None,
                Toggle::RestoreSpecial,
                draft.restore_special,
            ),
            toggle_row(
                "恢复标签时重新执行搜索",
                None,
                Toggle::RestoreSearches,
                draft.restore_searches,
            ),
            settings_field(
                "全部设置",
                vec![settings_chip(
                    "恢复默认值",
                    false,
                    on_field(SettingsField::ResetDefaults),
                    tokens,
                )],
                tokens,
            ),
            note("界面立即重建；系统标题栏与 Shell 图标下次启动一致。"),
        ])
        .into()
}

/// 「自定义菜单」对话框的内容（设置页里不再出现）。
///
/// 交互要点：
/// - 每个开关整行可点，右侧是自绘滑动开关（不再用「开 / 关」两枚文字按钮）；
/// - 样式选择用强调色高亮当前项；
/// - 内置项用两列勾选格，点一下切换显示 / 隐藏，标题与说明分开；
/// - 其他应用的功能列出上次 Shell 枚举发现的第三方项，没发现时给出怎么让它们出现的提示；
/// - 所有改动先写草稿，点「确定」才生效（与设置窗口同一套确认 / 取消语义）。
fn menu_customize_view(
    draft: &Settings,
    discovered_shell_items: &[String],
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    use cabin_core::menu::visibility_key;
    use cabin_core::settings::MenuItemId;

    let sender = context.sender();
    let on_field = |field: SettingsField| {
        let payload = field.clone();
        sender.callback(move |_: PointerEventInfo| Msg::SettingsSet(payload.clone()))
    };
    let switch_row = |label: &str,
                      hint: Option<&str>,
                      on: bool,
                      field: SettingsField|
     -> View {
        settings_switch_row(
            label,
            hint,
            on,
            on_field(field),
            tokens,
        )
    };

    // —— 菜单样式与弹出方式 ——
    let style_chips = vec![
        menu_style_chip(
            "Win11 样式",
            draft.menu_style == MenuStyle::Win11,
            on_field(SettingsField::MenuStyle(MenuStyle::Win11)),
            tokens,
        ),
        menu_style_chip(
            "Win10 样式",
            draft.menu_style == MenuStyle::Win10,
            on_field(SettingsField::MenuStyle(MenuStyle::Win10)),
            tokens,
        ),
    ];
    let style_row = settings_field("菜单样式", style_chips, tokens);
    let style_section = menu_section(
        "菜单样式",
        vec![
            style_row,
            switch_row(
                "一步直接显示",
                Some("不显示“显示更多选项”"),
                draft.menu_one_step,
                SettingsField::Toggle(Toggle::MenuOneStep, !draft.menu_one_step),
            ),
        ],
        tokens,
    );

    // —— 布局与 Win11 专属条目 ——
    let layout_section = menu_section(
        "Win11 条目",
        vec![
            switch_row(
                "将顶部图标显示为文字行",
                None,
                draft.menu_text,
                SettingsField::Toggle(Toggle::MenuText, !draft.menu_text),
            ),
            switch_row(
                "显示“发送到”",
                None,
                draft.menu_send_to,
                SettingsField::Toggle(Toggle::MenuSendTo, !draft.menu_send_to),
            ),
            switch_row(
                "显示“创建快捷方式”",
                None,
                draft.menu_shortcut,
                SettingsField::Toggle(Toggle::MenuShortcut, !draft.menu_shortcut),
            ),
            switch_row(
                "显示“打印”",
                None,
                draft.menu_print,
                SettingsField::Toggle(Toggle::MenuPrint, !draft.menu_print),
            ),
            switch_row(
                "将“属性”移到底部",
                None,
                draft.menu_properties_last,
                SettingsField::Toggle(Toggle::MenuPropertiesLast, !draft.menu_properties_last),
            ),
        ],
        tokens,
    );

    // —— 哪些内置项显示 ——
    let check_cell = |id: MenuItemId| -> View {
        let shown = !draft.menu_item_hidden(id);
        menu_check_cell(
            id.label(),
            shown,
            on_field(SettingsField::MenuHiddenItem(id, shown)),
            tokens,
        )
    };
    let builtin_rows: Vec<View> = vec![
        menu_subheading("文件与文件夹", tokens),
        menu_check_grid(&MenuItemId::ITEM_ALL, &check_cell, tokens),
        menu_subheading("文件夹空白处", tokens),
        menu_check_grid(&MenuItemId::BACKGROUND_ALL, &check_cell, tokens),
    ];
    let builtin_section = menu_section("显示内置项", builtin_rows, tokens);

    // —— 其他应用的功能 ——
    let mut extensions: Vec<(String, String)> = Vec::new();
    for label in discovered_shell_items {
        let key = visibility_key(label);
        if key.is_empty() || extensions.iter().any(|(_, known)| known == &key) {
            continue;
        }
        extensions.push((label.clone(), key));
    }
    // 已隐藏但这次没枚举到的项也要列出来，否则用户没法把它重新打开。
    for key in &draft.menu_hidden_extensions {
        if !extensions.iter().any(|(_, known)| known == key) {
            extensions.push((key.clone(), key.clone()));
        }
    }
    let mut extension_rows: Vec<View> = Vec::new();
    if extensions.is_empty() {
        extension_rows.push(menu_hint(
            "开启「一步直接显示」并右键一次后显示",
            tokens,
        ));
    } else {
        for (label, key) in extensions {
            let shown = !draft.menu_extension_hidden(&key);
            extension_rows.push(settings_switch_row(
                &label,
                None,
                shown,
                // 新隐藏状态 = 当前是否显示：显示着点一下变隐藏，隐藏着点一下恢复显示。
                on_field(SettingsField::MenuHiddenExtension(key, shown)),
                tokens,
            ));
        }
    }
    let extension_section = menu_section("其他应用的功能", extension_rows, tokens);

    // —— 底部动作 ——
    let footer = StackPanel::new()
        .orientation(Orientation::Horizontal)
        .horizontal_alignment(HorizontalAlignment::Right)
        .children(vec![settings_chip(
            "恢复默认",
            false,
            on_field(SettingsField::ResetMenuDefaults),
            tokens,
        )]);

    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(vec![
            style_section,
            layout_section,
            builtin_section,
            extension_section,
            footer.into(),
        ])
        .into()
}

/// 小节标题 + 带细边框的内容卡片。
fn menu_section(title: &str, rows: Vec<View>, tokens: &cabin_ui_kit::Tokens) -> View {
    let blocks: Vec<View> = vec![
        TextBlock::new()
            .text(tr(title))
            .font_size(tokens.font_size_ui)
            .font_weight(FontWeight::SEMI_BOLD)
            .foreground(color(tokens.palette.text_primary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
        Border::new()
            .padding(Thickness::uniform(4.0))
            .corner_radius(CornerRadius::uniform(tokens.corner_radius))
            .border_brush(color(tokens.palette.control_border))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Vertical)
                    .spacing(2.0)
                    .children(rows),
            )
            .into(),
    ];
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap / 2.0)
        .children(blocks)
        .into()
}

/// 卡片内的分组小标题（「文件与文件夹」「文件夹空白处」）。
fn menu_subheading(text: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    Border::new()
        .padding(Thickness::new(tokens.icon_gap, 8.0, tokens.icon_gap, 2.0))
        .content(
            TextBlock::new()
                .text(tr(text))
                .font_size(tokens.font_size_secondary)
                .font_weight(FontWeight::SEMI_BOLD)
                .foreground(color(tokens.palette.text_secondary))
                .text_wrapping(TextWrapping::Wrap),
        )
        .into()
}

/// 说明性小字。
fn menu_hint(text: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    TextBlock::new()
        .text(tr(text))
        .font_size(tokens.font_size_secondary)
        .foreground(color(tokens.palette.text_secondary))
        .text_wrapping(TextWrapping::Wrap)
        .into()
}

/// 自绘滑动开关（纯视觉；整行 / 勾选格负责点击）。
fn settings_switch_control(on: bool, tokens: &cabin_ui_kit::Tokens) -> View {
    let thumb = Border::new()
        .width(16.0)
        .height(16.0)
        .corner_radius(CornerRadius::uniform(8.0))
        // 滑块用强调色上的文字色：浅色、深色与高对比度下都保持对轨道的对比度。
        .background(color(tokens.palette.text_on_accent))
        .horizontal_alignment(if on {
            HorizontalAlignment::Right
        } else {
            HorizontalAlignment::Left
        });
    Border::new()
        .width(40.0)
        .height(22.0)
        .corner_radius(CornerRadius::uniform(11.0))
        .background(color(if on {
            tokens.palette.accent
        } else {
            tokens.palette.control_border
        }))
        .padding(Thickness::uniform(3.0))
        .vertical_alignment(VerticalAlignment::Center)
        .content(thumb)
        .into()
}

/// 整行可点的开关行：左侧标题（可带一行说明），右侧滑动开关。
///
/// 设置页与「自定义菜单」共用：整行是命中区并带悬停底色，比两枚小字按钮好点，
/// 长标签与说明也各占一行不用挤在控件旁边。
fn settings_switch_row(
    label: &str,
    hint: Option<&str>,
    on: bool,
    on_click: Callback<PointerEventInfo>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let text: View = match hint {
        Some(hint) => StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(2.0)
            .children((
                TextBlock::new()
                    .text(tr(label))
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.text_primary))
                    .text_wrapping(TextWrapping::Wrap),
                TextBlock::new()
                    .text(tr(hint))
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::Wrap),
            ))
            .into(),
        None => TextBlock::new()
            .text(tr(label))
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_primary))
            .text_wrapping(TextWrapping::Wrap)
            .vertical_alignment(VerticalAlignment::Center)
            .into(),
    };
    let grid = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(tokens.icon_gap)
        .children((
            text,
            Border::new().grid_column(1).content(settings_switch_control(on, tokens)),
        ));
    Border::new()
        .padding(Thickness::xy(tokens.icon_gap, 6.0))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .hover_background(Color::transparent(), color(tokens.palette.row_hover))
        .on_pointer_pressed(on_click)
        .automation_name(tr(label))
        .content(grid)
        .into()
}

/// 样式选择按钮：当前选中项用强调色填充 + 反白文字。
fn menu_style_chip(
    label: &str,
    selected: bool,
    on_click: Callback<PointerEventInfo>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let background = if selected {
        tokens.palette.accent
    } else {
        cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
    };
    let hover = if selected {
        tokens.palette.accent_hover
    } else {
        tokens.palette.row_hover
    };
    Border::new()
        .padding(Thickness::xy(tokens.icon_gap * 2.0, 7.0))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .background(color(background))
        .hover_background(color(background), color(hover))
        .border_brush(color(if selected {
            tokens.palette.accent
        } else {
            tokens.palette.control_border
        }))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .on_pointer_pressed(on_click)
        .automation_name(tr(label))
        .content(
            TextBlock::new()
                .text(tr(label))
                .font_size(tokens.font_size_ui)
                .font_weight(if selected {
                    FontWeight::SEMI_BOLD
                } else {
                    FontWeight::NORMAL
                })
                .foreground(color(if selected {
                    tokens.palette.text_on_accent
                } else {
                    tokens.palette.text_primary
                }))
                .text_wrapping(TextWrapping::Wrap)
                .text_alignment(TextAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
        )
        .into()
}

/// 一个可点的内置项勾选格：整格可点，左侧名称，右侧方形勾选框。
fn menu_check_cell(
    label: &str,
    shown: bool,
    on_click: Callback<PointerEventInfo>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let marker = Border::new()
        .width(16.0)
        .height(16.0)
        .corner_radius(CornerRadius::uniform(3.0))
        .background(color(if shown {
            tokens.palette.accent
        } else {
            cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
        }))
        .border_brush(color(if shown {
            tokens.palette.accent
        } else {
            tokens.palette.control_border
        }))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .vertical_alignment(VerticalAlignment::Center)
        .content(
            TextBlock::new()
                .text(if shown { "✓" } else { "" })
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_on_accent))
                .text_alignment(TextAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
        );
    let grid = Grid::new()
        .columns([GridLength::STAR, GridLength::Auto])
        .column_spacing(tokens.icon_gap)
        .children((
            TextBlock::new()
                .text(tr(label))
                .font_size(tokens.font_size_ui)
                .foreground(color(if shown {
                    tokens.palette.text_primary
                } else {
                    tokens.palette.text_secondary
                }))
                .text_wrapping(TextWrapping::Wrap)
                .vertical_alignment(VerticalAlignment::Center),
            marker.grid_column(1),
        ));
    Border::new()
        .padding(Thickness::xy(8.0, 6.0))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .hover_background(Color::transparent(), color(tokens.palette.row_hover))
        .on_pointer_pressed(on_click)
        .automation_name(tr(label))
        .content(grid)
        .into()
}

/// 把一组内置项排成两列勾选格（每行两格，奇数末尾留空）。
fn menu_check_grid(
    ids: &[cabin_core::settings::MenuItemId],
    cell: &impl Fn(cabin_core::settings::MenuItemId) -> View,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let mut rows: Vec<View> = Vec::new();
    for chunk in ids.chunks(2) {
        let left = Border::new().grid_column(0).content(cell(chunk[0]));
        let right: View = match chunk.get(1) {
            Some(&id) => Border::new().grid_column(1).content(cell(id)).into(),
            None => Border::new().grid_column(1).into(),
        };
        rows.push(
            Grid::new()
                .columns([GridLength::STAR, GridLength::STAR])
                .column_spacing(tokens.icon_gap / 2.0)
                .children((left, right))
                .into(),
        );
    }
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(1.0)
        .children(rows)
        .into()
}

/// 索引状态的说明块：一行汇总 + 每块卷的状态、原因与「重建索引 / 取消重建」。
///
/// 文案（状态词、不可用原因、最近建立时间）全部来自 `cabin_core::search_index`，
/// 这里只排布：状态与按钮属于同一行，原因单独一行，免得一行挤成两截。
fn index_status_views(
    rows: &[VolumeStatusRow],
    tokens: &cabin_ui_kit::Tokens,
    context: &mut ViewContext<ExplorerView>,
) -> View {
    let mut blocks: Vec<View> = vec![
        TextBlock::new()
            .text(cabin_core::search_index::summary(rows))
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_primary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
    ];
    for row in rows {
        let sender = context.sender();
        let chips = match row.state {
            VolumeIndexState::Building => vec![settings_chip(
                "取消重建",
                false,
                sender.callback(|_: PointerEventInfo| Msg::IndexRebuildCancel),
                tokens,
            )],
            _ if row.can_rebuild => {
                let root = row.root.clone();
                vec![settings_chip(
                    "重建索引",
                    false,
                    sender.callback(move |_: PointerEventInfo| Msg::IndexRebuild(root.clone())),
                    tokens,
                )]
            }
            _ => Vec::new(),
        };
        let label = tr_args(
            "{volume} · {state}",
            &[
                ("volume", &row.volume),
                ("state", tr(state_label(row.state))),
            ],
        );
        blocks.push(settings_row(&label, chips, tokens));
        blocks.push(
            TextBlock::new()
                .text(row.detail.clone())
                .font_size(tokens.font_size_secondary)
                .foreground(color(tokens.palette.text_secondary))
                .text_wrapping(TextWrapping::Wrap)
                .into(),
        );
    }
    blocks.push(
        TextBlock::new()
            .text(tr("整盘重新扫描，可随时取消；新搜索时后台建索引会让路。"))
            .font_size(tokens.font_size_secondary)
            .foreground(color(tokens.palette.text_secondary))
            .text_wrapping(TextWrapping::Wrap)
            .into(),
    );
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(tokens.icon_gap)
        .children(blocks)
        .into()
}

/// 一组设置的标题。
///
/// 加粗并用一条细分隔线与上一组收口；顶部多留一段空白，相邻分组之间（8 + 8）
/// 明显比组内行距宽，滚动时扫一眼就知道自己落在哪一组。
pub(in crate::explorer) fn settings_section(title: &str, tokens: &cabin_ui_kit::Tokens) -> View {
    Border::new()
        .padding(Thickness::new(
            tokens.icon_gap,
            tokens.icon_gap,
            tokens.icon_gap,
            0.0,
        ))
        .content(
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap / 2.0)
                .children((
                    TextBlock::new()
                        .text(tr(title))
                        .text_wrapping(TextWrapping::Wrap)
                        .font_size(tokens.font_size_ui)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .foreground(color(tokens.palette.text_primary)),
                    Border::new()
                        .height(tokens.hairline_width)
                        .background(color(tokens.palette.divider)),
                )),
        )
        .into()
}

fn settings_label(label: &str, tokens: &cabin_ui_kit::Tokens) -> TextBlock {
    TextBlock::new()
        .text(tr(label))
        .font_size(tokens.font_size_ui)
        .foreground(color(tokens.palette.text_secondary))
        .text_wrapping(TextWrapping::Wrap)
        .vertical_alignment(VerticalAlignment::Center)
}

/// 多选项行不能用横向 StackPanel 无限宽测量，否则英文或大字号会把最后一项挤出弹窗。
pub(in crate::explorer) fn settings_choices(chips: Vec<View>, tokens: &cabin_ui_kit::Tokens) -> Grid {
    settings_options(chips, tokens).horizontal_alignment(HorizontalAlignment::Left)
}

/// 等分列撑满整行：给纵向设置项里的选项组用（标签在上，选项吃满下面的宽度）。
fn settings_options(chips: Vec<View>, tokens: &cabin_ui_kit::Tokens) -> Grid {
    let columns = vec![GridLength::STAR; chips.len()];
    let cells: Vec<View> = chips
        .into_iter()
        .enumerate()
        .map(|(index, chip)| Border::new().grid_column(index as i32).content(chip).into())
        .collect();
    Grid::new()
        .columns(columns)
        .column_spacing(tokens.icon_gap)
        .children(cells)
}

/// 一个纵向设置项：标题在上，控件占满下面一整行。
///
/// 弹窗正文最宽只有 480 DIP，把标签放在左边只能给选项留 ~330 DIP：三档以上的
/// 选项（扫描预算、字体大小）在英文或大字号下会被挤成竖条多行。改成上下排布后
/// 选项按等分列展开，长文案只在格内换行，三块高度也自动对齐。
pub(in crate::explorer) fn settings_field(
    label: &str,
    chips: Vec<View>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    Border::new()
        .padding(Thickness::new(tokens.icon_gap, 0.0, tokens.icon_gap, 0.0))
        .content(
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap / 2.0)
                .children((
                    TextBlock::new()
                        .text(tr(label))
                        .font_size(tokens.font_size_ui)
                        .foreground(color(tokens.palette.text_primary))
                        .text_wrapping(TextWrapping::Wrap),
                    settings_options(chips, tokens),
                )),
        )
        .into()
}

/// 一行设置：左侧标签 + 右侧一组选项按钮。留给列清单、索引状态这类紧凑的横向行。
pub(in crate::explorer) fn settings_row(label: &str, chips: Vec<View>, tokens: &cabin_ui_kit::Tokens) -> View {
    Grid::new()
        .columns([
            GridLength::Pixel(tokens.settings_label_width),
            GridLength::STAR,
        ])
        .column_spacing(tokens.icon_gap)
        .children((
            settings_label(label, tokens),
            settings_choices(chips, tokens).grid_column(1),
        ))
        .into()
}

/// 一个选项按钮。选中态用行选中的底色与边框，和列表选中是同一套颜色；
/// 悬停时未选中项给出与列表行一致的底色，点下去之前就知道可点。
pub(in crate::explorer) fn settings_chip(
    label: &str,
    selected: bool,
    on_click: Callback<PointerEventInfo>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let background = if selected {
        tokens.palette.row_selected
    } else {
        cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
    };
    let hover = if selected {
        background
    } else {
        tokens.palette.row_hover
    };
    Border::new()
        .padding(Thickness::xy(tokens.icon_gap * 1.5, 6.0))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .hover_background(color(background), color(hover))
        .border_brush(color(if selected {
            tokens.palette.row_selected_border
        } else {
            tokens.palette.control_border
        }))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .on_pointer_pressed(on_click)
        .automation_name(tr(label))
        .content(
            TextBlock::new()
                .text(tr(label))
                .text_wrapping(TextWrapping::Wrap)
                .text_alignment(TextAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .font_size(tokens.font_size_ui)
                .font_weight(if selected {
                    FontWeight::SEMI_BOLD
                } else {
                    FontWeight::NORMAL
                })
                .foreground(color(tokens.palette.text_primary)),
        )
        .into()
}

/// 带档位名与代价说明的选项卡（扫描预算三档）：档位名一行、代价小字一行，
/// 三块高度一致，比较数字时不用在混排换行里找。
fn settings_option_card(
    title: &str,
    detail: &str,
    selected: bool,
    on_click: Callback<PointerEventInfo>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let background = if selected {
        tokens.palette.row_selected
    } else {
        cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
    };
    let hover = if selected {
        background
    } else {
        tokens.palette.row_hover
    };
    Border::new()
        .padding(Thickness::xy(tokens.icon_gap, tokens.icon_gap))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .hover_background(color(background), color(hover))
        .border_brush(color(if selected {
            tokens.palette.row_selected_border
        } else {
            tokens.palette.control_border
        }))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .on_pointer_pressed(on_click)
        .automation_name(format!("{title} {detail}"))
        .content(
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(2.0)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    TextBlock::new()
                        .text(title)
                        .font_size(tokens.font_size_ui)
                        .font_weight(if selected {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .foreground(color(tokens.palette.text_primary))
                        .text_alignment(TextAlignment::Center)
                        .text_wrapping(TextWrapping::Wrap),
                    TextBlock::new()
                        .text(detail)
                        .font_size(tokens.font_size_secondary)
                        .foreground(color(tokens.palette.text_secondary))
                        .text_alignment(TextAlignment::Center)
                        .text_wrapping(TextWrapping::Wrap),
                )),
        )
        .into()
}

/// 快捷键帮助：按分组列出 `cabin_core::shortcuts` 里声明过的键位。
pub(in crate::explorer) fn shortcuts_view(
    family: ThemeFamily,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let content_width = tokens.dialog_body_width - tokens.scroll_overlay_gutter();
    let column_width = (content_width - tokens.shortcut_column_gap) / 2.0;
    let action_width = column_width - tokens.shortcut_key_width - tokens.icon_gap;

    let column = |groups: &[ShortcutGroup]| {
        let mut blocks: Vec<View> = Vec::new();
        for &group in groups {
            let mut rows = cabin_core::shortcuts::visible(family)
                .filter(|shortcut| shortcut.group == group)
                .peekable();
            if rows.peek().is_none() {
                continue;
            }
            blocks.push(
                TextBlock::new()
                    .text(group.label())
                    .font_size(tokens.font_size_secondary)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_wrapping(TextWrapping::Wrap)
                    .into(),
            );
            blocks.extend(rows.map(|shortcut| -> View {
                Grid::new()
                    .columns([
                        GridLength::Star(tokens.shortcut_key_width),
                        GridLength::Star(action_width),
                    ])
                    .column_spacing(tokens.icon_gap)
                    .children((
                        TextBlock::new()
                            .text(shortcut.keys)
                            .font_size(tokens.font_size_ui)
                            .foreground(color(tokens.palette.text_primary))
                            .text_wrapping(TextWrapping::Wrap),
                        TextBlock::new()
                            .text(shortcut.action)
                            .font_size(tokens.font_size_ui)
                            .foreground(color(tokens.palette.text_secondary))
                            .text_wrapping(TextWrapping::Wrap)
                            .grid_column(1),
                    ))
                    .into()
            }));
        }
        StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(tokens.icon_gap)
            .children(blocks)
    };

    // 文件操作与导航放在左栏，两个常用分组可以从头连续阅读。
    let (left, right) = ShortcutGroup::ALL.split_at(2);
    Grid::new()
        .columns([GridLength::STAR, GridLength::STAR])
        .column_spacing(tokens.shortcut_column_gap)
        .children((column(left), column(right).grid_column(1)))
        .into()
}
