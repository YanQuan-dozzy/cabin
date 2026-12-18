//! Windows 压缩文件夹的浏览和提取入口。

use cabin_core::archive::{archive_folder_stem, is_archive_path};
use cabin_core::entry::FileTime;
use cabin_core::extract_batch::{ExtractBatchOutcome, ExtractTarget as BatchExtractTarget};
use crate::menu::{MenuCommand, MenuRow};

use super::*;

/// 「全部提取」的能力查询对象（单选，Win11 才有这条入口）。
#[derive(Clone, PartialEq, Eq)]
struct ExtractTarget {
    id: EntryId,
    revision: u64,
    modified: FileTime,
    size: u64,
}

struct ArchiveOpen {
    generation: u64,
    tab: Option<TabId>,
    revision: u64,
    task: ComponentTask,
}

#[derive(Default)]
pub(super) struct ArchiveActions {
    extract_target: Option<ExtractTarget>,
    extract_generation: u64,
    extract_enabled: Option<bool>,
    extract_query: Option<ComponentTask>,
    open: Option<ArchiveOpen>,
    open_generation: u64,
}

impl ExplorerView {
    fn extract_target(&self) -> Option<ExtractTarget> {
        if !self.theme.family().is_win11() {
            return None;
        }
        let entry = self.core.single_selected()?;
        let id = self.core.selected_archive()?.clone();
        Some(ExtractTarget { id, revision: self.revision, modified: entry.mtime, size: entry.size })
    }

    pub(super) fn sync_archive_actions(&mut self, context: &ComponentContext<Self>) {
        if self.archive_actions.open.as_ref().is_some_and(|open| {
            open.revision != self.revision || open.tab != self.core.tabs.active_id()
                || open.task.is_rejected()
        }) {
            self.cancel_archive_open();
        }
        let target = self.extract_target();
        let actions = &mut self.archive_actions;
        if actions.extract_target == target
            && !actions.extract_query.as_ref().is_some_and(ComponentTask::is_rejected)
        {
            return;
        }
        if let Some(query) = actions.extract_query.take() {
            query.cancel();
        }
        actions.extract_target = target.clone();
        actions.extract_enabled = None;
        actions.extract_generation = actions.extract_generation.wrapping_add(1);
        let (Some(target), Some(shell)) = (target, self.shell.clone()) else {
            return;
        };
        let generation = actions.extract_generation;
        actions.extract_query = Some(context.spawn_background(move |_| Msg::ArchiveExtractCapability {
            generation,
            enabled: shell.can_extract_archive(&target.id).unwrap_or(false),
        }));
    }

    pub(super) fn accept_archive_extract(&mut self, generation: u64, enabled: bool) {
        let target = self.extract_target();
        let actions = &mut self.archive_actions;
        if actions.extract_generation != generation || target != actions.extract_target {
            return;
        }
        actions.extract_query = None;
        actions.extract_enabled = Some(enabled);
        if let Some(menu) = self.menu.as_mut() {
            // 右键可以在查询完成前打开；保留浮层各项坐标，只更新命令状态。
            for row in &mut menu.rows {
                if let MenuRow::Item(item) = row {
                    if matches!(
                        item.command,
                        Some(MenuCommand::ExtractArchive | MenuCommand::ExtractArchiveToFolder)
                    ) {
                        item.enabled = enabled;
                    }
                }
            }
        }
    }

