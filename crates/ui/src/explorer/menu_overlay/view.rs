use super::*;
use cabin_ui_kit::{CommandIcon, Tokens, command_icon};

impl MenuPlacement {
    fn is_device_menu(self) -> bool {
        matches!(self, Self::ThisPcBackground | Self::ThisPcDrive | Self::NetworkComputer
            | Self::NetworkBackground | Self::NetworkNavigation)
    }

    /// 文件夹、磁盘和网络的右键共用同一套测量与绘制参数，避免设备菜单二次放大。
    fn tokens(self, base: Tokens) -> Tokens {
        match self {
            Self::HomeView => base.home_view_menu(),
            Self::RecycleMore => base.recycle_bin_menu(),
            _ => base,
        }
    }

    fn dropdown_y(self, y: f64) -> Option<f64> {
        matches!(self, Self::Dropdown | Self::RecycleMore | Self::HomeView).then_some(y)
    }

    fn panel_anchor(
        self,
        (x, y): (f64, f64),
        width: f64,
        right_edge: f64,
    ) -> (f64, f64) {
        let left = match self {
            Self::RecycleMore => x - width,
            // 窄窗口只往里收，不让右键定位把面板翻到按钮另一边。
            Self::HomeView => (x - width / 2.0).min(right_edge - width),
            _ => x,
        };
        (left, y)
    }

    fn submenu_top(self, top: f64, parent_bottom: f64, height: f64) -> f64 {
        // 主页「显示」始终是末行。向上翻时须保留横移到子菜单的通道。
        if self == Self::HomeView {
            top.max(parent_bottom - height)
        } else {
            top
        }
    }
}

/// 子菜单入口没有命令，按内置项身份识别，扩展始终沿用提供方的位图。
fn device_menu_icon(item: &crate::menu::MenuItem) -> Option<CommandIcon> {
    use cabin_shell_win::{NetworkAction, NetworkNavAction};
    Some(match item.menu_id {
        Some(MenuItemId::BackgroundView) => CommandIcon::GridView,
        Some(MenuItemId::BackgroundSort) => CommandIcon::Sort,
        Some(MenuItemId::BackgroundGroup) => CommandIcon::GroupBy,
        _ => match item.command.as_ref()? {
            MenuCommand::ThisPcRowNetworkPlace => CommandIcon::NetworkPlace,
            MenuCommand::FolderUndo => CommandIcon::Undo,
            MenuCommand::ThisPcSystemProperties | MenuCommand::Properties | MenuCommand::FolderProperties => CommandIcon::Wrench,
            MenuCommand::ThisPcBackgroundMoreOptions | MenuCommand::MoreItemOptions | MenuCommand::MoreBackgroundOptions => CommandIcon::MoreOptions,
            MenuCommand::Clip(ClipMode::Copy) => CommandIcon::Copy,
            MenuCommand::Rename => CommandIcon::Rename,
            MenuCommand::OpenInNewTab | MenuCommand::Network(NetworkAction::NewTab) => CommandIcon::NewTab,
            MenuCommand::OpenInNewWindow | MenuCommand::Network(NetworkAction::NewWindow) => CommandIcon::NewWindow,
            MenuCommand::Network(NetworkAction::TogglePin) => CommandIcon::Pin,
            MenuCommand::NetworkNavigation(NetworkNavAction::NewTab) => CommandIcon::NewTab,
            MenuCommand::NetworkNavigation(NetworkNavAction::NewWindow) => CommandIcon::NewWindow,
            MenuCommand::NetworkNavigation(NetworkNavAction::MapDrive) => CommandIcon::NetworkPlace,
            MenuCommand::NetworkNavigation(NetworkNavAction::Properties) => CommandIcon::Wrench,
            MenuCommand::NetworkNavigationMore => CommandIcon::MoreOptions,
            MenuCommand::NavFormatDrive(_) => CommandIcon::FormatDrive,
            MenuCommand::PinSelected | MenuCommand::PinToStart => CommandIcon::Pin,
            _ => return None,
        },
    })
}

