use super::*;

impl ExplorerView {
    /// 键盘语义。
    ///
    /// 只做"翻译"：把按键变成 `SelectionModel` 的操作，再决定要不要打开/导航。
    /// 这样键盘和鼠标走的是同一套语义，不会出现"键盘选得对、鼠标选得错"的分裂。
    pub(in crate::explorer) fn handle_key(
        &mut self,
        key: VirtualKey,
        modifiers: InputModifiers,
        page_rows: usize,
        context: &ComponentContext<Self>,
    ) {
        let ctrl = modifiers.contains(InputModifiers::CONTROL);
        let shift = modifiers.contains(InputModifiers::SHIFT);
        let alt = modifiers.contains(InputModifiers::ALT);

        // Ctrl+Shift+1..8 切视图。原生在空目录里也生效，所以放在"有没有条目"之前。
        // 26300 起两族都有 8 档（含「内容」），这里不再需要按观感忽略档位。
        if let Some(mode) = view_mode_for_shortcut(key, modifiers) {
            self.switch_view(mode, context);
            return;
        }

        if let Some(shortcut) = tab_switch_shortcut(key, modifiers).filter(|_| self.tabs_visible())
        {
            let target = self
                .active_tab_index()
                .and_then(|active| shortcut.target(active, self.core.tabs.tabs().len()));
            if let Some(index) = target {
                self.select_tab(index, context);
            }
            return;
        }

        // 与"目录里有没有条目"无关的快捷键先处理。空目录里 F5 / 新建同样要能用。
        match key {
            VirtualKey::P if alt && !ctrl && !modifiers.contains(InputModifiers::WINDOWS) => {
                if shift {
                    self.update_panes(Msg::ToggleDetailsPane, context);
                } else {
                    self.toggle_preview();
                }
                return;
            }
            VK_F3 => {
                let _ = context
                    .sender()
                    .send(Msg::FocusSearchEditor { attempt: 0 });
                return;
            }
            VirtualKey::D if alt => {
                self.begin_address_edit(context);
                return;
            }
            VirtualKey::D if modifiers == InputModifiers::CONTROL => {
                self.delete_selection(context);
                return;
            }
            VK_NUMPAD_ADD if modifiers == InputModifiers::CONTROL => {
                // 只有详细信息列表绘制列；其他视图不应修改记住的列宽。
                if !self.is_this_pc() && self.listing_view_mode() == ViewMode::Details {
                    self.autofit_columns();
                }
                return;
            }
            VirtualKey::E if ctrl && shift => {
                // 原生「展开到当前文件夹」。
                if let Some(path) = self.current_path() {
                    self.expand_nav_to(&path, context);
                }
                return;
            }
            VirtualKey::E if ctrl => {
                // 原生 Ctrl+E 与 F3 同效：把焦点交给搜索框。
                let _ = context
                    .sender()
                    .send(Msg::FocusSearchEditor { attempt: 0 });
                return;
            }
            VirtualKey::LEFT if alt => {
                self.go_back(context);
                return;
            }
            VirtualKey::BACK if modifiers == InputModifiers::NONE => {
                self.go_back(context);
                return;
            }
            VirtualKey::RIGHT if alt => {
                self.go_forward(context);
                return;
            }
            VirtualKey::UP if alt => {
                self.goto_parent(context);
                return;
            }
            // 原生：Alt+↓ 与地址栏右端的下箭头同效，弹位置历史。
            VirtualKey::DOWN if alt => {
                self.show_address_history(context);
                return;
            }
            VK_F4 => {
                self.show_address_history(context);
                return;
            }
            // 键盘唤起上下文菜单：有选中项给条目菜单，空选择给文件夹背景菜单。
            VK_APPS => {
                self.keyboard_menu(context);
                return;
            }
            VK_F10 if shift => {
                self.keyboard_menu(context);
                return;
            }
            VK_F1 => {
                self.begin_shortcuts();
                return;
            }
            // 原生 F11：在窗口全屏与普通窗口之间切换。
            VK_F11 => {
                self.toggle_fullscreen();
                return;
            }
            VirtualKey::ENTER if alt => {
                self.begin_properties(context);
                return;
            }
            // 原生 Ctrl+Shift+Enter：以管理员身份运行选中的程序。
            VirtualKey::ENTER if ctrl && shift => {
                self.run_as_admin_selected(context);
                return;
            }
            VirtualKey::C if ctrl && shift => {
                self.copy_paths(context);
                return;
            }
            VirtualKey::C if ctrl => {
                self.copy_to_clipboard(ClipMode::Copy, context);
                return;
            }
            VirtualKey::X if ctrl => {
                self.copy_to_clipboard(ClipMode::Cut, context);
                return;
            }
            // 原生 Ctrl+Shift+V：粘贴为快捷方式，不是普通粘贴。
            VirtualKey::V if ctrl && shift => {
                self.paste_shortcut(context);
                return;
            }
            VirtualKey::V if ctrl => {
                self.paste(context);
                return;
            }
            VirtualKey::N if ctrl && shift => {
                self.begin_new_folder();
                return;
            }
            VirtualKey::N if ctrl => {
                self.open_new_window(context);
                return;
            }
            VirtualKey::L if ctrl => {
                self.begin_address_edit(context);
                return;
            }
            VirtualKey::F if ctrl && shift => {
                // 筛选当前列表（即时过滤已加载的行）。Ctrl+F 仍然是搜索。
                return;
            }
            VirtualKey::F if ctrl => {
                // 焦点交给搜索框；元素还没发布时由它自己重试。
                let _ = context
                    .sender()
                    .send(Msg::FocusSearchEditor { attempt: 0 });
                return;
            }
            VirtualKey::Z if ctrl => {
                self.undo_last(context);
                return;
            }
            VirtualKey::Y if ctrl => {
                self.redo_last(context);
                return;
            }
            VirtualKey::T if ctrl && shift => {
                self.reopen_closed_tab(context);
                return;
            }
            VirtualKey::T if ctrl => {
                self.new_tab(context);
                return;
            }
            VirtualKey::W if ctrl => {
                if let Some(index) = self.active_tab_index() {
                    self.close_tab_at(index, context);
                }
                return;
            }
            VK_F5 => {
                if self.core.is_searching() {
                    self.refresh_search(context);
                    return;
                }
                if !self.is_home() {
                    self.refresh_recent_files(context);
                    self.refresh_file_favorites(context);
                }
                self.reload(context);
                return;
            }
            _ => {}
        }

        let count = self.core.len();
        if count == 0 {
            return;
        }
        let extend = shift;
        let previous_focus = self.core.selection.focus();
        if self.grouped_rows() && matches!(key, VirtualKey::UP | VirtualKey::DOWN
            | VirtualKey::LEFT | VirtualKey::RIGHT | VirtualKey::HOME | VirtualKey::END
            | VirtualKey::PAGE_UP | VirtualKey::PAGE_DOWN)
        {
            if let Some(index) = self.grouped_focus_target(key, previous_focus, page_rows) {
                if extend {
                    self.extend_to_listing_entry(index);
                } else {
                    self.core.selection.set_single(index);
                }
                self.bump_rows();
                self.reveal_listing_entry(index);
            }
            return;
        }
        let focus = previous_focus.unwrap_or(0);
        // 图标网格按「一行几格」上下移动；其余视图是逐行，步长为 1。
        let vertical = self.vertical_focus_step();

        match key {
            VirtualKey::DOWN => self.core.selection.move_focus(
                (focus + vertical).min(count - 1),
                count,
                extend,
            ),
            VirtualKey::UP => self
                .core
                .selection
                .move_focus(focus.saturating_sub(vertical), count, extend),
            // 图标网格里左右就是一格；详细信息 / 列表里是相邻行（原生的左右是树展开，
            // 本项目的列表没有层级，按相邻项处理更符合预期）。
            VirtualKey::RIGHT => self.core.selection.move_focus(
                (focus + 1).min(count - 1),
                count,
                extend,
            ),
            VirtualKey::LEFT => self
                .core
                .selection
                .move_focus(focus.saturating_sub(1), count, extend),
            VirtualKey::PAGE_DOWN => self
                .core
                .selection
                .move_focus((focus + page_rows).min(count - 1), count, extend),
            VirtualKey::PAGE_UP => self.core.selection.move_focus(
                focus.saturating_sub(page_rows),
                count,
                extend,
            ),
            VirtualKey::HOME => self.core.selection.focus_edge(false, count, extend),
            VirtualKey::END => self.core.selection.focus_edge(true, count, extend),
            VirtualKey::A if ctrl => {
                self.select_all_listed_entries();
            }
            VirtualKey::ENTER => {
                if let Some(index) = self.core.selection.primary() {
                    self.open(index, context);
                    return;
                }
            }
            VirtualKey::DELETE if shift => {
                self.begin_permanent_delete();
                return;
            }
            VirtualKey::DELETE => {
                self.delete_selection(context);
                return;
            }
            VK_F2 => {
                self.begin_rename(context);
                return;
            }
            _ => return,
        }
        self.bump_rows();
        if key != VirtualKey::A && self.core.selection.focus() != previous_focus {
            if let Some(index) = self.core.selection.focus() {
                self.reveal_listing_entry(index);
            }
        }
    }

