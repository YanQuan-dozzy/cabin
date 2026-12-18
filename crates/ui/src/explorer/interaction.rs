//! 指针手势：拖拽阈值、按住拖出、空白框选。
//!
//! 从 `explorer::mod` 机械切出，行为不变。
use super::*;

pub(super) fn exceeds_drag_threshold(dx: f64, dy: f64) -> bool {
    dx * dx + dy * dy >= DRAG_THRESHOLD * DRAG_THRESHOLD
}

/// 右键在源项目上结束采样时的唯一动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightPress {
    Menu,
    Drag,
    Cancel,
}

pub(super) fn right_press_action(down: bool, dx: f64, dy: f64) -> Option<RightPress> {
    match (down, exceeds_drag_threshold(dx, dy)) {
        (true, false) => None,
        (false, false) => Some(RightPress::Menu),
        (true, true) => Some(RightPress::Drag),
        // 已松手的甩动不能在光标的新位置触发拖放或菜单。
        (false, true) => Some(RightPress::Cancel),
    }
}

#[cfg(test)]
#[test]
fn right_press_waits_for_release_or_motion_but_never_drops_after_release() {
    assert_eq!(right_press_action(true, 0.0, 0.0), None);
    assert_eq!(right_press_action(false, 0.5, 0.5), Some(RightPress::Menu));
    assert_eq!(right_press_action(true, -DRAG_THRESHOLD, 0.0), Some(RightPress::Drag));
    assert_eq!(right_press_action(false, 0.0, DRAG_THRESHOLD), Some(RightPress::Cancel));
}

/// 同一次指针按下是否已经在更内层的元素上处理过。
///
/// 指针事件会从行 / 格子往背景冒泡，两层都会收到同一次点击；用窗口坐标认出来，
/// 比在消息里传"来源"可靠（冒泡顺序与事件路由实现无关）。允许 0.5 DIP 的取整误差。
pub(in crate::explorer) fn same_press(
    previous: Option<(f64, f64)>,
    current: (f64, f64),
) -> bool {
    previous.is_some_and(|(x, y)| {
        (x - current.0).abs() <= 0.5 && (y - current.1).abs() <= 0.5
    })
}

/// 共享一次文件拖动的手势状态。
///
/// **为什么不放在组件状态里**：指针移动一秒能来上百条事件，而每条 `Msg` 都会让整个
/// 视图重新声明一遍（`view()` 重建整棵树再 diff，几千个元素）。以前"还没超过阈值"的
/// 判断写在 `update` 里，等于每次鼠标移动都要付一次全量重建——拖动时表现为整窗卡顿，
/// 鼠标划过列表也一样慢。判断挪进行回调后，没到阈值就一条消息都不发；
/// 原生路径也用这份状态，让起拖回调能在 WinUI 事件内同步消费尚未提交的单击。
#[derive(Default)]
pub(super) struct DragTracker {
    /// 起点：视觉行号 + 窗口坐标。
    pub(super) origin: Cell<Option<(usize, f64, f64)>>,
    native: RefCell<Option<NativeDragPress>>,
}

pub(super) struct NativeDragPress {
    pub(super) source: EntryId,
    pub(super) click: Option<DragClick>,
    pub(super) payload: DragPayload,
}

/// 等到松手时才确认的选择动作。
#[derive(Clone, Copy, Debug)]
pub enum DragClick {
    Select,
    Toggle,
    Extend,
}

impl DragTracker {
    pub(super) fn press(&self, row: usize, x: f64, y: f64) {
        self.origin.set(Some((row, x, y)));
    }

    pub(super) fn clear(&self) {
        self.origin.set(None);
        self.native.borrow_mut().take();
    }

    pub(super) fn arm_native(&self, press: NativeDragPress) {
        self.native.replace(Some(press));
    }

    fn take_native(&self, source: &EntryId) -> Option<NativeDragPress> {
        let mut pending = self.native.borrow_mut();
        if pending.as_ref().is_some_and(|press| &press.source == source) {
            pending.take()
        } else {
            None
        }
    }

