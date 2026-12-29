//! 文件工具：哈希计算、NTFS 数据流，以及两个系统集成命令。
//!
//! 对标 Files 的「哈希」属性页与「创建数据流」动作：
//! - 哈希在后台线程一次读盘算六种摘要，结果回到 `DialogKind::Hashes`；
//! - 数据流对话框列出全部流与内容预览，可在对话框里新建空流 / 删除自建流；
//! - 「以其他用户身份运行」与「存储感知」各是一条系统调用，结果走状态栏提示。
//!
//! 纯逻辑（摘要算法、流名规则、区域解析）在 `cabin-core`，文件系统读写在
//! `cabin-fs-win::streams`，这里只负责状态与消息。

use super::*;

use cabin_core::file_kinds::{
    is_certificate_file, is_font_file, is_inf_file, is_wallpaper_image,
};
use cabin_core::hash::{hash_file_with_progress, HashResults};
use cabin_core::streams::{
    parse_zone_id, preview_stream, validate_stream_name, StreamPreview, MAX_STREAM_PREVIEW,
    ZONE_STREAM_NAME,
};
use cabin_fs_win::{delete_stream, list_streams, read_stream, write_stream};

/// 哈希对话框的状态。
#[derive(Debug)]
pub(super) struct HashState {
    /// 选中项显示名（不显示完整路径，和属性 / 详情窗格一致）。
    pub(super) name: String,
    pub(super) results: Option<HashResults>,
    pub(super) error: Option<String>,
    pub(super) running: bool,
    /// 读盘进度 `(已读字节, 总字节)`；总字节取不到时为 0（只显示不确定进度）。
    pub(super) progress: (u64, u64),
    /// 关掉对话框时置位，让后台线程在下一块读盘前收手。
    pub(super) cancel: CancelToken,
}

/// 数据流列表里的一行。`name` 为空串表示默认数据流（文件正文）。
#[derive(Debug)]
pub struct StreamRow {
    pub(super) name: String,
    pub(super) size: u64,
    /// 非默认流的内容预览；默认流不读正文，免得把整个文件当流内容展示。
    pub(super) preview: Option<StreamPreview>,
    /// `Zone.Identifier` 里解析出的区域编号。
    pub(super) zone: Option<u32>,
    pub(super) read_error: Option<String>,
}

/// 数据流对话框的状态。
#[derive(Debug)]
pub(super) struct DataStreamState {
    pub(super) name: String,
    pub(super) path: PathBuf,
    pub(super) streams: Vec<StreamRow>,
    pub(super) loading: bool,
    pub(super) error: Option<String>,
    /// 最近一次新建 / 删除的结果提示。
    pub(super) notice: Option<String>,
}

fn load_stream_rows(path: &Path) -> Result<Vec<StreamRow>, String> {
    let streams = list_streams(path).map_err(|error| error.to_string())?;
    let mut rows = Vec::with_capacity(streams.len());
    for info in streams {
        let is_default = info.name.is_empty();
        let mut preview = None;
        let mut zone = None;
        let mut read_error = None;
        if !is_default {
            match read_stream(path, &info.name, MAX_STREAM_PREVIEW as u64) {
                Ok(bytes) => {
                    let truncated = info.size > MAX_STREAM_PREVIEW as u64;
                    if info.name.eq_ignore_ascii_case(ZONE_STREAM_NAME) {
                        zone = parse_zone_id(&bytes);
                    }
                    preview = Some(preview_stream(&bytes, truncated));
                }
                Err(error) => read_error = Some(error.to_string()),
            }
        }
        rows.push(StreamRow {
            name: info.name,
            size: info.size,
            preview,
            zone,
            read_error,
        });
    }
    Ok(rows)
}

/// 能固定到「开始」菜单的本地项：文件夹、程序或快捷方式（与 Files 的条件一致）。
///
/// 其它文件（文本 / 图片 / 压缩包）系统菜单里也没有「固定到开始菜单」，
/// 命令应当置灰并说明原因，而不是点下去等系统报错。
pub(in crate::explorer) fn is_start_pinnable(path: &Path, is_dir: bool) -> bool {
    is_dir || super::ops::is_admin_runnable(path)
}

