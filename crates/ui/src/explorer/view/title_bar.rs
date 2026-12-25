//! 标题栏与 Win10 快速访问工具栏。
use cabin_core::tab::TabCloseScope;
use cabin_ui_kit::{RibbonIcon, Tokens, ribbon_icon};

use super::super::*;

impl ExplorerView {
    pub(in crate::explorer) fn current_title(&self) -> String {
        self.core
            .tabs
            .active()
            .map(|tab| if tab.location == EntryId::Home {
                self.home_label().to_string()
            } else {
                tab.title.clone()
            })
            .unwrap_or_else(|| "Cabin".to_string())
    }
    pub(in crate::explorer) fn window_title(&self) -> String {
        // 原生 Explorer 的标题栏就是当前文件夹名，不拼应用名。
        if self.search_tools_visible() {
            if let Some(state) = &self.search {
                let query = state.draft.trim();
                let location = self.search_in_title();
                return if query.is_empty() {
                    tr_args("搜索工具 · {location}", &[("location", &location)])
                } else {
                    tr_args(
                        "搜索工具 · {query} - “{location}”中的搜索结果",
                        &[("query", query), ("location", &location)],
                    )
                };
            }
        }
        self.current_title()
    }
    /// 标题栏按 profile 分派：Win11 放标签条，Win10 放设置和可选的快速访问工具栏。
    ///
    /// 两者都用 0.108 的 `TitleBar`：它会 `SetExtendsContentIntoTitleBar(true)` 并把
    /// `SetTitleBar` 指到自己身上，还开了 `SetAutoRefreshDragRegions(true)`——
    /// 那一步把按钮区域从拖动区里排除，所以按钮能点、空白处能拖窗。
    pub(in crate::explorer) fn title_bar(&self, context: &mut ViewContext<Self>) -> View {
        if self.theme.tokens.command_area == CommandArea::CommandBar {
            self.win11_title_bar(context)
        } else {
            self.win10_title_bar(context)
        }
    }
    /// Win11 的标题栏：整条标签条嵌在里面（对照 Win11 实际窗口）。
    ///
    /// `TitleBar` 的 Tall 高度是 48；`LeftHeader` 在图标/标题之前，标签从最左边开始排。
    /// 标题文字留空——标签本身就是标题。
    pub(in crate::explorer) fn win11_title_bar(&self, context: &mut ViewContext<Self>) -> View {
        TitleBar::new()
            .preferred_height(WindowTitleBarHeight::Tall)
            .left_header(self.tabs_view(context))
            .into()
    }
    /// Win10 的自绘标题栏：快速访问工具栏在上方时，与设置按钮一起放在标题左侧。
    pub(in crate::explorer) fn win10_title_bar(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let glyph = |icon: IconRef| self.theme.glyph(icon).to_string();
        let mut buttons: Vec<View> = Vec::new();
        if !self.core.settings.qat_below_ribbon {
            buttons.push(self.qat_toolbar(context, self.title_qat_budget()));
        }
        let sender = context.sender();
        // 原生 19045 的标题栏没有这一格，是我们自己的入口：原来的「选项」已经交给系统的
        // 文件夹选项（功能区「选项」组），所以这里留本程序的「设置」——Win10 观感下没有
        // 命令栏的「…」，否则这页就只剩快捷键能打开了。
        let settings = qat_button(
            "设置",
            FontIcon::new()
                .glyph(glyph(IconRef::Properties))
                .font_size(tokens.qat_icon_size)
                .foreground(color(tokens.palette.text_secondary))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            false,
            &tokens,
        );
        buttons.push(
            with_pointer_click(settings, move |button| {
                if button == PointerButton::Left {
                    let _ = sender.send(Msg::OpenSettings);
                }
            })
            .into(),
        );
        let left = StackPanel::new()
            .orientation(Orientation::Horizontal)
            .vertical_alignment(VerticalAlignment::Center)
            .children(buttons);

        // WinUI 只要任意一个 TitleBar 内容槽有子项，就会把模板切到 48 DIP。
        // 快捷按钮和标题放在同一行的相邻列，32 DIP 的原生标题仍掌管系统图标和标题按钮。
        Border::new()
            .height(tokens.title_bar_height)
            .background(color(tokens.palette.window))
            .content(
                Grid::new()
                    .columns([GridLength::Auto, GridLength::STAR])
                    .children((
                        left,
                        TitleBar::new()
                            .grid_column(1)
                            .preferred_height(WindowTitleBarHeight::Standard)
                            .height(tokens.title_bar_height)
                            .title(self.window_title())
                            .icon(Icon::font(glyph(if self.core.is_network() { IconRef::Network } else { IconRef::Folder }))),
                    )),
            )
            .into()
    }

