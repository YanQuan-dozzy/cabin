//! 指针交互：行点击 / 悬停、行内重命名、框选、拖放。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use super::super::*;

impl ExplorerView {
    pub(in crate::explorer) fn update_interaction(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::TypeAhead(ch) => {
                // 搜索框 / 地址栏在编辑时不抢：字符事件只会发给有焦点的元素，这里再兜一层，
                // 免得受控输入与列表选择同时动。
                if self.search_focused || self.address_editing {
                    return;
                }
                if self.core.type_ahead_push(ch) {
                    self.bump_rows();
                    if let Some(index) = self.core.selection.focus() {
                        self.reveal_listing_entry(index);
                    }
                }
            }
            Msg::RowMiddle { index } => {
                // 行号是视觉行，分组时先换算回条目下标。
                if let Some(index) = self.entry_at(index) {
                    self.middle_open(index, context);
                }
            }
            Msg::RowPressed {
                index,
                modifiers,
                window_x,
                window_y,
                checkbox,
            } => {
                // 先记坐标：这个手势落在行上，冒泡到背景时不能再算"点空白"。
                self.row_press_at = Some((window_x, window_y));
                self.drop_hover = None;
                // 点击等于"重新开始输"：原生点完另一项再敲字母，不会接着上一次的前缀。
                self.core.type_ahead_reset();
                // 新的一次按下：上一次手势留下的起点一律作废（下面按语义重新记）。
                self.drag.clear();
                // 上一次框选如果没收到松开（例如在窗口外松手），这里兜底结束。
                self.end_marquee();
                if std::mem::take(&mut self.press_in_rename_box) {
                    // 点在自己那个输入框里：光标定位 / 拉选区，不打断编辑。
                    return;
                }
                // 点在改名框外面（本行别处或另一行）：原生就是放弃这次改名，
                // 然后照常处理这次点击（选中那一行 / 空白处再清空选择）。
                let editing_row = self.entry_at(index).is_some_and(|entry| {
                    self.rename.as_ref().is_some_and(|rename| {
                        self.core
                            .visible_entries()
                            .get(entry)
                            .is_some_and(|item| item.id == rename.item)
                    })
                });
                if self.rename.take().is_some() {
                    self.bump_rows();
                }
                // 分组标题：点一下折叠 / 展开（原生行为），不参与选中与双击。
                if let Some(label) = self.group_header_at(index) {
                    self.toggle_group(&label);
                    return;
                }
                // 分组标题行吞掉点击：它不对应任何条目，选中 / 双击都没有意义。
                // 拖动起点记**视觉行号**：行回调只认视觉行，`begin_drag` 再换算回条目。
                let visual = index;
                let Some(index) = self.entry_at(index) else {
                    return;
                };
                // 点在自己那一行（框外面）：结束编辑就行，别再当成"重新选中 / 双击打开"。
                if editing_row {
                    return;
                }
                self.press_item(index, visual, (window_x, window_y), modifiers, checkbox, context);
            }
            Msg::RowClickReleased { source, click } => {
                let Some(index) = self
                    .core
                    .visible_entries()
                    .iter()
                    .position(|entry| entry.id == source)
                else {
                    return;
                };
                match click {
                    DragClick::Select => self.core.selection.set_single(index),
                    DragClick::Toggle => self.core.selection.toggle(index),
                    DragClick::Extend => self.extend_to_listing_entry(index),
                }
                self.bump_rows();
            }
            Msg::RowDragBegan => self.last_press = None,
            Msg::RowHover { index, inside } => {
                // 行内改名时不能重建行：`VirtualSource` 一重建，编辑框会重新创建并丢焦点。
                if self.rename.is_some() {
                    return;
                }
                // 框选期间鼠标扫过的行只应被"框住"，不该额外亮一层悬停底色。
                if self.marquee.is_some() {
                    return;
                }
                // 悬停记的是条目下标（行状态按条目算），标题行没有条目。
                let entry = self.entry_at(index);
                if inside {
                    if entry.is_some() && entry != self.row_hover {
                        self.row_hover = entry;
                        self.track_item_info_tip(context);
                        self.bump_rows();
                    }
                } else if entry.is_some() && self.row_hover == entry {
                    self.row_hover = None;
                    self.item_info_tip.clear();
                    self.bump_rows();
                }
            }
            Msg::ListBackgroundPressed {
                window_x,
                window_y,
                x,
                y,
                right,
                left,
                modifiers,
            } => {
                // 同一个手势已经在行上处理过（冒泡上来），不能再当成"点空白"。
                if self.row_press_at.take() == Some((window_x, window_y)) {
                    return;
                }
                self.drag.clear();
                self.drop_hover = None;
                // 空白点击同样结束编辑（有些情况下按下不会先让输入框失焦）。
                self.press_in_rename_box = false;
                if self.rename.take().is_some() {
                    self.bump_rows();
                }
                if right {
                    self.end_marquee();
                    // 原生在空白处右键会先取消选择，再弹背景菜单。
                    if !self.core.selection.is_empty() {
                        self.core.selection.clear();
                        self.bump_rows();
                        self.sync_preview(context);
                    }
                    self.queue_background_menu(
                        context, Some((window_x, window_y)), modifiers.contains(InputModifiers::SHIFT),
                    );
                    return;
                }
                if !left {
                    return;
                }
                // 空白处左键：先按原生取消选择（Ctrl 按住时保留，框选是累加的）。
                let additive = modifiers.contains(InputModifiers::CONTROL);
                if !additive && !self.core.selection.is_empty() {
                    self.core.selection.clear();
                    self.bump_rows();
                    self.sync_preview(context);
                }
                self.end_marquee();
                let geometry = self.marquee_geometry();
                let icons = self.marquee_icon_layout();
                self.marquee_generation = self.marquee_generation.wrapping_add(1);
                let generation = self.marquee_generation;
                self.marquee = Some(Marquee {
                    generation,
                    anchor: (x, y),
                    current: (x, y),
                    // 列表背景的坐标原点：窗口坐标减去相对坐标。行回调采样到的行顶边
                    // 也换算到同一套列表坐标里，才能反推滚动偏移。
                    list_origin: (window_x - x, window_y - y),
                    base_selection: if additive { self.core.selection.iter().collect() } else { Vec::new() },
                    active: false,
                    geometry,
                    icons,
                    content_anchor: None,
                    last_content_point: None,
                    pointer: [window_x, window_y],
                    overlay: None,
                    entries_epoch: self.core.entries_epoch(),
                    groups_epoch: self.group_slots_epoch,
                });
                // 采样到本次手势之前的位置一律作废：滚动过之后旧样本会把行号算错。
                self.marquee_tracker.armed.set(true);
                self.marquee_tracker.generation.set(generation);
                self.marquee_tracker.sample.set(None);
                self.row_hover = None;
                self.item_info_tip.clear();
                self.request_marquee_viewport(generation, [0.0; 2]);
                self.schedule_marquee_tick(generation, context);
            }
            Msg::MarqueeMove {
                window_x,
                window_y,
                left_down,
            } => {
                if !left_down {
                    self.end_marquee();
                    return;
                }
                self.update_marquee_pointer([window_x, window_y], context);
            }
            Msg::MarqueeEnd => self.end_marquee(),
            Msg::MarqueeTick(generation) => self.marquee_tick(generation, context),
            Msg::RowDragOver { dest, inside } => {
                // 只有目录会发这条消息；按目标 id 比较，分组 / 图标视图都不需要行号换算。
                let next = if inside { Some(dest) } else { None };
                if self.drop_hover != next {
                    self.drop_hover = next;
                    self.bump_rows();
                }
            }
            Msg::FilesDropped { target, data } => {
                self.drop_hover = None;
                self.nav_drop_hover = None;
                // 松手落下就不再悬停：取消可能已经排上的弹簧展开。
                self.nav_spring = None;
                self.drop_files(target, data, context)
            }
            Msg::RowDragStart { index } => self.begin_drag(index, context),
            Msg::RowDragDone { effect, error } => {
                if let Some(error) = error {
                    self.notice = Some(tr_args("拖放失败：{error}", &[("error", &error.to_string())]));
                } else if effect & windows::Win32::System::Ole::DROPEFFECT_MOVE.0 != 0 {
                    // 移动会改掉源目录内容，刷新一次；复制不需要。
                    self.reload(context);
                }
            }
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_interaction 收到不属于本域的消息"),
        }
    }

    fn request_marquee_viewport(&self, generation: u64, delta: [f64; 2]) {
        let tracker = Rc::clone(&self.marquee_tracker);
        let _ = self.marquee_viewport.request_scroll_viewport(delta, move |result| {
            let Ok(viewport) = result else { return };
            if tracker.armed.get() && tracker.generation.get() == generation {
                tracker.viewport.set(Some((generation, viewport)));
            }
        });
    }

    fn schedule_marquee_tick(&mut self, generation: u64, context: &ComponentContext<Self>) {
        self.marquee_timer = Some(context.set_timeout(
            std::time::Duration::from_millis(32),
            Msg::MarqueeTick(generation),
        ));
    }

    fn marquee_tick(&mut self, generation: u64, context: &ComponentContext<Self>) {
        if !self.marquee.as_ref().is_some_and(|marquee| marquee.generation == generation) {
            return;
        }
        self.marquee_timer = None;
        // 指针移到窗口外后 XAML 可能不再投递移动和松开，鼠标静止时定时器也继续步进。
        if !cabin_shell_win::drag::left_button_down() {
            self.end_marquee();
            return;
        }
        if let Some((x, y)) = cursor_client_dip(self.hwnd) {
            self.update_marquee_pointer([x, y], context);
        }
        let Some(marquee) = &self.marquee else { return };
        let mut delta = [0.0; 2];
        let clip = self.marquee_tracker.viewport.get()
            .filter(|(id, _)| marquee.active && *id == generation)
            .and_then(|(_, viewport)| self.marquee_clip(viewport));
        if let Some([left, top, right, bottom]) = clip {
            let [x, y] = marquee.pointer;
            let pitch = marquee.icons.as_ref().map_or(marquee.geometry.pitch, |icons| icons.size[1]);
            if marquee.icons.is_none() && marquee.geometry.flows_horizontally() {
                delta[0] = marquee_scroll_step(x, left, right, pitch);
            } else {
                delta[1] = marquee_scroll_step(y, top, bottom, pitch);
            }
        }
        self.request_marquee_viewport(generation, delta);
        self.schedule_marquee_tick(generation, context);
    }

    fn marquee_clip(&self, viewport: ScrollViewport) -> Option<[f64; 4]> {
        let pane = self.body_pane_widths();
        let left = pane.navigation + pane.nav_divider;
        let right = (left + pane.files).min(viewport.origin[0] + viewport.size[0]);
        let top = viewport.origin[1] + self.marquee_header_height();
        let bottom = viewport.origin[1] + viewport.size[1];
        (right > left && bottom > top).then_some([left, top, right, bottom])
    }

    fn marquee_header_height(&self) -> f64 {
        if self.listing_view_mode() == ViewMode::Details {
            self.theme.tokens.header_height
        } else {
            0.0
        }
    }

    fn update_marquee_pointer(&mut self, pointer: [f64; 2], context: &ComponentContext<Self>) {
        let Some(marquee) = self.marquee.as_ref() else { return };
        if marquee.entries_epoch != self.core.entries_epoch() || marquee.groups_epoch != self.group_slots_epoch {
            // 视觉位置换了含义。让下一次按下重建锚点，避免迟到的滚动消息选错项目。
            self.end_marquee();
            return;
        }
        let header = self.marquee_header_height();
        let frame = self.marquee_tracker.viewport.get().and_then(|(generation, viewport)| {
            (generation == marquee.generation).then_some(viewport)
        }).and_then(|viewport| self.marquee_clip(viewport).map(|clip| (viewport, clip)));
        let Some(marquee) = self.marquee.as_mut() else { return };
        marquee.pointer = pointer;
        marquee.current = (pointer[0] - marquee.list_origin.0, pointer[1] - marquee.list_origin.1);
        marquee.active |= exceeds_drag_threshold(
            marquee.current.0 - marquee.anchor.0,
            marquee.current.1 - marquee.anchor.1,
        );

        let hits = if let Some((viewport, [left, top, right, bottom])) = frame {
            let origin = [viewport.origin[0], viewport.origin[1] + header];
            let to_content = |window: [f64; 2]| [
                window[0] - origin[0] + viewport.offset[0],
                window[1] - origin[1] + viewport.offset[1],
            ];
            let anchor = *marquee.content_anchor.get_or_insert_with(|| to_content([
                marquee.anchor.0 + marquee.list_origin.0,
                marquee.anchor.1 + marquee.list_origin.1,
            ]));
            if !marquee.active {
                return;
            }
            let point = [pointer[0].clamp(left, right), pointer[1].clamp(top, bottom)];
            let anchor_window = [
                (anchor[0] + origin[0] - viewport.offset[0]).clamp(left, right),
                (anchor[1] + origin[1] - viewport.offset[1]).clamp(top, bottom),
            ];
            marquee.overlay = Some([
                point[0].min(anchor_window[0]) - viewport.origin[0],
                point[1].min(anchor_window[1]) - viewport.origin[1],
                (point[0] - anchor_window[0]).abs(),
                (point[1] - anchor_window[1]).abs(),
            ]);
            let current = to_content(point);
            if marquee.last_content_point.replace(current) == Some(current) {
                return;
            }
            if let Some(icons) = &marquee.icons {
                icons.layout.entries_in_rect([
                    anchor[0].min(current[0]), anchor[1].min(current[1]),
                    anchor[0].max(current[0]), anchor[1].max(current[1]),
                ], icons.size, icons.header)
            } else {
                let geometry = MarqueeGeometry { inset: 0.0, ..marquee.geometry };
                self.marquee_hits(geometry, (anchor[0], anchor[1]), (current[0], current[1]), (0.0, 0.0))
            }
        } else if marquee.active && marquee.icons.is_none() {
            // WinUI 尚未报告有效视口时沿用行采样，普通行框选仍可响应。
            let (geometry, anchor, current) = (marquee.geometry, marquee.anchor, marquee.current);
            let Some(shift) = self.marquee_shift(geometry) else { return };
            self.marquee_hits(geometry, anchor, current, shift)
        } else {
            return;
        };

        let base = self.marquee.as_ref().into_iter().flat_map(|marquee| marquee.base_selection.iter().copied());
        if self.core.selection.select_many(base.chain(hits), false) {
            self.bump_rows();
            self.sync_preview(context);
        }
    }

    /// 详细信息、列表、内容和图标视图共用同一套按下选项的语义。
    pub(in crate::explorer) fn press_item(
        &mut self,
        index: usize,
        visual: usize,
        at: (f64, f64),
        modifiers: InputModifiers,
        checkbox: bool,
        context: &ComponentContext<Self>,
    ) {
        if checkbox {
            self.core.selection.toggle(index);
            self.bump_rows();
            return;
        }

        let native = NATIVE_DRAG
            && self.core.visible_entries()[index].id.as_path().is_some();
        let selected = self.core.selection.contains(index);
        let click = if modifiers.contains(InputModifiers::SHIFT) {
            if native && selected {
                // Shift 也可以在起拖前按住，表示移动整批已选项。
                Some(DragClick::Extend)
            } else {
                self.extend_to_listing_entry(index);
                self.bump_rows();
                None
            }
        } else if modifiers.contains(InputModifiers::ALT) {
            // 原生 Alt+双击 = 属性（与 Alt+Enter 同效）；第一下仍按普通单击选中，
            // 按住 Alt 起拖仍交给拖放协商创建快捷方式。
            let now = Instant::now();
            let double = matches!(
                self.last_press,
                Some((last, at)) if last == index && now.duration_since(at).as_millis() < double_click_window_ms()
            );
            self.last_press = Some((index, now));
            if double {
                self.last_press = None;
                self.core.selection.set_single(index);
                self.bump_rows();
                self.begin_properties(context);
                return;
            }
            if native && selected {
                Some(DragClick::Select)
            } else {
                self.core.selection.set_single(index);
                self.bump_rows();
                None
            }
        } else if modifiers.contains(InputModifiers::CONTROL) {
            // 原生「Ctrl + 双击文件夹」在新窗口打开（Microsoft 的 Explorer 鼠标快捷表）。
            // 第一次按下的选择切换照旧保留，只有第二次落在双击窗内才换成开窗，
            // 与原生「第一下先选中、第二下开窗」的手感一致。
            let now = Instant::now();
            let double = matches!(
                self.last_press,
                Some((last, at)) if last == index && now.duration_since(at).as_millis() < double_click_window_ms()
            );
            self.last_press = Some((index, now));
            let folder_path = double
                .then(|| self.core.visible_entries().get(index))
                .flatten()
                .filter(|entry| entry.is_dir)
                .and_then(|entry| entry.navigation_target().as_path().map(Path::to_path_buf));
            if let Some(path) = folder_path {
                self.last_press = None;
                self.open_new_window_at(Some(path), context);
                return;
            }
            if native && selected {
                // 按住 Ctrl 从已选项起拖时，Ctrl 仍可用于指定复制。
                Some(DragClick::Toggle)
            } else {
                self.core.selection.toggle(index);
                self.bump_rows();
                None
            }
        } else {
            let now = Instant::now();
            let double = matches!(
                self.last_press,
                Some((last, at)) if last == index && now.duration_since(at).as_millis() < double_click_window_ms()
            );
            self.last_press = Some((index, now));
            if double {
                self.core.selection.set_single(index);
                self.bump_rows();
                self.open(index, context);
                return;
            }
            if native && selected && self.core.selection.len() > 1 {
                // 只有普通单击才收起多选，起拖时仍带上完整的选择。
                Some(DragClick::Select)
            } else {
                self.core.selection.set_single(index);
                self.bump_rows();
                None
            }
        };

        if native {
            self.arm_native_drag(index, click);
        } else if !NATIVE_DRAG {
            self.drag.press(visual, at.0, at.1);
        }
    }

    fn arm_native_drag(&self, index: usize, click: Option<DragClick>) {
        let entries = self.core.visible_entries();
        let source = &entries[index].id;
        let items = std::iter::once(index)
            .chain(self.core.selection.iter().filter(|&selected| selected != index))
            .filter_map(|index| {
                let entry = entries.get(index)?;
                Some(DragItem {
                    path: Rc::from(entry.id.as_path()?.to_string_lossy().as_ref()),
                    is_dir: entry.is_dir,
                })
            })
            .collect();
        let source_folder = self
            .core
            .active_location()
            .and_then(|location| location.as_path().map(Path::to_path_buf));
        self.drag.arm_native(NativeDragPress {
            source: source.clone(),
            click,
            payload: DragPayload { items, source_folder },
        });
    }

    /// 处理外部拖入：只接受文件 / 文件夹。
    ///
    /// 快捷方式由 WinUI 在实际 Drop 事件上协商 Link，普通文件传输仍用内部文件操作。
    pub(in crate::explorer) fn drop_files(
        &mut self,
        target: Option<EntryId>,
        data: DroppedData,
        context: &ComponentContext<Self>,
    ) {
        let (items, shortcut, right) = match data {
            DroppedData::StorageItems(items) => (items, false, None),
            DroppedData::ShortcutItems(items) => (items, true, None),
            DroppedData::RightDragItems { items, copy, move_items, link } => {
                (items, false, Some(cabin_core::drag::RightDropOptions { copy, move_items, link }))
            }
            _ => {
                self.notice = Some(tr("只支持拖入文件 / 文件夹").to_string());
                return;
            }
        };
        let dest = target.or_else(|| {
            self.core
                .tabs
                .active()
                .map(|tab| tab.location.clone())
        });
        let Some(dest) = dest else {
            return;
        };
        if right.is_some() && items.iter().any(|item| !Path::new(&item.path).is_absolute()) {
            self.notice = Some(tr("右键拖放需要所有项目都有完整文件系统路径").to_string());
            return;
        }
        if shortcut && items.iter().any(|item| !Path::new(&item.path).is_absolute()) {
            self.notice = Some(tr("拖入项中有项目缺少文件系统路径，无法创建快捷方式").to_string());
            return;
        }
        let ids: Vec<EntryId> = items
            .iter()
            .filter(|item| !item.path.is_empty())
            .map(|item| EntryId::from_path(Arc::from(Path::new(item.path.as_str()))))
            .collect();
        if ids.is_empty() {
            return;
        }
        if let Some(options) = right {
            let options = options.for_target(&ids, &dest);
            if options.copy || options.move_items || options.link {
                if self.uses_overlay_menus() {
                    let rows = self.right_drop_menu_rows(&ids, &dest, options);
                    self.open_context_menu_here(rows);
                } else {
                    // 菜单期间切换标签也不重读选择和当前目录。
                    self.queue_context_menu(context, move |owner, position| Msg::RightDropChosen {
                        items: ids,
                        dest,
                        choice: cabin_shell_win::right_drop_menu(owner, position, options),
                    });
                }
            }
            return;
        }
        if shortcut {
            self.drop_shortcuts(ids, dest, context);
            return;
        }
        // 拖到自己的子目录也无法完成，直接取消，避免进入冲突检查或 Shell 文件操作。
        if let Some(destination) = dest.as_path() {
            let destination = cabin_core::folder_view::normalize(&destination.to_string_lossy());
            if ids.iter().filter_map(EntryId::as_path).any(|source| {
                let source = cabin_core::folder_view::normalize(&source.to_string_lossy());
                Path::new(&destination).starts_with(Path::new(&source))
            }) {
                return;
            }
        }
        if self.shell.is_none() {
            self.notice = Some(tr("Shell 线程不可用，无法接收拖入的文件").to_string());
            return;
        }
        // 普通移动由 Cabin 稍后执行。不要向拖放来源报告 Move，否则来源也可能移除文件。
        // 原生按卷决定默认效果：同卷移动、跨卷复制；`Ctrl` 强制复制，`Shift` 强制移动。
        let modifiers = cabin_shell_win::drop_modifiers();
        let intent = DropIntent::from_modifiers(
            modifiers.ctrl,
            modifiers.shift,
            same_volume(&ids, &dest),
        );
        self.transfer_drop(ids, dest, intent.clip_mode(), context);
    }

    pub(in crate::explorer) fn transfer_drop(
        &mut self,
        ids: Vec<EntryId>,
        dest: EntryId,
        mode: ClipMode,
        context: &ComponentContext<Self>,
    ) {
        let undo = transfer_undo(mode, &ids, &dest);
        context.spawn_background(move |_| {
            let conflicts = transfer_conflicts(&ids, &dest);
            Msg::TransferChecked {
                op: TransferOp {
                    mode,
                    items: ids,
                    dest,
                    rename_on_collision: false,
                    cut_sequence: None,
                    undo,
                },
                conflicts,
            }
        });
    }
    /// 发起系统拖放。
    ///
    /// `SHDoDragDrop` 会接管鼠标并跑一个嵌套消息循环。这个循环**不能跑在 UI 线程上**：
    /// 组件的 `update` 是在 XAML 派发回调里就地执行的，而 WinUI 的输入管线不接受嵌套模态
    /// 循环——现场表现是拖影停在屏幕上不跟手、松手后循环没有出口、整窗只剩忙碌光标。
    /// 所以整段拖放交给 `start_detached` 的一次性 STA 线程，
    /// UI 线程只收 `Msg::RowDragDone`，期间照常派发消息。
    pub(in crate::explorer) fn begin_drag(&mut self, visual: usize, context: &ComponentContext<Self>) {
        // 行回调给的是视觉行号：分组时中间夹着标题行，先换算回条目下标。
        let Some(index) = self.entry_at(visual) else {
            return;
        };
        if self.rename.is_some() || index >= self.core.len() || self.hwnd == 0 {
            return;
        }
        // 拖动的是"当前选择"。拖一个没被选中的行时先把它选中，与 Explorer 一致。
        if !self.core.selection.contains(index) {
            self.core.selection.set_single(index);
            self.bump_rows();
        }
        self.drag_selection(cabin_shell_win::drag::DragButton::Left, context);
    }

    pub(in crate::explorer) fn drag_selection(
        &mut self,
        button: cabin_shell_win::drag::DragButton,
        context: &ComponentContext<Self>,
    ) {
        let Some(mut folder) = self
            .core
            .tabs
            .active()
            .map(|tab| tab.location.clone())
        else {
            return;
        };
        let items = self.core.selected_ids();
        // 图库 / 搜索结果是跨目录聚合：没有共同父目录可交给 Shell，用第一项的所在目录
        // 起拖。跨目录的项由 Shell 层退回完整 PIDL（`drag_data_object` 里的分支）。
        if folder.as_path().is_none() {
            if let Some(parent) = items
                .iter()
                .filter_map(EntryId::as_path)
                .filter_map(Path::parent)
                .next()
            {
                folder = EntryId::from(parent.to_path_buf());
            }
        }
        let hwnd = self.hwnd;
        let completion = context.completion();
        let started = cabin_shell_win::drag::start_button_detached(hwnd, folder, items, button, move |result| {
            let (effect, error) = match result {
                Ok(effect) => (effect.0, None),
                Err(error) => (0, Some(error.to_string())),
            };
            let _ = completion.complete(Msg::RowDragDone { effect, error });
        });
        if !started {
            self.notice = Some(tr("拖放失败：无法启动拖放线程").to_string());
        }
    }
}