impl ExplorerView {
    /// 当前单选且是本地文件时返回 `(路径, 显示名)`。哈希与数据流都只处理这种目标。
    pub(in crate::explorer) fn single_local_file(&self) -> Option<(PathBuf, String)> {
        let entry = self.core.single_selected()?;
        if entry.is_dir {
            return None;
        }
        let path = entry.id.as_path()?.to_path_buf();
        Some((
            path,
            display_name(entry, self.core.settings.show_known_extensions),
        ))
    }

    pub(in crate::explorer) fn hashes_enabled(&self) -> bool {
        self.single_local_file().is_some()
    }

    pub(in crate::explorer) fn data_streams_enabled(&self) -> bool {
        self.single_local_file().is_some()
    }

    /// 当前选中的全部是本地文件时返回它们的路径；混入文件夹、虚拟位置或空选区返回 `None`。
    fn selected_local_file_paths(&self) -> Option<Vec<PathBuf>> {
        let entries = self.core.selected_entries();
        if entries.is_empty() {
            return None;
        }
        let mut paths = Vec::with_capacity(entries.len());
        for entry in entries {
            if entry.is_dir {
                return None;
            }
            paths.push(entry.id.as_path()?.to_path_buf());
        }
        Some(paths)
    }

    pub(in crate::explorer) fn install_font_enabled(&self) -> bool {
        self.selected_local_file_paths()
            .is_some_and(|paths| paths.iter().all(|path| is_font_file(path)))
    }

    pub(in crate::explorer) fn install_certificate_enabled(&self) -> bool {
        self.selected_local_file_paths()
            .is_some_and(|paths| paths.iter().all(|path| is_certificate_file(path)))
    }

    pub(in crate::explorer) fn install_driver_enabled(&self) -> bool {
        self.selected_local_file_paths().is_some_and(|paths| {
            paths.len() == 1 && is_inf_file(&paths[0])
        })
    }

    pub(in crate::explorer) fn set_lockscreen_enabled(&self) -> bool {
        self.selected_local_file_paths().is_some_and(|paths| {
            paths.len() == 1 && is_wallpaper_image(&paths[0])
        })
    }

    pub(in crate::explorer) fn set_slideshow_enabled(&self) -> bool {
        self.selected_local_file_paths().is_some_and(|paths| {
            paths.len() > 1 && paths.iter().all(|path| is_wallpaper_image(path))
        })
    }

    pub(in crate::explorer) fn terminal_as_admin_enabled(&self) -> bool {
        self.current_path().is_some()
    }

    /// 用所选项目新建文件夹：当前位置可写、不是搜索 / 特殊页，选中的都是当前目录里的本地项。
    pub(in crate::explorer) fn create_folder_with_selection_enabled(&self) -> bool {
        if !self.core.command_state(CommandId::NewFolder).enabled {
            return false;
        }
        let Some(current) = self.current_path() else {
            return false;
        };
        let entries = self.core.selected_entries();
        !entries.is_empty()
            && entries.iter().all(|entry| {
                entry.id.as_path().is_some()
                    && entry
                        .parent
                        .as_path()
                        .is_some_and(|parent| same_path(parent, &current))
            })
    }

    /// 展平文件夹：单选一个本地文件夹；虚拟位置、回收站与搜索页不提供。
    pub(in crate::explorer) fn flatten_enabled(&self) -> bool {
        if self.is_this_pc()
            || self.core.is_searching()
            || self.core.folder_kind() == FolderKind::RecycleBin
        {
            return false;
        }
        self.core.single_selected().is_some_and(|entry| {
            entry.is_dir && entry.id.as_path().is_some_and(Path::is_dir)
        })
    }

    /// 计算文件夹大小：当前是本地目录，选区里至少有一个本地文件夹。
    pub(in crate::explorer) fn calculate_folder_size_enabled(&self) -> bool {
        self.current_path().is_some()
            && !self.core.is_searching()
            && self
                .core
                .selected_entries()
                .iter()
                .any(|entry| entry.is_dir && entry.id.as_path().is_some_and(Path::is_dir))
    }

    /// 格式化驱动器：此电脑页选中了一个允许格式化的盘（非系统盘、非网络盘）。
    pub(in crate::explorer) fn format_drive_enabled(&self) -> bool {
        self.is_this_pc() && self.selected_this_pc_drive().is_some_and(DriveInfo::can_format)
    }

