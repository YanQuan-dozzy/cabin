use super::*;

impl ExplorerView {
    /// 「显示所有文件夹」的桌面镜像：桌面本身 + 桌面上除锚点以外的每一项。
    ///
    /// 顺序沿用 Shell 给出的顺序（原生也是桌面命名空间的顺序）。真实目录走
    /// [`Self::nav_tree_row`]，因此能像其它节点一样展开；命名空间项（控制面板、回收站、
    /// 库、网络位置）没有本地路径，只画一行、点击经 Shell 解析后导航。
    pub(in crate::explorer) fn nav_desktop_mirror(
        &self,
        context: &mut ViewContext<Self>,
        rows: &mut NavRows,
        section_indent: f64,
    ) {
        let tokens = self.theme.tokens;
        let address = self.virtual_address.as_deref();
        self.push_nav_item(
            context,
            rows,
            DESKTOP_KEY.to_string(),
            0,
            NavItem {
                label: tr("桌面"),
                path: None,
                icon_key: DESKTOP_KEY,
                indent: section_indent,
                selected: address.is_some_and(|text| text.eq_ignore_ascii_case("shell:Desktop")),
                pinned: false,
                // 子项始终列在下面（原生展开桌面时也是这样），这里不再单画箭头。
                chevron: None,
                expandable: false,
                namespace: Some("shell:Desktop".to_string()),
            },
        );
        for place in cabin_core::ports::desktop_extras(&self.desktop_places) {
            // 「显示所有文件夹」镜像里同样去掉云存储入口。
            if self.cloud_hidden(place.cloud) {
                continue;
            }
            let key = Self::desktop_place_key(place);
            if key.is_empty() {
                continue;
            }
            match place.path.as_deref() {
                Some(path) => {
                    self.nav_tree_row(context, rows, &place.name, path, 1, NavBranch::Desktop(&key), true);
                }
                None => {
                    let namespace = place.namespace.as_deref().unwrap_or_default();
                    // 桌面镜像里的「库」和固定行一样可展开：子项问的是同一份
                    // `IShellLibrary` 清单，展开态也共用 `nav_libraries_expanded`。
                    let libraries = libraries_namespace(namespace);
                    let expanded = libraries && self.nav_libraries_expanded;
                    self.push_nav_item(
                        context,
                        rows,
                        key.clone(),
                        1,
                        NavItem {
                            label: &place.name,
                            path: None,
                            icon_key: &key,
                            indent: tokens.nav_indent + tokens.nav_child_indent,
                            selected: address.is_some_and(|text| text.eq_ignore_ascii_case(namespace)),
                            pinned: false,
                            chevron: libraries.then_some(expanded),
                            expandable: libraries,
                            namespace: Some(namespace.to_string()),
                        },
                    );
                    if expanded {
                        for (name, path) in library_child_rows(&self.library_places) {
                            self.nav_tree_row(context, rows, name, path, 2, NavBranch::Libraries, true);
                        }
                    }
                }
            }
        }
    }

    pub(in crate::explorer) fn nav_onedrive(&self, context: &mut ViewContext<Self>, rows: &mut NavRows) {
        // 这一组整块就是 OneDrive 同步根（来自注册表账户）：开关打开时整块不画。
        if self.core.settings.hide_cloud_locations {
            return;
        }
        for path in &self.onedrive_roots {
            let root = Self::nav_key(path);
            let label = path.file_name().unwrap_or_default().to_string_lossy();
            let label = if label.to_ascii_lowercase().starts_with("onedrive") {
                label.into_owned()
            } else {
                format!("OneDrive - {label}")
            };
            self.nav_tree_row(context, rows, &label, path, 0, NavBranch::OneDrive(&root), true);
        }
    }