    pub(in crate::explorer) fn grouped_focus_target(&self, key: VirtualKey, focus: Option<usize>, page_rows: usize) -> Option<usize> {
        if !matches!(self.listing_view_mode(), ViewMode::Details | ViewMode::List | ViewMode::Content) {
            return self.grouped_icon_focus_target(key, focus, page_rows);
        }
        let order = &self.group_visible.order;
        let last = order.len().checked_sub(1)?;
        let rank = focus.and_then(|entry| self.group_visible.rank_of(entry));
        let target = match (key, rank) {
            (VirtualKey::HOME, _) => 0,
            (VirtualKey::END, _) => last,
            (_, None) => 0,
            (VirtualKey::LEFT | VirtualKey::UP, Some(rank)) => rank.saturating_sub(1),
            (VirtualKey::RIGHT | VirtualKey::DOWN, Some(rank)) => (rank + 1).min(last),
            (VirtualKey::PAGE_UP, Some(rank)) => rank.saturating_sub(page_rows.max(1)),
            (VirtualKey::PAGE_DOWN, Some(rank)) => rank.saturating_add(page_rows.max(1)).min(last),
            _ => return None,
        };
        order.get(target).copied()
    }

    /// 选择、键入定位和行内改名共享同一个虚拟项实现入口。
    pub(in crate::explorer) fn reveal_listing_entry(&mut self, index: usize) {
        self.explicit_listing_reveal();
        if self.grouped_rows() && self.visual_index_of_entry(index).is_none()
            && self.expand_listing_group(index)
        {
            self.bump_rows();
        }
        match (self.listing_view_mode(), self.search_results_cards()) {
            (_, true) | (ViewMode::Details, _) => {
                if let Some(visual) = self.visual_index_of_entry(index) {
                    let _ = self.details_repeater.request_item_into_view(visual);
                }
            }
            (ViewMode::List | ViewMode::Content, _) => self.reveal_flow_entry(index),
            _ => self.reveal_icon_entry(index),
        }
    }

