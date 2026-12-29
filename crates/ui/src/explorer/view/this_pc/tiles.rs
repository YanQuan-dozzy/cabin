use super::*;

/// 只有键盘导航落到格子上的焦点才触发选中。
///
/// 鼠标按下时 WinUI 的 `AllowFocusOnInteraction` 会把焦点落到容器里第一个可聚焦格子
/// 而不是被点的那个；如果连这种焦点也当成选中，单击磁盘会先选中首项（Win10 上是
/// 「3D 对象」）并清掉双击计时，双击要按三次才进得去。
pub(in crate::explorer) fn this_pc_focus_selects(state: ElementFocusState) -> bool {
    state == ElementFocusState::Keyboard
}

impl ExplorerView {
    pub(in crate::explorer) fn this_pc_focus_targets(&self, ids: &[EntryId]) -> Vec<(EntryId, ElementRef<Border>)> {
        let mut rows = self.focus_area.this_pc_rows.borrow_mut();
        rows.retain(|id, _| ids.contains(id));
        *self.focus_area.this_pc_first.borrow_mut() = ids.first().cloned();
        ids.iter().map(|id| (id.clone(), rows.entry(id.clone()).or_default().clone())).collect()
    }

    pub(in crate::explorer) fn this_pc_keys(
        &self,
        context: &ViewContext<Self>,
        row_lengths: Vec<usize>,
        targets: Vec<(EntryId, ElementRef<Border>)>,
    ) -> RoutedCallback<KeyEventInfo> {
        let selected = self.this_pc_selected.clone();
        let focused = Rc::clone(&self.focus_area.this_pc_focused);
        let sender = context.sender();
        let interactive = self.dialog.is_none() && !self.backstage && self.menu.is_none();
        RoutedCallback::new(move |info: KeyEventInfo| {
            if !interactive {
                return false;
            }
            let Some(action) = this_pc_keyboard_action(info.key, info.modifiers) else { return false };
            let index_of = |id: &EntryId| targets.iter().position(|(candidate, _)| candidate == id);
            let active = focused.borrow().as_ref().and_then(index_of)
                .or_else(|| selected.as_ref().and_then(index_of));
            match action {
                ThisPcKeyboardAction::Move(key) => {
                    if let Some((_, target)) = this_pc_move(&row_lengths, active, key)
                        .and_then(|index| targets.get(index))
                    {
                        let _ = target.request_keyboard_focus();
                    }
                }
                ThisPcKeyboardAction::Open if !info.status.was_down => {
                    if let Some((id, _)) = active.and_then(|index| targets.get(index)) {
                        let _ = sender.send(Msg::ThisPcKeyboardOpen(id.clone()));
                    }
                }
                ThisPcKeyboardAction::Menu if !info.status.was_down => {
                    let id = active.and_then(|index| targets.get(index))
                        .map(|(id, _)| id.clone());
                    let _ = sender.send(Msg::ThisPcKeyboardContext(id));
                }
                ThisPcKeyboardAction::Clear if !info.status.was_down => {
                    let _ = sender.send(Msg::ThisPcKeyboardClear);
                }
                _ => {}
            }
            true
        })
    }

    pub(in crate::explorer) fn this_pc_group_header(
        &self,
        context: &mut ViewContext<Self>,
        label: &str,
        count: usize,
        devices: bool,
        tokens: &cabin_ui_kit::Tokens,
    ) -> View {
        let collapsed = self.this_pc_collapsed[usize::from(devices)];
        let glyph = if collapsed {
            IconRef::ChevronRight
        } else {
            IconRef::ChevronDown
        };
        let on_press = context
            .sender()
            .callback(move |info: PointerEventInfo| Msg::ThisPcToggle {
                devices,
                window_x: info.window_x,
                window_y: info.window_y,
            });
        // 原生 Win11 的此电脑分组标题不写数量（Win10 才带 `(N)`）。
        let count = (!tokens.family.is_win11()).then_some(count);
        Self::device_group_header(label, count, collapsed, self.theme.glyph(glyph), on_press, tokens)
    }

