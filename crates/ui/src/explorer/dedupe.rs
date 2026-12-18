//! 「查找重复文件…」：选目录 → 后台分阶段扫描 → 分组结果对话框。
//!
//! 扫描本体在 `cabin-dedupe`（纯逻辑、可单测），这里只做三件事：
//! 1. 用系统的文件夹选择器拿到要扫的目录（虚拟位置也能用，扫的是用户选的真实路径）；
//! 2. 把 `ProgressSink` 接到 UI 消息上，并让对话框的「取消」落到同一个 `CancelToken`；
//! 3. 把结果按「组」画出来，每组给建议保留项与「打开所在位置」，
//!    候选副本可勾选后整批移到回收站（走现有文件操作队列，可撤销）。

use super::*;

use std::collections::HashSet;

use cabin_core::ports::{CancelToken, PortError, ProgressSink};
use cabin_dedupe::{DeletionSelection, ScanReport};

/// 结果对话框默认先展开多少组；点「显示更多组」每次再追加这么多。
///
/// 对话框是给「看一眼再决定」用的：一次把上百组全画出来会拖慢打开速度，
/// 但也不能像以前那样超过就永久隐藏（那部分用户根本勾不到）。
pub(super) const DUPLICATE_GROUP_PAGE: usize = 20;
/// 一组默认最多展开多少行；点「显示其余 N 项」后这一组全部展开。
pub(super) const DUPLICATE_ROW_PAGE: usize = 5;

/// 结果对话框里的扫描状态。
#[derive(Debug)]
pub(super) struct DedupeState {
    /// 被扫描的目录（选择器给出的真实路径）。
    pub(super) root: PathBuf,
    /// 与后台扫描共享的取消位。对话框关闭 / 点「取消」时置位。
    pub(super) cancel: CancelToken,
    /// 当前阶段已处理的文件数。
    pub(super) done: u64,
    /// 当前阶段的总数；`0` 表示还在目录遍历阶段（总数未知）。
    pub(super) total: u64,
    /// 扫描完成后的报告。`None` 表示还在扫。
    pub(super) report: Option<ScanReport>,
    /// 结果里勾选待删的候选副本（保留项不可勾选）。
    pub(super) selection: DeletionSelection,
    /// 当前展开到第几组（按 [`DUPLICATE_GROUP_PAGE`] 递增）。
    pub(super) shown_groups: usize,
    /// 已经点开「显示其余项」的组（按建议保留项的路径标识）。
    pub(super) expanded_groups: HashSet<PathBuf>,
    /// 扫描失败的原因（目录不可读、盘被拔掉…）。
    pub(super) error: Option<String>,
}

impl DedupeState {
    pub(super) fn new(root: PathBuf, cancel: CancelToken) -> Self {
        Self {
            root,
            cancel,
            done: 0,
            total: 0,
            report: None,
            selection: DeletionSelection::new(),
            shown_groups: DUPLICATE_GROUP_PAGE,
            expanded_groups: HashSet::new(),
            error: None,
        }
    }

    /// 还在扫：没有报告也没有错误。
    pub(super) fn running(&self) -> bool {
        self.report.is_none() && self.error.is_none()
    }
}

/// 每多少个文件投递一次进度。
///
/// 太少会刷爆 UI 队列（一次扫描几万个文件），太多又看着像卡住；16 个在这个量级上
/// 既不卡也不吵。
const PROGRESS_STEP: u64 = 16;

/// 把 `ProgressSink` 接到消息队列上。
///
/// 用闭包而不是直接持有 `ComponentCompletion`：`complete` 是消费 `self` 的，
/// 而 `ProgressSink` 的方法拿着 `&mut self`，所以每次投递都要克隆一份。
struct UiSink<F: FnMut(u64, u64)> {
    send: F,
    last: u64,
}

impl<F: FnMut(u64, u64) + Send> ProgressSink for UiSink<F> {
    fn on_progress(&mut self, done: u64, total: u64) {
        // 换阶段时 `done` 会从头计：那一次必须上报，否则进度条会停在满格。
        let stage_changed = done < self.last;
        if stage_changed || done == total || done.saturating_sub(self.last) >= PROGRESS_STEP {
            self.last = done;
            (self.send)(done, total);
        }
    }