    /// QAT 移到功能区下方时，标题栏只保留设置按钮的客户区命中范围。
    pub(in crate::explorer) fn win10_title_controls_width(&self) -> f64 {
        let edge = self.theme.tokens.qat_button_size;
        if self.core.settings.qat_below_ribbon {
            edge
        } else {
            let visible = self.qat_visible_count(self.title_qat_budget());
            let overflow = usize::from(visible < self.core.settings.qat.len());
            #[allow(clippy::cast_precision_loss)]
            let controls = (visible + overflow + 2) as f64;
            controls * edge
        }
    }

    /// 给地址栏锚点和列表视口留出的工具栏高度。
    pub(in crate::explorer) fn qat_row_height(&self) -> f64 {
        if self.fullscreen {
            return 0.0;
        }
        if self.theme.tokens.command_area == CommandArea::Ribbon
            && self.core.settings.qat_below_ribbon
        {
            self.theme.tokens.qat_button_size
        } else {
            0.0
        }
    }

    /// 渲染放在功能区与地址栏之间的快速访问工具栏。
    pub(in crate::explorer) fn qat_below_ribbon(
        &self,
        context: &mut ViewContext<Self>,
        row: i32,
    ) -> View {
        let tokens = self.theme.tokens;
        Border::new()
            .grid_row(row)
            .height(self.qat_row_height())
            .background(color(tokens.palette.window))
            .content(self.qat_toolbar(context, self.viewport_width))
            .into()
    }

    fn title_qat_budget(&self) -> f64 {
        let tokens = self.theme.tokens;
        // 设置占一格，标题留一格。系统标题按钮占用的宽度由 WinUI 决定。
        (self.viewport_width - tokens.caption_buttons_width - 2.0 * tokens.qat_button_size)
            .max(2.0 * tokens.qat_button_size)
    }

    fn qat_visible_count(&self, available: f64) -> usize {
        let edge = self.theme.tokens.qat_button_size;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let slots = (available / edge).floor() as usize;
        // 自定义菜单固定占一格，放不下时再留一格给溢出菜单。
        let commands = slots.saturating_sub(1);
        let count = self.core.settings.qat.len();
        if count > commands {
            commands.saturating_sub(1)
        } else {
            count
        }
    }

