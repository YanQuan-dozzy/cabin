//! 归档创建选区、选项和后台操作。

use std::ffi::OsString;

use cabin_core::archive::{ArchiveFormat, ArchiveOptions};

use super::*;
use crate::menu::{MenuCommand, MenuRow};

pub(super) const ARCHIVE_FORMATS: [ArchiveFormat; 6] = [
    ArchiveFormat::Zip,
    ArchiveFormat::SevenZip,
    ArchiveFormat::Tar,
    ArchiveFormat::TarGzip,
    ArchiveFormat::TarBzip2,
    ArchiveFormat::TarXz,
];

/// 压缩向导完成时带回的选区快照。字段由归档模块维护。
#[derive(Debug)]
pub struct ArchiveSource {
    parent: PathBuf,
    names: Vec<OsString>,
    stem: String,
    tab: Option<TabId>,
    revision: u64,
    /// 来自导航窗格行（目标文件夹不在当前列表里）：不要求当前目录等于 `parent`，
    /// 压缩结果也只落盘，不抢当前列表的选区。
    detached: bool,
}

impl ArchiveSource {
    fn suggested_stem(&self, format: ArchiveFormat) -> String {
        let suffix = format.extension();
        let name = naming::unique_new_name(&self.stem, suffix, |name| self.parent.join(name).exists());
        name.strip_suffix(suffix).unwrap_or(&name).to_string()
    }
}