    pub(in crate::explorer) fn push_nav_item(
        &self,
        context: &ViewContext<Self>,
        rows: &mut NavRows,
        key: String,
        depth: usize,
        item: NavItem<'_>,
    ) {
        // Shell 位置可能通过多个显示名称指到同一目录，仍为每个实际绘制的行保留唯一键。
        let key = if rows.visible_refs.contains_key(&key) {
            (2..)
                .map(|occurrence| format!("{key}|{occurrence}"))
                .find(|candidate| !rows.visible_refs.contains_key(candidate))
                .unwrap_or(key)
        } else {
            key
        };
        let target = if item.icon_key == HOME_KEY {
            // 导航树的首项始终存在，F6 可以进入主页或快速访问。
            self.focus_area.navigation.clone()
        } else {
            // 保留展开前后同一个可见节点的引用，异步插入兄弟行时焦点仍留在原处。
            let target = rows.previous_refs.remove(&key).unwrap_or_default();
            rows.visible_refs.insert(key.clone(), target.clone());
            target
        };
        let mut focus = rows.focus.borrow_mut();
        let index = focus.len();
        focus.push(NavFocusRow { depth, target });
        drop(focus);
        let view = self.nav_item_view(context, item, rows, index);
        rows.views.push(keyed(key, view));
    }