    fn qat_toolbar(&self, context: &mut ViewContext<Self>, available: f64) -> View {
        let tokens = self.theme.tokens;
        let sender = context.sender();
        let (visible, overflow) = self
            .core
            .settings
            .qat
            .split_at(self.qat_visible_count(available));
        let mut buttons: Vec<View> = visible
            .iter()
            .copied()
            .map(|command| {
                let item = self.qat_item(command);
                let icon = ribbon_icon(item.icon, item.enabled, tokens.qat_icon_size, &tokens);
                let sender = sender.clone();
                let button = qat_button(&item.label, icon, item.active, &tokens);
                with_pointer_click(button, move |button| {
                    let message = match button {
                        PointerButton::Right => Msg::QatContext(command),
                        PointerButton::Left if item.enabled => Msg::QatInvoke(command),
                        PointerButton::Left => return,
                    };
                    let _ = sender.send(message);
                })
                .into()
            })
            .collect();
        if !overflow.is_empty() {
            buttons.push(self.qat_overflow_menu(overflow, context));
        }

        let arrow = ribbon_icon(
            RibbonIcon::Symbol(IconRef::ChevronDown),
            true,
            tokens.qat_icon_size,
            &tokens,
        );
        // 箭头固定在末尾，删光按钮或工具栏超宽时仍能打开自定义菜单。
        let dropdown = qat_button(tr("自定义快速访问工具栏"), arrow, false, &tokens);
        buttons.push(
            with_pointer_click(dropdown, move |_| {
                let _ = sender.send(Msg::QatMenu);
            })
            .into(),
        );
        StackPanel::new()
            .orientation(Orientation::Horizontal)
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Center)
            .children(buttons)
            .into()
    }

    fn qat_overflow_menu(&self, commands: &[QatCommand], context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let sender = context.sender();
        let items = commands.iter().copied().map(|command| {
            let item = self.qat_item(command);
            let key = command.key().into_owned();
            if item.enabled {
                MenuItem::item(key, item.label)
            } else {
                MenuItem::disabled(key, item.label)
            }
        });
        // 与功能区菜单一样，将字形放在模板外，避免 26 DIP 的按钮扣完内边距后截断符号。
        let transparent = Color::transparent();
        let menu = Button::new()
            .automation_name(tr("更多快速访问命令"))
            .min_width(0.0)
            .min_height(0.0)
            .horizontal_alignment(HorizontalAlignment::Stretch)
            .vertical_alignment(VerticalAlignment::Stretch)
            .resource_overrides(
                quiet_button_overrides(&tokens)
                    .set("ButtonBackgroundPointerOver", transparent)
                    .set("ButtonBackgroundPressed", transparent),
            )
            .menu(Menu::new(items, move |key: Key| {
                if let Some(command) = key.as_str().and_then(QatCommand::from_key) {
                    let _ = sender.send(Msg::QatInvoke(command));
                }
            }));
        Border::new()
            .width(tokens.qat_button_size)
            .height(tokens.qat_button_size)
            .hover_background(transparent, color(tokens.palette.row_hover))
            .content(Grid::new().children((
                TextBlock::new()
                    .text("»")
                    .font_size(tokens.qat_icon_size)
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center)
                    .foreground(color(tokens.palette.text_secondary)),
                menu,
            )))
            .into()
    }

    /// Win11 标题栏里的标签条（不含标签内容：内容在主区域的 Grid 里）。
    ///
    /// 选中、关闭与「+」沿用 `TabView`，标签移动由指针捕获处理。
    /// 宽度按「标签上限 × 个数 + 加号」算，并夹在「窗口宽 - 系统标题按钮」以内——
    /// 这个宽度同时也是命中测试里挖给客户区的那一条（`sync_qat_hit_area`），
    /// 两者必须用同一个算式，否则标签右边一截会被当成拖动区。
    pub(in crate::explorer) fn tabs_view(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let active_index = self.active_tab_index();
        let mut items = Vec::with_capacity(self.core.tabs.len());
        let mut tab_ids = Vec::with_capacity(self.core.tabs.len());
        let sender = context.sender();
        let count = self.core.tabs.len();
        // 没有关闭记录时入口置灰：与原生标签菜单一致。
        let can_reopen = self.core.tabs.closed_count() > 0;
        for (index, tab) in self.core.tabs.tabs().iter().enumerate() {
            // Symbol 由 WinUI 选字形。当前补丁的 FontIconSource 只传码位，
            // 标题栏使用的默认字体缺少该码位时会显示方框。
            let symbol = match tab.location {
                _ if tab.search().is_some() => Symbol::Find,
                EntryId::Home => Symbol::Home,
                EntryId::ThisPc | EntryId::Network => Symbol::Remote,
                EntryId::RecycleBin => Symbol::Delete,
                _ => Symbol::Folder,
            };
            let title = if let Some(search) = tab.search() {
                super::super::update::search::search_tab_title(
                    &search.query,
                    search.scope,
                    search.root.as_deref(),
                    &tab.title,
                )
            } else if tab.location == EntryId::Home {
                self.home_label().to_string()
            } else {
                tab.title.clone()
            };
            let key = format!("tab-{}", tab.id.clone().get());
            tab_ids.push((key.clone(), tab.id.clone()));
            let id = tab.id.clone();
            let close_key = key.clone();
            let middle_key = key.clone();
            let menu_sender = sender.clone();
            let bounds_tab = tab.id.clone();
            let drop_layout = Rc::clone(&self.tab_drop_layout);
            items.push(keyed(
                key,
                TabViewItem::new()
                    .header(title)
                    .icon_source(symbol)
                    .on_file_drag_hover(self.tab_file_hover.callback(tab.id.clone(), sender.clone()))
                    // 原生 Win11：中键点标签直接关闭。左键仍交给 TabView 处理选中。
                    .on_middle_click(sender.clone().callback(move |_: ()| Msg::TabClose(middle_key.clone())))
                    .on_native_bounds_changed(move |bounds| {
                        let mut layout = drop_layout.borrow_mut();
                        if let Some(bounds) = bounds {
                            layout.tabs.insert(bounds_tab.clone(), bounds);
                        } else {
                            layout.tabs.remove(&bounds_tab);
                        }
                    })
                    // 最后一个标签也能关：关掉它等于关窗口（`close_tab_at` 里处理）。
                    .is_closable(true)
                    .menu(Menu::new(
                        [
                            tab_group_menu_item("reopen", "重新打开关闭的标签页", can_reopen),
                            MenuItem::item("duplicate", tr("复制标签页")),
                            MenuItem::separator("close-separator"),
                            MenuItem::item("close", tr("关闭标签页")),
                            tab_group_menu_item("others", "关闭其他标签页", count > 1),
                            tab_group_menu_item("right", "关闭右侧标签页", index + 1 < count),
                        ],
                        move |key: Key| {
                            // 菜单可从后台标签弹出，命令始终按弹出时所点的身份投递。
                            let message = match key.as_str() {
                                Some("reopen") => Msg::ReopenClosedTab,
                                Some("duplicate") => Msg::TabDuplicate(id.clone()),
                                Some("close") => Msg::TabClose(close_key.clone()),
                                Some("others") => Msg::TabCloseGroup(id.clone(), TabCloseScope::Others),
                                Some("right") => Msg::TabCloseGroup(id.clone(), TabCloseScope::Right),
                                _ => return,
                            };
                            let _ = menu_sender.send(message);
                        },
                    )),
            ));
        }

        let add = context.callback(|_: ()| Msg::NewTab);
        let select = context
            .sender()
            .callback(|index: Option<usize>| Msg::TabSelected(index));
        let close = context.sender().callback(|key: Key| {
            Msg::TabClose(key.as_str().unwrap_or_default().to_string())
        });
        let sender = context.sender();
        let hwnd = self.hwnd;
        let strip_width = self.tab_strip_width();
        let drop_tab = move |(key, target): (Key, TabDropTarget)| {
            let Some((_, id)) = tab_ids
                .iter()
                .find(|(tab_key, _)| key.as_str() == Some(tab_key.as_str()))
            else {
                return;
            };
            let message = match target {
                TabDropTarget::Outside(point) => {
                    let screen = (point.x, point.y);
                    let Some((x, y)) = cabin_shell_win::screen_client_dip(hwnd, screen) else {
                        return;
                    };
                    // 加号与标签栏内的留白不属于拖出区域。
                    if (0.0..strip_width).contains(&x) && (0.0..tokens.title_bar_height).contains(&y)
                    {
                        return;
                    }
                    Msg::DetachTab(id.clone(), screen)
                }
                TabDropTarget::Reorder { anchor, before } => {
                    let Some((_, anchor)) = tab_ids
                        .iter()
                        .find(|(tab_key, _)| anchor.as_str() == Some(tab_key.as_str()))
                    else {
                        return;
                    };
                    Msg::TabReorder { source: id.clone(), anchor: anchor.clone(), before }
                }
            };
            let _ = sender.send(message);
        };

        let drop_layout = Rc::clone(&self.tab_drop_layout);
        let tabs = TabView::new()
            .can_reorder_tabs(false)
            .is_add_tab_button_visible(true)
            .selected_index(active_index)
            .keyed_tab_items(items)
            .on_add_tab_button_click(add)
            .on_selection_changed(select)
            .on_close_requested(close)
            .on_tab_dropped(drop_tab)
            .on_native_bounds_changed(move |bounds| drop_layout.borrow_mut().strip = bounds)
            .width(strip_width - tokens.tab_strip_inset)
            .margin(Thickness::new(tokens.tab_strip_inset, 0.0, 0.0, 0.0))
            .height(tokens.tab_strip_height)
            .vertical_alignment(VerticalAlignment::Bottom);
        let got_focus = Rc::clone(&self.focus_area.tabs_focused);
        let lost_focus = Rc::clone(&self.focus_area.tabs_focused);
        Border::new()
            .on_got_focus(move |_: FocusEventInfo| got_focus.set(true))
            .on_lost_focus(move |_: FocusEventInfo| lost_focus.set(false))
            .content(tabs)
            .into()
    }
    /// 标签条命中区宽度包括左侧留白以及标签和加号。
    pub(in crate::explorer) fn tab_strip_width(&self) -> f64 {
        let tokens = self.theme.tokens;
        #[allow(clippy::cast_precision_loss)]
        let count = self.core.tabs.len().max(1) as f64;
        let fixed_width = tokens.tab_strip_inset + tokens.tab_add_width;
        let available = (self.viewport_width - tokens.caption_buttons_width).max(fixed_width);
        (count * tokens.tab_max_width + fixed_width).min(available)
    }
}

fn tab_group_menu_item(key: &str, label: &str, enabled: bool) -> MenuItem {
    let label = tr(label);
    if enabled {
        MenuItem::item(key, label)
    } else {
        MenuItem::disabled(key, label)
    }
}

fn qat_button(label: &str, icon: View, active: bool, tokens: &Tokens) -> Border {
    // 为小图标保留完整点击区域，禁用的命令也能通过右键从工具栏移除。
    Border::new()
        .width(tokens.qat_button_size)
        .height(tokens.qat_button_size)
        .background(color(if active {
            tokens.palette.row_selected
        } else {
            tokens.palette.window
        }))
        .automation_name(label)
        .content(icon)
}