impl ExplorerView {
    fn archive_source(&self) -> Result<ArchiveSource, &'static str> {
        if self.running_op.is_some() {
            return Err("上一次压缩还没结束，请等它完成或按 Esc 取消");
        }
        let parent = self.current_path().ok_or("此位置不支持压缩")?;
        let mut items = Vec::new();
        let mut names = Vec::new();
        for index in self.core.selection.iter() {
            let Some(entry) = self.core.entry(index) else {
                continue;
            };
            let path = entry.id.as_path().ok_or("只能压缩文件系统上的文件与文件夹")?;
            // tar 在父目录下按相对名打开。搜索结果来自别处时不能借用同名文件。
            if path.parent() != Some(parent.as_path()) {
                return Err("选中项不在当前文件夹里，无法压缩");
            }
            let name = path.file_name().ok_or("选中项没有文件名，无法压缩")?;
            names.push(name.to_os_string());
            items.push((entry.name.as_ref(), entry.is_dir));
        }
        if names.is_empty() {
            return Err("先选择要压缩的项目");
        }
        Ok(ArchiveSource {
            parent,
            names,
            stem: naming::archive_stem(&items),
            tab: self.core.tabs.active_id(),
            revision: self.revision,
            detached: false,
        })
    }

    /// 导航窗格文件夹 / 驱动器为目标的压缩源：父目录就是目标的上一级。
    fn archive_source_folder(&self, path: &Path) -> Result<ArchiveSource, &'static str> {
        if self.running_op.is_some() {
            return Err("上一次压缩还没结束，请等它完成或按 Esc 取消");
        }
        let parent = path.parent().ok_or("此位置不支持压缩")?.to_path_buf();
        let name = path.file_name().ok_or("选中项没有文件名")?;
        let shown = name.to_string_lossy().into_owned();
        let stem = naming::archive_stem(&[(shown.as_str(), true)]);
        Ok(ArchiveSource {
            parent,
            names: vec![name.to_os_string()],
            stem,
            tab: self.core.tabs.active_id(),
            revision: self.revision,
            detached: true,
        })
    }

    /// 压缩行的共用形状：Win11 是「压缩到」子菜单，Win10 是单行（不可用时置灰）。
    fn compression_menu_row(&self, allowed: bool) -> Option<MenuRow> {
        if !self.theme.family().is_win11() {
            return Some(MenuRow::item("压缩为 ZIP 文件", MenuCommand::Compress).enabled(allowed));
        }
        if !allowed {
            return None;
        }
        let mut choices: Vec<_> = [ArchiveFormat::Zip, ArchiveFormat::SevenZip, ArchiveFormat::Tar]
            .into_iter()
            .map(|format| MenuRow::item(tr_fill("{} 文件", &[format.label()]), MenuCommand::CompressArchive(format)))
            .collect();
        choices.push(MenuRow::item("其他选项…", MenuCommand::CompressArchiveOptions));
        Some(MenuRow::submenu("压缩到", choices))
    }

    pub(in crate::explorer) fn archive_compression_menu(&self) -> Option<MenuRow> {
        let allowed = self.core.command_state(CommandId::Compress).enabled
            && self.archive_source().is_ok();
        self.compression_menu_row(allowed)
    }

    /// 导航窗格文件夹 / 驱动器的「压缩到」行：可用性按目标文件夹自身算。
    pub(in crate::explorer) fn archive_compression_menu_for_folder(&self, path: &Path) -> Option<MenuRow> {
        let allowed = self.archive_source_folder(path).is_ok();
        self.compression_menu_row(allowed)
    }

    /// 压缩导航窗格里的文件夹 / 驱动器（格式直选，无对话框）。
    pub(in crate::explorer) fn compress_target(
        &mut self,
        format: ArchiveFormat,
        path: &Path,
        context: &ComponentContext<Self>,
    ) {
        match self.archive_source_folder(path) {
            Ok(source) => {
                let stem = source.suggested_stem(format);
                self.start_archive(source, &stem, ArchiveOptions::new(format), context);
            }
            Err(error) => self.notice = Some(tr(error).to_string()),
        }
    }

    /// 导航窗格里目标的「压缩到 → 其他选项…」。
    pub(in crate::explorer) fn begin_archive_options_target(
        &mut self,
        path: &Path,
        context: &ComponentContext<Self>,
    ) {
        match self.archive_source_folder(path) {
            Ok(source) => self.begin_archive_options_from(source, context),
            Err(error) => self.notice = Some(tr(error).to_string()),
        }
    }

    pub(in crate::explorer) fn compress_selection(
        &mut self,
        format: ArchiveFormat,
        context: &ComponentContext<Self>,
    ) {
        match self.archive_source() {
            Ok(source) => {
                let stem = source.suggested_stem(format);
                self.start_archive(source, &stem, ArchiveOptions::new(format), context);
            }
            Err(error) => self.notice = Some(tr(error).to_string()),
        }
    }

    pub(in crate::explorer) fn begin_archive_options(&mut self, context: &ComponentContext<Self>) {
        if self.archive_wizard.as_ref().is_some_and(|task| !task.is_rejected()) {
            return;
        }
        let source = match self.archive_source() {
            Ok(source) => source,
            Err(error) => {
                self.notice = Some(tr(error).to_string());
                return;
            }
        };
        self.begin_archive_options_from(source, context);
    }

    fn begin_archive_options_from(&mut self, source: ArchiveSource, context: &ComponentContext<Self>) {
        let items = source.names.iter().map(|name| EntryId::from(source.parent.join(name).as_path()))
            .collect();
        if let Some(host) = self.shell.clone().filter(|_| {
            self.hwnd != 0 && cabin_shell_win::archive_wizard_registered()
        }) {
            let owner = self.hwnd;
            self.notice = None;
            self.archive_wizard = Some(context.spawn_background(move |cancel| Msg::ArchiveWizardDone {
                source,
                result: if cancel.is_cancelled() {
                    Err(PortError::Cancelled)
                } else {
                    host.invoke_archive_wizard(items, owner)
                },
            }));
        } else {
            self.show_archive_options(source);
        }
    }

    pub(super) fn finish_archive_wizard(&mut self, source: ArchiveSource, result: PortResult<bool>) {
        self.archive_wizard = None;
        match result {
            Ok(true) | Err(PortError::Cancelled) => return,
            Ok(false) => {}
            Err(error) => tracing::debug!(%error, "无法打开 Windows 压缩向导"),
        }
        // 系统命令尚未显示时，保留本来选中的文件。离开原目录后不补弹过期对话框
        //（导航窗格的 `detached` 目标本来就不要求当前目录等于父目录）。
        let still_here = source.detached
            || (source.revision == self.revision
                && source.tab == self.core.tabs.active_id()
                && self.current_path().as_deref() == Some(source.parent.as_path()));
        if self.dialog.is_none() && still_here {
            self.show_archive_options(source);
        }
    }

    fn show_archive_options(&mut self, source: ArchiveSource) {
        let options = ArchiveOptions::new(ArchiveFormat::Zip);
        let stem = source.suggested_stem(options.format);
        self.dialog = Some(DialogState {
            kind: DialogKind::CompressArchive {
                source,
                options,
                suggested_stem: stem.clone(),
            },
            draft: stem,
        });
    }

    pub(in crate::explorer) fn set_archive_format(&mut self, format: ArchiveFormat) {
        let Some(DialogState {
            kind: DialogKind::CompressArchive { source, options, suggested_stem },
            draft,
        }) = &mut self.dialog else {
            return;
        };
        if options.format == format {
            return;
        }
        let suggestion = source.suggested_stem(format);
        if draft == suggested_stem {
            draft.clone_from(&suggestion);
        }
        *suggested_stem = suggestion;
        // 压缩级别随格式而定，换格式后回到该格式的默认值。
        *options = ArchiveOptions::new(format);
    }

    pub(in crate::explorer) fn set_archive_level(&mut self, level: Option<u8>) {
        if let Some(DialogState { kind: DialogKind::CompressArchive { options, .. }, .. }) =
            &mut self.dialog
        {
            if options.format.supports_level() {
                options.level = level;
            }
        }
    }

    pub(in crate::explorer) fn archive_name_error(
        &self,
        stem: &str,
        options: ArchiveOptions,
    ) -> Option<String> {
        let file_name = archive_file_name(stem, options.format);
        let taken = |file_name: &str| match &self.dialog {
            Some(DialogState { kind: DialogKind::CompressArchive { source, .. }, .. })
                if source.detached =>
            {
                source.parent.join(file_name).exists()
            }
            _ => self.core.has_name(file_name),
        };
        match file_name {
            Err(error) => Some(error),
            Ok(file_name) if taken(&file_name) => Some("此文件夹中已存在同名项目".into()),
            Ok(_) => None,
        }
    }

    pub(in crate::explorer) fn start_archive(
        &mut self,
        source: ArchiveSource,
        stem: &str,
        options: ArchiveOptions,
        context: &ComponentContext<Self>,
    ) {
        if self.running_op.is_some() {
            self.notice = Some(tr("上一次压缩还没结束，请等它完成或按 Esc 取消").to_string());
            return;
        }
        if !source.detached
            && (source.revision != self.revision
                || source.tab != self.core.tabs.active_id()
                || self.current_path().as_deref() != Some(source.parent.as_path()))
        {
            self.notice = Some(tr("位置已变化，请重新选择要压缩的项目").to_string());
            return;
        }
        let file_name = match archive_file_name(stem, options.format) {
            Ok(file_name) => file_name,
            Err(error) => {
                self.notice = Some(error);
                return;
            }
        };
        let archive = source.parent.join(&file_name);
        let cancel = CancelToken::new();
        self.running_op = Some(RunningOp {
            cancel: cancel.clone(),
            entries: 0,
            current: String::new(),
            label: "正在取消压缩…",
        });
        self.notice = Some(tr_args("正在压缩 {count} 个项目…（Esc 取消）", &[("count", &source.names.len().to_string())]));
        self.bump_rows();
        let completion = context.completion();
        context.spawn_background(move |_| {
            // `report` 在 stderr 读取线程上调用，按 `Msg` 回 UI 线程合并。条目名由
            // shell-win 按控制台代码页解码，这里只管转交。
            let progress = completion.clone();
            let report: Option<Box<dyn Fn(cabin_shell_win::CompressProgress) + Send>> =
                Some(Box::new(move |progress_step| {
                    let _ = progress.clone().complete(Msg::ArchiveProgress(progress_step));
                }));
            Msg::ArchiveDone {
                parent: source.parent.clone(),
                tab: source.tab,
                file_name,
                result: cabin_shell_win::compress_archive_reported(
                    &archive, &source.parent, &source.names, options, &cancel, report,
                ),
            }
        });
    }

    /// 压缩中的状态栏文案：已写入的条目数 + 当前文件名，不编分母——
    /// `tar.exe` 不会告诉我们总共多少条。没拿到名字时退回只报条目数。
    pub(in crate::explorer) fn archive_progress_notice(&self) -> Option<String> {
        let op = self.running_op.as_ref()?;
        let count = op.entries.to_string();
        Some(if op.current.is_empty() {
            tr_args("已写入 {count} 个条目", &[("count", &count)])
        } else {
            tr_args(
                "正在写入 {name}（已写入 {count} 个条目）",
                &[("name", &op.current), ("count", &count)],
            )
        })
    }

    pub(in crate::explorer) fn finish_archive(
        &mut self,
        parent: PathBuf,
        tab: Option<TabId>,
        file_name: String,
        result: Result<(), PortError>,
        context: &ComponentContext<Self>,
    ) {
        self.running_op = None;
        match result {
            Ok(()) => {
                self.notice = Some(tr_args("已创建 {name}", &[("name", &file_name)]));
                // 完成时用户可能已换标签。只在发起操作的目录仍可见时选中新文件。
                if self.core.tabs.active_id() == tab
                    && self.current_path().as_deref() == Some(parent.as_path())
                    && !self.core.is_searching()
                {
                    self.pending_select = Some(file_name);
                    self.reload(context);
                }
            }
            Err(error) if error.is_cancelled() => self.notice = Some(tr("已取消压缩").to_string()),
            Err(error) => self.notice = Some(tr_args("压缩失败：{error}", &[("error", &error.to_string())])),
        }
        self.bump_rows();
    }
}

fn archive_file_name(stem: &str, format: ArchiveFormat) -> Result<String, String> {
    // 扩展名单独显示，防止用户误改后生成扩展名和内容不一致的包。
    naming::validate(stem).map_err(|error| error.to_string())?;
    let file_name = format!("{stem}{}", format.extension());
    naming::validate(&file_name).map_err(|error| error.to_string())?;
    Ok(file_name)
}
