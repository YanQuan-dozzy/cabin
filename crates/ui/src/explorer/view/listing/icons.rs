use super::*;

type IconCellBuilder = Rc<dyn Fn(usize, &Row, usize, Option<&Entry>) -> View>;

impl ExplorerView {
    /// 图标网格的分组标题行：箭头 + 「标签 (n)」+ 右侧横线，点一下折叠 / 展开。
    pub(in crate::explorer) fn icon_group_header(
        label: &str,
        count: usize,
        glyph: char,
        on_press: Callback<PointerEventInfo>,
        tokens: &cabin_ui_kit::Tokens,
    ) -> View {
        Border::new()
            .height(tokens.group_header_height)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .background(color(tokens.palette.ribbon))
            .border_brush(color(tokens.palette.divider))
            .border_thickness(Thickness::new(0.0, 0.0, 0.0, 1.0))
            .padding(Thickness::new(tokens.icon_gap, 0.0, 0.0, 0.0))
            .on_pointer_pressed(on_press)
            .automation_name(format!("{label} ({count})"))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(tokens.icon_gap / 2.0)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        FontIcon::new()
                            .glyph(glyph.to_string())
                            .font_size(tokens.font_size_secondary)
                            .foreground(color(tokens.palette.text_secondary))
                            .vertical_alignment(VerticalAlignment::Center),
                        TextBlock::new()
                            .text(format!("{label} ({count})"))
                            .font_family(tokens.font_ui)
                            .font_size(tokens.file_font_size)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .foreground(color(tokens.palette.text_primary))
                            .vertical_alignment(VerticalAlignment::Center),
                    )),
            )
            .into()
    }

    pub(in crate::explorer) fn icon_strip_layout(&self, columns: usize) -> Rc<IconStripLayout> {
        let mut current = self.icon_layout.borrow_mut();
        let entries = self.core.len();
        if let Some(layout) = current.as_ref().filter(|layout| {
            layout.columns == columns
                && layout.total_entries == entries
                && Arc::ptr_eq(&layout.slots, &self.group_slots)
        }) {
            return Rc::clone(layout);
        }
        let revision = current.as_ref().map_or(0, |layout| layout.revision.wrapping_add(1));
        let layout = Rc::new(IconStripLayout::new(
            Arc::clone(&self.group_slots),
            entries,
            columns,
            revision,
        ));
        *current = Some(Rc::clone(&layout));
        layout
    }

    pub(in crate::explorer) fn marquee_icon_layout(&self) -> Option<MarqueeIcons> {
        let mode = self.listing_view_mode();
        if mode.is_details_like() {
            return None;
        }
        let tokens = self.theme.tokens;
        let (width, height) = tokens.listing_cell(mode, self.core.is_network());
        Some(MarqueeIcons {
            layout: self.icon_strip_layout(self.icon_grid_columns(width)),
            size: [width, height],
            header: tokens.group_header_height,
        })
    }

    /// 从条目下标找到实际实现的格子行，供键盘选择和就地改名滚入视口。
    pub(in crate::explorer) fn reveal_icon_entry(&self, index: usize) {
        let mode = self.listing_view_mode();
        if mode.is_details_like() {
            return;
        }
        let tokens = self.theme.tokens;
        let (width, _) = tokens.listing_cell(mode, self.core.is_network());
        let layout = self.icon_strip_layout(self.icon_grid_columns(width));
        let Some((section, row)) = self
            .visual_index_of_entry(index)
            .and_then(|visual| layout.section_row_for_visual(visual))
        else {
            return;
        };
        let repeaters = self.icon_section_repeaters.borrow();
        if let Some(repeater) = repeaters.get(section) {
            let _ = repeater.request_item_into_view(row);
        }
    }

    /// 分组图标的方向键使用渲染用的格子布局，并把目标转回条目下标。
    pub(in crate::explorer) fn grouped_icon_focus_target(
        &self,
        key: VirtualKey,
        focus: Option<usize>,
        page_rows: usize,
    ) -> Option<usize> {
        let mode = self.listing_view_mode();
        if mode.is_details_like() || !self.grouped_rows() {
            return None;
        }
        let tokens = self.theme.tokens;
        let (width, height) = tokens.listing_cell(mode, self.core.is_network());
        let layout = self.icon_strip_layout(self.icon_grid_columns(width));
        let visible = focus.and_then(|index| self.visual_index_of_entry(index));
        // page_rows 以详细信息的行高计；图标页按格子行高换算。
        let page_height = page_rows as f64 * tokens.row_pitch() + tokens.header_height;
        let page_cell_rows = ((page_height / height).floor() as usize).max(1);
        layout.navigation_target(key, visible, page_cell_rows)
            .and_then(|visual| layout.entry_at(visual))
    }

    /// 图标 / 平铺视图：自绘等宽网格。
    ///
    /// 为什么不用 `GridView`：0.108 只给单选模型（`selected_index`），Ctrl/Shift 多选、
    /// Ctrl+A 之后的状态同步、浅蓝圆角选中块（不带勾选角标）都做不到，空白右键也被
    /// 控件吃掉。这里按 `Tokens::icon_cell` 的格子尺寸自己排 `Grid`，选中态完全由
    /// `core.selection` 决定，与详细信息 / 列表是同一套语义。
    ///
    /// 每段分组各占一个纵向块：标题固定高度，组内每排格子交给一个等高 `ItemsRepeater`。
    /// **不能把标题行和格子行混在同一条虚拟流里**：WinUI `StackLayout` 用已实现项的
    /// 平均高度推断总高度，32 / 179 两种高度混排会让滚动条在底部反复重估而抖动；
    /// 拆段后每个 repeater 的格子行等高，`with_fixed_row_height` 直接给出确定高度，
    /// 滚动范围不再变化。折叠的组只留标题。
    pub(in crate::explorer) fn icon_view(&self, context: &mut ViewContext<Self>, column: i32) -> View {
        let tokens = self.theme.tokens;
        let wheel = self.file_pane_wheel(context);
        let target = || self.focus_area.files_target(Border::new().grid_column(column))
            .on_pointer_wheel_changed(wheel.clone());
        if let Some(placeholder) = self.listing_placeholder(context) {
            return target()
                .background(color(tokens.palette.list))
                .content(placeholder)
                .into();
        }

        let mode = self.listing_view_mode();
        let network = self.core.is_network();
        let (cell_w, cell_h) = tokens.listing_cell(mode, network);
        let columns = self.icon_grid_columns(cell_w);
        let layout = self.icon_strip_layout(columns);
        let rows = Rc::new(self.row_projection());
        let entries = self.core.visible_entries_snapshot();
        // 图标格子的位置播报与详情 / 列表同源：只数条目，组标题不占号。
        let entry_count = entries.len();
        let listed = Arc::clone(&self.group_visible);
        let shell_tip = self.item_info_tip_snapshot();
        let sender = context.sender();
        let window_active = self.window_active;
        // 项目复选框：格子左上角，命中区与 `icon_cell_view` 的绘制位置一致。
        let checkboxes = self.core.settings.checkboxes;
        let checkbox_zone = tokens.icon_gap + tokens.checkbox_size;
        let check_glyph = self.theme.glyph(IconRef::Check);
        // 就地改名：只有一格带编辑参数，其余格子照常渲染。
        let rename_draft = self.rename.as_ref().map(|rename| rename.draft.clone());
        let rename_ref = self.rename_editor.clone();
        let drag = Rc::clone(&self.drag);

        let thumbnails = self.wants_thumbnails().then(|| self.listing_thumbnails.view(self.icon_px));
        let make_cell: IconCellBuilder = {
            let sender = sender.clone();
            let listed = Arc::clone(&listed);
            let shell_tip = shell_tip.clone();
            Rc::new(move |index: usize, row: &Row, column: usize, entry: Option<&Entry>| {
                let on_press = sender.clone().callback(move |info: PointerEventInfo| {
                    if info.is_middle_button_pressed {
                        Msg::GridMiddle { index }
                    } else if info.is_right_button_pressed {
                        Msg::GridContext {
                            index,
                            window_x: info.window_x,
                            window_y: info.window_y,
                            extended: info.modifiers.contains(InputModifiers::SHIFT),
                        }
                    } else {
                        Msg::GridPressed {
                            index,
                            modifiers: info.modifiers,
                            window_x: info.window_x,
                            window_y: info.window_y,
                            checkbox: checkboxes && info.x < checkbox_zone && info.y < checkbox_zone,
                        }
                    }
                });
                let on_enter = sender.clone().callback(move |_: PointerEventInfo| {
                    Msg::GridHover { index, inside: true }
                });
                let on_exit = sender.clone().callback(move |_: PointerEventInfo| {
                    Msg::GridHover { index, inside: false }
                });
                let edit = row.editing.then(|| RowEdit {
                    draft: rename_draft.clone().unwrap_or_default(),
                    reference: rename_ref.clone(),
                    on_draft: sender
                        .clone()
                        .callback(|text: Rc<str>| Msg::RenameDraft(text.to_string())),
                    on_submit: sender.clone().callback(|_: ()| Msg::RenameSubmit),
                    on_cancel: sender.clone().callback(|_: ()| Msg::RenameCancel),
                    // 失焦＝放弃，与行内编辑一致（只有 Enter 才提交）。
                    on_blur: sender.clone().callback(|_: FocusEventInfo| Msg::RenameCancel),
                    on_press: sender.clone().callback(|_: PointerEventInfo| Msg::RenameBoxPressed),
                });
                let cell = icon_cell_view(
                    row,
                    &tokens,
                    IconCellLayout {
                        mode,
                        network,
                        width: cell_w,
                        height: cell_h,
                    },
                    IconCellState {
                        selected: row.selected,
                        focused: row.focused,
                        window_active,
                        hovered: row.hovered,
                        drop_hovered: row.drop_hovered,
                        cut: row.cut,
                        checked: row.selected,
                        show_checkbox: checkboxes,
                        check_glyph,
                        position: entry_position(&listed, entry_count, index),
                    },
                    IconCellEvents {
                        press: on_press,
                        released: row_release_callback(&sender, &drag, row.id.as_ref()),
                        enter: on_enter,
                        exit: on_exit,
                        drag_items: native_drag_items(&sender, &drag, row.id.as_ref()),
                        drop: row.dest.clone().map(|dest| row_drop(&sender, dest)),
                        edit,
                    },
                );
                item_info_tip_view(
                    cell.grid_column(column as i32).into(), entry, row, shell_tip.as_ref(), &tokens,
                )
            })
        };

        let header_sender = sender.clone();
        let collapsed_glyph = self.theme.glyph(if network { IconRef::ChevronRight } else { IconRef::ChevronUp });
        let expanded_glyph = self.theme.glyph(IconRef::ChevronDown);
        let source_revision = self.listing_revision();
        let thumbnail_revision = self.listing_thumbnails.revision;
        let key_revision = layout.revision;
        let mut sections: Vec<View> = Vec::with_capacity(layout.sections_len());
        let mut section_refs = self.icon_section_repeaters.borrow_mut();
        section_refs.clear();
        section_refs.resize_with(layout.sections_len(), ElementRef::new);
        for section_index in 0..layout.sections_len() {
            let Some((header, cell_range, row_count)) = layout.section_layout(section_index) else {
                continue;
            };
            if let Some(visual) = header {
                let Some(GroupSlot::Header { label, count, collapsed }) = layout.slots.get(visual) else {
                    continue;
                };
                let on_press = header_sender.clone().callback(move |info: PointerEventInfo| Msg::RowPressed {
                    index: visual,
                    modifiers: info.modifiers,
                    window_x: info.window_x,
                    window_y: info.window_y,
                    checkbox: false,
                });
                let glyph = if *collapsed { collapsed_glyph } else { expanded_glyph };
                let header_view = if network {
                    Self::device_group_header(label, Some(*count), *collapsed, glyph, on_press, &tokens)
                } else {
                    Self::icon_group_header(label, *count, glyph, on_press, &tokens)
                };
                sections.push(header_view);
            }
            if row_count == 0 {
                continue;
            }
            let repeater_ref = section_refs[section_index].clone();
            let start = cell_range.start;
            let end = cell_range.end;
            let mut revision = DefaultHasher::new();
            (
                source_revision,
                thumbnail_revision,
                key_revision,
                mode,
                cell_w.to_bits(),
                cell_h.to_bits(),
                section_index,
            ).hash(&mut revision);
            let key_layout = Rc::clone(&layout);
            let key_source = move |row_index: usize| -> Key {
                let visual = start + row_index * columns;
                Key::from(key_layout.entry_at(visual).unwrap_or(visual))
            };
            let view_layout = Rc::clone(&layout);
            let view_rows = Rc::clone(&rows);
            let view_entries = Arc::clone(&entries);
            let view_thumbnails = thumbnails.clone();
            let view_cell = Rc::clone(&make_cell);
            let make_row = move |row_index: usize| -> View {
                let row_start = start + row_index * columns;
                let row_end = (row_start + columns).min(end);
                let mut cells: Vec<View> = Vec::with_capacity(row_end - row_start);
                let mut thumbnail_keys = Vec::new();
                for (column, visual) in (row_start..row_end).enumerate() {
                    let Some(index) = view_layout.entry_at(visual) else { continue };
                    let Some(mut row) = view_rows.paint_entry(index) else { continue };
                    let entry = view_entries.get(index).map(Arc::as_ref);
                    if let Some(key) = view_thumbnails
                        .as_ref()
                        .and_then(|thumbnails| thumbnails.apply(entry?, &mut row))
                    {
                        thumbnail_keys.push(key);
                    }
                    cells.push(view_cell(index, &row, column, entry));
                }
                let strip: View = Grid::new()
                    .columns(std::iter::repeat_n(GridLength::Pixel(cell_w), columns))
                    .rows([GridLength::Auto])
                    .horizontal_alignment(HorizontalAlignment::Left)
                    .children(cells)
                    .into();
                match &view_thumbnails {
                    Some(thumbnails) => thumbnails.observe(strip, thumbnail_keys),
                    None => strip,
                }
            };
            let source = VirtualSource::new(
                revision.finish(),
                row_count,
                key_source,
                make_row,
            )
            .with_key_set_revision(key_revision)
            .with_fixed_row_height(cell_h);
            let repeater = ItemsRepeater::new()
                .element_ref(&repeater_ref)
                .horizontal_alignment(HorizontalAlignment::Stretch)
                // 外层非虚拟 StackPanel 里先占住整段高度：虚拟化布局在完全离屏、
                // 尚未实现任何行时会按空估算量测量，不给显式高度就会把段落压扁。
                .height(row_count as f64 * cell_h)
                .virtual_source(source);
            sections.push(repeater.into());
        }
        drop(section_refs);
        let content: View = StackPanel::new()
            .orientation(Orientation::Vertical)
            .spacing(0.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .children(sections)
            .into();

        // 背景按下 / 右键与列表视图走同一条消息：空白右键弹文件夹菜单，左键清空选择。
        // 滑块是覆盖在视口右缘的，按下滑块冒泡到这里时不能当成点空白（会清选区并启动框选，
        // 拖动期间每帧重建整棵树，滑块跟着抖动）。
        let background_end = background_right_edge(self.content_width(), None, &tokens);
        let scroll_input = self.listing_scroll_input();
        let background_sender = sender.clone();
        let on_background = Callback::new(move |info: PointerEventInfo| {
            if info.x >= background_end {
                scroll_input();
                return;
            }
            let _ = background_sender.send(Msg::ListBackgroundPressed {
                window_x: info.window_x,
                window_y: info.window_y,
                x: info.x,
                y: info.y,
                right: info.is_right_button_pressed,
                left: info.is_left_button_pressed,
                modifiers: info.modifiers,
            });
        });
        let move_tracker = Rc::clone(&self.marquee_tracker);
        let move_sender = sender.clone();
        let on_marquee_move = Callback::new(move |info: PointerEventInfo| {
            if move_tracker.armed.get() {
                let _ = move_sender.send(Msg::MarqueeMove {
                    window_x: info.window_x,
                    window_y: info.window_y,
                    left_down: info.is_left_button_pressed,
                });
            }
        });
        let end_tracker = Rc::clone(&self.marquee_tracker);
        let end_sender = sender.clone();
        let on_marquee_end = Callback::new(move |info: PointerEventInfo| {
            if end_tracker.armed.get() && !info.is_left_button_pressed {
                let _ = end_sender.send(Msg::MarqueeEnd);
            }
        });
        // 图标格子和分组标题共用文件区键盘入口。
        let keys = context.sender();
        let page_rows = self.viewport_rows;
        let inline_editing = self.rename.is_some() && tokens.family.is_win11();
        let on_key = RoutedCallback::new(move |info: KeyEventInfo| {
            if inline_editing {
                return false;
            }
            let _ = keys.send(Msg::Key {
                key: info.key,
                modifiers: info.modifiers,
                page_rows,
            });
            true
        });
        let typed_sender = context.sender().clone();
        let typed = RoutedCallback::new(move |info: CharacterEventInfo| {
            if inline_editing {
                return false;
            }
            let blocked = info.modifiers.contains(InputModifiers::CONTROL)
                || info.modifiers.contains(InputModifiers::ALT);
            let ch = if blocked {
                '\0'
            } else {
                char::from_u32(u32::from(info.character)).unwrap_or('\0')
            };
            let _ = typed_sender.send(Msg::TypeAhead(ch));
            true
        });
        target()
            .background(color(tokens.palette.list))
            .padding(Thickness::new(tokens.list_inset, 0.0, 0.0, 0.0))
            .on_pointer_pressed(on_background)
            .on_pointer_moved(on_marquee_move)
            .on_pointer_released(on_marquee_end)
            .allow_focus_on_interaction(true)
            .on_preview_key_down(on_key)
            .on_character_received(typed)
            .content(
                Grid::new().children((
                    ScrollViewer::new()
                        .element_ref(&self.marquee_viewport)
                        .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                        .vertical_scroll_bar_visibility(scrollbar_visibility(&tokens))
                        .content(Border::new()
                            .background(Color::transparent())
                            .on_pointer_wheel_changed(wheel)
                            .min_height(self.listing_height().max(0.0))
                            .content(content)),
                    self.marquee_overlay(&tokens),
                )),
            )
            .into()
    }
}