    pub(in crate::explorer) fn expand_listing_group(&mut self, index: usize) -> bool {
        if self.collapsed_groups().is_empty() {
            return false;
        }
        let Some(entry) = self.core.entry(index) else {
            return false;
        };
        let label = if self.is_gallery() {
            gallery_month_order(entry).1
        } else {
            let Some(group_by) = self.core.group_by() else {
                return false;
            };
            group_order(group_by, entry, self.show_listing_extensions(), today_days()).1
        };
        self.expand_collapsed_group(&label)
    }

    pub(in crate::explorer) fn extend_to_listing_entry(&mut self, index: usize) {
        if self.grouped_rows() {
            self.core.selection.extend_in_order(index, &self.group_visible.order);
        } else {
            self.core.selection.extend_to(index);
        }
    }

    pub(in crate::explorer) fn listed_entry_count(&self) -> usize {
        if self.grouped_rows() { self.group_visible.order.len() } else { self.core.len() }
    }

    pub(in crate::explorer) fn select_all_listed_entries(&mut self) {
        if self.grouped_rows() {
            self.core.selection.select_many(self.group_visible.order.iter().copied(), false);
        } else {
            self.core.selection.select_all(self.core.len());
        }
    }

    /// 列头全选框与 `Ctrl+A` 共用的"全选 / 取消全选"。
    pub(in crate::explorer) fn toggle_all_listed(&mut self) {
        let count = self.listed_entry_count();
        if count == 0 {
            return;
        }
        if self.core.selection.len() == count {
            self.core.selection.clear();
        } else {
            self.select_all_listed_entries();
        }
    }
    /// 方向键上下移动的步长：图标网格是一行的格数，其它视图逐行（1）。
    ///
    /// 图标视图换成自绘网格后，方向键不再由 `GridView` 内建处理，必须把列数编进
    /// `focus` 的换算里，否则「下」会变成「右」。
    pub(in crate::explorer) fn vertical_focus_step(&self) -> usize {
        let mode = self.listing_view_mode();
        if matches!(
            mode,
            ViewMode::Details | ViewMode::List | ViewMode::Content
        ) {
            return 1;
        }
        let tokens = self.theme.tokens;
        let (cell_w, _) = tokens.listing_cell(mode, self.core.is_network());
        self.icon_grid_columns(cell_w)
    }

