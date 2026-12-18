//! 选择模型。
//!
//! 自行实现（而不是用 `ListView` 的选中），因为文件列表用的是 `ItemsRepeater` + 自绘行。
//! 这里只放**语义**，键位映射留给 UI 层；语义可单测，映射不可。

use std::collections::BTreeSet;

/// 当前选择：一组索引 + 一个焦点 + 一个锚点。
///
/// - 焦点（focus）：键盘移动的起点，也是"唯一高亮描边"的那一行；可以不在选择集里（Ctrl+空格）。
/// - 锚点（anchor）：Shift 范围选择的固定端。普通点击时锚点 = 点击项。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionModel {
    selected: BTreeSet<usize>,
    focus: Option<usize>,
    anchor: Option<usize>,
}

impl SelectionModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub fn contains(&self, index: usize) -> bool {
        self.selected.contains(&index)
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    pub fn anchor(&self) -> Option<usize> {
        self.anchor
    }

    /// 有序的选中索引，供批量操作按视图顺序处理。
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.selected.iter().copied()
    }

    /// 主选中项（第一项）。打开、重命名、属性对话框都以它为准。
    pub fn primary(&self) -> Option<usize> {
        self.selected.iter().next().copied()
    }

    /// 普通单击：清掉旧选择，只选这一项。**锚点随之移动。**
    pub fn set_single(&mut self, index: usize) {
        self.selected.clear();
        self.selected.insert(index);
        self.focus = Some(index);
        self.anchor = Some(index);
    }

    /// Ctrl+单击：切换单项，锚点移到该项（这样紧接着的 Shift+单击从这里算范围）。
    pub fn toggle(&mut self, index: usize) {
        if !self.selected.remove(&index) {
            self.selected.insert(index);
        }
        self.focus = Some(index);
        self.anchor = Some(index);
    }

    /// Shift+单击：从锚点到目标的范围**替换**当前选择。
    ///
    /// 锚点不动，所以连续 Shift+点击会把范围"缩放"，而不是不断累加——这是 Explorer 的行为。
    pub fn extend_to(&mut self, index: usize) {
        let anchor = self.anchor.or(self.focus).unwrap_or(index);
        let (low, high) = if anchor <= index {
            (anchor, index)
        } else {
            (index, anchor)
        };
        self.selected.clear();
        self.selected.extend(low..=high);
        self.focus = Some(index);
        // anchor 保持不变
    }

    /// Shift 范围选取当前视图顺序内的条目。折叠组不会出现在 order 中。
    pub fn extend_in_order(&mut self, index: usize, order: &[usize]) {
        let Some(end) = order.iter().position(|entry| *entry == index) else {
            return;
        };
        let start = [self.anchor, self.focus].into_iter().flatten()
            .find_map(|anchor| order.iter().position(|entry| *entry == anchor))
            .unwrap_or(end);
        self.selected.clear();
        self.selected.extend(order[start.min(end)..=start.max(end)].iter().copied());
        self.focus = Some(index);
        self.anchor = Some(order[start]);
    }

    /// Ctrl+Shift+单击：把范围**并入**已有选择，锚点不动。
    pub fn extend_add_to(&mut self, index: usize) {
        let anchor = self.anchor.or(self.focus).unwrap_or(index);
        let (low, high) = if anchor <= index {
            (anchor, index)
        } else {
            (index, anchor)
        };
        self.selected.extend(low..=high);
        self.focus = Some(index);
    }

    /// 右键点击：点在已选中的项上保持原选择（多选不被打散），点在未选中项上改成单选。
    ///
    /// 焦点与锚点都移到点击项，与 Explorer 一致：右键之后紧接着的方向键从这一项开始。
    pub fn context_click(&mut self, index: usize) {
        self.focus = Some(index);
        self.anchor = Some(index);
        if !self.selected.contains(&index) {
            self.selected.clear();
            self.selected.insert(index);
        }
    }

    pub fn select_all(&mut self, count: usize) {
        self.selected = (0..count).collect();
        self.focus = (count > 0).then_some(0);
        self.anchor = self.focus;
    }

    /// 框选：用矩形命中的下标**替换**当前选择；`additive` 为真时并入已有选择
    /// （Ctrl+拖动，只增不减，与 Explorer 一致）。
    ///
    /// 返回选择是否真的变了——没变时调用方不必重建列表。
    pub fn select_many(&mut self, indices: impl IntoIterator<Item = usize>, additive: bool) -> bool {
        let mut next = if additive {
            self.selected.clone()
        } else {
            BTreeSet::new()
        };
        next.extend(indices);
        if next == self.selected {
            return false;
        }
        self.selected = next;
        // 框选没有"最后点到的那一项"，焦点取第一个选中项：之后的方向键有起点，
        // 状态栏与详细信息窗格也按主选中项走。
        self.focus = self.primary();
        self.anchor = self.focus;
        true
    }

    pub fn clear(&mut self) {
        self.selected.clear();
        self.focus = None;
        self.anchor = None;
    }

    /// 反向选择：已选的取消、未选的选中。焦点尽量保留，否则落到第一项。
    pub fn invert(&mut self, count: usize) {
        self.selected = (0..count)
            .filter(|index| !self.selected.contains(index))
            .collect();
        self.focus = self
            .focus
            .filter(|index| *index < count)
            .or_else(|| (count > 0).then_some(0));
        self.anchor = self.focus;
    }

    /// 空格 / Ctrl+空格：切换焦点项的选中态而不移动焦点。
    pub fn toggle_focus(&mut self) {
        if let Some(index) = self.focus {
            if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
        }
    }

    /// 移动焦点（方向键）。`extend` 为真时同步扩展选择（Shift+方向键）。
    pub fn move_focus(&mut self, to: usize, count: usize, extend: bool) {
        if count == 0 {
            return;
        }
        let to = to.min(count - 1);
        self.focus = Some(to);
        if extend {
            self.extend_to(to);
        } else {
            self.set_single(to);
        }
    }

    /// Home / End。
    pub fn focus_edge(&mut self, to_last: bool, count: usize, extend: bool) {
        if count == 0 {
            return;
        }
        let target = if to_last { count - 1 } else { 0 };
        self.move_focus(target, count, extend);
    }

    /// 目录内容变化后裁剪选择。
    ///
    /// 返回 `true` 表示有索引越界被丢弃——此时状态栏必须刷新，否则会显示"已选择 3 个项目"
    /// 而实际只剩 2 个。
    pub fn clamp_to(&mut self, count: usize) -> bool {
        let before = self.selected.len();
        self.selected.retain(|index| *index < count);
        self.focus = self.focus.filter(|index| *index < count);
        self.anchor = self.anchor.filter(|index| *index < count);
        before != self.selected.len() || (count == 0 && self.focus.is_some())
    }

    /// 目录内容变化后按「旧下标 → 新下标」重映射选择。
    ///
    /// `clamp_to` 只能挡住越界，挡不住"第 3 项还在，但位置变成了第 5 项"：增量对账之后
    /// 列表会重新排序，索引整体错位，按旧下标保留选择就会选到别的文件上。所以选择必须
    /// **跟着项走**——调用方提供旧项到新位置的映射，`None` 表示那一项已经不在列表里。
    ///
    /// 返回被丢弃的项数（删除、被过滤或移出视口）；非零时状态栏要刷新。
    pub fn remap(&mut self, map: impl Fn(usize) -> Option<usize>) -> usize {
        let before = self.selected.len();
        self.selected = self.selected.iter().filter_map(|index| map(*index)).collect();
        self.focus = self.focus.and_then(&map);
        self.anchor = self.anchor.and_then(&map);
        // 焦点项被删掉时落到主选中项：否则方向键会从"没有焦点"开始，下一次按键跳回第一行。
        if self.focus.is_none() {
            self.focus = self.primary();
        }
        before.saturating_sub(self.selected.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_range_follows_display_order_and_resets_a_hidden_anchor() {
        let mut selection = SelectionModel::new();
        let visual = [4, 1, 7, 0];
        selection.set_single(4);
        selection.extend_in_order(7, &visual);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 4, 7]);
        assert_eq!(selection.focus(), Some(7));
        selection.extend_in_order(1, &visual);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 4]);

        selection.set_single(2);
        selection.extend_in_order(0, &visual);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![0]);
        assert_eq!(selection.anchor(), Some(0));
        selection.extend_in_order(2, &visual);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![0]);
    }

    #[test]
    fn single_click_replaces_selection_and_moves_anchor() {
        let mut selection = SelectionModel::new();
        selection.set_single(3);
        selection.set_single(7);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![7]);
        assert_eq!(selection.anchor(), Some(7));
    }

    #[test]
    fn shift_click_replaces_range_and_keeps_anchor() {
        let mut selection = SelectionModel::new();
        selection.set_single(2);
        selection.extend_to(6);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![2, 3, 4, 5, 6]);
        assert_eq!(selection.focus(), Some(6));
        assert_eq!(selection.anchor(), Some(2));

        // 反向缩放：锚点仍是 2
        selection.extend_to(4);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![2, 3, 4]);
    }

    #[test]
    fn shift_click_upwards_yields_low_to_high() {
        let mut selection = SelectionModel::new();
        selection.set_single(8);
        selection.extend_to(5);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![5, 6, 7, 8]);
        assert_eq!(selection.focus(), Some(5));
    }

    #[test]
    fn ctrl_click_toggles_without_losing_others() {
        let mut selection = SelectionModel::new();
        selection.set_single(1);
        selection.toggle(4);
        selection.toggle(9);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 4, 9]);
        selection.toggle(4);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 9]);
        assert_eq!(selection.focus(), Some(4));
    }

    #[test]
    fn marquee_replaces_or_adds() {
        let mut selection = SelectionModel::new();
        selection.set_single(5);
        // 替换：命中什么就是什么，焦点跟到第一个命中项。
        assert!(selection.select_many([1, 2, 3], false));
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(selection.focus(), Some(1));
        // 同一批再框一次不算变化，调用方可以跳过重建。
        assert!(!selection.select_many([1, 2, 3], false));
        // 并入：只增不减。
        assert!(selection.select_many([3, 9], true));
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 2, 3, 9]);
        // 空框：非累加时清空选择与焦点。
        assert!(selection.select_many([], false));
        assert!(selection.is_empty());
        assert_eq!(selection.focus(), None);
    }

    #[test]
    fn ctrl_shift_click_accumulates_ranges() {
        let mut selection = SelectionModel::new();
        selection.set_single(1);
        selection.extend_to(3);
        selection.extend_add_to(6);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn select_all_and_clear() {
        let mut selection = SelectionModel::new();
        selection.select_all(3);
        assert_eq!(selection.len(), 3);
        assert_eq!(selection.primary(), Some(0));
        selection.clear();
        assert!(selection.is_empty());
        assert_eq!(selection.focus(), None);
    }

    #[test]
    fn invert_swaps_selected_and_unselected() {
        let mut selection = SelectionModel::new();
        selection.set_single(1);
        selection.toggle(3);
        selection.invert(5);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![0, 2, 4]);
        // 焦点 3 仍有效，保留
        assert_eq!(selection.focus(), Some(3));

        // 焦点越界时落到第一项；空集合没有焦点
        selection.set_single(4);
        selection.invert(4);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!(selection.focus(), Some(0));
        selection.invert(0);
        assert!(selection.is_empty());
        assert_eq!(selection.focus(), None);
    }

    #[test]
    fn clamp_drops_out_of_range_indices() {
        let mut selection = SelectionModel::new();
        selection.select_all(10);
        assert!(selection.clamp_to(4));
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert!(!selection.clamp_to(4));
        assert!(selection.clamp_to(0));
        assert!(selection.is_empty());
    }

    #[test]
    fn remap_moves_selection_with_items_that_shuffled() {
        let mut selection = SelectionModel::new();
        selection.set_single(1);
        selection.toggle(3);

        // 旧 0 → 新 2，旧 1 → 新 0，旧 3 已删除。
        let map = |index: usize| match index {
            0 => Some(2),
            1 => Some(0),
            _ => None,
        };
        assert_eq!(selection.remap(map), 1);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![0]);
        // 焦点项（旧 3）已被删掉，回落到主选中项，键盘不会失去落点。
        assert_eq!(selection.focus(), Some(0));
        assert_eq!(selection.anchor(), None);
    }

    #[test]
    fn context_click_keeps_existing_multi_selection() {
        let mut selection = SelectionModel::new();
        selection.set_single(1);
        selection.toggle(4);
        selection.toggle(7);

        // 点在已选中的项上：多选保持不变，只移动焦点与锚点。
        selection.context_click(4);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![1, 4, 7]);
        assert_eq!(selection.focus(), Some(4));
        assert_eq!(selection.anchor(), Some(4));

        // 点在未选中的项上：改成单选。
        selection.context_click(9);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![9]);
    }

    #[test]
    fn arrow_moves_focus_and_selects() {
        let mut selection = SelectionModel::new();
        selection.set_single(1);
        selection.move_focus(2, 10, false);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![2]);
        selection.move_focus(5, 10, true);
        assert_eq!(selection.iter().collect::<Vec<_>>(), vec![2, 3, 4, 5]);
        assert_eq!(selection.focus(), Some(5));
    }
}
