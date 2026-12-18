use super::*;

/// 正在拖动的列宽手柄。
#[derive(Clone, Copy, Debug)]
pub(in crate::explorer) struct ColumnDrag {
    pub(in crate::explorer) column: ColumnId,
    /// 按下时的窗口横坐标。用窗口坐标而不是元素坐标：手柄本身会随着拖动移动。
    pub(in crate::explorer) start_x: f64,
    pub(in crate::explorer) start_width: f64,
}

/// 正在拖动的列头（调整列顺序）。
///
/// 与 `ColumnDrag` 分开：列宽手柄在列的右边缘，列头拖动在文字格上；
/// 两者可以同时存在（不同指针），但同一指针的按下只会进其中一个。
#[derive(Clone, Copy, Debug)]
pub(in crate::explorer) struct ColumnReorder {
    pub(in crate::explorer) source: ColumnId,
    /// 按下时的窗口横坐标。落点按"被拖列的中心"换算，不依赖表头起点。
    pub(in crate::explorer) start_x: f64,
    /// 指针移动超过阈值才算拖动；没越过阈值时松手仍按点击排序处理。
    pub(in crate::explorer) moved: bool,
    /// 当前落点，`visible_columns()` 的下标（名称列占第 0 位）。
    pub(in crate::explorer) target: usize,
}

impl ColumnReorder {
    /// 按可见列宽度把指针位移换算成落点下标。
    ///
    /// `widths` 与 `visible_columns()` 逐项对齐；`source` 是被拖列在其中的下标。
    /// 用被拖列的中心判断落在哪一列，与拖动时看到的列边界一致。
    pub(in crate::explorer) fn target_for(widths: &[f64], source: usize, delta: f64) -> usize {
        if widths.is_empty() {
            return 0;
        }
        let source = source.min(widths.len() - 1);
        let left: f64 = widths[..source].iter().sum();
        let center = left + widths[source] / 2.0 + delta;
        let mut acc = 0.0;
        for (index, width) in widths.iter().enumerate() {
            if center < acc + width {
                return index;
            }
            acc += width;
        }
        widths.len() - 1
    }
}

#[derive(Clone, Copy, Debug)]
pub(in crate::explorer) struct PaneDrag {
    pub(in crate::explorer) divider: PaneDivider,
    pub(in crate::explorer) pointer_id: u32,
    pub(in crate::explorer) start_x: f64,
    pub(in crate::explorer) start_width: f64,
    pub(in crate::explorer) opposite_width: f64,
    pub(in crate::explorer) width: f64,
    pub(in crate::explorer) collapse: bool,
}

impl PaneDrag {
    pub(in crate::explorer) fn track(&mut self, window_x: f64, minimum: f64, maximum: f64, collapse_slop: f64) {
        let delta = window_x - self.start_x;
        let requested = self.start_width + match self.divider {
            PaneDivider::Navigation => delta,
            PaneDivider::Side => -delta,
        };
        self.width = requested.clamp(minimum, maximum);
        self.collapse = requested < minimum - collapse_slop;
    }
}

#[derive(Clone, Copy)]
pub(in crate::explorer) enum RightPane {
    Preview,
    Details,
}