    fn on_item_done(&mut self, _item: &cabin_core::id::EntryId) {
        // 查重的进度单位是「已比较的文件数」，没有逐项完成的语义。
    }
}

impl ExplorerView {
    /// 「查找重复文件…」：先选目录。
    ///
    /// 不用「当前目录」直接开扫：虚拟位置（此电脑、压缩包、MTP）没有可递归的文件系统路径，
    /// 让用户明确选一个本地文件夹，行为在所有位置上一致。
    pub(in crate::explorer) fn begin_find_duplicates(&mut self, context: &ComponentContext<Self>) {
        self.dedupe_token = self.dedupe_token.wrapping_add(1);
        let token = self.dedupe_token;
        context.spawn_background(move |_| Msg::DedupeFolderPicked {
            token,
            result: cabin_shell_win::pick_folder_titled(tr("选择要扫描的文件夹"))
                .map_err(|error| error.to_string()),
        });
    }

    /// 打开结果对话框并启动后台扫描。
    pub(in crate::explorer) fn start_duplicate_scan(
        &mut self,
        root: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        self.dedupe_token = self.dedupe_token.wrapping_add(1);
        let token = self.dedupe_token;
        let cancel = CancelToken::new();
        self.dialog = Some(DialogState {
            kind: DialogKind::Duplicates {
                state: Box::new(DedupeState::new(root.clone(), cancel.clone())),
            },
            draft: String::new(),
        });
        let completion = context.completion();
        let options = cabin_dedupe::ScanOptions::default();
        context.spawn_background(move |_| {
            let mut sink = UiSink {
                last: 0,
                send: {
                    let completion = completion.clone();
                    move |done: u64, total: u64| {
                        let _ = completion
                            .clone()
                            .complete(Msg::DedupeProgress { token, done, total });
                    }
                },
            };
            let probe = cabin_fs_win::dedupe_probe();
            let result = cabin_dedupe::scan_with_probe(
                &root,
                &options,
                probe.as_ref(),
                &cancel,
                &mut sink,
            );
            Msg::DedupeDone { token, result }
        });
    }

    /// 取消并收起对话框。迟到的进度与结果靠 `dedupe_token` 作废。
    pub(in crate::explorer) fn cancel_duplicate_scan(&mut self) {
        if let Some(state) = self.duplicate_state_mut() {
            state.cancel.cancel();
        }
        self.dedupe_token = self.dedupe_token.wrapping_add(1);
        self.dialog = None;
    }

    fn duplicate_state_mut(&mut self) -> Option<&mut DedupeState> {
        match self.dialog.as_mut().map(|dialog| &mut dialog.kind) {
            Some(DialogKind::Duplicates { state }) => Some(state),
            _ => None,
        }
    }