    /// 网络与此电脑共用可折叠的设备标题，横线只填满文字右边的剩余区域。
    pub(in crate::explorer::view) fn device_group_header(
        label: &str,
        count: Option<usize>,
        collapsed: bool,
        glyph: char,
        on_press: Callback<PointerEventInfo>,
        tokens: &cabin_ui_kit::Tokens,
    ) -> View {
        let win11 = tokens.family.is_win11();
        // Win11 此电脑的标题只有展开箭头与常规字重的组名。网络页仍保留计数和横线。
        let plain = win11 && count.is_none();
        let title = count.map_or_else(|| label.to_string(), |count| format!("{label} ({count})"));
        Border::new()
            .min_height(tokens.group_header_height)
            .automation_name(title.clone())
            .automation_help_text(if collapsed { tr("展开") } else { tr("折叠") })
            .background(Color::transparent())
            .on_pointer_pressed(on_press)
            .content(
                Grid::new()
                    .columns([GridLength::Auto, GridLength::Auto, GridLength::STAR])
                    .column_spacing(tokens.icon_gap)
                    .children((
                        FontIcon::new()
                            .glyph(glyph.to_string())
                            .font_size(tokens.font_size_secondary)
                            .foreground(color(tokens.palette.text_secondary))
                            .vertical_alignment(VerticalAlignment::Center),
                        TextBlock::new()
                            .text(title)
                            .grid_column(1)
                            .font_family(tokens.font_ui)
                            .font_size(if plain { tokens.tile_font_size } else { tokens.this_pc_group_font_size })
                            .font_weight(if win11 && !plain {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .foreground(color(if win11 {
                                tokens.palette.text_primary
                            } else {
                                tokens.palette.focus
                            }))
                            .vertical_alignment(VerticalAlignment::Center),
                        Border::new()
                            .grid_column(2)
                            .height(if plain { 0.0 } else { tokens.hairline_width })
                            .background(color(tokens.palette.divider))
                            .vertical_alignment(VerticalAlignment::Center),
                    )),
            )
            .into()
    }

    pub(in crate::explorer) fn this_pc_place_tile(
        &self,
        context: &mut ViewContext<Self>,
        place: &ThisPcPlace,
        width: f64,
    ) -> View {
        let tokens = self.theme.tokens;
        let device = place.kind == ThisPcKind::Device;
        let edge = this_pc_icon_edge(width, device, &tokens);
        let icon = self.this_pc_location_icon(&place.location, edge);
        let ink = self.this_pc_tile_text(&place.location, tokens.palette.text_primary);
        let fluent_device = device && tokens.family.is_win11();
        let label = TextBlock::new()
            .text(&place.name)
            .font_size(if fluent_device { tokens.tile_font_size } else { tokens.font_size_ui })
            .foreground(ink)
            .text_trimming(TextTrimming::CharacterEllipsis)
            .vertical_alignment(VerticalAlignment::Center);
        let mut accessible = place.name.clone();
        let content = if fluent_device {
            let mut lines: Vec<View> = vec![label.max_lines(1).into()];
            if let Some(description) = &place.tile_description {
                accessible = format!("{}，{description}", place.name);
                lines.push(TextBlock::new()
                    .text(description)
                    .font_size(tokens.tile_font_size)
                    .foreground(self.this_pc_tile_text(&place.location, tokens.palette.text_secondary))
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(1)
                    .into());
            }
            let text = StackPanel::new()
                .orientation(Orientation::Vertical)
                .vertical_alignment(VerticalAlignment::Center)
                .children(lines);
            icon_and_text(icon, edge, text.into(), tokens.device_icon_gap)
        } else if !device && tokens.family.is_win11() {
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(tokens.icon_gap / 2.0)
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .children((
                    icon,
                    label
                        .max_width((width - tokens.icon_gap * 2.0).max(0.0))
                        .text_alignment(TextAlignment::Center)
                        .max_lines(2),
                ))
                .into()
        } else {
            this_pc_icon_and_text(icon, edge, label.max_lines(1).into(), &tokens)
        };
        let height = if device || !self.this_pc_order().grouped {
            tokens.this_pc_device_height
        } else {
            tokens.this_pc_tile_height
        };
        self.this_pc_tile(
            context,
            &place.location,
            &accessible,
            (width, height),
            content,
        )
    }

    pub(in crate::explorer) fn this_pc_drive_tile(
        &self,
        context: &mut ViewContext<Self>,
        drive: &DriveInfo,
        width: f64,
    ) -> View {
        let tokens = self.theme.tokens;
        let location = EntryId::from(drive.path.as_path());
        let edge = this_pc_icon_edge(width, true, &tokens);
        let icon = self.this_pc_location_icon(&location, edge);
        let label = self.this_pc_drive_label(drive);
        let mut accessible = label.clone();
        let win11 = tokens.family.is_win11();
        let mut details: Vec<View> = vec![TextBlock::new()
            .text(&label)
            .font_size(if win11 { tokens.tile_font_size } else { tokens.font_size_ui })
            .foreground(self.this_pc_tile_text(&location, tokens.palette.text_primary))
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
            .into()];
        if let Some(space) = drive.space.filter(|space| space.total != 0) {
            let capacity = format::capacity_line(space.free, space.total);
            let room = width - edge - tokens.device_icon_gap * 3.0 - tokens.hairline_width * 2.0;
            details.push(drive_capacity_bar(
                space.free,
                space.total,
                tokens.drive_bar_width.min(room.max(0.0)),
                tokens.drive_tile_bar_height,
                &tokens,
            ));
            details.push(
                TextBlock::new()
                    .text(&capacity)
                    .font_size(if win11 { tokens.tile_font_size } else { tokens.font_size_secondary })
                    .foreground(self.this_pc_tile_text(&location, tokens.palette.text_secondary))
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(1)
                    .into(),
            );
            accessible = format!("{label}，{capacity}");
        }
        let details = StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(if win11 { 0.0 } else { tokens.icon_gap / 3.0 })
            .vertical_alignment(VerticalAlignment::Center)
            .children(details);
        let content = icon_and_text(icon, edge, details.into(), tokens.device_icon_gap);
        self.this_pc_tile(
            context,
            &location,
            &accessible,
            (width, tokens.this_pc_device_height),
            content,
        )
    }

    pub(in crate::explorer) fn this_pc_tile_text(&self, id: &EntryId, fallback: cabin_ui_kit::Rgba) -> Color {
        let tokens = self.theme.tokens;
        color(
            if tokens.high_contrast && self.this_pc_selected.as_ref() == Some(id) {
                tokens.palette.text_on_accent
            } else {
                fallback
            },
        )
    }

    pub(in crate::explorer) fn this_pc_tile(
        &self,
        context: &mut ViewContext<Self>,
        location: &EntryId,
        label: &str,
        (width, height): (f64, f64),
        content: View,
    ) -> View {
        let tokens = self.theme.tokens;
        let selected = self.this_pc_selected.as_ref() == Some(location);
        let menu_target = selected && self.window_active && !tokens.high_contrast
            && self.menu.as_ref().is_some_and(|menu| menu.targets_drive(location));
        let hovered = self.this_pc_hover.as_ref() == Some(location);
        let drop_hovered = self.drop_hover.as_ref() == Some(location);
        let sender = context.sender();
        let press = sender.callback({
            let location = location.clone();
            move |info: PointerEventInfo| {
                let location = location.clone();
                let (window_x, window_y) = (info.window_x, info.window_y);
                if info.is_right_button_pressed {
                    Msg::ThisPcContext {
                        location,
                        window_x,
                        window_y,
                    }
                } else {
                    Msg::ThisPcPress {
                        location,
                        window_x,
                        window_y,
                        modifiers: info.modifiers,
                    }
                }
            }
        });
        let hover = |inside| {
            let location = location.clone();
            sender.callback(move |_: PointerEventInfo| Msg::ThisPcHover {
                location: location.clone(),
                inside,
            })
        };
        let focus_target = self.focus_area.this_pc_rows.borrow().get(location).cloned();
        let got_focus = {
            let focused = Rc::clone(&self.focus_area.this_pc_focused);
            let location = location.clone();
            let sender = sender.clone();
            Callback::new(move |info: FocusEventInfo| {
                // 只有键盘导航（Tab / 方向键 / F6）带来的焦点才更新选中。
                // 鼠标按下时 WinUI 会把焦点落到容器里第一个可聚焦格子而不是被点的那个，
                // 照单全收会先把选中抢到首项（例如「3D 对象」）并清掉双击计时，
                // 双击磁盘就要点三次才进得去。被点的格子由 focus_on_pointer_release 接管焦点。
                if !this_pc_focus_selects(info.state) {
                    return;
                }
                *focused.borrow_mut() = Some(location.clone());
                let _ = sender.send(Msg::ThisPcKeyboardFocus(location.clone()));
            })
        };
        let lost_focus = {
            let focused = Rc::clone(&self.focus_area.this_pc_focused);
            let location = location.clone();
            Callback::new(move |_: FocusEventInfo| {
                let mut focused = focused.borrow_mut();
                if focused.as_ref() == Some(&location) {
                    *focused = None;
                }
            })
        };
        let mut tile = Border::new()
            .width(width)
            // 大字号下卷名、容量条与可用空间可能高于默认格子，按同排最高内容分配高度。
            .min_height(height)
            .corner_radius(CornerRadius::uniform(if menu_target { tokens.hairline_width } else { tokens.corner_radius }))
            .automation_name(if selected { tr_args("{label}，已选中", &[("label", label)]) } else { label.to_string() })
            .automation_help_text(tr("按 Enter 打开。按菜单键查看操作"))
            .is_tab_stop(true)
            .use_system_focus_visuals(true)
            .allow_focus_on_interaction(true)
            // 鼠标点击的焦点落到被点的格子上，而不是容器里的第一个格子；
            // 以 Pointer 状态聚焦，不出现键盘焦点框（与原生单击一致）。
            .focus_on_pointer_release(true)
            .on_got_focus(got_focus)
            .on_lost_focus(lost_focus)
            .background(color(file_selection_background(
                selected, self.window_active, hovered || drop_hovered, &tokens,
            )))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .border_brush(color(if drop_hovered {
                tokens.palette.accent
            } else if menu_target {
                tokens.palette.text_primary
            } else {
                row_selection_border(selected && self.window_active, &tokens)
            }))
            .on_pointer_pressed(press)
            .on_pointer_entered(hover(true))
            .on_pointer_exited(hover(false))
            .content(content);
        if let Some(target) = &focus_target {
            tile = tile.element_ref(target);
        }
        if location.as_path().is_some() {
            let drop = row_drop(&sender, location.clone());
            tile.drop_policy(drop.policy)
                .on_drop(drop.on_drop)
                .on_drag_enter(drop.on_enter)
                .on_drag_leave(drop.on_leave)
                .into()
        } else {
            tile.into()
        }
    }
}