    /// 记录一次指针移动，返回是否该发起拖放（只会为 `true` 一次）。
    ///
    /// 换了行、按键已经松开、还在阈值内都返回 `false`，前两种顺便把起点作废。
    pub(super) fn moved(&self, row: usize, left_down: bool, x: f64, y: f64) -> bool {
        let Some((origin_row, origin_x, origin_y)) = self.origin.get() else {
            return false;
        };
        if origin_row != row || !left_down {
            self.origin.set(None);
            return false;
        }
        if !exceeds_drag_threshold(x - origin_x, y - origin_y) {
            return false;
        }
        // 起点随这次手势一起作废：拖动已经交给系统，后续移动不该再发消息。
        self.origin.set(None);
        true
    }
}

/// 框选手势的共享状态：行回调与 `update` 之间只通过 `Cell` 交换，不发消息。
///
/// 原生视口发布前，旧的框选路径正常从已实现的行反推滚动偏移。
/// 布局和指针回调通过 `Cell` 交付读数，避免每次采样都重建视图。
#[derive(Default)]
pub(super) struct MarqueeTracker {
    /// 已按下空白处、正在等框选（含还没越过阈值的阶段）。行回调据此决定要不要采样。
    pub(super) armed: Cell<bool>,
    /// 最近一次经过的视觉行：`(行号, 左上角窗口 x, 左上角窗口 y)`。
    pub(super) sample: Cell<Option<(usize, f64, f64)>>,
    /// 原生读数可能在手势结束后才到，代次必须与当前手势一致。
    pub(super) viewport: Cell<Option<(u64, ScrollViewport)>>,
    pub(super) generation: Cell<u64>,
}

/// 一次框选手势。
#[derive(Clone, Debug)]
pub(super) struct Marquee {
    pub(super) generation: u64,
    /// 起点（相对列表背景，未扣左内缩）。
    pub(super) anchor: (f64, f64),
    /// 当前点（同上）。
    pub(super) current: (f64, f64),
    /// 列表背景左上角的窗口坐标：把后续窗口坐标换算成列表坐标。
    pub(super) list_origin: (f64, f64),
    /// Ctrl 按住：并入已有选择。
    pub(super) base_selection: Vec<usize>,
    /// 已越过拖动阈值。没越过之前不画、不选（原生也是移动后才出现）。
    pub(super) active: bool,
    /// 按下时算好的排版参数：布局只在换视图 / 换目录时变，不必每次移动重算。
    pub(super) geometry: MarqueeGeometry,
    pub(super) icons: Option<MarqueeIcons>,
    pub(super) content_anchor: Option<[f64; 2]>,
    pub(super) last_content_point: Option<[f64; 2]>,
    pub(super) pointer: [f64; 2],
    /// 当前框在线程已绘制的 Canvas 内的坐标，滚动时仍保持在视口内。
    pub(super) overlay: Option<[f64; 4]>,
    pub(super) entries_epoch: u64,
    pub(super) groups_epoch: u64,
}

#[derive(Clone, Debug)]
pub(super) struct MarqueeIcons {
    pub(super) layout: Rc<IconStripLayout>,
    pub(super) size: [f64; 2],
    pub(super) header: f64,
}

/// 视口外的距离决定每帧步长，停在边缘只需小步，远离视口则加速。
pub(super) fn marquee_scroll_step(pointer: f64, start: f64, end: f64, unit: f64) -> f64 {
    let over = pointer - pointer.clamp(start, end);
    over.signum() * if over == 0.0 { 0.0 } else { (over.abs() * 0.5).clamp(unit / 4.0, unit) }
}

/// 框选命中用的排版参数，与 `list_view` / `rows` 的算式保持一致。
#[derive(Clone, Copy, Debug)]
pub(super) struct MarqueeGeometry {
    pub(super) layout: RowLayout,
    /// 视觉行总数（含分组标题）。
    pub(super) rows: usize,
    /// 列表 / 内容视图每列的行数；详细信息用不到。
    pub(super) per_column: usize,
    /// 行宽：`None` 表示铺满内容区（Win11 详细信息）。
    pub(super) row_width: Option<f64>,
    /// 列表 / 内容视图的列宽。
    pub(super) column_width: f64,
    /// 行距（含行间隙）。
    pub(super) pitch: f64,
    /// 行内容高度（不含行间隙）。
    pub(super) band: f64,
    /// 行内容顶端在一个行距内的偏移（详细信息上下各留半个间隙）。
    pub(super) band_offset: f64,
    /// 内容区左内缩（行坐标从这里开始算）。
    pub(super) inset: f64,
}