    pub(in crate::explorer) fn update_dedupe(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::FindDuplicates => self.begin_find_duplicates(context),
            Msg::DedupeFolderPicked { token, result } => {
                if token != self.dedupe_token {
                    return;
                }
                match result {
                    Ok(Some(root)) => self.start_duplicate_scan(root, context),
                    Ok(None) => {}
                    Err(error) => {
                        self.notice = Some(tr_args(
                            "打开文件夹选择器失败：{error}",
                            &[("error", &error)],
                        ))
                    }
                }
            }
            Msg::DedupeProgress { token, done, total } => {
                if token != self.dedupe_token {
                    return;
                }
                if let Some(state) = self.duplicate_state_mut() {
                    state.done = done;
                    state.total = total;
                }
            }
            Msg::DedupeDone { token, result } => {
                if token != self.dedupe_token {
                    return;
                }
                // 摘要先算好：`duplicate_state_mut` 借住 `self.dialog`，同一段里不能再写 `notice`。
                let summary = result.as_ref().ok().map(duplicate_summary);
                match result {
                    Ok(report) => {
                        if let Some(state) = self.duplicate_state_mut() {
                            state.report = Some(report);
                        }
                    }
                    // 用户点「取消」时对话框已经收起来了，走到这里说明是别的原因。
                    Err(PortError::Cancelled) => {}
                    Err(error) => {
                        if let Some(state) = self.duplicate_state_mut() {
                            state.error = Some(tr_args(
                                "扫描重复文件失败：{error}",
                                &[("error", &error.to_string())],
                            ));
                        }
                    }
                }
                if let Some(summary) = summary {
                    self.notice = Some(summary);
                }
            }
            Msg::DedupeCancel => self.cancel_duplicate_scan(),
            Msg::DedupeReveal(path) => {
                // 结果列表在模态框里，先收起来再跳；否则用户看不到被选中的那一项。
                self.cancel_duplicate_scan();
                self.reveal_path(path, context);
            }
            Msg::DedupeSelect { path, selected } => {
                if let Some(state) = self.duplicate_state_mut() {
                    if let Some(report) = &state.report {
                        state.selection.set(report, &path, selected);
                    }
                }
            }
            Msg::DedupeShowMoreGroups => {
                if let Some(state) = self.duplicate_state_mut() {
                    let total = state.report.as_ref().map_or(0, |report| report.groups.len());
                    state.shown_groups = state
                        .shown_groups
                        .saturating_add(DUPLICATE_GROUP_PAGE)
                        .min(total.max(DUPLICATE_GROUP_PAGE));
                }
            }
            Msg::DedupeToggleGroup(path) => {
                if let Some(state) = self.duplicate_state_mut() {
                    if !state.expanded_groups.remove(&path) {
                        state.expanded_groups.insert(path);
                    }
                }
            }
            _ => debug_assert!(false, "update_dedupe 收到不属于本域的消息"),
        }
    }

    /// 收起查重对话框：还在扫就停掉后台任务并作废旧轮次；
    /// 主按钮（移到回收站）则把已勾选的副本交给现有删除队列，可撤销。
    pub(in crate::explorer) fn finish_duplicate_dialog(
        &mut self,
        result: ContentDialogResult,
        context: &ComponentContext<Self>,
    ) {
        let Some(DialogState {
            kind: DialogKind::Duplicates { state },
            ..
        }) = self.dialog.take()
        else {
            return;
        };
        let delete = if result == ContentDialogResult::Primary {
            state
                .report
                .as_ref()
                .and_then(|report| duplicate_delete_plan(&state.selection, report))
        } else {
            None
        };
        state.cancel.cancel();
        self.dedupe_token = self.dedupe_token.wrapping_add(1);
        if let Some((paths, bytes)) = delete {
            let items = duplicate_delete_items(&paths);
            if delete_undo(&items).is_none() {
                // 网络共享 / 非本地磁盘卷没有回收站：直接删不可撤销，先确认。
                self.dialog = Some(DialogState {
                    kind: DialogKind::DuplicatePermanentDelete { paths, bytes },
                    draft: String::new(),
                });
                return;
            }
            self.delete_duplicate_files(paths, bytes, false, context);
        }
    }

    /// 用户确认永久删除后（没有回收站的路径），真正排队删除。
    pub(in crate::explorer) fn confirm_duplicate_permanent_delete(
        &mut self,
        paths: Vec<PathBuf>,
        bytes: u64,
        context: &ComponentContext<Self>,
    ) {
        self.delete_duplicate_files(paths, bytes, true, context);
    }

    /// 把查重结果里勾选的副本排队删除；`permanent` 为真时用于没有回收站的位置。
    /// 撤销 / 同名冲突沿用现有删除队列。
    fn delete_duplicate_files(
        &mut self,
        paths: Vec<PathBuf>,
        bytes: u64,
        permanent: bool,
        context: &ComponentContext<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        if self.shell.is_none() {
            self.notice = Some(tr("Shell 线程不可用，无法删除").to_string());
            return;
        }
        let items = duplicate_delete_items(&paths);
        let count = items.len();
        // 进度由右下角的自绘进度卡片显示；状态栏在完成后报结果。
        self.pending_notice = Some(tr_args(
            "已删除 {count} 个重复文件，回收 {size}",
            &[
                ("count", &count.to_string()),
                ("size", &crate::format::size(bytes, false)),
            ],
        ));
        // 撤销记录必须在删除前算：删完原路径就不存在了；永久删除不记撤销。
        let undo = if permanent { None } else { delete_undo(&items) };
        let owner = self.hwnd;
        let title = tr_args("正在删除 {count} 个重复文件", &[("count", &count.to_string())]);
        let work: FileOpWork = Box::new(move |host, sink, abort| {
            let error = host
                .operate_with_progress(
                    owner,
                    FileOp::Delete { items, permanent },
                    sink,
                    abort,
                )
                .err()
                .map(|error| file_operation_notice("删除", &error));
            Msg::OpDone {
                refresh: true,
                clear_clipboard: false,
                error,
                undo,
            }
        });
        self.enqueue_file_op(title, work, context);
    }
}