/// 以命令身份选图，切到英文或显示勾选标记时仍保留同一图标。
fn home_view_icon(command: &MenuCommand) -> Option<CommandIcon> {
    Some(match command {
        MenuCommand::View(mode) => CommandIcon::home_layout(*mode),
        MenuCommand::ToggleDetailsPane => CommandIcon::Details { active: true },
        MenuCommand::TogglePreviewPane => CommandIcon::Preview { active: false },
        MenuCommand::ToggleNavPane => CommandIcon::NavigationPane,
        MenuCommand::ToggleCompact => CommandIcon::Compact,
        MenuCommand::ToggleCheckboxes => CommandIcon::ItemCheckboxes,
        MenuCommand::ToggleExtensions => CommandIcon::FileExtensions,
        MenuCommand::ToggleHidden => CommandIcon::HiddenItems,
        _ => return None,
    })
}

/// 单选圆点、勾号只占第一列。「显示」也保留两列空位，与同级文字对齐。
fn home_view_leading(item: &crate::menu::MenuItem, mark: View, tokens: &Tokens) -> View {
    let icon = item.command.as_ref().and_then(home_view_icon)
        .map(|kind| command_icon(kind, item.enabled, tokens))
        .unwrap_or_else(|| Border::new().into());
    Grid::new()
        .columns([
            GridLength::Pixel(tokens.menu_icon_size),
            GridLength::Pixel(tokens.menu_mark_slot - tokens.menu_icon_size),
            GridLength::Pixel(tokens.menu_icon_size),
        ])
        .children((
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .content(mark),
            Border::new().grid_column(2).content(icon),
        ))
        .into()
}

impl ExplorerView {
    fn menu_tokens(&self) -> cabin_ui_kit::Tokens {
        let tokens = self.theme.tokens;
        self.menu.as_ref().map_or(tokens, |menu| menu.placement.tokens(tokens))
    }

