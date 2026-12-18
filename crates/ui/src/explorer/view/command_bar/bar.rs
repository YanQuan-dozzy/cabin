use super::*;

impl ExplorerView {
    /// 标题栏里交给客户区的那一条，登记给 `WM_NCHITTEST` 的子类过程。
    ///
    /// `TitleBar` 会把整条区域注册成窗口标题栏：拖动、双击最大化都由非客户区处理。
    /// 自己画的按钮（Win10 的 QAT 是 `Border` + 指针事件）落在 caption 里就永远收不到
    /// 点击——点上去只会拖窗，看起来正是"顶部按钮没反应"。
    ///
    /// Win11 的标签条也是自绘区域：宽度按 `tab_strip_width()` 算，并只在左端这一条
    /// 交给客户区；标签右侧的空白仍然可以拖窗，与原生一致。
    pub(in crate::explorer) fn sync_qat_hit_area(&self) {
        if self.hwnd == 0 {
            return;
        }
        let tokens = self.theme.tokens;
        // 全屏时没有自绘标题栏：高度传 0 等于"本窗口不接管标题栏"，
        // 否则顶部那一条仍会被判成 caption，地址栏在左边距之外点不动。
        let height = self.visible_title_bar_height();
        let left = if height <= 0.0 {
            0.0
        } else if tokens.command_area == CommandArea::CommandBar {
            self.tab_strip_width()
        } else {
            self.win10_title_controls_width()
        };
        // 右端留给框架（系统标题按钮），中间那一段（Win10 的标题文字）做拖动兜底。
        cabin_shell_win::enable_client_hit_area(
            self.hwnd,
            left,
            tokens.caption_buttons_width,
            height,
        );
    }
    /// Win11 命令栏（对照 Win11 实际窗口）。
    ///
    /// 分组：`新建 ▾ │ 剪切 复制 粘贴 重命名 共享 删除 │ 排序 ▾ 查看 ▾ │ …`，
    /// 右端是预览窗格开关。0.108 的 `CommandBar` 只能把标签放在图标下方，做不出原生
    /// 「图标在左、文字在右、纯图标组不带文字」，所以整行用 `Button`(Subtle) 自绘。
    ///
    /// 根据可用宽度逐档减项，并把移出的命令收进「更多」。
    pub(in crate::explorer) fn command_bar(&self, context: &mut ViewContext<Self>, row: i32) -> View {
        let tokens = self.theme.tokens;
        let enabled = |id: CommandId| self.core.command_state(id).enabled;
        let collapsed = self.command_area_collapsed;
        let CommandBarLayout {
            density,
            available,
            details_active,
            primary_has_label,
            primary_width,
            right_width,
            show_wallpaper,
            home_filter,
            search,
            ..
        } = self.command_bar_layout();
        let preview_pane = (
            "预览",
            CommandIcon::Preview {
                active: self.preview.visible,
            },
            context.callback(|_: ()| Msg::PreviewToggle),
        );
        let details = (
            "详细信息",
            CommandIcon::Details {
                active: details_active,
            },
            context.callback(|_: ()| Msg::ToggleDetailsPane),
        );
        // 原生右端只放当前窗格这一枚开关：另一个窗格从「查看」菜单进入。
        let primary = if details_active { details } else { preview_pane };
        let new_item = context.callback(|_: ()| Msg::NewItemMenu);
        let sort = context.callback(|_: ()| Msg::SortMenu);
        let view = context.callback(|_: ()| Msg::ViewMenu);
        let cut = context.callback(|_: ()| Msg::Clip(ClipMode::Cut));
        let copy = context.callback(|_: ()| Msg::Clip(ClipMode::Copy));
        let paste = context.callback(|_: ()| Msg::Paste);
        let rename = context.callback(|_: ()| Msg::Rename);
        let share = context.callback(|_: ()| Msg::ShareRequested);
        let delete = context.callback(|_: ()| Msg::Delete);
        let filter = context.callback(|_: ()| Msg::HomeTypeFilterMenu);
        let can_create = enabled(CommandId::NewFolder);
        // 纯图标命令组：窄档只取前三个，其余在「…」里。
        let icon_group = |items: &[(CommandIcon, CommandId, Callback<()>)]| -> View {
            let mut children: Vec<View> = Vec::with_capacity(items.len());
            for (icon, command, on_click) in items {
                children.push(command_bar_icon(
                    command.label(),
                    &command_tip(*command),
                    *icon,
                    if *command == CommandId::Rename { self.rename_enabled() } else { enabled(*command) },
                    &tokens,
                    on_click.clone(),
                ));
            }
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(tokens.command_button_spacing)
                .vertical_alignment(VerticalAlignment::Center)
                .children(children)
                .into()
        };
        let all_icons = [
            (CommandIcon::Cut, CommandId::Cut, cut),
            (CommandIcon::Copy, CommandId::Copy, copy),
            (CommandIcon::Paste, CommandId::Paste, paste),
            (CommandIcon::Rename, CommandId::Rename, rename),
            (CommandIcon::Share, CommandId::Share, share),
            (CommandIcon::Delete, CommandId::Delete, delete),
        ];

        let more: View = command_bar_tooltip(
            command_button(&tokens)
                .width(tokens.command_button_width)
                .automation_name(tr("更多"))
                .content(command_icon(CommandIcon::More, true, &tokens))
                .on_click(context.callback(|_: ()| Msg::CommandMoreMenu))
                .into(),
            MORE_TIP,
        );

        // 搜索状态下命令栏多两个按钮，位置与原生一致（查看之后、「…」之前）：
        // 「搜索选项 ▾」放范围与筛选，「关闭搜索」结束本轮。
        let search_controls: Option<View> = search.and_then(|layout| {
            let menu = self.search_options_menu(&context.sender())?;
            let options: View = if layout.label_options {
                command_bar_tooltip(
                    command_bar_label_button(SEARCH_OPTIONS_LABEL, CommandIcon::SearchOptions, true, true, &tokens)
                        .menu(menu),
                    SEARCH_OPTIONS_LABEL,
                )
            } else {
                command_bar_tooltip(
                    command_button(&tokens)
                        .width(tokens.command_button_width)
                        .automation_name(tr(SEARCH_OPTIONS_LABEL))
                        .content(command_icon(CommandIcon::SearchOptions, true, &tokens))
                        .menu(menu),
                    SEARCH_OPTIONS_LABEL,
                )
            };
            let close: View = if layout.label_close {
                command_bar_label(
                    CLOSE_SEARCH_LABEL,
                    CLOSE_SEARCH_LABEL,
                    CommandIcon::CloseSearch,
                    false,
                    true,
                    &tokens,
                    context.callback(|_: ()| Msg::SearchCancel),
                )
            } else {
                command_bar_icon(
                    CLOSE_SEARCH_LABEL,
                    CLOSE_SEARCH_LABEL,
                    CommandIcon::CloseSearch,
                    true,
                    &tokens,
                    context.callback(|_: ()| Msg::SearchCancel),
                )
            };
            Some(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .vertical_alignment(VerticalAlignment::Center)
                    .spacing(tokens.icon_gap)
                    .children((options, close))
                    .into(),
            )
        });

        let groups = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .spacing(tokens.icon_gap * 1.5)
            .vertical_alignment(VerticalAlignment::Center)
            .horizontal_alignment(HorizontalAlignment::Left);
        // 回收站是上下文命令栏：原生只给「还原」与「清空回收站」，文件管理类命令
        // 仍留在「…」里，能力不丢但不再占据主位。
        let left: View = if self.core.folder_kind() == FolderKind::RecycleBin {
            let restore = context.callback(|_: ()| Msg::RestoreFromRecycle { all: false });
            let empty = context.callback(|_: ()| Msg::EmptyRecycleBin);
            // 没有选中项就没有可还原的：与原生置灰一致。
            let can_restore = !self.core.selection.is_empty();
            match density {
                CommandBarDensity::Full | CommandBarDensity::Icons => {
                    let mut row = vec![
                        command_bar_label(
                            "还原",
                            "还原选定的项目",
                            CommandIcon::Restore,
                            false,
                            can_restore,
                            &tokens,
                            restore,
                        ),
                        command_bar_label(
                            "清空回收站",
                            "清空回收站",
                            CommandIcon::Delete,
                            false,
                            true,
                            &tokens,
                            empty,
                        ),
                        command_bar_separator(&tokens),
                    ];
                    if let Some(search) = search_controls {
                        row.push(search);
                        row.push(command_bar_separator(&tokens));
                    }
                    row.push(more);
                    groups.children(row).into()
                }
                CommandBarDensity::Minimal => {
                    let mut row = vec![
                        command_bar_icon(
                            "还原",
                            "还原选定的项目",
                            CommandIcon::Restore,
                            can_restore,
                            &tokens,
                            restore,
                        ),
                        command_bar_icon(
                            "清空回收站",
                            "清空回收站",
                            CommandIcon::Delete,
                            true,
                            &tokens,
                            empty,
                        ),
                        command_bar_separator(&tokens),
                    ];
                    if let Some(search) = search_controls {
                        row.push(search);
                        row.push(command_bar_separator(&tokens));
                    }
                    row.push(more);
                    groups.children(row).into()
                }
                // 折叠或极窄窗口：只留「展开命令栏（如已折叠）+ …」，
                // 还原 / 清空从「…」菜单进入，与普通目录的收法一致。
                CommandBarDensity::Overflow => {
                    let expand_label = "展开命令栏";
                    let expand_width = command_bar_label_width(expand_label, false, &tokens);
                    let mut controls = Vec::with_capacity(2);
                    if collapsed
                        && available >= expand_width + tokens.command_button_width
                            + tokens.icon_gap * 1.5 + right_width
                    {
                        controls.push(command_bar_label(
                            expand_label,
                            expand_label,
                            CommandIcon::ChevronDown,
                            false,
                            true,
                            &tokens,
                            context.callback(|_: ()| Msg::CommandAreaCollapsed(false)),
                        ));
                    }
                    controls.push(more);
                    groups.children(controls).into()
                }
            }
        } else {
            match density {
                CommandBarDensity::Full => {
                    let mut row = vec![
                        command_bar_label("新建", "新建", CommandIcon::New, true, can_create, &tokens, new_item),
                        command_bar_separator(&tokens),
                        icon_group(&all_icons),
                        command_bar_separator(&tokens),
                        command_bar_label("排序", SORT_TIP, CommandIcon::Sort, true, true, &tokens, sort),
                        command_bar_label("查看", VIEW_TIP, CommandIcon::View, true, true, &tokens, view),
                    ];
                    if home_filter {
                        row.push(command_bar_label(
                            "筛选器",
                            "筛选器",
                            CommandIcon::Filter,
                            true,
                            true,
                            &tokens,
                            filter.clone(),
                        ));
                    }
                    row.push(command_bar_separator(&tokens));
                    if let Some(search) = search_controls {
                        row.push(search);
                        row.push(command_bar_separator(&tokens));
                    }
                    row.push(more);
                    groups.children(row).into()
                }
                // 第二档只收文字：下拉按钮的文案收成图标，四组分隔关系不变。
                CommandBarDensity::Icons => {
                    let mut row = vec![
                        command_bar_icon("新建", "新建", CommandIcon::New, can_create, &tokens, new_item),
                        command_bar_separator(&tokens),
                        icon_group(&all_icons),
                        command_bar_separator(&tokens),
                        command_bar_icon("排序", SORT_TIP, CommandIcon::Sort, true, &tokens, sort),
                        command_bar_icon("查看", VIEW_TIP, CommandIcon::View, true, &tokens, view),
                    ];
                    if home_filter {
                        row.push(command_bar_icon(
                            "筛选器",
                            "筛选器",
                            CommandIcon::Filter,
                            true,
                            &tokens,
                            filter.clone(),
                        ));
                    }
                    row.push(command_bar_separator(&tokens));
                    if let Some(search) = search_controls {
                        row.push(search);
                        row.push(command_bar_separator(&tokens));
                    }
                    row.push(more);
                    groups.children(row).into()
                }
                // 第三档只留「新建 + 剪切 / 复制 / 粘贴 + …」，其余命令进溢出菜单。
                CommandBarDensity::Minimal => {
                    let mut row = vec![
                        command_bar_icon("新建", "新建", CommandIcon::New, can_create, &tokens, new_item),
                        command_bar_separator(&tokens),
                        icon_group(&all_icons[..3]),
                        command_bar_separator(&tokens),
                    ];
                    if let Some(search) = search_controls {
                        row.push(search);
                        row.push(command_bar_separator(&tokens));
                    }
                    row.push(more);
                    groups.children(row).into()
                }
                CommandBarDensity::Overflow => {
                    let expand_label = "展开命令栏";
                    let expand_width = command_bar_label_width(expand_label, false, &tokens);
                    let mut controls = Vec::with_capacity(2);
                    if collapsed
                        && available >= expand_width + tokens.command_button_width
                            + tokens.icon_gap * 1.5 + right_width
                    {
                        controls.push(command_bar_label(
                            expand_label,
                            expand_label,
                            CommandIcon::ChevronDown,
                            false,
                            true,
                            &tokens,
                            context.callback(|_: ()| Msg::CommandAreaCollapsed(false)),
                        ));
                    }
                    controls.push(more);
                    groups.children(controls).into()
                }
            }
        };

        let left = if show_wallpaper {
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .horizontal_alignment(HorizontalAlignment::Left)
                .vertical_alignment(VerticalAlignment::Center)
                .spacing(tokens.icon_gap)
                .children((
                    left,
                    command_bar_label(
                        WALLPAPER_LABEL,
                        "设为桌面背景",
                        CommandIcon::Wallpaper,
                        false,
                        true,
                        &tokens,
                        context.callback(|_: ()| Msg::SetWallpaper),
                    ),
                ))
                .into()
        } else {
            left
        };
        let mut controls = vec![left];
        if primary_width > 0.0 {
            let (label, icon, invoke) = primary;
            let tip = if details_active { DETAILS_TIP } else { PREVIEW_TIP };
            let button = if primary_has_label {
                command_bar_label(label, tip, icon, false, true, &tokens, invoke)
            } else {
                command_bar_icon(label, tip, icon, true, &tokens, invoke)
            };
            controls.push(
                StackPanel::new()
                    .grid_column(1)
                    .orientation(Orientation::Horizontal)
                    .spacing(tokens.icon_gap)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((button,))
                    .into(),
            );
        }

        Border::new()
            .grid_row(row)
            .height(self.command_area_height())
            // 命令栏在原生里是纯白（截图 112..168 逐行都是 #FFFFFF），
            // 不是地址栏那条 Mica 灰；用 list 而不是 window。
            .background(color(tokens.palette.list))
            .border_brush(color(tokens.palette.divider))
            .border_thickness(Thickness::new(0.0, 0.0, 0.0, tokens.hairline_width))
            .padding(Thickness::new(tokens.icon_gap, 0.0, tokens.icon_gap, 0.0))
            .content(
                Grid::new()
                    .columns([GridLength::STAR, GridLength::Pixel(right_width)])
                    .children(controls),
            )
            .into()
    }
    /// 主页专属的「筛选器」是否出现在命令栏。
    ///
    /// 原生只在 Win11 主页显示；进入搜索结果后由「搜索选项」接管筛选，不再重复。
    pub(in crate::explorer) fn shows_home_type_filter(&self) -> bool {
        self.theme.family().is_win11() && self.is_home() && !self.core.is_searching()
    }

