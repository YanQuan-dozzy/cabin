use super::*;

impl ExplorerView {
    /// 编辑态：回车提交、Esc 取消、失焦取消。
    pub(in crate::explorer) fn address_editor(&self, context: &mut ViewContext<Self>) -> View {
        let on_text = context
            .sender()
            .callback(|text: Rc<str>| Msg::AddressDraft(text.to_string()));
        let keys = context.sender();
        // 补全下拉开着时上下选候选、`Tab` 补进草稿。没有候选就不拦键，
        // `Tab` 仍按原生习惯把焦点移到下一个控件。内联补全时 `→` 接受它
        // （原生此时光标停在选中态末尾，按右键就是"接受并继续"）。
        let has_suggestions = !self.address_suggestions.is_empty();
        let has_inline = self.address_inline.is_some();
        let on_key = RoutedCallback::new(move |info: KeyEventInfo| match info.key {
            VirtualKey::ENTER => {
                // `submit_address` 里先看有没有键盘高亮的候选，再解析草稿。
                let _ = keys.send(Msg::AddressSubmit);
                true
            }
            VirtualKey::ESCAPE => {
                let _ = keys.send(Msg::AddressCancel);
                true
            }
            VirtualKey::DOWN if has_suggestions => {
                let _ = keys.send(Msg::AddressSuggestionStep(1));
                true
            }
            VirtualKey::UP if has_suggestions => {
                let _ = keys.send(Msg::AddressSuggestionStep(-1));
                true
            }
            VirtualKey::TAB if has_suggestions => {
                let _ = keys.send(Msg::AddressSuggestionAccept);
                true
            }
            VirtualKey::RIGHT if has_inline => {
                let _ = keys.send(Msg::AddressSuggestionAccept);
                true
            }
            _ => false,
        });
        let on_blur = context
            .sender()
            .callback(|_info: FocusEventInfo| Msg::AddressCancel);

        // `TextBox` 自己没有键盘事件接口（`on_preview_key_down` / `on_lost_focus` 只在
        // `Border` 这类容器上）。包一层 `Border`：预览键事件是隧道式的，祖先先于
        // `TextBox` 收到 Enter / Esc；失焦事件会从 `TextBox` 冒泡上来。
        Border::new()
            .vertical_alignment(VerticalAlignment::Center)
            .on_preview_key_down(on_key)
            .on_lost_focus(on_blur)
            .content(
                TextBox::new()
                    .text(self.address_display())
                    .automation_name(tr("地址栏"))
                    .accepts_return(false)
                    // `TextBox` 模板自带 MinHeight 32 与上下内边距，矮框会把字的下沿裁掉；
                    // 按 30 高垂直居中，超出的部分透明。
                    .min_width(0.0)
                    .min_height(0.0)
                    .height(self.theme.tokens.rename_edit_height)
                    .vertical_alignment(VerticalAlignment::Center)
                    .border_thickness(Thickness::uniform(0.0))
                    .background(color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0)))
                    .resource_overrides(cabin_ui_kit::text_box_overrides(
                        &self.theme.tokens,
                    ))
                    .element_ref(&self.address_editor)
                    .on_text_changed(on_text),
            )
            .into()
    }

    /// 输入补全下拉：贴在地址框下方，列出同级匹配项（目录在前）。
    ///
    /// 它不是模态层：没有全屏遮罩，点列表或其它控件都照常生效；点别处会让编辑框失焦，
    /// 由 `AddressCancel` 收起。层级放在右键菜单下面，菜单打开时不会互相盖住。
    pub(in crate::explorer) fn address_suggestions(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        if !self.address_editing || self.address_suggestions.is_empty() {
            // 空 `Border` 没有背景，不参与命中测试。
            return Border::new().into();
        }
        let (x, y, width, height) = suggestion_panel_bounds(
            self.address_suggestion_anchor(),
            address_suggestion_width(&self.address_suggestions, &tokens),
            self.address_suggestions.len(),
            (self.viewport_width, self.viewport_height),
            &tokens,
        );
        let sender = context.sender();
        let transparent = color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0));
        let rows = self.address_suggestions.iter().enumerate().map(|(index, entry)| {
            let path = entry.path.to_string_lossy().into_owned();
            let on_press = sender.callback({
                let path = entry.path.clone();
                let is_dir = entry.is_dir;
                move |_: PointerEventInfo| Msg::AddressSuggestionChosen {
                    path: path.clone(),
                    is_dir,
                }
            });
            let highlighted = self.address_suggest_index == Some(index);
            keyed(
                index.to_string(),
                Border::new()
                    .height(tokens.menu_item_height)
                    .corner_radius(tokens.menu_item_corner_radius)
                    .padding(Thickness::new(
                        tokens.menu_item_padding,
                        0.0,
                        tokens.menu_item_padding.max(tokens.scroll_overlay_gutter()),
                        0.0,
                    ))
                    .background(if highlighted {
                        color(tokens.palette.menu_hover)
                    } else {
                        transparent
                    })
                    .automation_name(path.clone())
                    .on_pointer_pressed(on_press)
                    .content(
                        TextBlock::new()
                            .text(&path)
                            .font_size(tokens.menu_font_size)
                            .foreground(color(tokens.palette.text_primary))
                            .text_trimming(TextTrimming::CharacterEllipsis)
                            .max_lines(1)
                            .vertical_alignment(VerticalAlignment::Center),
                    ),
            )
        });
        let panel = Border::new()
            .width(width)
            .height(height)
            // 拖动滚动条时编辑框失焦会直接关闭候选列表。
            .allow_focus_on_interaction(false)
            .corner_radius(tokens.menu_corner_radius)
            .background(color(tokens.palette.menu_background))
            .border_brush(color(tokens.palette.menu_border))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .padding(Thickness::uniform(tokens.menu_padding))
            .content(
                ScrollViewer::new()
                    .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                    .content(
                        ItemsRepeater::new()
                            .element_ref(&self.address_suggestion_rows)
                            .items(rows),
                    ),
            );
        Border::new()
            .margin(Thickness::new(x, y, 0.0, 0.0))
            .horizontal_alignment(HorizontalAlignment::Left)
            .vertical_alignment(VerticalAlignment::Top)
            .content(panel)
            .into()
    }
}