    /// 选中的归档（可多选）与它们共同所在的当前目录。只接受当前目录里的文件系统归档。
    fn archive_folder_source(&self) -> Result<(PathBuf, Vec<BatchExtractTarget>), &'static str> {
        let parent = self.current_path().ok_or("此位置不支持解压")?;
        let mut targets = Vec::new();
        for index in self.core.selection.iter() {
            let Some(entry) = self.core.entry(index) else {
                continue;
            };
            let path = entry.id.as_path().filter(|_| !entry.is_dir)
                .ok_or("只能解压文件系统上的压缩文件")?;
            if !is_archive_path(path) {
                return Err("先选择要解压的压缩文件");
            }
            // 目标目录建在当前文件夹里，源也必须在这里：搜索结果的项来自别的目录，
            // 凭空在当前目录建一个「解压到「x」」会让人以为解压错了位置。
            if path.parent() != Some(parent.as_path()) {
                return Err("选中项不在当前文件夹里，无法解压");
            }
            let name = path.file_name().and_then(|name| name.to_str())
                .ok_or("只能解压文件系统上的压缩文件")?;
            targets.push(BatchExtractTarget {
                id: entry.id.clone(),
                stem: archive_folder_stem(name),
                name: name.to_string(),
            });
        }
        if targets.is_empty() {
            return Err("先选择要解压的压缩文件");
        }
        Ok((parent, targets))
    }

    /// 「解压到「<名>」」行：单选沿用「全部提取」的能力查询，多选逐个建目录。
    ///
    /// 多选没有逐项能力查询的入口（`can_extract_archive` 一次一项），入口照常给出；
    /// 真的没有系统文件夹关联时，由提取结果在状态栏报错，而不是把入口藏起来。
    pub(super) fn archive_extract_folder_row(&self) -> Option<MenuRow> {
        if !self.theme.family().is_win11() {
            return None;
        }
        let (_, targets) = self.archive_folder_source().ok()?;
        let label = if targets.len() == 1 {
            tr_fill("解压到「{}」", &[targets[0].stem.as_str()])
        } else {
            tr("解压到各自的文件夹").to_string()
        };
        let enabled = if targets.len() == 1 {
            let target = self.extract_target();
            let actions = &self.archive_actions;
            target.is_some()
                && actions.extract_target == target
                && actions.extract_enabled == Some(true)
        } else {
            true
        };
        Some(MenuRow::item(label, MenuCommand::ExtractArchiveToFolder).enabled(enabled))
    }

    /// 把选中的归档解压到当前目录里各自新建的文件夹。
    ///
    /// **整批只排一条文件操作**：多个包共用同一张进度卡与同一个取消入口，
    /// 取消后尚未开始的包不再开始，单个包失败只记这一条、其余继续。包与包之间的边界
    /// 在 `cabin_core::extract_batch` 里算；每个包仍由
    /// `cabin_shell_win::extract_archives_to_new_folders` 走单包通路（建目录、复制顶层项、
    /// 取消 / 失败时清理空目录）。
    pub(super) fn extract_archives_to_folders(&mut self, context: &ComponentContext<Self>) {
        let (parent, targets) = match self.archive_folder_source() {
            Ok(source) => source,
            Err(error) => {
                self.notice = Some(tr(error).to_string());
                return;
            }
        };
        let tab = self.core.tabs.active_id();
        let owner = self.hwnd;
        // 单包沿用原本文案（带包名）；多选说清这一批有多少个包。
        let title = match targets.as_slice() {
            [one] => tr_args("正在解压 {name}", &[("name", &one.name)]),
            many => tr_args("正在解压 {count} 个压缩文件", &[("count", &many.len().to_string())]),
        };
        let parent_now = parent.clone();
        let tab_now = tab.clone();
        self.enqueue_file_op(
            title,
            Box::new(move |host, sink, abort| {
                let outcome = cabin_shell_win::extract_archives_to_new_folders(
                    host, owner, &parent_now, &targets, sink, abort,
                );
                Msg::ArchiveExtractDone {
                    parent: parent_now,
                    tab: tab_now,
                    outcome,
                }
            }),
            context,
        );
    }

    /// 一次解压的收尾：成功时只有目录仍可见才选中新文件夹。
    ///
    /// 多选时没有「多选某个待选项」的入口，只刷新列表；失败与取消都不会盖掉已经解出的
    /// 包——状态栏报的是整批的账（成功 N 个 / 失败 M 个）。
    pub(super) fn finish_archive_extract(
        &mut self,
        parent: PathBuf,
        tab: Option<TabId>,
        outcome: ExtractBatchOutcome,
        context: &ComponentContext<Self>,
    ) {
        self.notice = Some(extract_batch_notice(&outcome));
        let same_folder = self.core.tabs.active_id() == tab
            && self.current_path().as_deref() == Some(parent.as_path());
        if let [(_, folder)] = outcome.extracted.as_slice() {
            if same_folder && !self.core.is_searching() {
                self.pending_select =
                    folder.file_name().map(|name| name.to_string_lossy().into_owned());
            }
        }
        // 成功与失败都可能改了目录内容（失败留下的部分结果由平台层按空目录规则处理），
        // 刷新一次让用户看到真实状态；纯取消且什么都没写时不必刷新。
        if same_folder && !(outcome.extracted.is_empty() && outcome.failures.is_empty()) {
            self.reload(context);
        }
    }

    pub(super) fn archive_extract_row(&self) -> Option<MenuRow> {
        let target = self.extract_target()?;
        let actions = &self.archive_actions;
        let enabled = if actions.extract_target.as_ref() == Some(&target) {
            actions.extract_enabled
        } else {
            None
        };
        (enabled != Some(false)).then(|| {
            MenuRow::item("全部提取…", MenuCommand::ExtractArchive).enabled(enabled == Some(true))
        })
    }

    pub(super) fn extract_archive(&mut self) {
        let Some(target) = self.extract_target() else {
            return;
        };
        if self.archive_actions.extract_target.as_ref() != Some(&target)
            || self.archive_actions.extract_enabled != Some(true)
        {
            return;
        }
        self.notice = cabin_shell_win::show_archive_extract_dialog(self.hwnd, &target.id)
            .err()
            .map(|error| tr_args("无法打开提取向导：{error}", &[("error", &error.to_string())]));
    }

    pub(super) fn open_file_target(&mut self, item: EntryId, context: &ComponentContext<Self>) {
        self.cancel_archive_open();
        let (Some(path), Some(shell)) = (item.as_path().filter(|path| is_archive_path(path)), self.shell.clone())
        else {
            self.spawn_open(item, context);
            return;
        };
        let title = path.file_name().map_or_else(
            || path.to_string_lossy().into_owned(), |name| name.to_string_lossy().into_owned(),
        );
        let actions = &mut self.archive_actions;
        actions.open_generation = actions.open_generation.wrapping_add(1);
        let generation = actions.open_generation;
        let task = context.spawn_background(move |_| {
            let folder = shell.resolve_archive_folder(&item).unwrap_or_else(|error| {
                tracing::debug!(%error, "无法绑定归档文件夹");
                None
            });
            Msg::ArchiveFolderResolved { generation, item, title, folder }
        });
        actions.open = Some(ArchiveOpen {
            generation,
            tab: self.core.tabs.active_id(),
            revision: self.revision,
            task,
        });
    }

    fn cancel_archive_open(&mut self) {
        if let Some(open) = self.archive_actions.open.take() {
            open.task.cancel();
        }
    }

    pub(super) fn accept_archive_folder(
        &mut self,
        generation: u64,
        item: EntryId,
        title: String,
        folder: Option<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        if !self.archive_actions.open.as_ref().is_some_and(|open| {
            open.generation == generation && open.revision == self.revision
                && open.tab == self.core.tabs.active_id()
        }) {
            return;
        }
        self.archive_actions.open = None;
        if let Some(folder) = folder {
            self.load_virtual(folder, Some(title), true, context);
        } else {
            self.spawn_open(item, context);
        }
    }
}