impl MarqueeGeometry {
    /// 从行的实际左上角反推内容相对视口的偏移。
    pub(super) fn sampled_shift(
        &self,
        (visual, x, y): (usize, f64, f64),
        (origin_x, origin_y): (f64, f64),
        family: ThemeFamily,
    ) -> (f64, f64) {
        let (left, top, _, _) = self.row_bounds(visual);
        // 列表与内容视图无论是否分组都共享横向滚动视口。
        let shift_x = if family.is_win11() || self.flows_horizontally() {
            x - origin_x - self.inset - left
        } else {
            0.0
        };
        (shift_x, y - origin_y - top)
    }

    pub(super) fn flows_horizontally(&self) -> bool {
        matches!(self.layout, RowLayout::List | RowLayout::Content)
    }

    /// 框选只需检查与矩形相交的可见行带和列带。
    pub(super) fn candidates(
        &self, left: f64, top: f64, right: f64, bottom: f64,
    ) -> impl Iterator<Item = usize> + '_ {
        let (per_column, columns) = if self.flows_horizontally() {
            let per_column = self.per_column.max(1);
            let width = self.column_width;
            (
                per_column,
                intersecting_bands(left, right, width, width, self.rows.div_ceil(per_column)),
            )
        } else {
            (self.rows, 0..1)
        };
        let rows = intersecting_bands(
            top - self.band_offset, bottom - self.band_offset, self.pitch, self.band, per_column,
        );
        columns.flat_map(move |column| rows.clone().map(move |row| column * per_column + row))
            .take_while(|index| *index < self.rows)
    }

    /// 第 `visual` 个视觉行顶边的内容坐标 y。
    pub(super) fn row_top(&self, visual: usize) -> f64 {
        match self.layout {
            RowLayout::Details | RowLayout::Search => visual as f64 * self.pitch + self.band_offset,
            RowLayout::List | RowLayout::Content => {
                (visual % self.per_column.max(1)) as f64 * self.pitch
            }
        }
    }

    /// 第 `visual` 个视觉行的内容坐标矩形：`(左, 上, 右, 下)`。
    pub(super) fn row_bounds(&self, visual: usize) -> (f64, f64, f64, f64) {
        let left = match self.layout {
            RowLayout::Details | RowLayout::Search => 0.0,
            RowLayout::List | RowLayout::Content => {
                (visual / self.per_column.max(1)) as f64 * self.column_width
            }
        };
        let right = match (self.layout, self.row_width) {
            // 详细信息列宽固定时行只占列宽那一截，右侧是空白。
            (RowLayout::Details | RowLayout::Search, Some(width)) => left + width,
            (RowLayout::Details | RowLayout::Search, None) => f64::INFINITY,
            (RowLayout::List | RowLayout::Content, _) => left + self.column_width,
        };
        let top = self.row_top(visual);
        (left, top, right, top + self.band)
    }
}

pub(super) fn intersecting_bands(start: f64, end: f64, pitch: f64, band: f64, count: usize)
    -> std::ops::Range<usize>
{
    // 支持与旧命中规则相同的闭区间：指针恰好压在两列之间时，两侧都可能命中。
    let first = (((start - band) / pitch).ceil() as usize).min(count);
    let end = (((end / pitch).floor() + 1.0) as usize).min(count);
    first..end
}

/// 行上的指针移动回调。
///
/// - 框选期间顺手记下这一行的位置（见 [`MarqueeTracker`]），不发消息；
/// - 非原生拖放时顺便判断起拖阈值，越过阈值只发一条 `Msg::RowDragStart`。
pub(super) fn row_move_callback(
    sender: &LocalSender<Msg>,
    drag: Option<&Rc<DragTracker>>,
    marquee: &Rc<MarqueeTracker>,
    index: usize,
) -> Callback<PointerEventInfo> {
    let drag = drag.cloned();
    let marquee = Rc::clone(marquee);
    let sender = sender.clone();
    Callback::new(move |info: PointerEventInfo| {
        if marquee.armed.get() {
            marquee.sample.set(Some((
                index,
                info.window_x - info.x,
                info.window_y - info.y,
            )));
        }
        if let Some(drag) = &drag {
            if drag.moved(
                index,
                info.is_left_button_pressed,
                info.window_x,
                info.window_y,
            ) {
                let _ = sender.send(Msg::RowDragStart { index });
            }
        }
    })
}

