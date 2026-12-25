use super::*;

impl ExplorerView {
    /// 框选的橡皮筋。
    ///
    /// 只画四条边、不填色：填充会把指针罩住，行回调收不到移动，框选就丢了
    /// 原生视口发布前仍会采样经过的行，橡皮筋边缘不应挡住这条回退路径。
    pub(in crate::explorer) fn marquee_overlay(&self, tokens: &cabin_ui_kit::Tokens) -> View {
        let Some(marquee) = &self.marquee else {
            return Canvas::new().into();
        };
        if !marquee.active {
            return Canvas::new().into();
        }
        let [x, y, w, h] = marquee.overlay.unwrap_or_else(|| [
            marquee.anchor.0.min(marquee.current.0) - marquee.geometry.inset,
            marquee.anchor.1.min(marquee.current.1),
            (marquee.anchor.0 - marquee.current.0).abs(),
            (marquee.anchor.1 - marquee.current.1).abs(),
        ]);
        let left = x.max(0.0);
        let top = y.max(0.0);
        let width = (x + w - left).max(tokens.hairline_width);
        let height = (y + h - top).max(tokens.hairline_width);
        Canvas::new()
            .children((
                // 用强调色而不是 `row_selected_border`：Win11 亮色的选中边框本身就很浅，
                // 白底上几乎看不见；原生橡皮筋用的也是系统强调色。
                Rectangle::new()
                    .canvas_left(left)
                    .canvas_top(top)
                    .width(width)
                    .height(height)
                    .stroke(color(tokens.palette.accent))
                    .stroke_thickness(1.0),
            ))
            .into()
    }
    /// 列表本体（列头 + 行 / 图标网格），不含详细信息窗格。
    pub(in crate::explorer) fn list_content(&self, context: &mut ViewContext<Self>, column: i32) -> View {
        let tokens = self.theme.tokens;
        if self.is_home() && !self.core.is_searching() {
            return self.home_page(context, column);
        }
        // 图库沿用图标网格与分组（月份标题），只是内容来自聚合结果。
        // 「此电脑」是聚合页：内容不是目录枚举结果，页面自己按当前档位组装（A01 + 小图标截图）。
        if self.is_this_pc() && !self.core.is_searching() {
            return self.this_pc_page(context, column);
        }
        // 图库顶部的「集锦」条要一直可见（加载 / 空态 / 错误都有），所以整页单独组装。
        if self.is_gallery() && !self.core.is_searching() {
            return self.gallery_page(context, column);
        }
        if self.search_results_cards() {
            return Border::new()
                .grid_column(column)
                .content(self.rows(context, 0, RowLayout::Search))
                .into();
        }
        let mode = self.listing_view_mode();
        match mode {
            // 详细信息：列头 + 四列行。
            //
            // 表体放前面、跨两行，列头后置浮在上面：原生列表的竖向滚动条与列头齐平
            // （列头比列表窄一条滚动条），滚动条要从列表最顶端就开始，不能从列头下面
            // 才开始。表体内容自己让出列头高度，行滚上去会被不透明的列头挡住。
            ViewMode::Details => {
                let table = Grid::new()
                    .background(color(tokens.palette.list))
                    .rows([
                        GridLength::Pixel(tokens.header_height),
                        GridLength::STAR,
                    ])
                    .children((
                        self.rows(context, 0, RowLayout::Details),
                        self.column_header(context, 0),
                    ));
                let overflow = self.details_overflow();
                let table = if overflow {
                    // 整张表进入横向视口，列头和行一起移动。分隔线拖动跨过溢出临界点时，
                    // 保留同一个滚动容器，表头焦点和行的纵向滚动位置可以沿用。
                    let gutter = tokens.scroll_overlay_gutter();
                    table
                        .width(self.fixed_columns_total() + tokens.list_inset + gutter)
                        // 横向滑块浮在底边，给最后一行和竖向滑块的下端留出点击区。
                        .margin(Thickness::new(0.0, 0.0, 0.0, gutter))
                } else {
                    table
                };
                ScrollViewer::new()
                    .element_ref(&self.listing_scroll.header_ref)
                    .grid_column(column)
                    .horizontal_scroll_bar_visibility(if overflow {
                        ScrollBarVisibility::Auto
                    } else {
                        ScrollBarVisibility::Disabled
                    })
                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                    .content(table)
                    .into()
            }
            // 内容：没有列头，32px 图标 + 名称 + 元数据，按视口竖填后横向换列。
            ViewMode::Content => self.list_view(context, column, RowLayout::Content),
            // 列表：按视口高度竖着填满一列再换列，横向滚动。
            ViewMode::List => self.list_view(context, column, RowLayout::List),
            // 平铺 / 各档图标：自绘等宽网格（见 `icon_view`）。
            _ => self.icon_view(context, column),
        }
    }
    /// 列表视图：按视口高度算出每列几行，竖着填满一列再换到下一列，横向滚动。
    ///
    /// 每个虚拟项是一整列。分组标题和文件共用同一套视觉行号，各列只构造视口需要的行。
    pub(in crate::explorer) fn list_view(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
        layout: RowLayout,
    ) -> View {
        let tokens = self.theme.tokens;
        let wheel = self.file_pane_wheel(context);
        let target = || self.focus_area.files_target(Border::new().grid_column(column))
            .background(Color::transparent())
            .on_pointer_wheel_changed(wheel.clone());
        // 空态/错误也要占住列表所在的 Grid 列，否则会跑到导航窗格下面。
        if let Some(placeholder) = self.listing_placeholder(context) {
            return target().content(placeholder).into();
        }

        let rows = self.row_projection();
        let row_count = rows.len();
        let entries = self.core.visible_entries_snapshot();
        let shell_tip = self.item_info_tip_snapshot();
        // `viewport_rows` 是按详细信息行高算出来的；折回像素后按列表行高分列。
        // 列表没有列头，把列头高度补回来。
        let rows_per_column = list_rows_per_column(self.viewport_rows, &tokens);
        let column_count = row_count.div_ceil(rows_per_column).max(1);

        let column_width = self.flow_list_column_width(layout, column_count);
        let icon_side = match layout {
            RowLayout::Content | RowLayout::Search => ViewMode::Content.icon_size() as f64,
            RowLayout::Details | RowLayout::List => tokens.list_icon_size,
        };

        let sender = context.sender();
        let inline_editing = self.rename.is_some();
        let rename_draft = self.rename.as_ref().map(|rename| rename.draft.clone());
        let rename_ref = self.rename_editor.clone();
        // 复选框命中区：行首 内缩 + 复选框宽度。只在开关打开时生效。
        let checkboxes = self.core.settings.checkboxes;
        let checkbox_zone = if layout == RowLayout::List && tokens.family.is_win11() {
            tokens.row_inset + tokens.hairline_width + tokens.icon_gap + tokens.checkbox_size
        } else {
            tokens.list_inset + tokens.icon_gap + tokens.checkbox_size
        };
        let check_glyph = self.theme.glyph(IconRef::Check);
        let group_chevrons = [
            self.theme.glyph(IconRef::ChevronDown),
            self.theme.glyph(IconRef::ChevronRight),
        ];
        let drag = Rc::clone(&self.drag);
        let marquee = Rc::clone(&self.marquee_tracker);
        let window_active = self.window_active;
        let row_sender = sender.clone();
        // 位置播报按「条目序号 + 条目总数」，组标题不占号：与图标网格同一口径。
        let listed = Arc::clone(&self.group_visible);
        let make_column = move |chunk_index| -> View {
            let sender = &row_sender;
            let range = compact_list_range(chunk_index, rows_per_column, row_count);
            let mut cells: Vec<View> = Vec::with_capacity(range.len());
            for index in range {
                let Some(row) = rows.paint(index) else {
                    continue;
                };
                let on_press = sender.clone().callback(move |info: PointerEventInfo| {
                    // 列表 / 内容两种流式视图都接中键：Win11 观感开后台标签，
                    // Win10 观感开新窗口（由 `middle_open` 分派），不能只在一种观感下生效。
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
                    sender,
                    (!NATIVE_DRAG).then_some(&drag),
                    &marquee,
                    index,
                );
                let on_release = row_release_callback(sender, &drag, row.id.as_ref());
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
                let position = rows
                    .entry_at(index)
                    .map(|entry| entry_position(&listed, entries.len(), entry));
                let view = row_view(
                    &row,
                    position,
                    &tokens,
                    window_active,
                    icon_side,
                    layout,
                    &[],
                    &[],
                    column_width,
                    Some(column_width),
                    None,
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
                        drag_items: native_drag_items(sender, &drag, row.id.as_ref()),
                        drop: row.dest.clone().map(|dest| row_drop(sender, dest)),
                    },
                );
                let entry = visible_entry_at(&entries, &rows.groups, index).map(Arc::as_ref);
                cells.push(item_info_tip_view(view, entry, &row, shell_tip.as_ref(), &tokens));
            }
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .spacing(0.0)
                .width(column_width)
                .children(cells)
                .into()
        };
        // 列键只标识横向槽位。布局、外观或分组改变时更新已实现的列，保留滚动位置。
        let mut revision = DefaultHasher::new();
        (
            self.listing_revision(),
            matches!(layout, RowLayout::Content),
            rows_per_column,
            column_width.to_bits(),
        ).hash(&mut revision);
        let source = VirtualSource::new(revision.finish(), column_count, Key::from, make_column)
            .with_key_set_revision(column_count as u64)
            // 横向列表的每一项是一整列，宽度固定为 `column_width`。列容器在内容异步
            // 填充前以零宽度参与测量时，横向滚动范围会随已实现列反复重算而抖动。
            .with_fixed_column_width(column_width);
        let content = ItemsRepeater::new()
            .element_ref(&self.compact_list)
            .layout_orientation(Orientation::Horizontal)
            .virtual_source(source);

        let keys = context.sender();
        let page_rows = self.viewport_rows;
        let on_key = RoutedCallback::new(move |info: KeyEventInfo| {
            // 行内改名时按键归编辑框。
            if inline_editing {
                return false;
            }
            let _ = keys.send(Msg::Key {
                key: info.key,
                modifiers: info.modifiers,
                page_rows,
            });
            // 与详细信息一致：方向键交给 core，避免 ScrollViewer 同时滚一屏。
            true
        });
        // 键入定位：字符事件只会发给有焦点的元素，行里敲字母会冒泡到这一层。
        // 控制字符（Ctrl 组合）与 Alt 组合不进前缀，交给快捷键。
        let typed_sender = context.sender().clone();
        let typed = RoutedCallback::new(move |info: CharacterEventInfo| {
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
        // 滑块覆盖视口边缘：按下滑块时事件会冒泡到列表背景，必须排除滚动条槽位，
        // 否则会清掉选区并启动框选，拖动期间反复重建视图导致滑块抖动。
        let background_end_x = background_right_edge(self.content_width(), None, &tokens);
        let background_end_y = background_bottom_edge(self.listing_height(), &tokens);
        let scroll_input = self.listing_scroll_input();
        let background_sender = sender.clone();
        let on_background = Callback::new(move |info: PointerEventInfo| {
            if info.x >= background_end_x || info.y >= background_end_y {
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
        let move_sender = sender.clone();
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
        let end_sender = sender.clone();
        let on_marquee_end = Callback::new(move |_: PointerEventInfo| {
            if end_tracker.armed.get() {
                let _ = end_sender.send(Msg::MarqueeEnd);
            }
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
                        .horizontal_scroll_bar_visibility(scrollbar_visibility(&tokens))
                        .vertical_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                        .content(Border::new()
                            .background(Color::transparent())
                            .on_pointer_wheel_changed(wheel)
                            .min_width(self.content_width())
                            .content(content)),
                    self.marquee_overlay(&tokens),
                )),
            )
            .into()
    }

    /// 先按可见分组定位视觉行，再实现键盘或重命名目标所在列。
    pub(in crate::explorer) fn reveal_flow_entry(&self, index: usize) {
        if self.search_results_cards()
            || !matches!(self.listing_view_mode(), ViewMode::List | ViewMode::Content)
        {
            return;
        }
        let Some(visual) = self.visual_index_of_entry(index) else {
            return;
        };
        let per_column = list_rows_per_column(self.viewport_rows, &self.theme.tokens);
        let _ = self.compact_list.request_item_into_view(visual / per_column);
    }
}
