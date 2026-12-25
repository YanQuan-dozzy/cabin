use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn rows(&self, context: &mut ViewContext<Self>, row: i32, layout: RowLayout) -> View {
        let tokens = self.details_tokens();
        let has_header = layout == RowLayout::Details;
        let wheel = self.file_pane_wheel(context);
        // 空态 / 错误 / 加载占位都在列头下面（表体本身跨两行，不能直接塞进第 0 行）。
        let target = || self.focus_area.files_target(Border::new())
            .background(Color::transparent())
            .on_pointer_wheel_changed(wheel.clone());
        if let Some(placeholder) = self.listing_placeholder(context) {
            return target().grid_row(row + i32::from(has_header)).content(placeholder).into();
        }

        let entries = self.core.visible_entries_snapshot();
        let rows = if self.core.is_searching() {
            // 搜索经常发布新快照。复制顺序引用，生成日期、大小、路径只发生在视口内。
            VirtualRows::Search {
                entries,
                groups: Arc::clone(&self.group_slots),
                format: self.row_cache_key(),
                icons: self.icons.clone(),
                visuals: self.row_visual_state(),
            }
        } else {
            VirtualRows::Listing { rows: self.row_projection(), entries }
        };
        let rows = Arc::new(rows);
        let count = rows.len();
        // 图标在 DIP 里的边长（列宽用），与取位图用的像素边长分开：
        // 200% DPI 下要 32px 的位图画进 16 DIP 的格子里。
        // 内容视图走 `list_view`，搜索复用内容视图的图标尺寸。
        let icon_side = match layout {
            RowLayout::Details => tokens.details_row_icon_size,
            RowLayout::List => self.listing_view_mode().icon_size() as f64,
            RowLayout::Content | RowLayout::Search => ViewMode::Content.icon_size() as f64,
        };
        let sender = context.sender();
        let key_rows = Arc::clone(&rows);
        let view_rows = Arc::clone(&rows);
        let shell_tip = self.item_info_tip_snapshot();
        // 列显示开关只影响详细信息；列表 / 内容视图仍是一列布局。
        let columns = match layout {
            RowLayout::Details => self.visible_columns(),
            RowLayout::List | RowLayout::Content | RowLayout::Search => Vec::new(),
        };
        let layout_widths = match layout {
            RowLayout::Details => self.column_grid_layout(),
            RowLayout::List | RowLayout::Content | RowLayout::Search => Vec::new(),
        };
        let name_width = if layout == RowLayout::Search {
            search_name_width(self.content_width(), &tokens, icon_side, self.core.settings.checkboxes)
        } else {
            self.name_column_width()
        };
        let search_query = self.search.as_ref().filter(|_| layout == RowLayout::Search)
            .and_then(|state| {
                let text = state.active_query.as_str();
                let filter = crate::explorer::search_filters::content_clause(text).ok().flatten()
                    .map_or(text, |(_, filter)| filter);
                Query::parse(filter)
            });
        let checkboxes = self.core.settings.checkboxes;
        let checkbox_zone = if layout == RowLayout::Search {
            tokens.search_result_inset + tokens.checkbox_size
        } else if layout == RowLayout::Details {
            if tokens.family.is_win11() {
                tokens.row_inset + tokens.hairline_width + tokens.icon_gap / 1.5 + tokens.checkbox_size
            } else {
                tokens.details_column_padding / 2.0 + tokens.checkbox_size
            }
        } else {
            tokens.list_inset + tokens.icon_gap + tokens.checkbox_size
        };
        let check_glyph = self.theme.glyph(IconRef::Check);
        let group_chevrons = [
            self.theme.glyph(IconRef::ChevronDown),
            self.theme.glyph(IconRef::ChevronRight),
        ];
        // 行内改名：只有一行处于编辑态，其余行照常渲染。
        let inline_editing = self.rename.is_some();
        // 草稿按行带过去：分组后视觉行与条目下标不再相等，不能再按下标去匹配。
        let rename_draft = self.rename.as_ref().map(|rename| rename.draft.clone());
        let rename_ref = self.rename_editor.clone();
        // 行色带和框选均延伸到末列；横向滚动后仍能命中滚进视口的单元格。
        // 列表视图仍是一列布局（原生是多列流式），先不套固定宽度。
        let row_width = match layout {
            RowLayout::Details => Some(self.fixed_columns_total()),
            RowLayout::List | RowLayout::Content | RowLayout::Search => None,
        };
        // 行模板是 `'static` 闭包，起点要按 `Rc` 搬进去，不能借 `self` 的字段。
        let drag = Rc::clone(&self.drag);
        let marquee = Rc::clone(&self.marquee_tracker);
        let window_active = self.window_active;
        // 位置播报要按「条目序号 + 条目总数」算，组标题不占号。
        let listed = Arc::clone(&self.group_visible);

        let source = VirtualSource::new(
            self.listing_revision(),
            count,
            move |index| key_rows.key(index),
            move |index| {
                let row = view_rows.row(index);
                let position = view_rows.position(index, &listed);
                let on_press = sender.clone().callback(move |info: PointerEventInfo| {
                    if info.is_middle_button_pressed {
                        Msg::RowMiddle { index }
                    } else if info.is_right_button_pressed {
                        Msg::RowContext {
                            index,
                            window_x: info.window_x,
                            window_y: info.window_y,
                            extended: info.modifiers.contains(InputModifiers::SHIFT),
                        }
                    } else {
                        Msg::RowPressed {
                            index,
                            modifiers: info.modifiers,
                            window_x: info.window_x,
                            window_y: info.window_y,
                            checkbox: checkboxes && info.x < checkbox_zone,
                        }
                    }
                });
                // 原生拖放（NATIVE_DRAG）由框架自己按位移起拖，这里只留框选的采样。
                let on_move = row_move_callback(
                    &sender,
                    (!NATIVE_DRAG).then_some(&drag),
                    &marquee,
                    index,
                );
                let on_release = row_release_callback(&sender, &drag, row.id.as_ref());
                let on_enter = sender.clone().callback(move |_: PointerEventInfo| {
                    Msg::RowHover { index, inside: true }
                });
                let on_exit = sender.clone().callback(move |_: PointerEventInfo| {
                    Msg::RowHover { index, inside: false }
                });
                let edit = row
                    .editing
                    .then(|| rename_draft.clone().unwrap_or_default())
                    .map(|draft| RowEdit {
                        draft,
                        reference: rename_ref.clone(),
                        on_draft: sender
                            .clone()
                            .callback(|text: Rc<str>| Msg::RenameDraft(text.to_string())),
                        on_submit: sender.clone().callback(|_: ()| Msg::RenameSubmit),
                        on_cancel: sender.clone().callback(|_: ()| Msg::RenameCancel),
                        // 失焦＝放弃：原生点别处 / Alt+Tab 都不会把半截名字写下去，
                        // 只有 Enter 才提交（`on_submit`）。
                        on_blur: sender.clone().callback(|_: FocusEventInfo| Msg::RenameCancel),
                        on_press: sender.clone().callback(|_: PointerEventInfo| Msg::RenameBoxPressed),
                    });
                let view = row_view(
                    &row,
                    position,
                    &tokens,
                    window_active,
                    icon_side,
                    layout,
                    &columns,
                    &layout_widths,
                    name_width,
                    row_width,
                    search_query.as_ref(),
                    checkboxes,
                    check_glyph,
                    group_chevrons,
                    RowEvents {
                        press: on_press,
                        moved: on_move,
                        released: on_release,
                        enter: on_enter,
                        exit: on_exit,
                        edit,
                        drag_items: native_drag_items(&sender, &drag, row.id.as_ref()),
                        drop: row.dest.clone().map(|dest| row_drop(&sender, dest)),
                    },
                );
                let entry = view_rows.entry(index).map(Arc::as_ref);
                item_info_tip_view(view, entry, &row, shell_tip.as_ref(), &tokens)
            },
        )
        .with_key_set_revision(rows.key_set_revision());
        // 所有行布局（详细 / 列表 / 内容 / 搜索）的普通行与组标题都占同一份行距。
        // 不交给 `with_fixed_row_height` 的话，滚动时新实现的行容器在内容异步填充前
        // 以零高度参与测量，虚拟布局估算的总高反复变化，滑块会抖动。
        let source = layout.fixed_source(source, &tokens);

        // 滚动条和列表背景共用外层 Border。滑块按下即使冒泡，也不能清空选区、
        // 启动框选计时器或在每次移动时重绘窗口。横向溢出时以整张表的宽度为准。
        let background_end = background_right_edge(self.content_width(), row_width, &tokens);
        let scroll_input = self.listing_scroll_input();
        let background_sender = context.sender();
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
        // 框选的移动 / 松开都挂在列表背景上：行上的事件会冒泡到这里，空白处也直接落在这里。
        //
        // **只有按下空白之后才发消息**：这段回调挂在整块列表上，不加判断的话普通鼠标移动
        // 每帧都会触发一次整树重建。
        let move_tracker = Rc::clone(&self.marquee_tracker);
        let move_sender = context.sender();
        let on_marquee_move = Callback::new(move |info: PointerEventInfo| {
            if !move_tracker.armed.get() {
                return;
            }
            let _ = move_sender.send(Msg::MarqueeMove {
                window_x: info.window_x,
                window_y: info.window_y,
                left_down: info.is_left_button_pressed,
            });
        });
        // 松开同样只在框选期间发：普通点击也会冒泡到这里，不该为它重建整棵树。
        let end_tracker = Rc::clone(&self.marquee_tracker);
        let end_sender = context.sender();
        let on_marquee_end = Callback::new(move |_: PointerEventInfo| {
            if end_tracker.armed.get() {
                let _ = end_sender.send(Msg::MarqueeEnd);
            }
        });
        let keys = context.sender();
        let page_rows = if has_header {
            self.details_viewport_rows()
        } else {
            self.search_viewport_rows()
        };
        let on_key = RoutedCallback::new(move |info: KeyEventInfo| {
            // 行内改名时按键归编辑框：否则 Delete / F2 会作用到整个列表。
            if inline_editing {
                return false;
            }
            let _ = keys.send(Msg::Key {
                key: info.key,
                modifiers: info.modifiers,
                page_rows,
            });
            // 返回 true 表示已处理：否则 ScrollViewer 会同时按方向键自己滚，
            // 出现"选中走一格、列表滚一格"的双重响应。
            true
        });
        // 焦点必须落在这个 `Border` 上，否则键盘事件根本不会进来（`Grid`/`ScrollViewer`
        // 没有 `on_preview_key_down`）。`allow_focus_on_interaction` 让点击行时焦点落在
        // 这里而不是被行容器吃掉。
        target()
            .grid_row(row)
            // 表体跨列头行 + 表体行：滚动条跟着这个 Border 走，才能从列表顶端开始。
            .grid_row_span(if has_header { 2 } else { 1 })
            .allow_focus_on_interaction(true)
            .background(color(tokens.palette.list))
            .padding(Thickness::new(tokens.list_inset, 0.0, 0.0, 0.0))
            .on_pointer_pressed(on_background)
            .on_pointer_moved(on_marquee_move)
            .on_pointer_released(on_marquee_end)
            .on_preview_key_down(on_key)
            .content(
                Grid::new().children((
                    ScrollViewer::new()
                        .element_ref(&self.marquee_viewport)
                        // 必须禁用横向滚动：否则 `ScrollViewer` 给内容无限宽度，
                        // 名称列的 `STAR` 会塌成内容宽，四列全挤在左边。
                        .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                        .vertical_scroll_bar_visibility(scrollbar_visibility(&tokens))
                        .content(
                            // 留白加在内容上、不加在 `Border` 上：加在 `Border` 上会
                            // 把 `ScrollViewer`（连同滚动条）一起推进去，滚动条就又
                            // 从列头下面开始了。右侧让出滚动条宽度，色带不压滚动条。
                            Border::new()
                                .background(Color::transparent())
                                .on_pointer_wheel_changed(wheel)
                                .min_height((self.listing_height() - if has_header && self.details_overflow() {
                                    tokens.scroll_overlay_gutter()
                                } else { 0.0 }).max(0.0))
                                .padding(Thickness::new(
                                    0.0,
                                    if has_header { tokens.header_height } else { 0.0 },
                                    tokens.scroll_overlay_gutter(),
                                    0.0,
                                ))
                                .content(ItemsRepeater::new()
                                    .element_ref(&self.details_repeater)
                                    .virtual_source(source)),
                        ),
                    self.marquee_overlay(&tokens),
                )),
            )
            .into()
    }
}
