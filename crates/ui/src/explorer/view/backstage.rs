//! 从 `explorer::mod` 机械切出的视图/处理代码，行为不变。
use super::super::*;

impl ExplorerView {
    /// Win10「文件」Backstage 菜单：左侧强调色栏 + 右侧空白页。
    ///
    /// 原生把整个客户区换成菜单页（不是下拉菜单），所以这里直接替换窗口内容；
    /// 返回箭头与 Esc 收起。菜单项没有图标，与 Win10 原生的「文件」页一致。
    pub(in crate::explorer) fn backstage_view(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;

        let back = icon_clickable(
            "返回",
            &self.theme.glyph(IconRef::Back).to_string(),
            tokens.font_size_icon,
            tokens.palette.text_on_accent,
            true,
            tokens.backstage_item_height,
            context
                .sender()
                .callback(|_: PointerEventInfo| Msg::Backstage(false)),
            &tokens,
        );
        let back_row: View = Border::new()
            .height(tokens.backstage_item_height)
            .padding(Thickness::new(tokens.icon_gap * 2.0, 0.0, 0.0, 0.0))
            .content(back)
            .into();

        let mut children: Vec<View> = vec![back_row];
        for &(label, command) in BACKSTAGE_ITEMS {
            children.push(self.backstage_item(label, command, context, &tokens));
        }

        let pane = Border::new()
            .width(tokens.backstage_width)
            .background(color(tokens.palette.accent))
            .content(
                ScrollViewer::new()
                    .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
                    .vertical_scroll_bar_visibility(ScrollBarVisibility::Auto)
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Vertical)
                            .children(children),
                    ),
            );
        let blank = Border::new()
            .grid_column(1)
            .background(color(tokens.palette.window));

        Border::new()
            .background(color(tokens.palette.window))
            .content(
                Grid::new()
                    .columns([
                        GridLength::Pixel(tokens.backstage_width),
                        GridLength::STAR,
                    ])
                    .children((pane, blank)),
            )
            .into()
    }
    /// Backstage 菜单的一行。悬停变亮，按下即执行并收起菜单。
    pub(in crate::explorer) fn backstage_item(
        &self,
        label: &'static str,
        command: BackstageCommand,
        context: &mut ViewContext<Self>,
        tokens: &cabin_ui_kit::Tokens,
    ) -> View {
        let background = if self.backstage_hover == Some(label) {
            tokens.palette.accent_hover
        } else {
            tokens.palette.accent
        };
        let press = context.callback(move |_: PointerEventInfo| Msg::BackstageCommand(command));
        let enter = context.sender().callback(move |_: PointerEventInfo| Msg::BackstageHover {
            key: label,
            inside: true,
        });
        let exit = context.callback(move |_: PointerEventInfo| Msg::BackstageHover {
            key: label,
            inside: false,
        });

        Border::new()
            .min_height(tokens.backstage_item_height)
            .background(color(background))
            .padding(Thickness::new(
                tokens.icon_gap * 2.0,
                0.0,
                tokens.scroll_overlay_gutter(),
                0.0,
            ))
            .on_pointer_pressed(press)
            .on_pointer_entered(enter)
            .on_pointer_exited(exit)
            .content(
                TextBlock::new()
                    .text(crate::menu::menu_label(label))
                    .text_wrapping(TextWrapping::Wrap)
                    .font_size(tokens.font_size_ui)
                    .foreground(color(tokens.palette.text_on_accent))
                    .vertical_alignment(VerticalAlignment::Center),
            )
            .into()
    }
}