    pub(in crate::explorer) fn command_bar_layout(&self) -> CommandBarLayout {
        let tokens = self.theme.tokens;
        let home_filter = self.shows_home_type_filter();
        let available = (self.viewport_width - tokens.icon_gap * 2.0).max(0.0);
        // 折叠后命令栏只剩「展开 + …」，搜索按钮也一并收进溢出菜单。
        let search = if self.core.is_searching() && !self.command_area_collapsed {
            search_controls_layout(available, &tokens)
        } else {
            None
        };
        let search_budget = search.map_or(0.0, |search| search.width + tokens.icon_gap);
        let density = if self.command_area_collapsed {
            CommandBarDensity::Overflow
        } else {
            CommandBarDensity::for_width(self.viewport_width - search_budget, home_filter, &tokens)
        };
        let left_width = command_bar_left_width(density, home_filter, &tokens) + search_budget;
        let details_active = self.core.settings.details_pane && !self.preview.visible;
        let label = if details_active { "详细信息" } else { "预览" };
        let label_width = command_bar_label_width(label, false, &tokens);
        let primary_has_label =
            density.preview_has_label() && available >= left_width + label_width;
        let primary_width = if primary_has_label {
            label_width
        } else {
            density
                .preview_width(available - search_budget, home_filter, &tokens)
                .min(tokens.command_button_width)
        };
        let right_width = primary_width;
        let wallpaper_available = self.core.single_selected().is_some_and(|entry| {
            entry.id.as_path().is_some()
                && preview::kind_for(&entry.name, entry.is_dir) == PreviewKind::Image
        });
        let wallpaper_width = command_bar_label_width(WALLPAPER_LABEL, false, &tokens);
        let show_wallpaper = wallpaper_available
            && density == CommandBarDensity::Full
            && available >= left_width + tokens.icon_gap + wallpaper_width + right_width;

        CommandBarLayout {
            density,
            available,
            details_active,
            primary_has_label,
            primary_width,
            right_width,
            show_wallpaper,
            wallpaper_in_more: wallpaper_available && !show_wallpaper,
            home_filter,
            search,
        }
    }
}