/// 结果对话框当前页显示多少组、还剩多少组没展开。
///
/// `shown` 存的是累计上限（翻页只加不减），夹到总组数；返回值第一项是
/// 传给 `take` 的数量，第二项用于「显示更多组」按钮的剩余计数。
pub(super) fn group_window(total: usize, shown: usize) -> (usize, usize) {
    let visible = shown.min(total);
    (visible, total - visible)
}

/// 一组里显示多少条候选副本、还剩多少条被折叠。
///
/// 展开后全量显示（`hidden == 0`）。
pub(super) fn row_window(total: usize, expanded: bool) -> (usize, usize) {
    if expanded {
        return (total, 0);
    }
    let visible = total.min(DUPLICATE_ROW_PAGE);
    (visible, total - visible)
}

/// 结果对话框的勾选 → 删除计划：按报告顺序列出的待删路径与能回收的字节数。
///
/// 没有勾选任何副本时返回 `None`，主按钮不会提交一次空操作。
pub(in crate::explorer) fn duplicate_delete_plan(
    selection: &DeletionSelection,
    report: &ScanReport,
) -> Option<(Vec<PathBuf>, u64)> {
    let chosen = selection.chosen_files(report);
    if chosen.is_empty() {
        return None;
    }
    let bytes = chosen.iter().map(|file| file.len).sum();
    Some((chosen.into_iter().map(|file| file.path).collect(), bytes))
}

/// 勾选副本的路径 → 队列项。与 [`delete_undo`] 保存的原路径同一套身份。
fn duplicate_delete_items(paths: &[PathBuf]) -> Vec<EntryId> {
    paths
        .iter()
        .map(|path| EntryId::from_path(Arc::from(path.as_path())))
        .collect()
}

/// 结果对话框末尾的「跳过」说明。
///
/// 抽成纯函数：文案可单测，视图只负责逐行渲染。顺序固定（不可读项在前、
/// 扫描期间变化在后），数量为 0 的项不产出。
pub(in crate::explorer) fn duplicate_skip_lines(report: &ScanReport) -> Vec<String> {
    let stats = report.stats;
    let mut lines = Vec::new();
    let skipped = stats.skipped_links + stats.skipped_cloud + stats.skipped_unreadable;
    if skipped > 0 {
        lines.push(tr_args(
            "已跳过 {count} 个链接、云占位符或不可读文件",
            &[("count", &skipped.to_string())],
        ));
    }
    // 扫描期间被改写过的文件不能参与判定（旧 size 配新内容算出来的"重复"是假的），
    // 同样按「跳过」告诉用户，而不是悄悄消失。
    if stats.changed_during_scan > 0 {
        lines.push(tr_args(
            "已跳过 {count} 个在扫描期间发生变化的文件",
            &[("count", &stats.changed_during_scan.to_string())],
        ));
    }
    lines
}

/// 一行结果摘要：组数与可回收空间。状态栏与对话框标题下方共用。
pub(in crate::explorer) fn duplicate_summary(report: &ScanReport) -> String {
    if report.groups.is_empty() {
        return tr("没有找到重复文件").to_string();
    }
    tr_args(
        "找到 {groups} 组重复文件，可回收 {size}",
        &[
            ("groups", &report.groups.len().to_string()),
            ("size", &crate::format::size(report.reclaimable(), false)),
        ],
    )
}
