//! 文件区的原生视口与标签中保存的位置。

use super::*;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SearchScrollPosition {
    layout: ListingScrollLayout,
    offset: [f64; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ListingScrollLayout {
    mode: ViewMode,
    cards: bool,
}

impl ListingScrollLayout {
    fn details(self) -> bool {
        self.mode == ViewMode::Details && !self.cards
    }

    fn horizontal(self) -> bool {
        matches!(self.mode, ViewMode::List | ViewMode::Content) && !self.cards
    }

    fn primary_offset(self, offset: [f64; 2]) -> [f64; 2] {
        if self.horizontal() { [offset[0], 0.0] } else { [0.0, offset[1]] }
    }
}

#[derive(PartialEq)]
struct ListingScrollKey {
    tab: TabId,
    location: EntryId,
    search: Option<u64>,
    layout: ListingScrollLayout,
}

struct TrackedListing {
    key: ListingScrollKey,
    primary: ScrollViewportTracker,
    header: Option<ScrollViewportTracker>,
    _observers: Vec<ElementObservation>,
    empty: bool,
}

impl TrackedListing {
    fn offset(&self) -> [f64; 2] {
        if self.empty {
            return [0.0; 2];
        }
        let [x, y] = self.primary.position().unwrap_or_default();
        let header_x = self.header.as_ref()
            .and_then(ScrollViewportTracker::position)
            .map_or(0.0, |offset| offset[0]);
        [if self.key.layout.details() { header_x } else { x }, y]
    }

    fn cancel_restore(&self) {
        self.primary.cancel_restore();
        if let Some(header) = &self.header {
            header.cancel_restore();
        }
    }
}

impl Drop for TrackedListing {
    fn drop(&mut self) {
        self.primary.stop();
        if let Some(header) = &self.header {
            header.stop();
        }
    }
}

#[derive(Default)]
pub(super) struct ListingScroll {
    pub(super) header_ref: ElementRef<ScrollViewer>,
    current: Option<TrackedListing>,
    search_generation: u64,
    restored_search: Option<SearchScrollPosition>,
    explicit_reveal: bool,
    reveal_timer: Option<ComponentTimer>,
}

impl ExplorerView {
    pub(in crate::explorer) fn listing_search_generation(&self) -> u64 {
        self.listing_scroll.search_generation
    }

    pub(super) fn sync_listing_scroll(&mut self) {
        let explicit_reveal = std::mem::take(&mut self.listing_scroll.explicit_reveal);
        // Win10 也有一个底层标签，搜索返回时同样要恢复目录位置。
        let Some(tab) = self.core.tabs.active() else {
            self.listing_scroll.current = None;
            return;
        };
        let tab_id = tab.id.clone();
        let location = tab.location.clone();
        let mut offset = tab.view.scroll_offset;
        let anchor = tab.view.restore_anchor.clone();
        let remainder = tab.view.restore_remainder;
        let search = self.core.is_searching();
        if !search && (self.is_home() || self.is_this_pc()) {
            self.listing_scroll.current = None;
            return;
        }
        let layout = ListingScrollLayout { mode: self.listing_view_mode(), cards: self.search_results_cards() };
        let key = ListingScrollKey {
            tab: tab_id,
            location,
            search: search.then_some(self.listing_scroll.search_generation),
            layout,
        };
        let ready = if search {
            self.search.as_ref().is_some_and(|state| !state.running)
        } else {
            !self.loading && self.displayed_location.as_ref() == Some(&key.location)
        };
        // 会话恢复的锚点要等首屏内容到位后再换算成像素偏移；行还没建好时留到下一帧。
        if ready && !search {
            if let Some(anchor) = anchor {
                match self.restored_scroll_offset(&anchor, remainder) {
                    Some(resolved) => {
                        offset = resolved;
                        if let Some(tab) = self.core.tabs.active_mut() {
                            tab.view.scroll_offset = resolved;
                            tab.view.restore_anchor = None;
                            tab.view.restore_remainder = 0;
                        }
                        self.listing_scroll.current = None;
                    }
                    // 锚点条目已经不在这次枚举结果里：安全退化为列表顶部，
                    // 不能把用户留在"另一个条目"的位置上。
                    None if !self.core.visible_entries().iter().any(|entry| entry.id == anchor) => {
                        offset = [0.0; 2];
                        if let Some(tab) = self.core.tabs.active_mut() {
                            tab.view.scroll_offset = offset;
                            tab.view.restore_anchor = None;
                            tab.view.restore_remainder = 0;
                        }
                        self.listing_scroll.current = None;
                    }
                    None => {}
                }
            }
        }
        if self.listing_scroll.current.as_ref().is_none_or(|current| current.key != key) {
            let changed_layout = self.listing_scroll.current.as_ref().is_some_and(|current| {
                current.key.tab == key.tab && current.key.location == key.location
                    && current.key.search == key.search && current.key.layout != layout
            });
            let offset = if search {
                self.listing_scroll.restored_search.take().filter(|position| position.layout == layout)
                    .map(|position| position.offset).unwrap_or_default()
            } else if changed_layout {
                [0.0; 2]
            } else {
                offset
            };
            let primary = ScrollViewportTracker::new(layout.primary_offset(offset));
            let mut observers = vec![self.marquee_viewport.track_scroll_viewport(primary.clone())];
            let header = layout.details().then(|| {
                let header = ScrollViewportTracker::new([offset[0], 0.0]);
                observers.push(self.listing_scroll.header_ref.track_scroll_viewport(header.clone()));
                header
            });
            self.listing_scroll.current = Some(TrackedListing {
                key, primary, header, _observers: observers, empty: false,
            });
        }
        if let Some(current) = &mut self.listing_scroll.current {
            current.empty = ready && self.core.is_empty();
            if explicit_reveal || current.empty {
                current.cancel_restore();
            }
            if ready {
                current.primary.permit_clamping();
                if let Some(header) = &current.header {
                    header.permit_clamping();
                }
            }
        }
    }

    /// 把会话里的视口锚点换算成像素偏移。
    ///
    /// 三种行布局的几何在快照（[`Self::scroll_anchor`]）与恢复两处必须成对：
    /// 详情 / 搜索结果按固定行距向下排，列表按固定列宽横向排，图标按固定格子成行。
    /// 分组标题也占一个视觉槽，所以详情视图直接用视觉下标而不是条目下标。
    ///
    /// 返回 `None` 表示**这一帧还算不出来**（分组的视觉映射尚未建立），调用方保留锚点，
    /// 下一帧再试；条目本身已被删除的情况由调用方按"列表顶部"处理。
    fn restored_scroll_offset(&self, anchor: &EntryId, remainder: i32) -> Option<[f64; 2]> {
        let tokens = &self.theme.tokens;
        let mode = self.listing_view_mode();
        let entry = self.core.visible_entries().iter().position(|entry| &entry.id == anchor)?;
        let visual = self.visual_index_of_entry(entry)?;
        let remainder = f64::from(remainder.max(0));
        if self.search_results_cards() || matches!(mode, ViewMode::Details) {
            let pitch = if self.search_results_cards() {
                tokens.search_result_row_height
            } else {
                tokens.row_pitch()
            };
            return Some([0.0, visual as f64 * pitch + remainder]);
        }
        if matches!(mode, ViewMode::List | ViewMode::Content) {
            let layout = if mode == ViewMode::Content { RowLayout::Content } else { RowLayout::List };
            let rows = list_rows_per_column(self.viewport_rows, tokens);
            let columns = self.core.len().div_ceil(rows).max(1);
            let width = self.flow_list_column_width(layout, columns).max(1.0);
            let column = visual / rows;
            return Some([column as f64 * width + remainder, 0.0]);
        }
        let (width, height) = tokens.listing_cell(mode, self.core.is_network());
        let columns = self.icon_grid_columns(width).max(1);
        let row = visual / columns;
        Some([0.0, row as f64 * height + remainder])
    }

    /// 当前视口顶端对应的锚点与行内余量（[`Self::restored_scroll_offset`] 的逆运算）。
    fn scroll_anchor(&self, offset: [f64; 2]) -> (Option<EntryId>, i32) {
        if self.core.is_empty() {
            return (None, 0);
        }
        let tokens = &self.theme.tokens;
        let mode = self.listing_view_mode();
        let (visual, remainder) = if self.search_results_cards() || matches!(mode, ViewMode::Details) {
            let pitch = if self.search_results_cards() {
                tokens.search_result_row_height
            } else {
                tokens.row_pitch()
            };
            let visual = (offset[1].max(0.0) / pitch.max(1.0)).floor() as usize;
            (visual, offset[1] - visual as f64 * pitch)
        } else if matches!(mode, ViewMode::List | ViewMode::Content) {
            let layout = if mode == ViewMode::Content { RowLayout::Content } else { RowLayout::List };
            let rows = list_rows_per_column(self.viewport_rows, tokens);
            let columns = self.core.len().div_ceil(rows).max(1);
            let width = self.flow_list_column_width(layout, columns).max(1.0);
            let column = (offset[0].max(0.0) / width).floor() as usize;
            (column * rows, offset[0] - column as f64 * width)
        } else {
            let (width, height) = tokens.listing_cell(mode, self.core.is_network());
            let columns = self.icon_grid_columns(width).max(1);
            let row = (offset[1].max(0.0) / height.max(1.0)).floor() as usize;
            (row * columns, offset[1] - row as f64 * height)
        };
        let anchor = self.entry_at_visual(visual);
        let remainder = remainder.round().clamp(0.0, f64::from(i32::MAX)) as i32;
        (anchor, remainder)
    }

    /// 视觉行 → 条目身份。分组标题不占条目，落在标题上时取它下面的第一项；
    /// 滚到末尾之外时取最后一项，避免"到底了反而没有锚点"。
    fn entry_at_visual(&self, visual: usize) -> Option<EntryId> {
        if !self.grouped_rows() {
            let index = visual.min(self.core.len().checked_sub(1)?);
            return self.core.entry(index).map(|entry| entry.id.clone());
        }
        let slots = self.group_slots.as_slice();
        if slots.is_empty() {
            return None;
        }
        let visual = visual.min(slots.len() - 1);
        let forward = slots[visual..].iter().find_map(|slot| match slot {
            GroupSlot::Entry(index) => Some(*index),
            GroupSlot::Header { .. } => None,
        });
        let index = forward.or_else(|| {
            slots[..visual].iter().rev().find_map(|slot| match slot {
                GroupSlot::Entry(index) => Some(*index),
                GroupSlot::Header { .. } => None,
            })
        })?;
        self.core.entry(index).map(|entry| entry.id.clone())
    }

    pub(in crate::explorer) fn remember_listing_scroll(&mut self) {
        let Some(offset) = self.listing_scroll.current.as_ref().filter(|current| {
            self.core.tabs.active().is_some_and(|tab| {
                current.key.tab == tab.id && current.key.location == tab.location && current.key.search.is_none()
            })
        }).map(TrackedListing::offset) else {
            return;
        };
        let (anchor, remainder) = self.scroll_anchor(offset);
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.view.scroll_offset = offset;
            tab.view.restore_anchor = anchor;
            tab.view.restore_remainder = remainder;
        }
    }

    /// 离开当前目录前把视口和选区一起记到标签上。
    ///
    /// 历史项（后退 / 前进）与切标签共用这份状态；两者必须同一次落账，
    /// 否则"记住位置"和"记住选了谁"会来自不同的时刻。
    /// 搜索态不记选区：命中的是结果列表里的项，不能当成当前目录的选区带进历史。
    pub(in crate::explorer) fn remember_departure_state(&mut self) {
        if !self.core.is_searching() {
            self.core.remember_selection();
            // 离开的目录也把当前视图记下来：图片文件夹首次进入会自动套用大图标模板，
            // 不记的话后退回上一个普通目录会顺着标签的视图一起变成大图标。
            self.remember_folder_view();
        }
        self.remember_listing_scroll();
    }

    pub(in crate::explorer) fn explicit_listing_reveal(&mut self) {
        // 定位的新文件优先于保存的位置，即使这次加载尚未绑定新的视口。
        self.listing_scroll.explicit_reveal = true;
        self.listing_scroll.reveal_timer = None;
        if let Some(current) = &self.listing_scroll.current {
            current.cancel_restore();
        }
    }

    pub(in crate::explorer) fn reveal_loaded_listing_entry(&mut self, index: usize, context: &ComponentContext<Self>) {
        if !self.tabs_visible() {
            self.reveal_listing_entry(index);
            return;
        }
        let Some(tab) = self.core.tabs.active_id() else { return };
        let Some(entry) = self.core.visible_entries().get(index) else { return };
        let target = entry.id.clone();
        self.explicit_listing_reveal();
        // 首次枚举时，旧视口可能还是空态。等这次结果发布后再调用虚拟项引用。
        self.listing_scroll.reveal_timer = Some(context.set_timeout(std::time::Duration::from_millis(1), Msg::RevealLoadedListingEntry {
            tab,
            revision: self.revision,
            target,
        }));
    }

    pub(super) fn finish_loaded_listing_reveal(&mut self, tab: TabId, revision: u64, target: EntryId) {
        if self.revision != revision || self.core.tabs.active_id() != Some(tab) || self.core.is_searching() {
            return;
        }
        self.listing_scroll.reveal_timer = None;
        if let Some(index) = self.core.visible_entries().iter().position(|entry| entry.id == target) {
            self.reveal_listing_entry(index);
        }
    }

    pub(in crate::explorer) fn begin_search_scroll(&mut self) {
        self.remember_listing_scroll();
        self.listing_scroll.search_generation = self.listing_scroll.search_generation.wrapping_add(1);
        self.listing_scroll.restored_search = None;
    }

    pub(in crate::explorer) fn search_scroll_position(&self) -> Option<SearchScrollPosition> {
        let current = self.listing_scroll.current.as_ref()?;
        let tab = self.core.tabs.active()?;
        (self.core.is_searching() && current.key.tab == tab.id
            && current.key.search == Some(self.listing_scroll.search_generation))
            .then(|| SearchScrollPosition { layout: current.key.layout, offset: current.offset() })
    }

    pub(in crate::explorer) fn restore_search_scroll(&mut self, position: Option<SearchScrollPosition>) {
        self.listing_scroll.restored_search = position;
    }

    pub(in crate::explorer) fn listing_scroll_input(&self) -> impl Fn() + 'static {
        let trackers = self.listing_scroll.current.as_ref()
            .map(|current| (current.primary.clone(), current.header.clone()));
        move || {
            if let Some((primary, header)) = &trackers {
                primary.cancel_restore();
                if let Some(header) = header {
                    header.cancel_restore();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scroll_positions_use_the_active_layout_axis() {
        let offset = [320.0, 640.0];
        let details = ListingScrollLayout { mode: ViewMode::Details, cards: false };
        assert!(details.details());
        assert_eq!(details.primary_offset(offset), [0.0, 640.0]);
        for mode in [ViewMode::List, ViewMode::Content] {
            let flow = ListingScrollLayout { mode, cards: false };
            assert_eq!(flow.primary_offset(offset), [320.0, 0.0]);
        }
        let cards = ListingScrollLayout { mode: ViewMode::List, cards: true };
        assert_eq!(cards.primary_offset(offset), [0.0, 640.0]);
    }
}
