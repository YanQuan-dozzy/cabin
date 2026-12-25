use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn column_header(&self, context: &mut ViewContext<Self>, row: i32) -> View {
        let tokens = self.details_tokens();
        let columns = self.visible_columns();
        let sort = self.core.sort_spec();
        let sender = context.sender();
        let hovered = self.header_hover;

        let checkboxes = self.core.settings.checkboxes;
        // 复选框的命中上界（相对列头文字格）：文字格左内缩 + 复选框自身的内缩 + 复选框宽。
        // 与 `resizable_header` 里的排版算式保持一致，点复选框不能误触排序。
        let checkbox_zone = tokens.details_column_padding + tokens.icon_gap / 1.5 + tokens.checkbox_size;
        let check_glyph = self.theme.glyph(IconRef::Check);
        let remove_glyph = self.theme.glyph(IconRef::Remove);
        let mut cells = Vec::with_capacity(columns.len());
        for (index, column) in columns.iter().copied().enumerate() {
            let direction = sort_key_for(column)
                .filter(|key| sort.key == *key)
                .map(|_| sort.direction);
            let on_press = sender.clone().callback(move |info: PointerEventInfo| {
                if info.is_right_button_pressed {
                    Msg::ColumnContext { column }
                } else {
                    Msg::ColumnPress {
                        column,
                        window_x: info.window_x,
                        checkbox: checkboxes && column == ColumnId::Name && info.x < checkbox_zone,
                    }
                }
            });
            let drag_moved = sender.clone().callback(|info: PointerEventInfo| {
                if info.is_left_button_pressed {
                    Msg::ColumnDragMove {
                        window_x: info.window_x,
                    }
                } else {
                    // 松开事件丢失时，下一次移动兜底结束拖动。
                    Msg::ColumnDragEnd
                }
            });
            let drag_end = sender.clone().callback(|_: PointerEventInfo| Msg::ColumnDragEnd);
            let drag_cancel = sender.clone().callback(|_: ()| Msg::ColumnDragCancel);
            let start = sender.clone().callback(move |info: PointerEventInfo| {
                if info.is_right_button_pressed {
                    Msg::ColumnContext { column }
                } else {
                    Msg::ColumnResizeStart {
                        column,
                        window_x: info.window_x,
                    }
                }
            });
            let moved = sender.clone().callback(|info: PointerEventInfo| {
                if info.is_left_button_pressed {
                    Msg::ColumnResizeMove {
                        window_x: info.window_x,
                    }
                } else {
                    // 松开事件丢失时，下一次移动兜底结束拖动。
                    Msg::ColumnResizeEnd
                }
            });
            let end = sender.clone().callback(|_: PointerEventInfo| Msg::ColumnResizeEnd);
            let lost = sender.clone().callback(|_: ()| Msg::ColumnResizeEnd);
            let enter = sender.clone().callback(move |_: PointerEventInfo| Msg::HeaderHover {
                column,
                inside: true,
            });
            let exit = sender.clone().callback(move |_: PointerEventInfo| Msg::HeaderHover {
                column,
                inside: false,
            });
            let filter = sender.clone().callback(move |info: PointerEventInfo| {
                if info.is_right_button_pressed {
                    Msg::ColumnContext { column }
                } else {
                    Msg::ColumnFilter(column)
                }
            });
            let filtering = self.column_filters.contains_key(&column);
            // 原生列头的互动提示：悬停浅蓝、按住拖动更深一档（Win10 token）。
            let dragging = self
                .column_drag
                .is_some_and(|drag| drag.column == column)
                || self
                    .column_reorder
                    .is_some_and(|drag| drag.source == column && drag.moved);
            // 拖动排序的落点：在目标列左缘画一条强调色竖线，与原生插入标记一致。
            let drop_target = self
                .column_reorder
                .is_some_and(|drag| drag.moved && drag.target == index);
            let background = if dragging {
                tokens.palette.row_selected
            } else if hovered == Some(column) {
                tokens.palette.row_hover
            } else {
                cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
            };
            let header_check = (checkboxes && column == ColumnId::Name).then(|| {
                let state = header_check_state(self.core.selection.len(), self.listed_entry_count());
                HeaderCheckbox {
                    state,
                    glyph: if state == HeaderCheck::Partial {
                        remove_glyph
                    } else {
                        check_glyph
                    },
                }
            });
            cells.push(resizable_header(
                HeaderTitle {
                    text: tr(details_column_label(column, &tokens)),
                    checkbox: header_check,
                },
                index as i32,
                direction,
                // 所有列都能筛：路径列在搜索结果里按父目录分桶。
                HeaderFilter {
                    shown: hovered == Some(column) || filtering,
                    active: filtering,
                    on_press: filter,
                },
                HeaderVisual {
                    background,
                    dragging,
                    drop_target,
                    inactive: !self.window_active,
                },
                HeaderEvents {
                    press: on_press,
                    drag_moved,
                    drag_end,
                    drag_cancel,
                    start,
                    moved,
                    end,
                    capture_lost: lost,
                    enter,
                    exit,
                },
                &tokens,
            ));
        }

        Border::new()
            .grid_row(row)
            .height(tokens.header_height)
            .background(color(tokens.palette.list))
            // 截图里列头没有通栏底边线，只有列之间的竖线。
            .padding(Thickness::new(tokens.list_inset, 0.0, 0.0, 0.0))
            // 列头不盖住滚动条：原生列头比列表窄一条滚动条的宽度。
            .margin(Thickness::new(0.0, 0.0, tokens.scroll_overlay_gutter(), 0.0))
            .content(
                Grid::new()
                    .columns(self.column_grid_layout())
                    .children(cells),
            )
            .into()
    }
}