    /// 一行导航项：图标 + 文字 +（快速访问项的）图钉。
    pub(in crate::explorer) fn nav_item_view(
        &self,
        context: &ViewContext<Self>,
        item: NavItem<'_>,
        rows: &NavRows,
        index: usize,
    ) -> View {
        let focus_rows = &rows.focus;
        let tokens = &self.theme.tokens;
        let NavItem {
            label,
            path,
            icon_key,
            indent,
            selected,
            pinned,
            chevron,
            expandable,
            namespace,
        } = item;
        // 固定折叠的行只画箭头，不响应展开：点击、键盘与弹簧文件夹都当叶节点处理。
        let toggle = if expandable { chevron } else { None };
        let home = icon_key == HOME_KEY;
        let gallery = icon_key == GALLERY_KEY;
        let network = icon_key == NETWORK_KEY;
        // 「Linux」节点有路径（能选中、能导航），但子项来自发行版快照而不是惰性目录枚举，
        // 展开 / 折叠必须发 `NavToggleWsl`，走 `NavToggle(path)` 会去读一个读不了的目录。
        let wsl = icon_key == LINUX_KEY;
        // 「库」节点的子项来自 Shell 的 `IShellLibrary`，展开 / 折叠走 `NavToggleLibraries`。
        // 按命名空间认而不是按图标键认：桌面镜像里这一行的键是 `desktop:{GUID}`。
        let libraries = namespace.as_deref().is_some_and(libraries_namespace);
        // 展示、提示与无障碍名称统一用译文；行键 / 路径仍是原文与真实路径。
        let shown = tr(label);
        let fluent = tokens.family.is_win11();
        let drop_hovered = self.nav_drop_hover.as_deref() == Some(icon_key);
        let (background, hover) = nav_row_background(tokens, selected, drop_hovered);
        let selected_high_contrast = selected && tokens.high_contrast;
        let label_color = if selected_high_contrast {
            tokens.palette.text_on_accent
        } else {
            tokens.palette.text_primary
        };
        let detail_color = if selected_high_contrast {
            tokens.palette.text_on_accent
        } else {
            tokens.palette.text_secondary
        };
        let metrics = nav_row_layout(tokens, rows.pane_width, indent, pinned);
        // 命中区和渲染都用压缩后的缩进，窄窗下单击名称仍然打开目录。
        let chevron_zone = metrics.left + tokens.nav_chevron_size
            + if fluent { tokens.hairline_width } else { 0.0 };

        let sender = context.sender();
        let home_title = self.home_label().to_string();
        let on_press = match path {
            Some(target) => {
                let target = target.to_path_buf();
                let title = shown.to_string();
                sender.clone().callback(move |info: PointerEventInfo| {
                    if info.is_right_button_pressed {
                        Msg::NavContext(Some(target.clone()))
                    } else if info.is_middle_button_pressed {
                        // 原生 Win11：中键点导航窗格里的文件夹，在新标签中打开。
                        Msg::OpenLocationInBackgroundTab {
                            location: EntryId::from_path(Arc::from(target.as_path())),
                            title: title.clone(),
                        }
                    } else if toggle.is_some() && info.x < chevron_zone {
                        if wsl { Msg::NavToggleWsl } else { Msg::NavToggle(target.clone()) }
                    } else {
                        Msg::Navigate(target.clone())
                    }
                })
            }
            None => match namespace.clone() {
                Some(namespace) => sender.clone().callback(move |info: PointerEventInfo| {
                    if info.is_right_button_pressed && network {
                        Msg::NavNetworkContext { extended: info.modifiers.contains(InputModifiers::SHIFT) }
                    } else if info.is_right_button_pressed {
                        Msg::NavContext(None)
                    } else if info.is_middle_button_pressed {
                        // 命名空间要先经 Shell 解析成 PIDL，当前没有后台标签通路；
                        // 显式吞掉，避免中键把当前页导航走。
                        Msg::Noop
                    } else if network && toggle.is_some() && info.x < chevron_zone {
                        Msg::NavToggleNetwork
                    } else if libraries && toggle.is_some() && info.x < chevron_zone {
                        Msg::NavToggleLibraries
                    } else {
                        Msg::OpenNamespace(namespace.clone())
                    }
                }),
                None if home => sender.clone().callback(move |info: PointerEventInfo| {
                    if info.is_right_button_pressed {
                        Msg::NavContext(None)
                    } else if info.is_middle_button_pressed {
                        Msg::OpenLocationInBackgroundTab {
                            location: EntryId::Home,
                            title: home_title.clone(),
                        }
                    } else if toggle.is_some() && info.x < chevron_zone {
                        Msg::NavToggleHome
                    } else {
                        Msg::OpenLocation(EntryId::Home)
                    }
                }),
                // 「图库」没有右键菜单（原生这里也没有可复用项），中键开后台标签。
                None if gallery => sender.clone().callback(move |info: PointerEventInfo| {
                    if info.is_right_button_pressed {
                        Msg::Noop
                    } else if info.is_middle_button_pressed {
                        Msg::OpenLocationInBackgroundTab {
                            location: EntryId::Gallery,
                            title: tr("图库").to_string(),
                        }
                    } else {
                        Msg::OpenLocation(EntryId::Gallery)
                    }
                }),
                None => sender.clone().callback(move |info: PointerEventInfo| {
                    if info.is_right_button_pressed {
                        Msg::NavThisPcContext
                    } else if info.is_middle_button_pressed {
                        Msg::OpenLocationInBackgroundTab {
                            location: EntryId::ThisPc,
                            title: tr("此电脑").to_string(),
                        }
                    } else if toggle.is_some() && info.x < chevron_zone {
                        Msg::NavToggleThisPc
                    } else {
                        Msg::ThisPc
                    }
                }),
            },
        };
        let on_key = RoutedCallback::new({
            let sender = sender.clone();
            let target = path.map(Path::to_path_buf);
            let namespace = namespace.clone();
            let focus_rows = Rc::clone(focus_rows);
            move |info: KeyEventInfo| {
                // 属性归焦点行所有，即使右边仍停在另一个文件夹。
                if info.key == VirtualKey::ENTER && info.modifiers == InputModifiers::ALT {
                    if info.status.was_down {
                        return true;
                    }
                    if network {
                        let _ = sender.send(Msg::SystemTask(SystemTask::NetworkSharingCenter));
                        return true;
                    }
                    let Some(target) = target.as_deref() else {
                        return false;
                    };
                    let _ = sender.send(Msg::NavProperties(target.to_path_buf()));
                    return true;
                }
                // 原生导航窗格：Shift+F10 / 菜单键弹出与右键相同的菜单。
                // 根节点把这两个键留给导航项处理（`file_pane_action_shortcut`），
                // 所以这里必须自己接，否则焦点在导航树上时菜单键没有任何反应。
                let menu_key = info.key == VK_APPS
                    || (info.key == VK_F10 && info.modifiers == InputModifiers::SHIFT);
                if menu_key {
                    if info.status.was_down {
                        return true;
                    }
                    if network {
                        let _ = sender.send(Msg::NavNetworkContext { extended: false });
                        return true;
                    }
                    // 图库没有可复用的导航菜单。
                    if gallery {
                        return true;
                    }
                    let message = match nav_menu_target(
                        target.as_deref(),
                        namespace.is_some(),
                        home,
                    ) {
                        NavMenuTarget::Folder(path) => Msg::NavContext(Some(path.to_path_buf())),
                        NavMenuTarget::ThisPc => Msg::NavThisPcContext,
                        NavMenuTarget::None => return false,
                    };
                    let _ = sender.send(message);
                    return true;
                }
                if info.modifiers != InputModifiers::NONE {
                    return false;
                }
                match info.key {
                    VirtualKey::ENTER | VirtualKey::SPACE => {
                        if !info.status.was_down {
                            let message = match (&target, namespace.as_deref()) {
                                (Some(target), _) => Msg::Navigate(target.clone()),
                                (None, Some(namespace)) => Msg::OpenNamespace(namespace.to_string()),
                                (None, None) if home => Msg::OpenLocation(EntryId::Home),
                                (None, None) if gallery => Msg::OpenLocation(EntryId::Gallery),
                                (None, None) => Msg::ThisPc,
                            };
                            let _ = sender.send(message);
                        }
                    }
                    VirtualKey::UP | VirtualKey::DOWN | VirtualKey::LEFT | VirtualKey::RIGHT
                    | VirtualKey::HOME | VirtualKey::END
                    | VK_NUMPAD_ADD | VK_NUMPAD_SUBTRACT => {
                        let rows = focus_rows.borrow();
                        match nav_key_action(&rows, index, toggle, info.key) {
                            Some(NavKeyAction::Focus(next)) => {
                                let target = rows[next].target.clone();
                                drop(rows);
                                let _ = target.request_keyboard_focus();
                            }
                            Some(NavKeyAction::Toggle) if !info.status.was_down => {
                                drop(rows);
                                // 展开状态更新前，按住方向键也只投递一次反转。
                                let message = match &target {
                                    Some(_) if wsl => Msg::NavToggleWsl,
                                    Some(path) => Msg::NavToggle(path.clone()),
                                    None if libraries => Msg::NavToggleLibraries,
                                    None if network => Msg::NavToggleNetwork,
                                    None if home => Msg::NavToggleHome,
                                    None => Msg::NavToggleThisPc,
                                };
                                let _ = sender.send(message);
                            }
                            Some(NavKeyAction::Toggle) | None => {}
                        }
                    }
                    _ => return false,
                }
                true
            }
        });
        // Win11 主页用线框字形；经典快速访问用 Shell 的蓝色星标。
        let bitmap = self.nav_icons.get(icon_key).filter(|_| !home || (!fluent && !tokens.high_contrast));
        let icon: View = match bitmap {
            None if home => FontIcon::new()
                .glyph(self.theme.glyph(if fluent { IconRef::Home } else { IconRef::FavoriteStar }).to_string())
                .font_size(tokens.nav_icon_size)
                .foreground(color(label_color))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            Some(png) => Image::new()
                .source_data(EncodedImage::new(Arc::clone(png)))
                .width(tokens.nav_icon_size)
                .height(tokens.nav_icon_size)
                .stretch(Stretch::Uniform)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            None if gallery || network || path.and_then(Path::to_str)
                .and_then(cabin_shell_win::unc_server_root).is_some() => FontIcon::new()
                .glyph(self.theme.glyph(if gallery { IconRef::Gallery } else { IconRef::Network }).to_string())
                .font_size(tokens.nav_icon_size)
                .foreground(color(label_color))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            // 文件夹占位和 Shell 位图共用固定图标列，位图到达时标签不会跳动。
            None => cabin_ui_kit::folder_placeholder(
                tokens.nav_icon_size,
                if selected_high_contrast {
                    label_color
                } else {
                    tokens.palette.folder_icon
                },
            ),
        };

        let arrow: View = match chevron {
            Some(expanded) => FontIcon::new()
                .glyph(
                    self.theme
                        .glyph(if expanded {
                            IconRef::ChevronDown
                        } else {
                            IconRef::ChevronRight
                        })
                        .to_string(),
                )
                .font_size(tokens.nav_icon_size / 2.0)
                .foreground(color(detail_color))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            None => Border::new().into(),
        };

        let mut cells: Vec<View> = vec![
            Border::new()
                .grid_column(0)
                .width(tokens.nav_chevron_size)
                .content(arrow)
                .into(),
            Border::new().grid_column(1).content(icon).into(),
            Border::new()
                .grid_column(2)
                .padding(Thickness::new(metrics.gap, 0.0, 0.0, 0.0))
                .content(
                    nav_display_label(shown, color(label_color), tokens, metrics.label_width)
                        .tooltip(shown),
                )
                .into(),
        ];
        if pinned {
            cells.push(
                FontIcon::new()
                    .glyph(self.theme.glyph(IconRef::Pin).to_string())
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(if selected_high_contrast {
                        tokens.palette.text_on_accent
                    } else {
                        tokens.palette.placeholder
                    }))
                    .grid_column(3)
                    .margin(Thickness::new(metrics.end, 0.0, 0.0, 0.0))
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
            );
        }