    /// 在 VS Code 中打开：当前目录是本地路径，且本机检测到了 VS Code。
    pub(in crate::explorer) fn open_in_vscode_enabled(&self) -> bool {
        self.current_path().is_some() && cabin_shell_win::vscode_path().is_some()
    }

    /// 固定到「开始」菜单的候选：有选区时要求全部是本地文件夹 / 程序 / 快捷方式；
    /// 没有选区时退回当前本地目录（与 Files 的 `PinToStartAction` 一致）。
    fn pin_to_start_targets(&self) -> Option<Vec<PathBuf>> {
        let entries = self.core.selected_entries();
        if entries.is_empty() {
            let dir = self.current_path()?;
            return dir.is_dir().then(|| vec![dir]);
        }
        let mut paths = Vec::with_capacity(entries.len());
        for entry in entries {
            let path = entry.id.as_path()?;
            if !is_start_pinnable(path, entry.is_dir) {
                return None;
            }
            paths.push(path.to_path_buf());
        }
        Some(paths)
    }

    pub(in crate::explorer) fn pin_to_start_enabled(&self) -> bool {
        self.pin_to_start_targets().is_some()
    }

    pub(in crate::explorer) fn run_as_another_user_enabled(&self) -> bool {
        self.core
            .single_selected()
            .and_then(|entry| entry.id.as_path())
            .is_some_and(super::ops::is_admin_runnable)
    }

