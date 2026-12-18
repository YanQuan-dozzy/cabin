//! 文件操作队列与自绘进度中心。
//!
//! 复制、移动、删除都排进同一条队列，Shell STA 上一次只跑一个。原生资源管理器也是一次
//! 只显示一个传输窗口；串行还避免了多个 `IFileOperation` 在同一个目标目录里互相覆盖。
//!
//! 进度来自 Shell 的 `IFileOperationProgressSink`（见 `cabin_shell_win::fileop`），取消只是
//! 置位 `AbortHandle`，由 Shell 在下一个回调里中止——UI 线程从不阻塞在文件 I/O 上。
use super::*;

use cabin_core::ports::{AbortHandle, ProgressSink};

/// 在后台线程执行的一次文件操作。
///
/// 参数分别是 Shell 端口、进度回调、取消句柄；返回值是完成后要投递给 UI 的消息
/// （通常是 `Msg::OpDone` 或 `Msg::UndoFailed`）。把"怎么收尾"留在调用方，撤销 / 重做
/// 与普通粘贴就能共用同一条队列。
pub(in crate::explorer) type FileOpWork =
    Box<dyn FnOnce(&ShellHost, Box<dyn ProgressSink>, AbortHandle) -> Msg + Send>;

/// 队列与当前操作的进度。
#[derive(Default)]
pub(in crate::explorer) struct FileOpProgressState {
    active: Option<ActiveFileOp>,
    queued: std::collections::VecDeque<QueuedFileOp>,
    next_id: u64,
}

struct ActiveFileOp {
    id: u64,
    title: String,
    /// 当前正在处理的项（Shell 的 `Post*Item` 回调给出）。
    detail: String,
    done: u64,
    total: u64,
    abort: AbortHandle,
    cancelling: bool,
}

struct QueuedFileOp {
    id: u64,
    title: String,
    abort: AbortHandle,
    work: FileOpWork,
}

impl Drop for FileOpProgressState {
    fn drop(&mut self) {
        // 窗口关闭（或组件被替换）时让 Shell 停下，别留一条没人看得到的后台复制。
        if let Some(active) = &self.active {
            active.abort.cancel();
        }
        for job in &self.queued {
            job.abort.cancel();
        }
    }
}

impl FileOpProgressState {
    pub(in crate::explorer) fn running(&self) -> bool {
        self.active.is_some()
    }
}

/// 把 Shell 回调转成消息的后台侧接收端。
struct UiProgressSink {
    id: u64,
    sender: ComponentCompletion<Msg>,
    /// 上一次投递的千分比。`UpdateProgress` 来得非常密，按 0.1% 变化去重。
    last_permille: u64,
}

impl ProgressSink for UiProgressSink {
    fn on_progress(&mut self, done: u64, total: u64) {
        if total == 0 {
            return;
        }
        let permille = done.min(total).saturating_mul(1000) / total;
        if permille == self.last_permille {
            return;
        }
        self.last_permille = permille;
        let _ = self.sender.clone().complete(Msg::FileOpProgress {
            id: self.id,
            done,
            total,
        });
    }

    fn on_item_done(&mut self, item: &EntryId) {
        let Some(name) = item
            .as_path()
            .and_then(Path::file_name)
            .and_then(|name| name.to_str())
        else {
            return;
        };
        let _ = self.sender.clone().complete(Msg::FileOpItemDone {
            id: self.id,
            name: name.to_string(),
        });
    }
}

impl ExplorerView {
    /// 排队一次文件操作；队列空闲时立刻开跑。
    pub(in crate::explorer) fn enqueue_file_op(
        &mut self,
        title: String,
        work: FileOpWork,
        context: &ComponentContext<Self>,
    ) {
        self.file_ops.next_id += 1;
        let id = self.file_ops.next_id;
        self.file_ops.queued.push_back(QueuedFileOp {
            id,
            title,
            abort: AbortHandle::default(),
            work,
        });
        self.start_next_file_op(context);
    }

    fn start_next_file_op(&mut self, context: &ComponentContext<Self>) {
        if self.file_ops.active.is_some() {
            return;
        }
        let Some(job) = self.file_ops.queued.pop_front() else {
            return;
        };
        let QueuedFileOp {
            id,
            title,
            abort,
            work,
        } = job;
        self.file_ops.active = Some(ActiveFileOp {
            id,
            title,
            detail: String::new(),
            done: 0,
            total: 0,
            abort: abort.clone(),
            cancelling: false,
        });
        let Some(host) = self.shell.clone() else {
            // 没有 Shell 时不能把队列卡死：直接结束这一项，让下一项继续。
            let _ = context.sender().send(Msg::FileOpFinished { id });
            self.notice = Some(tr("Shell 线程不可用，无法执行文件操作").to_string());
            return;
        };
        let completion = context.completion();
        let progress = completion.clone();
        context.spawn_background(move |_| {
            let sink = Box::new(UiProgressSink {
                id,
                sender: progress,
                last_permille: u64::MAX,
            });
            let next = work(&host, sink, abort);
            // 先投递收尾消息，再报告本项结束：UI 会先刷新目录，再启动队列里的下一项。
            let _ = completion.complete(next);
            Msg::FileOpFinished { id }
        });
    }

    pub(in crate::explorer) fn file_op_progress(&mut self, id: u64, done: u64, total: u64) {
        if let Some(active) = self.file_ops.active.as_mut().filter(|active| active.id == id) {
            active.done = done;
            active.total = total;
        }
    }