        let layout = Grid::new()
            .columns([
                GridLength::Pixel(tokens.nav_chevron_size),
                GridLength::Pixel(tokens.nav_icon_size),
                GridLength::STAR,
                GridLength::Pixel(metrics.pin),
            ])
            .margin(Thickness::new(metrics.left, 0.0, metrics.end, 0.0))
            .children(cells);
        let content: View = if fluent && selected {
            // 选中标记占据行的左边缘，始终与目录深度无关。
            Grid::new()
                .children((
                    Border::new()
                        .width(tokens.hairline_width * 2.0)
                        .height(tokens.nav_icon_size)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .vertical_alignment(VerticalAlignment::Center)
                        .background(color(if selected_high_contrast {
                            tokens.palette.text_on_accent
                        } else {
                            tokens.palette.focus
                        })),
                    layout,
                ))
                .into()
        } else {
            layout.into()
        };
        let row = if tokens.nav_wrap_labels {
            Border::new()
                .min_height(tokens.nav_row_height)
                .padding(Thickness::xy(0.0, metrics.gap))
        } else {
            Border::new().height(tokens.nav_row_height)
        };
        let row = row
            .automation_name(nav_automation_name(shown, pinned))
            .is_tab_stop(true)
            .use_system_focus_visuals(true)
            .allow_focus_on_interaction(true)
            .hover_background(background, hover)
            .corner_radius(CornerRadius::uniform(tokens.corner_radius))
            .border_brush(color(if drop_hovered {
                tokens.palette.accent
            } else {
                cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
            }))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .on_pointer_pressed(on_press)
            .on_preview_key_down(on_key)
            .element_ref(&focus_rows.borrow()[index].target)
            .content(content);