/// 合并队列的状态栏文案：整批报账，不用一个包的失败盖掉其余包的结果。
///
/// 单包成功沿用「已解压到「<名>」」，失败沿用「解压失败：…」——单包解压的文案
/// 与合并之前逐字一致。
fn extract_batch_notice(outcome: &ExtractBatchOutcome) -> String {
    let done = outcome.extracted.len();
    let failed = outcome.failures.len();
    if outcome.cancelled {
        if done == 0 {
            return tr("已取消解压").to_string();
        }
        let done = done.to_string();
        if outcome.skipped == 0 {
            return tr_args("已取消解压，已完成 {count} 个", &[("count", &done)]);
        }
        // 说清「有几个根本没开始」：否则用户会以为剩下的包也解过一遍。
        return tr_args(
            "已取消解压，已完成 {done} 个，还有 {skipped} 个未开始",
            &[("done", &done), ("skipped", &outcome.skipped.to_string())],
        );
    }
    if failed == 0 {
        if let [(_, folder)] = outcome.extracted.as_slice() {
            let name = folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            return tr_args("已解压到「{name}」", &[("name", &name)]);
        }
        return tr_args("已解压 {count} 个压缩文件", &[("count", &done.to_string())]);
    }
    let (name, error) = &outcome.failures[0];
    let error = error.to_string();
    if done == 0 && failed == 1 {
        return tr_args("解压失败：{error}", &[("error", &error)]);
    }
    let count = failed.to_string();
    if done == 0 {
        return tr_args(
            "{count} 个压缩文件解压失败（{name}：{error}）",
            &[("count", &count), ("name", name), ("error", &error)],
        );
    }
    let extracted = done.to_string();
    tr_args(
        "已解压 {done} 个，{failed} 个失败（{name}：{error}）",
        &[
            ("done", &extracted),
            ("failed", &count),
            ("name", name),
            ("error", &error),
        ],
    )
}