    pub(in crate::explorer) fn file_op_item_done(&mut self, id: u64, name: String) {
        if let Some(active) = self.file_ops.active.as_mut().filter(|active| active.id == id) {
            active.detail = name;
        }
    }

    pub(in crate::explorer) fn file_op_finished(
        &mut self,
        id: u64,
        context: &ComponentContext<Self>,
    ) {
        if self.file_ops.active.as_ref().is_some_and(|active| active.id == id) {
            self.file_ops.active = None;
            self.start_next_file_op(context);
        }
    }

    /// 取消当前这一项；已在队列里等待的项不受影响（原生取消的也是当前窗口）。
    pub(in crate::explorer) fn cancel_file_op(&mut self) {
        let Some(active) = self.file_ops.active.as_mut() else {
            return;
        };
        if active.cancelling {
            return;
        }
        active.cancelling = true;
        active.abort.cancel();
        self.notice = Some(tr("正在取消文件操作…").to_string());
    }

    /// 文件区右下角的进度卡片；没有操作时不占位、不参与命中测试。
    pub(in crate::explorer) fn progress_overlay(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let Some(active) = &self.file_ops.active else {
            return Border::new().into();
        };
        let ratio = if active.total > 0 {
            active.done.min(active.total) as f64 / active.total as f64
        } else {
            0.0
        };
        let percent = if active.total > 0 {
            format!("{}%", (ratio * 100.0).round() as u32)
        } else {
            String::new()
        };
        let detail = if active.cancelling {
            tr("正在取消…").to_string()
        } else if active.detail.is_empty() {
            tr("正在准备…").to_string()
        } else {
            active.detail.clone()
        };
        let text = |value: String, size: f64, color_value: cabin_ui_kit::Rgba| -> View {
            TextBlock::new()
                .automation_name(value.clone())
                .text(value)
                .font_family(tokens.font_ui)
                .font_size(size)
                .foreground(color(color_value))
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(1)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        };

        let title_row = Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(tokens.progress_card_gap)
            .children((
                text(
                    active.title.clone(),
                    tokens.file_font_size,
                    tokens.palette.text_primary,
                ),
                text(percent, tokens.status_font_size, tokens.palette.text_secondary),
            ));

        let bar = ProgressBar::new()
            .minimum(0.0)
            .maximum(100.0)
            .value(ratio * 100.0)
            .is_indeterminate(active.total == 0)
            .height(tokens.progress_bar_height);

        let cancel_color = if active.cancelling {
            tokens.palette.text_disabled
        } else {
            tokens.palette.accent
        };
        let cancel = Border::new()
            .corner_radius(tokens.menu_item_corner_radius)
            .padding(Thickness::uniform(tokens.progress_card_gap / 2.0))
            .on_pointer_released(context.callback(|_: PointerEventInfo| Msg::CancelOp))
            .content(text(tr("取消").to_string(), tokens.status_font_size, cancel_color));

        let bottom_row = Grid::new()
            .columns([GridLength::STAR, GridLength::Auto])
            .column_spacing(tokens.progress_card_gap)
            .children((
                text(
                    detail,
                    tokens.status_font_size,
                    tokens.palette.text_secondary,
                ),
                cancel,
            ));

        let mut rows: Vec<View> = vec![title_row.into(), bar.into(), bottom_row.into()];
        if !self.file_ops.queued.is_empty() {
            rows.push(text(
                tr_fill("还有 {} 个操作等待", &[&self.file_ops.queued.len().to_string()]),
                tokens.status_font_size,
                tokens.palette.text_secondary,
            ));
        }
        let card: View = Border::new()
            .width(tokens.progress_card_width)
            .corner_radius(tokens.menu_corner_radius)
            .background(color(tokens.palette.menu_background))
            .border_brush(color(tokens.palette.menu_border))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .padding(Thickness::uniform(tokens.progress_card_padding))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Vertical)
                    .spacing(tokens.progress_card_gap)
                    .children(rows),
            )
            .into();

        Border::new()
            .horizontal_alignment(HorizontalAlignment::Right)
            .vertical_alignment(VerticalAlignment::Bottom)
            .margin(Thickness::new(
                0.0,
                0.0,
                tokens.progress_card_margin,
                tokens.status_bar_height + tokens.progress_card_margin,
            ))
            .content(card)
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 窗口关闭时，正在跑的和还在排队的操作都必须收到取消，不能留下看不见的后台复制。
    #[test]
    fn dropping_the_queue_cancels_active_and_waiting_work() {
        let active_abort = AbortHandle::default();
        let queued_abort = AbortHandle::default();
        let state = FileOpProgressState {
            active: Some(ActiveFileOp {
                id: 1,
                title: "正在复制".to_string(),
                detail: String::new(),
                done: 0,
                total: 0,
                abort: active_abort.clone(),
                cancelling: false,
            }),
            queued: std::collections::VecDeque::from([QueuedFileOp {
                id: 2,
                title: "正在删除".to_string(),
                abort: queued_abort.clone(),
                work: Box::new(|_, _, _| Msg::Noop),
            }]),
            next_id: 2,
        };
        assert!(state.running());
        drop(state);
        assert!(active_abort.is_cancelled());
        assert!(queued_abort.is_cancelled());
    }
}