    pub(in crate::explorer) fn update_tools(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::OpenHashes => self.open_hashes(context),
            Msg::HashesProgress { token, read, total } => {
                if token != self.tools_token {
                    return;
                }
                if let Some(DialogState { kind: DialogKind::Hashes { state }, .. }) = &mut self.dialog {
                    state.progress = (read, total);
                }
            }
            Msg::HashesDone { token, result } => {
                if token != self.tools_token {
                    return;
                }
                if let Some(DialogState { kind: DialogKind::Hashes { state }, .. }) = &mut self.dialog {
                    state.running = false;
                    match result {
                        Ok(results) => state.results = Some(results),
                        Err(error) => state.error = Some(error),
                    }
                }
            }
            Msg::OpenDataStreams => self.open_data_streams(context),
            Msg::DataStreamsLoaded {
                token,
                streams,
                action,
                clear_draft,
            } => {
                if token != self.tools_token {
                    return;
                }
                let mut notice = action;
                if let Some(DialogState {
                    kind: DialogKind::DataStreams { state },
                    draft,
                }) = &mut self.dialog
                {
                    state.loading = false;
                    match streams {
                        Ok(rows) => {
                            state.streams = rows;
                            state.error = None;
                        }
                        Err(error) => state.error = Some(error),
                    }
                    if clear_draft {
                        draft.clear();
                    }
                    if notice.is_some() {
                        state.notice = notice.take();
                    }
                }
            }
            Msg::DataStreamAdd => self.add_data_stream(context),
            Msg::DataStreamDelete(name) => self.delete_data_stream(&name, context),
            Msg::RunAsAnotherUser => self.run_as_another_user(context),
            Msg::InstallFont => self.install_fonts(context),
            Msg::InstallCertificate => self.install_certificates(context),
            Msg::InstallDriver => self.install_driver(context),
            Msg::SetLockScreen => self.set_lockscreen(context),
            Msg::SetSlideshow => self.set_slideshow(context),
            Msg::TerminalAsAdmin => self.terminal_as_admin(context),
            Msg::FlattenFolder => self.begin_flatten(),
            Msg::FlattenDone(result) => self.finish_flatten(result, context),
            Msg::CalculateFolderSize => self.calculate_folder_size(context),
            Msg::FolderSizesDone { token, sizes } => {
                if token != self.folder_sizes_token {
                    return;
                }
                let mut computed = 0usize;
                for (path, bytes) in sizes {
                    if let Some(bytes) = bytes {
                        self.folder_sizes.insert(path, bytes);
                        computed += 1;
                    }
                }
                if computed > 0 {
                    self.folder_sizes_epoch = self.folder_sizes_epoch.wrapping_add(1);
                    self.bump_rows();
                    self.notice = Some(tr_args(
                        "已计算 {count} 个文件夹的大小",
                        &[("count", &computed.to_string())],
                    ));
                } else {
                    self.notice = Some(tr("没有算出文件夹的大小").to_string());
                }
            }
            Msg::FormatDrive => self.begin_format_drive(context),
            Msg::FormatDriveDone(result) => match result {
                Ok(()) => {
                    self.notice = Some(tr("格式化已完成").to_string());
                    self.reload(context);
                }
                Err(error) if error.is_cancelled() => {
                    self.notice = Some(tr("已取消格式化").to_string());
                }
                Err(error) => {
                    self.notice = Some(tr_args(
                        "格式化失败：{error}",
                        &[("error", &error.to_string())],
                    ));
                }
            },
            Msg::OpenInVSCode => self.open_in_vscode(context),
            Msg::PinToStart => self.pin_to_start_selection(true),
            Msg::UnpinFromStart => self.pin_to_start_selection(false),
            Msg::SetFolderOrder(order) => self.set_folder_order(order, context),
            _ => {}
        }
    }

    fn set_folder_order(
        &mut self,
        order: cabin_core::sort::FolderOrder,
        context: &ComponentContext<Self>,
    ) {
        if self.core.settings.folder_order == order {
            self.notice = Some(tr_args(
                "当前已是{order}",
                &[("order", order.label())],
            ));
            return;
        }
        let mut settings = self.core.settings.clone();
        settings.folder_order = order;
        self.apply_settings(settings, context);
        self.notice = Some(tr_args(
            "已切换排列方式：{order}",
            &[("order", order.label())],
        ));
    }

    /// 固定 / 取消固定到「开始」菜单。系统谓词失败时把错误原样显示出来，
    /// 不把「没做成」说成成功（Win11 24H2 起系统可能拒绝第三方调用）。
    fn pin_to_start_selection(&mut self, pin: bool) {
        let Some(targets) = self.pin_to_start_targets() else {
            self.notice =
                Some(tr("固定到「开始」菜单需要选中本地文件夹、程序或快捷方式").to_string());
            return;
        };
        self.pin_to_start_paths(targets, pin);
    }

    /// 固定 / 取消固定指定的本地项（内容页选区与导航窗格行共用）。
    pub(in crate::explorer) fn pin_to_start_paths(&mut self, targets: Vec<PathBuf>, pin: bool) {
        let mut ok = 0usize;
        let mut failure: Option<String> = None;
        for path in &targets {
            let result = if pin {
                cabin_shell_win::pin_to_start(path, self.hwnd)
            } else {
                cabin_shell_win::unpin_from_start(path, self.hwnd)
            };
            match result {
                Ok(()) => ok += 1,
                Err(error) => {
                    if failure.is_none() {
                        failure = Some(error.to_string());
                    }
                }
            }
        }
        let total = targets.len();
        self.notice = Some(match (failure, pin) {
            (None, true) if total == 1 => tr("已固定到「开始」菜单").to_string(),
            (None, true) => tr_args(
                "已把 {count} 个项目固定到「开始」菜单",
                &[("count", &total.to_string())],
            ),
            (None, false) if total == 1 => tr("已从「开始」菜单取消固定").to_string(),
            (None, false) => tr_args(
                "已把 {count} 个项目从「开始」菜单取消固定",
                &[("count", &total.to_string())],
            ),
            (Some(error), true) if ok == 0 => {
                tr_args("固定到「开始」菜单失败：{error}", &[("error", &error)])
            }
            (Some(error), false) if ok == 0 => {
                tr_args("从「开始」菜单取消固定失败：{error}", &[("error", &error)])
            }
            (Some(error), true) => tr_args(
                "已固定 {ok} 个项目，{failed} 个失败：{error}",
                &[
                    ("ok", &ok.to_string()),
                    ("failed", &(total - ok).to_string()),
                    ("error", &error),
                ],
            ),
            (Some(error), false) => tr_args(
                "已取消固定 {ok} 个项目，{failed} 个失败：{error}",
                &[
                    ("ok", &ok.to_string()),
                    ("failed", &(total - ok).to_string()),
                    ("error", &error),
                ],
            ),
        });
    }

    fn open_hashes(&mut self, context: &ComponentContext<Self>) {
        let Some((path, name)) = self.single_local_file() else {
            self.notice = Some(tr("请选择一个本地文件").to_string());
            return;
        };
        self.tools_token = self.tools_token.wrapping_add(1);
        let token = self.tools_token;
        // 令牌由对话框持有：关掉对话框时置位，后台线程不再继续读盘。
        let cancel = CancelToken::new();
        self.dialog = Some(DialogState {
            kind: DialogKind::Hashes {
                state: Box::new(HashState {
                    name,
                    results: None,
                    error: None,
                    running: true,
                    progress: (0, 0),
                    cancel: cancel.clone(),
                }),
            },
            draft: String::new(),
        });
        let progress = context.completion();
        context.spawn_background(move |_| {
            // 按整百分比节流：大文件每个 64 KiB 块都发一次会把消息队列灌满，界面反而更卡。
            let mut last_percent = u64::MAX;
            let result = hash_file_with_progress(&path, &cancel, |read, total| {
                if total == 0 {
                    return;
                }
                let percent = read.saturating_mul(100) / total;
                if percent != last_percent {
                    last_percent = percent;
                    let _ = progress.clone().complete(Msg::HashesProgress { token, read, total });
                }
            })
            .map_err(|error| error.to_string());
            Msg::HashesDone { token, result }
        });
    }

    fn open_data_streams(&mut self, context: &ComponentContext<Self>) {
        let Some((path, name)) = self.single_local_file() else {
            self.notice = Some(tr("请选择一个本地文件").to_string());
            return;
        };
        self.tools_token = self.tools_token.wrapping_add(1);
        let token = self.tools_token;
        self.dialog = Some(DialogState {
            kind: DialogKind::DataStreams {
                state: Box::new(DataStreamState {
                    name,
                    path: path.clone(),
                    streams: Vec::new(),
                    loading: true,
                    error: None,
                    notice: None,
                }),
            },
            draft: String::new(),
        });
        context.spawn_background(move |_| Msg::DataStreamsLoaded {
            token,
            streams: load_stream_rows(&path),
            action: None,
            clear_draft: false,
        });
    }

    fn add_data_stream(&mut self, context: &ComponentContext<Self>) {
        let Some(DialogState {
            kind: DialogKind::DataStreams { state },
            draft,
        }) = &mut self.dialog
        else {
            return;
        };
        let name = draft.trim().to_string();
        if let Err(error) = validate_stream_name(&name) {
            state.notice = Some(error.to_string());
            return;
        }
        if state
            .streams
            .iter()
            .any(|row| row.name.eq_ignore_ascii_case(&name))
        {
            state.notice = Some(tr("数据流已存在").to_string());
            return;
        }
        let path = state.path.clone();
        state.notice = None;
        state.loading = true;
        self.tools_token = self.tools_token.wrapping_add(1);
        let token = self.tools_token;
        context.spawn_background(move |_| {
            let (action, clear_draft) = match write_stream(&path, &name, &[]) {
                Ok(()) => (
                    Some(tr_args("已新建数据流「{name}」", &[("name", &name)])),
                    true,
                ),
                Err(error) => (
                    Some(tr_args(
                        "新建数据流失败：{error}",
                        &[("error", &error.to_string())],
                    )),
                    false,
                ),
            };
            Msg::DataStreamsLoaded {
                token,
                streams: load_stream_rows(&path),
                action,
                clear_draft,
            }
        });
    }

    fn delete_data_stream(&mut self, name: &str, context: &ComponentContext<Self>) {
        let Some(DialogState { kind: DialogKind::DataStreams { state }, .. }) = &mut self.dialog
        else {
            return;
        };
        if name.is_empty() {
            return;
        }
        let path = state.path.clone();
        let name = name.to_string();
        state.notice = None;
        state.loading = true;
        self.tools_token = self.tools_token.wrapping_add(1);
        let token = self.tools_token;
        context.spawn_background(move |_| {
            let action = match delete_stream(&path, &name) {
                Ok(()) => Some(tr_args("已删除数据流「{name}」", &[("name", &name)])),
                Err(error) => Some(tr_args(
                    "删除数据流失败：{error}",
                    &[("error", &error.to_string())],
                )),
            };
            Msg::DataStreamsLoaded {
                token,
                streams: load_stream_rows(&path),
                action,
                clear_draft: false,
            }
        });
    }

    fn run_as_another_user(&mut self, context: &ComponentContext<Self>) {
        let Some(entry) = self.core.single_selected() else {
            self.notice = Some(tr("以其他用户身份运行只支持单个程序").to_string());
            return;
        };
        let Some(path) = entry.id.as_path().map(Path::to_path_buf) else {
            self.notice = Some(tr("虚拟位置的项目不能以其他用户身份运行").to_string());
            return;
        };
        if !super::ops::is_admin_runnable(&path) {
            self.notice = Some(tr("只有程序或快捷方式能以其他用户身份运行").to_string());
            return;
        }
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let notice = match cabin_shell_win::run_as_another_user(&path, owner) {
                Ok(()) => tr("已请求以其他用户身份运行").to_string(),
                Err(error) if error.is_cancelled() => tr("已取消以其他用户身份运行").to_string(),
                Err(error) => tr_args(
                    "以其他用户身份运行失败：{error}",
                    &[("error", &error.to_string())],
                ),
            };
            Msg::Notice(notice)
        });
    }

    fn install_fonts(&mut self, context: &ComponentContext<Self>) {
        let Some(paths) = self.selected_local_file_paths() else {
            self.notice = Some(tr("请选择字体文件（.ttf / .otf / .ttc / .fon）").to_string());
            return;
        };
        if !paths.iter().all(|path| is_font_file(path)) {
            self.notice = Some(tr("请选择字体文件（.ttf / .otf / .ttc / .fon）").to_string());
            return;
        }
        context.spawn_background(move |_| {
            let report = cabin_shell_win::install_fonts(&paths);
            let notice = if report.failures.is_empty() {
                tr_args(
                    "已安装 {count} 个字体",
                    &[("count", &report.installed.to_string())],
                )
            } else if report.installed == 0 {
                tr_args(
                    "安装字体失败：{error}",
                    &[("error", &report.failures.join("；"))],
                )
            } else {
                tr_args(
                    "已安装 {count} 个字体，{failed} 个失败：{error}",
                    &[
                        ("count", &report.installed.to_string()),
                        ("failed", &report.failures.len().to_string()),
                        ("error", &report.failures.join("；")),
                    ],
                )
            };
            Msg::Notice(notice)
        });
    }

    fn install_certificates(&mut self, context: &ComponentContext<Self>) {
        let Some(paths) = self.selected_local_file_paths() else {
            self.notice =
                Some(tr("请选择证书文件（.cer / .crt / .der / .pfx）").to_string());
            return;
        };
        if !paths.iter().all(|path| is_certificate_file(path)) {
            self.notice =
                Some(tr("请选择证书文件（.cer / .crt / .der / .pfx）").to_string());
            return;
        }
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let mut done = 0usize;
            let mut error = None;
            for path in &paths {
                match cabin_shell_win::install_certificate(path, owner) {
                    Ok(()) => done += 1,
                    // 用户关掉导入向导：已经打开过向导的项照常计数，不再继续弹下一个。
                    Err(failure) if failure.is_cancelled() => break,
                    Err(failure) => {
                        error = Some(failure);
                        break;
                    }
                }
            }
            let notice = match error {
                Some(error) => tr_args(
                    "安装证书失败：{error}",
                    &[("error", &error.to_string())],
                ),
                None if done == 0 => tr("已取消安装证书").to_string(),
                None => tr_args(
                    "已请求安装 {count} 个证书",
                    &[("count", &done.to_string())],
                ),
            };
            Msg::Notice(notice)
        });
    }

    fn install_driver(&mut self, context: &ComponentContext<Self>) {
        let Some(paths) = self.selected_local_file_paths() else {
            self.notice = Some(tr("请选择一个 .inf 驱动安装信息文件").to_string());
            return;
        };
        let Some(path) = paths.into_iter().next().filter(|path| is_inf_file(path)) else {
            self.notice = Some(tr("请选择一个 .inf 驱动安装信息文件").to_string());
            return;
        };
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let notice = match cabin_shell_win::install_inf_driver(&path, owner) {
                Ok(()) => tr("已请求安装驱动").to_string(),
                Err(error) if error.is_cancelled() => tr("已取消安装驱动").to_string(),
                Err(error) => tr_args(
                    "安装驱动失败：{error}",
                    &[("error", &error.to_string())],
                ),
            };
            Msg::Notice(notice)
        });
    }

    fn set_lockscreen(&mut self, context: &ComponentContext<Self>) {
        let Some(paths) = self.selected_local_file_paths() else {
            self.notice = Some(tr("设为锁屏背景需要选中一张本地图片").to_string());
            return;
        };
        let Some(path) = paths.into_iter().next().filter(|path| is_wallpaper_image(path)) else {
            self.notice = Some(tr("设为锁屏背景需要选中一张本地图片").to_string());
            return;
        };
        context.spawn_background(move |_| {
            let notice = match cabin_shell_win::set_lockscreen_wallpaper(&path) {
                Ok(()) => tr("已设为锁屏背景").to_string(),
                Err(error) => tr_args(
                    "设为锁屏背景失败：{error}",
                    &[("error", &error.to_string())],
                ),
            };
            Msg::Notice(notice)
        });
    }

    fn set_slideshow(&mut self, context: &ComponentContext<Self>) {
        let Some(paths) = self.selected_local_file_paths() else {
            self.notice =
                Some(tr("设为幻灯片背景需要选中两张以上本地图片").to_string());
            return;
        };
        if paths.len() < 2 || !paths.iter().all(|path| is_wallpaper_image(path)) {
            self.notice =
                Some(tr("设为幻灯片背景需要选中两张以上本地图片").to_string());
            return;
        }
        let count = paths.len();
        context.spawn_background(move |_| {
            let notice = match cabin_shell_win::set_slideshow_wallpaper(&paths) {
                Ok(()) => tr_args(
                    "已设为幻灯片背景（{count} 张图片）",
                    &[("count", &count.to_string())],
                ),
                Err(error) => tr_args(
                    "设为幻灯片背景失败：{error}",
                    &[("error", &error.to_string())],
                ),
            };
            Msg::Notice(notice)
        });
    }

    fn terminal_as_admin(&mut self, context: &ComponentContext<Self>) {
        let Some(dir) = self.current_path() else {
            self.notice =
                Some(tr("这个位置没有文件路径，无法以管理员身份打开终端").to_string());
            return;
        };
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let notice = match cabin_shell_win::open_terminal_as_admin(Some(&dir), owner) {
                Ok(()) => return Msg::Noop,
                Err(error) if error.is_cancelled() => {
                    tr("已取消以管理员身份打开终端").to_string()
                }
                Err(error) => tr_args(
                    "以管理员身份打开终端失败：{error}",
                    &[("error", &error.to_string())],
                ),
            };
            Msg::Notice(notice)
        });
    }

    /// 清空列表的文件夹大小覆盖值，并作废在途计算。
    ///
    /// 换目录 / 刷新目录时调用：文件夹内容可能已经变了，旧数字不能继续显示。
    pub(in crate::explorer) fn clear_folder_sizes(&mut self) {
        self.folder_sizes_cancel.cancel();
        self.folder_sizes_cancel = CancelToken::new();
        self.folder_sizes_token = self.folder_sizes_token.wrapping_add(1);
        if !self.folder_sizes.is_empty() {
            self.folder_sizes.clear();
            self.folder_sizes_epoch = self.folder_sizes_epoch.wrapping_add(1);
        }
    }

    fn begin_flatten(&mut self) {
        let Some(entry) = self.core.single_selected().filter(|_| self.flatten_enabled()) else {
            self.notice = Some(tr("展平文件夹需要选中一个本地文件夹").to_string());
            return;
        };
        let Some(path) = entry.id.as_path().map(Path::to_path_buf) else {
            return;
        };
        let name = display_name(entry, self.core.settings.show_known_extensions);
        self.dialog = Some(DialogState {
            kind: DialogKind::FlattenFolder { path, name },
            draft: String::new(),
        });
    }

    pub(in crate::explorer) fn start_flatten(
        &mut self,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        self.notice = Some(tr("正在展平文件夹…").to_string());
        context.spawn_background(move |_| {
            Msg::FlattenDone(
                cabin_fs_win::flatten_folder(&path).map_err(|error| error.to_string()),
            )
        });
    }

    fn finish_flatten(
        &mut self,
        result: Result<cabin_fs_win::FlattenReport, String>,
        context: &ComponentContext<Self>,
    ) {
        match result {
            Ok(report) => {
                let mut notice = tr_args(
                    "已展平文件夹：移动 {moved} 项，删除 {removed} 个空文件夹，跳过 {conflicts} 个同名项",
                    &[
                        ("moved", &report.moved.to_string()),
                        ("removed", &report.removed_dirs.to_string()),
                        ("conflicts", &report.conflicts.to_string()),
                    ],
                );
                if let Some((first, rest)) = report.errors.split_first() {
                    notice.push_str(&tr_args(
                        "（{failed} 项失败：{error}）",
                        &[
                            ("failed", &(rest.len() + 1).to_string()),
                            ("error", first),
                        ],
                    ));
                }
                self.notice = Some(notice);
                self.reload(context);
            }
            Err(error) => {
                self.notice = Some(tr_args(
                    "展平文件夹失败：{error}",
                    &[("error", &error)],
                ));
            }
        }
    }

    fn calculate_folder_size(&mut self, context: &ComponentContext<Self>) {
        let dirs: Vec<PathBuf> = self
            .core
            .selected_entries()
            .into_iter()
            .filter(|entry| entry.is_dir)
            .filter_map(|entry| entry.id.as_path().map(Path::to_path_buf))
            .filter(|path| path.is_dir())
            .collect();
        if dirs.is_empty() {
            self.notice = Some(tr("请选择本地文件夹").to_string());
            return;
        }
        self.folder_sizes_cancel.cancel();
        let cancel = CancelToken::new();
        self.folder_sizes_cancel = cancel.clone();
        self.folder_sizes_token = self.folder_sizes_token.wrapping_add(1);
        let token = self.folder_sizes_token;
        // 不提前写状态栏提示：换目录 / 取消后它可能没人来清掉；完成时再给结果。
        self.notice = None;
        context.spawn_background(move |_| {
            let mut sizes = Vec::with_capacity(dirs.len());
            for dir in &dirs {
                if cancel.is_cancelled() {
                    return Msg::Noop;
                }
                let bytes = cabin_fs_win::folder_size(dir, &cancel)
                    .ok()
                    .map(|size| size.bytes);
                sizes.push((dir.clone(), bytes));
            }
            Msg::FolderSizesDone { token, sizes }
        });
    }

    fn begin_format_drive(&mut self, context: &ComponentContext<Self>) {
        let Some(drive) = self
            .selected_this_pc_drive()
            .filter(|drive| drive.can_format())
            .map(|drive| drive.path.clone())
        else {
            self.notice = Some(tr("请选择一个可格式化的驱动器").to_string());
            return;
        };
        self.begin_format_drive_path(drive, context);
    }

    /// 格式化指定盘符根（此电脑页格子与导航窗格驱动器行共用）。
    pub(in crate::explorer) fn begin_format_drive_path(
        &mut self,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        let Some(drive) = self
            .drives
            .iter()
            .find(|drive| same_path(&drive.path, &path) && drive.can_format())
            .map(|drive| drive.path.clone())
        else {
            self.notice = Some(tr("请选择一个可格式化的驱动器").to_string());
            return;
        };
        self.notice = None;
        // SHFormatDriveW 是模态对话框，必须在拥有发起窗口的 UI 线程上打开。
        if !context.run_window(move |window| {
            let owner = window.as_raw() as isize;
            Msg::FormatDriveDone(cabin_shell_win::open_format_drive_dialog(&drive, owner))
        }) {
            self.notice = Some(tr("窗口尚未就绪，无法格式化").to_string());
        }
    }

    fn open_in_vscode(&mut self, context: &ComponentContext<Self>) {
        let Some(dir) = self.current_path() else {
            self.notice = Some(tr("这个位置没有文件路径，无法在 VS Code 中打开").to_string());
            return;
        };
        if cabin_shell_win::vscode_path().is_none() {
            self.notice = Some(tr("未检测到 Visual Studio Code").to_string());
            return;
        }
        context.spawn_background(move |_| {
            let notice = match cabin_shell_win::open_in_vscode(&dir) {
                Ok(()) => return Msg::Noop,
                Err(error) => tr_args(
                    "在 VS Code 中打开失败：{error}",
                    &[("error", &error.to_string())],
                ),
            };
            Msg::Notice(notice)
        });
    }

}