    /// 弹层视图：一层遮罩 + 主面板 + 可能展开的子菜单。
    pub(in crate::explorer) fn menu_overlay(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.menu_tokens();
        let Some(menu) = &self.menu else {
            // 没有菜单时不挂任何东西：空 `Border` 没有背景，不参与命中测试。
            return Border::new().into();
        };
        let bounds = (self.viewport_width, self.viewport_height);
        // 先在窗口可用宽度内排版：超宽标签按两行算高度，循环里再和纵向滚动一起定宽。
        let max_width =
            (bounds.0 - tokens.menu_anchor_margin * 2.0).min(tokens.menu_max_width);
        let (base_width, natural_height) =
            crate::menu::panel_size_within(&menu.rows, &tokens, max_width);
        let grid = crate::menu::grid_width(base_width, &tokens);
        let height = natural_height + tokens.hairline_width * 2.0;
        let dropdown_y = menu.placement.dropdown_y(menu.anchor.1);
        let fitted = crate::menu::fit_panel((base_width, height), bounds, dropdown_y, &tokens);
        let scroll = fitted.1 < height;
        // 纵向溢出时给滚动条留右侧列：面板加宽 `gutter - menu_padding`（右侧 padding 被收起），
        // 内容仍保持原来的行宽，滚动条贴着菜单右缘而不是压在行背景上。
        let width = if scroll {
            (base_width + tokens.scroll_overlay_gutter() - tokens.menu_padding).min(max_width)
        } else {
            base_width
        };
        let size = crate::menu::fit_panel((width, height), bounds, dropdown_y, &tokens);
        let anchor = menu.placement.panel_anchor(menu.anchor, size.0, bounds.0 - tokens.menu_anchor_margin);
        let (x, y) = crate::menu::place(anchor, size, bounds, &tokens);

        let scrim = Border::new()
            .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
            .on_pointer_pressed(context.callback(|_: PointerEventInfo| Msg::MenuClose));

        // 面板按「左上角 + margin」摆位：`Grid` 单格里的子元素默认拉伸，必须显式靠左上。
        let main: View = Border::new()
            .margin(Thickness::new(x, y, 0.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Top)
            .content(self.menu_panel(
                context,
                &menu.rows,
                size,
                grid,
                height,
                menu.hover,
                scroll.then_some(menu.row_focus.as_slice()),
                false,
                Some(menu.scroll_ref.clone()),
            ))
            .into();

        // 两层投影都放在遮罩背后，让指针能穿过阴影到达父项，点空白也能正常关闭。
        let shadow = menu.placement == MenuPlacement::HomeView && !tokens.high_contrast;
        let mut shadows = Vec::new();
        if shadow {
            shadows.push(cabin_ui_kit::resources::menu_shadow((x, y), size, &tokens));
        }
        let sub = menu.sub.and_then(|index| {
            let MenuRow::Item(parent) = menu.rows.get(index)? else {
                return None;
            };
            if parent.children.is_empty() {
                return None;
            }
            let (sub_width, sub_height) =
                crate::menu::panel_size_within(&parent.children, &tokens, max_width);
            let sub_grid = crate::menu::grid_width(sub_width, &tokens);
            let sub_height = sub_height + tokens.hairline_width * 2.0;
            let sub_fitted = crate::menu::fit_panel((sub_width, sub_height), bounds, None, &tokens);
            let sub_scroll = sub_fitted.1 < sub_height;
            let sub_width = if sub_scroll {
                (sub_width + tokens.scroll_overlay_gutter() - tokens.menu_padding).min(max_width)
            } else {
                sub_width
            };
            let sub_size = crate::menu::fit_panel(
                (sub_width, sub_height),
                bounds,
                None,
                &tokens,
            );
            let (left, top) = crate::menu::submenu_place(
                (x, y),
                size.0,
                grid,
                &menu.rows,
                index,
                menu.scroll_offset(),
                sub_size,
                bounds,
                &tokens,
            );
            let at = (left, menu.placement.submenu_top(top, y + size.1, sub_size.1));
            if shadow {
                shadows.push(cabin_ui_kit::resources::menu_shadow(at, sub_size, &tokens));
            }
            let panel: View = Border::new()
                .margin(Thickness::new(at.0, at.1, 0.0, 0.0))
                .horizontal_alignment(HorizontalAlignment::Left)
                .vertical_alignment(VerticalAlignment::Top)
                .content(self.menu_panel(
                    context,
                    &parent.children,
                    sub_size,
                    sub_grid,
                    sub_height,
                    menu.sub_hover,
                    None,
                    true,
                    None,
                ))
                .into();
            Some(panel)
        });

        let mut layer: Vec<View> = Vec::new();
        if shadow {
            layer.push(Grid::new().children(shadows).into());
        }
        layer.push(scrim.into());
        layer.push(main);
        if let Some(sub) = sub {
            layer.push(sub);
        }
        Grid::new().children(layer).into()
    }

    /// 一块菜单面板（主面板 / 子菜单共用）。
    // 参数对应渲染一次面板所需的各项独立输入；拆成结构体只是把同一组名字挪个地方。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn menu_panel(
        &self,
        context: &mut ViewContext<Self>,
        rows: &[MenuRow],
        size: (f64, f64),
        grid_width: f64,
        natural_height: f64,
        hover: Option<usize>,
        focus: Option<&[ElementRef<Border>]>,
        sub: bool,
        scroll_ref: Option<ElementRef<ScrollViewer>>,
    ) -> View {
        let tokens = self.menu_tokens();
        // 面板高度被窗口夹矮了才需滚动：natural_height 已按当前行宽算好折行高度。
        let scroll = size.1 < natural_height;
        let mut children: Vec<View> = Vec::with_capacity(rows.len());
        let transparent = color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0));
        let action_count = rows.iter().take_while(|row| row.in_toolbar()).count();
        let mut actions: Vec<View> = Vec::with_capacity(action_count * 2);
        let separate_mark = tokens.menu_mark_slot > 0.0;
        let (leading_width, spacing) = crate::menu::row_columns(&tokens);
        let device_menu = !sub && self.menu.as_ref().is_some_and(|menu| menu.placement.is_device_menu());
        // 命令栏的线条图标按菜单图标槽缩放，避免 20 DIP 画布挤占文字列。
        let icon_tokens = Tokens { command_icon_box: tokens.menu_icon_size, ..tokens };
        for (index, row) in rows.iter().enumerate() {
            let MenuRow::Item(item) = row else {
                children.push(
                    Border::new()
                        .height(tokens.menu_separator_height)
                        .content(
                            Border::new()
                                .height(tokens.hairline_width)
                                .vertical_alignment(VerticalAlignment::Center)
                                .background(color(tokens.palette.divider)),
                        )
                        .into(),
                );
                continue;
            };
            let text_color = if item.enabled {
                tokens.palette.text_primary
            } else {
                tokens.palette.text_disabled
            };
            let mark_color = if !item.enabled || tokens.high_contrast {
                text_color
            } else if separate_mark {
                tokens.palette.text_secondary
            } else {
                tokens.palette.focus
            };
            let new_index = match item.command {
                Some(MenuCommand::NewItem(index)) => Some(index),
                _ => None,
            };
            let new_folder = new_index
                .and_then(|index| self.new_item_types.get(index))
                .is_some_and(|kind| matches!(kind.kind, NewItemKind::Folder));
            let file_icon = if tokens.high_contrast {
                None
            } else {
                new_index.and_then(|index| self.new_item_icons.as_ref()?.get(&index))
            };
            // 行自带的位图图标（应用 / 扩展）优先于新建类型按命令下标取的那张。
            let bitmap: Option<Arc<[u8]>> = item
                .image
                .as_ref()
                .map(|image| image.png().clone())
                .or_else(|| file_icon.cloned());
            let glyph = match item.command {
                Some(MenuCommand::FolderRefresh) => Some(self.theme.glyph(IconRef::Refresh)),
                Some(MenuCommand::Network(cabin_shell_win::NetworkAction::Open)) => Some(self.theme.glyph(IconRef::Open)),
                Some(MenuCommand::Network(cabin_shell_win::NetworkAction::RemoteDesktop)) => Some(self.theme.glyph(IconRef::Network)),
                _ => item.glyph,
            };
            let icon: View = match item.mark {
                MenuMark::Check => FontIcon::new()
                    .glyph(self.theme.glyph(IconRef::Check).to_string())
                    .font_size(if separate_mark { tokens.font_size_secondary } else { tokens.menu_font_size })
                    .foreground(color(mark_color))
                    .into(),
                MenuMark::Radio if separate_mark => Ellipse::new()
                    .width(tokens.menu_icon_size / 4.0)
                    .height(tokens.menu_icon_size / 4.0)
                    .fill(color(mark_color))
                    .into(),
                // 原生的单选标记是一个小圆点，不是勾。用正文字体的「•」比赌一个图标码位稳。
                MenuMark::Radio => TextBlock::new()
                    .text("•")
                    .font_family(tokens.font_ui)
                    .font_size(tokens.menu_font_size)
                    .foreground(color(mark_color))
                    .into(),
                MenuMark::None if new_folder || (device_menu && item.command == Some(MenuCommand::Open)) => {
                    cabin_ui_kit::folder_placeholder(
                        tokens.menu_icon_size,
                        tokens.palette.folder_icon,
                    )
                }
                MenuMark::None => match (bitmap, glyph) {
                    (Some(png), _) => Image::new()
                        .source_data(EncodedImage::new(png))
                        .width(tokens.menu_icon_size)
                        .height(tokens.menu_icon_size)
                        .stretch(Stretch::Uniform)
                        .into(),
                    (None, Some(glyph)) => FontIcon::new()
                        .glyph(glyph.to_string())
                        .font_size(tokens.menu_icon_size)
                        .foreground(color(text_color))
                        .into(),
                    (None, None) => Border::new().into(),
                },
            };
            let icon = if device_menu {
                device_menu_icon(item).map(|kind| command_icon(kind, item.enabled, &icon_tokens)).unwrap_or(icon)
            } else {
                icon
            };
            let chevron: View = if item.children.is_empty() {
                Border::new().into()
            } else {
                FontIcon::new()
                    .glyph(
                        self.theme
                            .glyph(IconRef::ChevronRight)
                            .to_string(),
                    )
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .into()
            };
            // 原生把快捷键提示右对齐放在箭头之前（「属性    Alt+Enter」）。
            let shortcut: View = match &item.shortcut {
                Some(text) => TextBlock::new()
                    .text(text)
                    .font_family(tokens.font_ui)
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(if item.enabled {
                        tokens.palette.text_secondary
                    } else {
                        tokens.palette.text_disabled
                    }))
                    .vertical_alignment(VerticalAlignment::Center)
                    .into(),
                None => Border::new().into(),
            };
            let hovered = hover == Some(index) && item.enabled;
            let enter = if sub {
                context.callback(move |_: PointerEventInfo| Msg::MenuSubHover(Some(index)))
            } else {
                context.callback(move |_: PointerEventInfo| Msg::MenuHover(Some(index)))
            };
            let pick = if sub {
                context.callback(move |_: PointerEventInfo| Msg::MenuSubPick(index))
            } else {
                context.callback(move |_: PointerEventInfo| Msg::MenuPick(index))
            };
            let press = if sub {
                context.callback(move |_: PointerEventInfo| Msg::MenuSubPress(index))
            } else {
                context.callback(move |_: PointerEventInfo| Msg::MenuPress(index))
            };
            if index < action_count {
                let button = Border::new()
                    .grid_column(index as i32)
                    .automation_name(item.label.clone())
                    .height(crate::menu::toolbar_height(&tokens))
                    .corner_radius(tokens.menu_item_corner_radius)
                    .background(if hovered { color(tokens.palette.menu_hover) } else { transparent })
                    .on_pointer_entered(enter)
                    .on_pointer_pressed(press)
                    .on_pointer_released(pick)
                    .content(StackPanel::new()
                        .orientation(Orientation::Vertical)
                        .vertical_alignment(VerticalAlignment::Center)
                        .horizontal_alignment(HorizontalAlignment::Center)
                        .spacing(tokens.menu_padding)
                        .children((
                            Border::new().horizontal_alignment(HorizontalAlignment::Center).content(icon),
                            TextBlock::new().text(&item.label).font_family(tokens.font_ui)
                                .font_size(tokens.font_size_secondary)
                                .foreground(color(text_color))
                                .horizontal_alignment(HorizontalAlignment::Center),
                        )));
                let button = match focus.and_then(|refs| refs.get(index)) {
                    Some(reference) => button.is_tab_stop(item.enabled).element_ref(reference),
                    None => button,
                };
                actions.push(button.into());
                if index > 0 {
                    actions.push(Border::new()
                        .grid_column(index as i32)
                        .horizontal_alignment(HorizontalAlignment::Left)
                        .vertical_alignment(VerticalAlignment::Center)
                        .width(tokens.hairline_width)
                        .height(tokens.menu_item_height)
                        .background(color(tokens.palette.divider))
                        .into());
                }
                if index + 1 == action_count {
                    let column = if device_menu {
                        let available = grid_width + tokens.menu_item_padding * 2.0;
                        GridLength::Pixel(tokens.drive_menu_button_width().min(available / action_count as f64))
                    } else {
                        GridLength::STAR
                    };
                    children.push(Grid::new().columns(vec![column; action_count])
                        .children(std::mem::take(&mut actions)).into());
                }
                continue;
            }
            let wrapped = crate::menu::label_wraps(item, grid_width, &tokens);
            let icon = if separate_mark {
                home_view_leading(item, icon, &tokens)
            } else {
                icon
            };
            let row_height = if wrapped {
                tokens.menu_wrapped_item_height
            } else {
                tokens.menu_item_height
            };
            let row = Border::new()
                .height(row_height)
                // 普通行也是可点区域，但文字在子元素里；没有名称时 Narrator 只念「菜单项」。
                .automation_name(item.label.clone())
                .corner_radius(tokens.menu_item_corner_radius)
                .padding(Thickness::new(
                    tokens.menu_item_padding,
                    0.0,
                    tokens.menu_item_padding,
                    0.0,
                ))
                .background(if hovered {
                    color(tokens.palette.menu_hover)
                } else {
                    transparent
                })
                .on_pointer_entered(enter)
                .on_pointer_pressed(press)
                // 松开后撤掉菜单，以免同一次点击落到下面的列表行。
                .on_pointer_released(pick)
                .content(
                    Grid::new()
                        .columns([
                            GridLength::Pixel(leading_width),
                            GridLength::STAR,
                            GridLength::Auto,
                            GridLength::Auto,
                        ])
                        .column_spacing(spacing)
                        .children((
                            Border::new()
                                .vertical_alignment(VerticalAlignment::Center)
                                .content(icon),
                            TextBlock::new()
                                .grid_column(1)
                                .text(&item.label)
                                .font_family(tokens.font_ui)
                                .font_size(tokens.menu_font_size)
                                .foreground(color(text_color))
                                // 不留省略号：放不下时折成两行（行高同步用 menu_wrapped_item_height）。
                                .text_wrapping(if wrapped {
                                    TextWrapping::Wrap
                                } else {
                                    TextWrapping::NoWrap
                                })
                                .max_lines(if wrapped { 2 } else { 1 })
                                .vertical_alignment(VerticalAlignment::Center),
                            Border::new()
                                .grid_column(2)
                                .vertical_alignment(VerticalAlignment::Center)
                                .content(shortcut),
                            Border::new()
                                .grid_column(3)
                                .vertical_alignment(VerticalAlignment::Center)
                                .content(chevron),
                        )),
                );
            children.push(
                match focus.and_then(|rows| rows.get(index)) {
                    Some(reference) => row.is_tab_stop(item.enabled).element_ref(reference),
                    None => row,
                }
                .into(),
            );
        }

        let content: View = StackPanel::new()
            .orientation(Orientation::Vertical)
            .children(children)
            .into();
        // 可滚动时给右侧滚动条留一列：行只铺到滚动条左边（行高亮背景不再从滑块底下穿过），
        // 右边距放到 0 让面板自身的 ScrollViewer 滑块贴着菜单右缘（与 `scroll_overlay_gutter` 一致）。
        let (content, padding) = if scroll {
            (
                Border::new()
                    .padding(Thickness::new(0.0, 0.0, tokens.scroll_overlay_gutter(), 0.0))
                    .content(content)
                    .into(),
                Thickness::new(tokens.menu_padding, tokens.menu_padding, 0.0, tokens.menu_padding),
            )
        } else {
            (content, Thickness::uniform(tokens.menu_padding))
        };
        let viewer: View = match scroll_ref {
            Some(reference) => ScrollViewer::new()
                .element_ref(&reference)
                .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                .content(content)
                .into(),
            None => ScrollViewer::new()
                .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                .content(content)
                .into(),
        };
        Border::new()
            .width(size.0)
            .height(size.1)
            .corner_radius(tokens.menu_corner_radius)
            .background(color(tokens.palette.menu_background))
            .border_brush(color(tokens.palette.menu_border))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .padding(padding)
            .content(viewer)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_device_popups_use_the_folder_metrics_in_both_looks() {
        let rows = [
            MenuRow::item("在新窗口中打开", MenuCommand::OpenInNewWindow),
            MenuRow::separator(),
            MenuRow::item("属性", MenuCommand::Properties).shortcut("Alt+Enter"),
        ];
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            for scale in [1.0, 1.5] {
                let base = Tokens::for_family(family).with_text_scale(scale);
                let folder = MenuPlacement::Context.tokens(base);
                let size = |t: &Tokens| crate::menu::panel_size_within(&rows, t, t.menu_max_width);
                for placement in [MenuPlacement::ThisPcBackground, MenuPlacement::ThisPcDrive,
                    MenuPlacement::NetworkNavigation, MenuPlacement::NetworkBackground, MenuPlacement::NetworkComputer]
                {
                    let menu = placement.tokens(base);
                    assert_eq!(menu.menu_font_size, folder.menu_font_size);
                    assert_eq!(menu.font_size_secondary, folder.font_size_secondary);
                    assert_eq!(menu.menu_item_height, folder.menu_item_height);
                    assert_eq!(menu.menu_corner_radius, folder.menu_corner_radius);
                    assert_eq!(menu.menu_icon_size, folder.menu_icon_size);
                    assert_eq!(crate::menu::row_columns(&menu), crate::menu::row_columns(&folder));
                    assert_eq!(crate::menu::toolbar_height(&menu), crate::menu::toolbar_height(&folder));
                    assert_eq!(size(&menu), size(&folder));
                }
            }
        }
    }

    #[test]
    fn this_pc_menus_can_flip_above_the_cursor() {
        let tokens = Tokens::for_family(ThemeFamily::Win11).this_pc_menu(true);
        for placement in [MenuPlacement::ThisPcBackground, MenuPlacement::ThisPcDrive] {
            let bounds = (1200.0, 800.0);
            let anchor = (800.0, 750.0);
            let size = crate::menu::fit_panel((332.0, 467.0), bounds, placement.dropdown_y(anchor.1), &tokens);
            assert_eq!(size.1, 467.0);
            let (_, top) = crate::menu::place(anchor, size, bounds, &tokens);
            assert!(top + size.1 <= anchor.1);
        }
    }

    #[test]
    fn home_view_menu_stays_under_the_button_and_show_remains_reachable() {
        let placement = MenuPlacement::HomeView;
        let tokens = Tokens::for_family(ThemeFamily::Win11).home_view_menu();
        let rows = ExplorerView::home_view_rows(ViewMode::Tiles, &Settings::default(), false);
        let Some(MenuRow::Item(show)) = rows.last() else { panic!("显示子菜单") };
        let panel = |items: &[MenuRow]| {
            let (width, height) = crate::menu::panel_size_within(items, &tokens, tokens.menu_max_width);
            (width, height + tokens.hairline_width * 2.0)
        };
        let main = panel(&rows);
        let sub = panel(&show.children);
        let grid = crate::menu::grid_width(main.0, &tokens);
        let anchor = placement.panel_anchor((650.0, 176.0), main.0, 1280.0);
        assert_eq!(anchor.0 + main.0 / 2.0, 650.0);
        let narrow = placement.panel_anchor((375.0, 176.0), main.0, 392.0);
        assert_eq!(narrow.0 + main.0, 392.0);
        let bounds = (400.0, 450.0);
        let (left, top) = crate::menu::submenu_place(
            narrow, main.0, grid, &rows, rows.len() - 1, 0.0, sub, bounds, &tokens,
        );
        let bottom = narrow.1 + main.1;
        let y = placement.submenu_top(top, bottom, sub.1);
        assert!(left < narrow.0);
        assert!(y >= tokens.menu_anchor_margin && y + sub.1 <= bounds.1 - tokens.menu_anchor_margin);
        assert!(y + sub.1 >= bottom);
    }

    #[test]
    fn home_view_keeps_native_mark_icon_and_label_positions_across_text_sizes() {
        for scale in [0.9, 1.0, 1.15, 1.3] {
            let dropdown = Tokens::for_family(ThemeFamily::Win11).with_text_scale(scale);
            let home = dropdown.home_view_menu();
            let inset = home.hairline_width + home.menu_padding + home.menu_item_padding;
            let mark_center = inset + home.menu_icon_size / 2.0;
            let (leading, spacing) = crate::menu::row_columns(&home);
            assert_eq!(mark_center, 27.0);
            assert_eq!(mark_center + home.menu_mark_slot, 64.0);
            assert_eq!(inset + leading + spacing, 89.0);
            assert_eq!(home.menu_font_size, dropdown.menu_font_size);
            assert_eq!(home.command_icon_box, dropdown.menu_icon_size);
            assert_eq!(home.menu_icon_size, dropdown.menu_icon_size);
            assert!(home.menu_icon_gap > 0.0);
            assert!(home.font_size_secondary <= home.menu_icon_size);
        }
    }

    #[test]
    fn home_view_reserves_both_columns_and_keeps_the_show_panel_aligned() {
        let rows = ExplorerView::home_view_rows(ViewMode::Tiles, &Settings::default(), false);
        let Some(MenuRow::Item(show)) = rows.last() else { panic!("显示子菜单") };
        for scale in [0.9, 1.0, 1.3] {
            let base = Tokens::for_family(ThemeFamily::Win11).with_text_scale(scale);
            let tokens = base.home_view_menu();
            assert_eq!(base.menu_mark_slot, 0.0);
            assert!(tokens.menu_mark_slot > tokens.menu_icon_size);
            let panel = |items: &[MenuRow]| {
                let (width, height) = crate::menu::panel_size_within(items, &tokens, tokens.menu_max_width);
                let grid = crate::menu::grid_width(width, &tokens);
                for row in items {
                    if let MenuRow::Item(item) = row {
                        assert!(!crate::menu::label_wraps(item, grid, &tokens), "{}", item.label);
                        if let Some(command) = &item.command {
                            assert!(home_view_icon(command).is_some());
                        }
                    }
                }
                (width, height + tokens.hairline_width * 2.0)
            };
            let main = panel(&rows);
            let sub = panel(&show.children);
            assert_eq!(main.1, sub.1);
            if scale == 1.0 {
                assert_eq!(main.1, 214.0);
                assert!(main.0 > sub.0);
            }
        }
    }
}

