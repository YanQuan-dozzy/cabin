//! 行渲染：行快照到 Reactor 视图的映射（详细信息 / 列表 / 内容 / 图标）。
//!
//! 从 `view::listing` 再切一刀，行为不变。
use cabin_ui_kit::resources::scrollbar_visibility;

use super::super::item_info_tip::item_info_tip_view;
use super::super::*;

mod cells;
mod layout;
mod row_parts;
mod rows_view;
mod search_rows;
mod virtual_rows;

pub(in crate::explorer) use cells::*;
pub(in crate::explorer) use layout::*;
pub(in crate::explorer) use row_parts::*;
pub(in crate::explorer) use search_rows::*;
pub(in crate::explorer) use virtual_rows::*;

#[cfg(test)]
mod tests {
    use super::*;
    use windows_reactor::test::{Mutation, RealizationRequest, RealizedContainer, RecordingAdapter, Runtime};

    #[test]
    fn icon_names_wrap_at_the_inner_width_and_ellipsize_after_two_lines() {
        use windows_reactor::test::{PropertyId, PropertyValue};
        let row = Row {
            name: "第8组-图书管理系统实验报告VeryLongFileName.docx".into(),
            ..Row::empty()
        };
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = cabin_ui_kit::Tokens::for_family(family).with_compact_layout();
            let layout = tokens.icon_cell_layout(ViewMode::MediumIcons, false);
            let events = IconCellEvents {
                press: Callback::new(|_| {}),
                released: Callback::new(|_| {}),
                enter: Callback::new(|_| {}),
                exit: Callback::new(|_| {}),
                drag_items: None,
                drop: None,
                edit: None,
            };
            let mut adapter = RecordingAdapter::new();
            adapter.record_batches(true);
            let mut runtime = Runtime::new(adapter);
            runtime.update(icon_cell_view(&row, &tokens, layout, IconCellState::default(), events));
            let label = runtime.adapter().batches().iter().flatten().find_map(|change| match change {
                Mutation::SetProperties { set, .. } if set.iter().any(|p| p.id == PropertyId::Text) => Some(set),
                _ => None,
            }).expect("图标下方的文件名");
            let value = |id| label.iter().find(|p| p.id == id).map(|p| &p.value);
            let width = layout.width - 2.0 * (layout.padding + tokens.hairline_width + layout.gutter);
            assert_eq!(value(PropertyId::MaxWidth), Some(&PropertyValue::F64(width)));
            assert_eq!(value(PropertyId::LineHeight), Some(&PropertyValue::F64(tokens.icon_name_line_height())));
            assert_eq!(value(PropertyId::MaxLines), Some(&PropertyValue::I32(2)));
            assert!(matches!(value(PropertyId::TextWrapping), Some(PropertyValue::Enum { variant: "Wrap", .. })));
            assert!(matches!(value(PropertyId::TextTrimming), Some(PropertyValue::Enum { variant: "CharacterEllipsis", .. })));
        }
    }

    /// 纵向四种行布局都按「胶囊 + 行距」固定容器高度；横向列表按整列宽固定容器宽度。
    /// 两者都要写进原生虚拟源，滚动范围才不会随空容器的异步填充反复变化。
    #[test]
    fn fixed_virtual_extents_reach_the_native_source_for_both_axes() {
        let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win11);
        let mut adapter = RecordingAdapter::new();
        adapter.record_batches(true);
        let mut runtime = Runtime::new(adapter);
        for layout in [RowLayout::Details, RowLayout::List, RowLayout::Content, RowLayout::Search] {
            let (height, gap) = layout.height_and_gap(&tokens);
            let source = VirtualSource::new(1, 10, Key::from, |_| Border::new());
            runtime.update(ItemsRepeater::new().virtual_source(layout.fixed_source(source, &tokens)));
            let last = runtime
                .adapter()
                .batches()
                .iter()
                .flatten()
                .filter_map(|mutation| match mutation {
                    Mutation::SetVirtualSource { fixed_row_height, .. } => *fixed_row_height,
                    _ => None,
                })
                .next_back();
            assert_eq!(last, Some(height + gap), "layout {layout:?}");
        }
        let column = VirtualSource::new(2, 4, Key::from, |_| Border::new())
            .with_fixed_column_width(430.0);
        runtime.update(
            ItemsRepeater::new()
                .layout_orientation(Orientation::Horizontal)
                .virtual_source(column),
        );
        let last = runtime
            .adapter()
            .batches()
            .iter()
            .flatten()
            .filter_map(|mutation| match mutation {
                Mutation::SetVirtualSource { fixed_column_width, .. } => *fixed_column_width,
                _ => None,
            })
            .next_back();
        assert_eq!(last, Some(430.0));
    }

    #[test]
    fn search_row_pitch_changes_without_resetting_the_result_order() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = cabin_ui_kit::Tokens::for_family(family);
            let mut adapter = RecordingAdapter::new();
            adapter.record_batches(true);
            let mut runtime = Runtime::new(adapter);
            let source = VirtualSource::new(1, 100, Key::from, |_| Border::new());
            for layout in [RowLayout::Search, RowLayout::Details] {
                runtime.update(ItemsRepeater::new().virtual_source(layout.fixed_source(source.clone(), &tokens)));
            }
            runtime.update(ItemsRepeater::new().virtual_source(source));
            let changes: Vec<_> = runtime.adapter().batches().iter().flatten().filter_map(|mutation| {
                match mutation {
                    Mutation::SetVirtualSource { source_revision, fixed_row_height, .. } => {
                        Some((*source_revision, *fixed_row_height))
                    }
                    _ => None,
                }
            }).collect();
            assert_eq!(changes, [
                (0, Some(tokens.search_result_row_height)),
                (0, Some(tokens.row_pitch())),
                (0, None),
            ]);
        }
    }

    #[test]
    fn search_scroll_skips_recycled_rows_before_building_the_destination() {
        let tokens = cabin_ui_kit::Tokens::for_family(ThemeFamily::Win10);
        let built = Rc::new(RefCell::new(Vec::new()));
        let rows = Rc::clone(&built);
        let source = VirtualSource::new(1, 100_000, Key::from, move |index| {
            rows.borrow_mut().push(index);
            Border::new()
        });
        let mut runtime = Runtime::new(RecordingAdapter::new());
        runtime.update(ItemsRepeater::new().virtual_source(RowLayout::Search.fixed_source(source, &tokens)));
        let collection = runtime.graph().root().expect("搜索结果列表");
        for index in [0, 50_000, 99_999] {
            let container = RealizedContainer(index as u64);
            runtime.queue_realization(RealizationRequest::RealizeKey {
                collection, container, index, token: index as u64,
            });
            if index != 99_999 {
                runtime.queue_realization(RealizationRequest::Recycle {
                    collection, container, source_revision: 0,
                });
            }
        }
        runtime.dispatch_native_events();
        assert_eq!(built.borrow().as_slice(), &[99_999]);
        assert_eq!(runtime.adapter().realized_count(collection), 1);
    }

    #[test]
    fn background_excludes_the_scrollbar_even_when_details_overflow() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = cabin_ui_kit::Tokens::for_family(family);
            let width = 800.0;
            let right = tokens.list_inset + width - tokens.scroll_overlay_gutter();
            assert_eq!(background_right_edge(width, None, &tokens), right);
            assert_eq!(background_right_edge(width, Some(900.0), &tokens), tokens.list_inset + 900.0);
            assert_eq!(background_bottom_edge(600.0, &tokens), 600.0 - tokens.scroll_overlay_gutter());
            assert_eq!(background_bottom_edge(8.0, &tokens), 0.0);
        }
    }

    #[test]
    fn inactive_selection_stays_visible_and_takes_precedence_over_hover() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = cabin_ui_kit::Tokens::for_family(family);
            assert_eq!(
                file_selection_background(true, false, true, &tokens),
                tokens.palette.row_selected_inactive,
            );
            assert_ne!(
                file_selection_background(true, false, true, &tokens),
                file_selection_background(true, true, true, &tokens),
            );
            assert_eq!(
                file_selection_background(false, false, true, &tokens),
                tokens.palette.row_hover,
            );
        }
    }

    #[test]
    fn search_highlight_preserves_filename_case_and_unicode_boundaries() {
        let parts = |name: &'static str| search_name_parts(name, &name.to_lowercase(), "md");
        assert_eq!(parts("说明.MD"), Some(("说明.", "MD", "")));
        assert_eq!(parts("İ.xMD"), None);
    }
}