        if home {
            return row
                .drop_policy(DragDropPolicy::new().storage_items(DragDropAction::new(DragDropOperation::Copy)))
                .on_drop(context.sender().callback(Msg::PinDropped))
                .into();
        }
        // 「Linux」节点只是发行版列表的容器：根 `\\wsl.localhost` 不是可写入的目录，
        // 拖上去既落不了盘，悬停展开也走不通（它的子项来自快照，不来自目录枚举）。
        if wsl {
            return row.into();
        }
        // 其余虚拟节点没有可写的目录目标。
        let Some(target) = path else {
            return row.into();
        };
        let policy = drop_policy(Some(target));
        let drag_path = target.to_path_buf();
        let target = EntryId::from_path(Arc::from(target));
        let on_drop = context.sender().callback(move |data: DroppedData| {
            Msg::FilesDropped {
                target: Some(target.clone()),
                data,
            }
        });
        // 拖动经过时给目标行加强调色边框（与列表里的目录行、此电脑格子一致）。
        // 折叠的节点同时启动"弹簧文件夹"计时：悬停约一秒后自动展开。
        // 固定折叠的行没有可展开的子树，不参与弹簧展开。
        let drag_key = icon_key.to_string();
        let collapsed = toggle == Some(false);
        let on_drag_enter = context.sender().callback(move |kind: DragKind| Msg::NavDragOver {
            key: drag_key.clone(),
            path: Some(drag_path.clone()),
            collapsed,
            inside: kind == DragKind::StorageItems,
        });
        let drag_key = icon_key.to_string();
        let on_drag_leave = context.sender().callback(move |_: ()| Msg::NavDragOver {
            key: drag_key.clone(),
            path: None,
            collapsed: false,
            inside: false,
        });
        row.drop_policy(policy)
            .on_drop(on_drop)
            .on_drag_enter(on_drag_enter)
            .on_drag_leave(on_drag_leave)
            .into()
    }
}
