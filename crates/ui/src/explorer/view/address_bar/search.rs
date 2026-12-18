use super::*;

impl ExplorerView {
    /// 搜索框位于地址栏右侧。Win10 的范围和筛选通过搜索功能区操作。
    ///
    /// 与地址栏不同，它**始终**可编辑（原生也是）——不需要先点一下进入编辑态。
    /// `TextBox` 自己没有键盘事件接口，所以外面包一层 `Border` 接 Esc：
    /// 预览键事件是隧道式的，祖先先于 `TextBox` 收到。
    pub(in crate::explorer) fn search_box(&self, context: &mut ViewContext<Self>, width: f64) -> View {
        let tokens = self.theme.tokens;
        let draft = self
            .search
            .as_ref()
            .map(|state| state.draft.as_str())
            .unwrap_or_default();
        let scope = self
            .search
            .as_ref()
            .map(|state| state.scope)
            .unwrap_or_else(|| self.default_search_scope());
        let sender = context.sender();
        let tab = self.core.tabs.active_id();
        let on_text = sender
            .clone()
            .callback(move |text: Rc<str>| Msg::SearchDraft {
                tab: tab.clone(),
                text: text.to_string(),
            });
        let keys = sender.clone();
        let on_key = RoutedCallback::new(move |info: KeyEventInfo| match info.key {
            VirtualKey::ESCAPE => {
                let _ = keys.send(Msg::SearchCancel);
                true
            }
            VirtualKey::ENTER => {
                let _ = keys.send(Msg::SearchSubmit);
                true
            }
            _ => false,
        });
        let focused = sender
            .clone()
            .callback(|_info: FocusEventInfo| Msg::SearchFocus(true));
        let blurred = sender
            .clone()
            .callback(|_info: FocusEventInfo| Msg::SearchFocus(false));
        // Win10 的搜索框较窄，输入框本身的左边距足够。
        let left_padding = if tokens.family.is_win11() {
            tokens.icon_gap
        } else {
            0.0
        };
        let search_icon_size = if tokens.family.is_win11() {
            tokens.font_size_ui + 2.0
        } else {
            tokens.address_icon_size
        };
        let text_width_without_icon = width
            - left_padding
            - tokens.icon_gap
            - tokens.hairline_width * 2.0
            - tokens.search_text_horizontal_padding
            // WinUI 自绘占位文字，给字号估算和字体替换预留少量空间。
            - tokens.search_placeholder_font_size / 2.0;
        let magnifier_width = search_icon_size + tokens.icon_gap;
        let show_magnifier = text_width_without_icon
            >= magnifier_width + estimate_text_width("搜索", tokens.search_placeholder_font_size);
        let magnifier_width = if show_magnifier {
            magnifier_width
        } else {
            0.0
        };
        let placeholder = search_placeholder(
            scope,
            &self.search_in_title(),
            text_width_without_icon - magnifier_width,
            tokens.search_placeholder_font_size,
        );
        let transparent = color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0));
        let editor = TextBox::new()
            .text(draft)
            .automation_name(tr("搜索"))
            .automation_help_text(if tokens.family.is_win11() {
                tr("在命令栏的「搜索选项」里选择搜索范围、显示选项和筛选条件。")
            } else {
                tr("在搜索功能区选择范围、显示选项和筛选条件。")
            })
            .placeholder_text(&placeholder)
            .accepts_return(false)
            .min_width(0.0)
            .min_height(0.0)
            .height(tokens.rename_edit_height)
            .vertical_alignment(VerticalAlignment::Center)
            .border_thickness(Thickness::uniform(0.0))
            .background(transparent)
            .resource_overrides(cabin_ui_kit::text_box_overrides(&tokens))
            .element_ref(&self.search_editor)
            .on_text_changed(on_text);
        let mut columns = vec![GridLength::STAR];
        let mut children: Vec<View> = vec![editor.into()];
        if show_magnifier {
            let column = columns.len() as i32;
            columns.push(GridLength::Pixel(magnifier_width));
            children.push(
                Border::new()
                    .grid_column(column)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(icon_clickable(
                        "开始搜索",
                        &self.theme.glyph(IconRef::Search).to_string(),
                        search_icon_size,
                        tokens.palette.text_secondary,
                        true,
                        magnifier_width,
                        sender.callback(|_: PointerEventInfo| Msg::SearchSubmit),
                        &tokens,
                    ))
                    .into(),
            );
        }

        self.address_field(self.search_focused)
            .padding(Thickness::new(left_padding, 0.0, tokens.icon_gap, 0.0))
            .on_preview_key_down(on_key)
            .on_got_focus(focused)
            .on_lost_focus(blurred)
            .content(Grid::new().columns(columns).children(children))
            .into()
    }
    /// 只读态：路径分量逐段可点。虚拟位置没有文件系统路径，回退成单段标题。
    pub(in crate::explorer) fn breadcrumb_trail(&self, context: &mut ViewContext<Self>, width: f64) -> View {
        let tokens = self.theme.tokens;
        let sender = context.sender();
        let on_blank_press = Callback::new(move |info: PointerEventInfo| {
            // 中键消息会从面包屑冒泡，不能同时把源标签地址栏切成编辑态。
            if !info.is_middle_button_pressed {
                let _ = sender.send(Msg::AddressBarPressed {
                    window_x: info.window_x,
                    window_y: info.window_y,
                });
            }
        });
        // 透明背景让 ScrollViewer 的空白处也能接到点击。祖先下拉在此命中区之外。
        let edit_hit_area = Border::new()
            .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
            .on_pointer_pressed(on_blank_press);
        if self.core.is_searching() {
            let title = self.search_in_title();
            return edit_hit_area
                .padding(Thickness::xy(tokens.icon_gap, 0.0))
                .content(
                    TextBlock::new()
                        .text(tr_args("“{title}”中的搜索结果", &[("title", &title)]))
                        .font_size(tokens.address_font_size)
                        .foreground(color(tokens.palette.text_primary))
                        .text_trimming(TextTrimming::CharacterEllipsis)
                        .max_lines(1)
                        .vertical_alignment(VerticalAlignment::Center),
                )
                .into();
        }
        let Some(path) = self.current_path() else {
            // 虚拟位置用加载任务沿 Shell 父 PIDL 算好的面包屑；拿不到就退回标题。
            let trail = if self.virtual_crumbs.is_empty() {
                TextBlock::new()
                    .text(self.current_title())
                    .font_size(tokens.address_font_size)
                    .foreground(color(tokens.palette.text_secondary))
                    .vertical_alignment(VerticalAlignment::Center)
                    .into()
            } else {
                self.virtual_crumb_trail(context)
            };
            return edit_hit_area.content(trail).into();
        };

        let mut crumbs = breadcrumb::breadcrumbs(&path);
        if breadcrumb::is_wsl_path(&path) {
            // 面包屑目标统一挂在已解析的根下：`\\wsl$\Ubuntu` 这类老别名也点得回
            // 发行版列表（根是 `self.wsl.root`，与导航窗格「Linux」行同一个位置）。
            if let Some(root) = self.wsl.root.as_deref() {
                retarget_wsl_crumbs(&mut crumbs, root);
            }
        }
        if let Some(root) = crumbs.first_mut().filter(|_| tokens.family.is_win11()) {
            let drive = self.drives.iter().find(|drive| same_path(&root.path, &drive.path));
            if let Some(drive) = drive {
                root.label = self.this_pc_drive_label(drive);
            }
        }
        // 原生面包屑从「此电脑」起，盘符是第二段（`此电脑 › 本地磁盘 (C:) › Users`）。
        // UNC 的根在原生里挂在「网络」下，这里不补：Cabin 把「网络」当顶层位置。
        let mut trail: Vec<TrailCrumb> = Vec::with_capacity(crumbs.len() + 1);
        if is_drive_path(&path) {
            trail.push(TrailCrumb {
                label: tr("此电脑").to_string(),
                target: TrailTarget::ThisPc,
            });
        }
        trail.extend(crumbs.into_iter().map(|crumb| TrailCrumb {
            label: crumb.label,
            target: TrailTarget::Path(crumb.path),
        }));
        let budget = (width - tokens.icon_gap * 2.0).max(0.0);
        let first_visible = if tokens.family.is_win11() {
            first_visible_crumb(&trail, budget, &tokens)
        } else {
            0
        };
        let overflow_width = if first_visible > 0 {
            tokens.address_arrow_size
        } else {
            0.0
        };
        let label_width = (budget - overflow_width
            - tokens.address_crumb_chevron_width - tokens.icon_gap * 2.0).max(0.0);
        let mut items: Vec<View> = Vec::with_capacity(trail.len() * 2);
        for (offset, crumb) in trail[first_visible..].iter().enumerate() {
            let on_press = context.sender().callback({
                let target = crumb.target.clone();
                let title = crumb.label.clone();
                move |info: PointerEventInfo| match &target {
                    // 「此电脑」是命名空间节点，走虚拟位置的打开通路（同样写后退历史）。
                    // 坐标要带回去：不然点击冒泡到空白区，会顺带把地址栏切成编辑态。
                    TrailTarget::ThisPc => {
                        if info.is_middle_button_pressed {
                            Msg::OpenLocationInBackgroundTab {
                                location: EntryId::ThisPc,
                                title: title.clone(),
                            }
                        } else {
                            Msg::CrumbEntry {
                                target: EntryId::ThisPc,
                                window_x: info.window_x,
                                window_y: info.window_y,
                            }
                        }
                    }
                    TrailTarget::Path(path) => {
                        if info.is_middle_button_pressed {
                            Msg::OpenLocationInBackgroundTab {
                                location: EntryId::from_path(Arc::from(path.as_path())),
                                title: title.clone(),
                            }
                        } else {
                            Msg::CrumbPressed {
                                target: path.clone(),
                                window_x: info.window_x,
                                window_y: info.window_y,
                            }
                        }
                    }
                }
            });
            let mut cell = Border::new()
                .padding(Thickness::xy(tokens.icon_gap, 0.0))
                .vertical_alignment(VerticalAlignment::Center)
                // 面包屑的每一段是一个按钮，名称就是段上的文字（盘符 / 目录名）。
                .automation_name(crumb.label.clone())
                .automation_help_text(tr("转到此位置"))
                .on_pointer_pressed(on_press);
            // 面包屑段也是拖放目标（原生行为）：把文件拖到上级目录名上就送到那里。
            // 走与行 / 导航项同一条 `FilesDropped` 通路，冲突预检与撤销都复用。
            // 「此电脑」没有文件系统落点，不做目标。
            if let TrailTarget::Path(path) = &crumb.target {
                let on_drop = context.sender().callback({
                    let target = EntryId::from_path(Arc::from(path.as_path()));
                    move |data: DroppedData| Msg::FilesDropped {
                        target: Some(target.clone()),
                        data,
                    }
                });
                cell = cell
                    .drop_policy(drop_policy(Some(path)))
                    .on_drop(on_drop);
            }
            let mut label = TextBlock::new()
                .text(&crumb.label)
                .font_size(tokens.address_font_size)
                .foreground(color(tokens.palette.text_primary));
            if tokens.family.is_win11() {
                // 单个超长目录名也要给编辑区留出空白。
                label = label
                    .max_width(label_width)
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(1);
            }
            items.push(cell.content(label).into());
            // 下拉挂的是「下一段」：在「此电脑」上列出驱动器，在目录上列出子目录。
            let child = trail
                .get(first_visible + offset + 1)
                .map(TrailCrumb::entry);
            items.push(self.crumb_folder_button(crumb.entry(), child, &crumb.label, context));
        }

        let scroller = crumb_scroller(items);
        if first_visible == 0 {
            return edit_hit_area.content(scroller).into();
        }

        let hidden = &trail[..first_visible];
        let targets: Vec<TrailTarget> = hidden.iter().map(|crumb| crumb.target.clone()).collect();
        let sender = context.sender();
        let menu = Menu::new(
            hidden
                .iter()
                .enumerate()
                .map(|(index, crumb)| MenuItem::item(index.to_string(), crumb.label.as_str())),
            move |key: Key| {
                if let Some(target) = key
                    .as_str()
                    .and_then(|index| index.parse::<usize>().ok())
                    .and_then(|index| targets.get(index))
                {
                    let _ = sender.send(match target {
                        TrailTarget::ThisPc => Msg::OpenLocation(EntryId::ThisPc),
                        TrailTarget::Path(path) => Msg::Navigate(path.clone()),
                    });
                }
            },
        );
        Grid::new()
            .columns([GridLength::Pixel(overflow_width), GridLength::STAR])
            .children((
                command_button(&tokens)
                    .automation_name(tr("上级路径"))
                    .width(overflow_width)
                    .vertical_alignment(VerticalAlignment::Center)
                    .content(cabin_ui_kit::command_icon(
                        cabin_ui_kit::CommandIcon::More,
                        true,
                        &tokens,
                    ))
                    .menu(menu)
                    .tooltip(tr("上级路径")),
                edit_hit_area.grid_column(1).content(scroller),
            ))
            .into()
    }
}