    /// 网格排版和方向键共用列数，Win11 先为滚动条让出空间。
    pub(in crate::explorer) fn icon_grid_columns(&self, cell_w: f64) -> usize {
        let tokens = self.theme.tokens;
        let width = if tokens.family.is_win11() {
            self.content_width() - tokens.scroll_overlay_gutter()
        } else {
            self.content_width()
        };
        icon_columns(width, cell_w)
    }

    /// 紧凑列表按估算名称宽度排版。Win10 保持原有列宽下限，Win11 的单列可用满视口。
    pub(in crate::explorer) fn flow_list_column_width(
        &self,
        layout: RowLayout,
        columns: usize,
    ) -> f64 {
        let tokens = self.theme.tokens;
        let base = match layout {
            RowLayout::Content => tokens.content_column_width,
            _ => list_column_width_for_name(self.longest_visible_list_name(), &tokens),
        };
        if tokens.family.is_win11() && layout == RowLayout::List {
            if columns == 1 {
                let checkbox_room = if self.core.settings.checkboxes {
                    tokens.checkbox_size + tokens.icon_gap / 2.0
                } else {
                    0.0
                };
                let icon_and_padding = tokens.list_icon_size
                    + tokens.icon_gap * 3.0
                    + tokens.row_inset * 2.0
                    + checkbox_room;
                return (self.longest_visible_list_name() + icon_and_padding)
                    .min(self.content_width())
                    .max(tokens.list_column_min);
            }
            return base;
        }
        base.min(self.content_width() / columns as f64)
            .max(tokens.list_column_min)
    }

    pub(in crate::explorer) fn longest_visible_list_name(&self) -> f64 {
        let tokens = self.theme.tokens;
        let font_size = tokens.file_font_size;
        let key = (
            self.core.entries_epoch(),
            self.group_slots_epoch,
            self.show_listing_extensions(),
            font_size.to_bits(),
        );
        if let Some((cached_key, width)) = self.row_cache.borrow().compact_name_width {
            if cached_key == key {
                return width;
            }
        }
        let rows = self.row_data();
        let width = if self.grouped_rows() {
            self.group_slots.iter().map(|slot| match slot {
                GroupSlot::Header { label, count, .. } => {
                    measure_text_width(&format!("{label} ({count})"), font_size, &tokens)
                }
                GroupSlot::Entry(index) => {
                    measure_text_width(&rows[*index].name, font_size, &tokens)
                }
            }).fold(0.0, f64::max)
        } else {
            longest_list_name_width(&rows, &tokens)
        };
        self.row_cache.borrow_mut().compact_name_width = Some((key, width));
        width
    }
}
