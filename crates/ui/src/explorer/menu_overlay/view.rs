use super::*;

impl ExplorerView {

    /// 弹层视图：一层遮罩 + 主面板 + 可能展开的子菜单。
    pub(in crate::explorer) fn menu_overlay(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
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
        let dropdown_y = menu.dropdown.then_some(menu.anchor.1);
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
        let (x, y) = crate::menu::place(menu.anchor, size, bounds, &tokens);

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
            let at = crate::menu::submenu_place(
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

        let mut layer: Vec<View> = vec![scrim.into(), main];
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
        let tokens = self.theme.tokens;
        // 面板高度被窗口夹矮了才需滚动：natural_height 已按当前行宽算好折行高度。
        let scroll = size.1 < natural_height;
        let mut children: Vec<View> = Vec::with_capacity(rows.len());
        let transparent = color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0));
        let action_count = rows.iter().take_while(|row| row.in_toolbar()).count();
        let mut actions: Vec<View> = Vec::with_capacity(action_count * 2);
        for (index, row) in rows.iter().enumerate() {
            let MenuRow::Item(item) = row else {
                children.push(
                    Border::new()
                        .height(tokens.menu_separator_height)
                        .padding(Thickness::new(0.0, tokens.menu_padding, 0.0, tokens.menu_padding))
                        .content(
                            Border::new()
                                .height(tokens.hairline_width)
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
            let mark_color = if item.enabled && !tokens.high_contrast {
                tokens.palette.focus
            } else {
                text_color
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
            let icon: View = match item.mark {
                MenuMark::Check => FontIcon::new()
                    .glyph(self.theme.glyph(IconRef::Check).to_string())
                    .font_size(tokens.menu_font_size)
                    .foreground(color(mark_color))
                    .into(),
                // 原生的单选标记是一个小圆点，不是勾。用正文字体的「•」比赌一个图标码位稳。
                MenuMark::Radio => TextBlock::new()
                    .text("•")
                    .font_family(tokens.font_ui)
                    .font_size(tokens.menu_font_size)
                    .foreground(color(mark_color))
                    .into(),
                MenuMark::None if new_folder => {
                    cabin_ui_kit::folder_placeholder(
                        tokens.menu_icon_size,
                        tokens.palette.folder_icon,
                    )
                }
                MenuMark::None => match (bitmap, item.glyph) {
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
                    children.push(Grid::new().columns(vec![GridLength::STAR; action_count])
                        .children(std::mem::take(&mut actions)).into());
                }
                continue;
            }
            let wrapped = crate::menu::label_wraps(item, grid_width, &tokens);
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
                            GridLength::Pixel(tokens.menu_icon_size),
                            GridLength::STAR,
                            GridLength::Auto,
                            GridLength::Auto,
                        ])
                        .column_spacing(tokens.menu_icon_gap)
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