/// 起拖必须同步取走待处理的点击，即使之后在源目录里松手也不会把多选收成单选。
pub(super) fn native_drag_items(
    sender: &LocalSender<Msg>,
    drag: &Rc<DragTracker>,
    source: Option<&EntryId>,
) -> Option<DragItems> {
    let source = source.filter(|id| id.as_path().is_some())?.clone();
    let drag = Rc::clone(drag);
    let sender = sender.clone();
    Some(DragItems::new(move || {
        let press = drag.take_native(&source)?;
        let _ = sender.send(Msg::RowDragBegan);
        Some(press.payload)
    }))
}

/// 单击只有在源项松开时才提交，空白框选的结束由列表背景负责。
pub(super) fn row_release_callback(
    sender: &LocalSender<Msg>,
    drag: &Rc<DragTracker>,
    source: Option<&EntryId>,
) -> Callback<PointerEventInfo> {
    let sender = sender.clone();
    let drag = Rc::clone(drag);
    let source = source.cloned();
    Callback::new(move |info: PointerEventInfo| {
        if info.is_left_button_pressed {
            return;
        }
        drag.origin.set(None);
        let Some(source) = &source else {
            return;
        };
        if let Some(click) = drag.take_native(source).and_then(|press| press.click) {
            let _ = sender.send(Msg::RowClickReleased {
                source: source.clone(),
                click,
            });
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marquee_scroll_ticks_only_past_the_edge_and_limits_speed() {
        assert_eq!(marquee_scroll_step(10.0, 10.0, 210.0, 40.0), 0.0);
        assert_eq!(marquee_scroll_step(210.0, 10.0, 210.0, 40.0), 0.0);
        assert_eq!(marquee_scroll_step(8.0, 10.0, 210.0, 40.0), -10.0);
        assert_eq!(marquee_scroll_step(250.0, 10.0, 210.0, 40.0), 20.0);
        assert_eq!(marquee_scroll_step(450.0, 10.0, 210.0, 40.0), 40.0);
    }

    #[test]
    fn marquee_icon_hits_use_visible_content_coordinates_across_groups() {
        let slots = Arc::new(vec![
            GroupSlot::Header { label: "A".into(), count: 2, collapsed: false },
            GroupSlot::Entry(2),
            GroupSlot::Entry(0),
            GroupSlot::Header { label: "B".into(), count: 1, collapsed: true },
            GroupSlot::Header { label: "C".into(), count: 1, collapsed: false },
            GroupSlot::Entry(3),
        ]);
        let grid = IconStripLayout::new(slots, 4, 2, 0);
        let size = [60.0, 40.0];
        assert_eq!(grid.entries_in_rect([5.0, 21.0, 20.0, 130.0], size, 20.0), [2, 3]);
        assert_eq!(grid.entries_in_rect([61.0, 21.0, 100.0, 130.0], size, 20.0), [0]);
        assert!(grid.entries_in_rect([5.0, 62.0, 110.0, 99.0], size, 20.0).is_empty());
    }

    #[test]
    fn native_drag_consumes_pending_click_for_the_grabbed_row() {
        let drag = DragTracker::default();
        let folder = PathBuf::from("C:/work");
        let source = EntryId::from(folder.join("second.txt").as_path());
        let other = EntryId::from(folder.join("first.txt").as_path());
        drag.arm_native(NativeDragPress {
            source: source.clone(),
            click: Some(DragClick::Select),
            payload: DragPayload {
                items: vec![
                    DragItem { path: "C:/work/second.txt".into(), is_dir: false },
                    DragItem { path: "C:/work/first.txt".into(), is_dir: false },
                ],
                source_folder: Some(folder),
            },
        });

        assert!(drag.take_native(&other).is_none());
        let press = drag.take_native(&source).expect("所抓行应取得此次手势");
        assert_eq!(press.payload.items.len(), 2);
        assert_eq!(&*press.payload.items[0].path, "C:/work/second.txt");
        assert!(drag.take_native(&source).is_none(), "拖回松开也不能再提交单击");
    }
}
