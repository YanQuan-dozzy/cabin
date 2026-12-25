//! 预览与图标：预览窗格、缩略图、属性、详细信息图标。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use super::super::*;
use crate::explorer::listing_thumbnails::{load_thumbnail, thumbnail_key};

impl ExplorerView {
    pub(in crate::explorer) fn update_preview(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::IconsReloaded {
                revision,
                px,
                icons,
                overlaid,
            } => {
                // 两条都要对：目录没换（revision）且像素边长没再变（px），否则是过期结果。
                if revision == self.revision && px == self.icon_px {
                    self.icons = LoadedIcons::from_parts(icons, overlaid);
                    self.bump_assets();
                    self.bump_rows();
                }
            }
            Msg::ThumbCacheTrimmed { deleted } => {
                if deleted > 0 {
                    tracing::debug!(deleted, "缩略图落盘缓存已裁剪");
                }
            }
            Msg::PreviewToggle => self.toggle_preview(),
            Msg::PreviewText { generation, result } => {
                if !self.preview.accepts(generation) {
                    return;
                }
                self.preview.task = None;
                self.preview.content = match result {
                    Ok((doc, encoding)) => {
                        self.preview.note = Some(match encoding {
                            Some(encoding) if doc.truncated => {
                                tr_args("{encoding} · 已截断（前 64 KB）", &[("encoding", encoding)])
                            }
                            Some(encoding) => encoding.to_owned(),
                            None if doc.truncated => tr("文字预览 · 已截断").to_owned(),
                            None => tr("文字预览").to_owned(),
                        });
                        if doc.is_empty() {
                            PreviewContent::Message(tr("空文件").to_owned())
                        } else {
                            PreviewContent::Document(rich_text(&doc))
                        }
                    }
                    Err(error) => PreviewContent::failed(error),
                };
            }
            Msg::PreviewImage { generation, result } => {
                if !self.preview.accepts(generation) {
                    return;
                }
                self.preview.task = None;
                self.preview.content = match result {
                    Ok(Some(png)) => PreviewContent::Image(png),
                    Ok(None) => PreviewContent::unsupported(),
                    Err(error) => PreviewContent::failed(error),
                };
            }
            Msg::PreviewMedia {
                generation,
                audio_only,
                uri,
            } => {
                if !self.preview.accepts(generation) {
                    return;
                }
                self.preview.task = None;
                self.preview.content = match uri {
                    Ok(uri) => PreviewContent::Media { uri, audio_only },
                    Err(error) => PreviewContent::failed(error),
                };
            }
            Msg::PreviewMediaFailed { generation, error } => {
                if self.preview.accepts(generation)
                    && matches!(self.preview.content, PreviewContent::Media { .. })
                {
                    self.preview.content = PreviewContent::failed(error);
                }
            }
            message @ (Msg::PreviewShellBounds { .. }
                | Msg::PreviewShellLoaded { .. }
                | Msg::PreviewShellFocus { .. }
                | Msg::PreviewPdfPage { .. }
                | Msg::PreviewPdfLoaded { .. }) => self.update_document_preview(message, context),
            Msg::Properties => self.begin_properties(context),
            Msg::NamespacePropertiesDone { tab, location, targets, result } => {
                if self.core.tabs.active_id() == tab
                    && self.core.active_location() == location
                    && self.property_targets() == targets
                {
                    match result {
                        Ok(true) | Err(PortError::Cancelled) => {}
                        Ok(false) => self.show_readonly_properties(targets, context),
                        Err(error) => self.notice = Some(tr_args("打开属性失败：{error}", &[("error", &error.to_string())])),
                    }
                }
            }
            Msg::PropertiesLoaded {
                target,
                items,
                error,
            } => {
                // 对话框可能已经关掉或换成了别的项，晚到的结果直接丢。
                if let Some(DialogState {
                    kind: DialogKind::Properties {
                        item,
                        items: stored,
                        error: stored_error,
                        summary: None,
                    },
                    ..
                }) = &mut self.dialog
                {
                    if *item == target {
                        *stored = Some(items);
                        *stored_error = error;
                    }
                }
            }
            Msg::DetailsIcon {
                item,
                png,
                thumbnail,
            } => {
                // 期间又换了选择 / 关掉了窗格：丢掉这张。
                if self.core.settings.details_pane && self.details_icon_item.as_ref() == Some(&item)
                {
                    self.details_icon_task = None;
                    self.details_icon = png;
                    self.details_icon_thumbnail = thumbnail;
                    self.bump_rows();
                }
            }
            Msg::DetailsSize { item, bytes } => {
                // 同一个过期判据：窗格关掉或选择已变，这份结果就没有意义。
                if self.core.settings.details_pane && self.details_size_item.as_ref() == Some(&item)
                {
                    self.details_size = bytes;
                    self.details_size_ready = true;
                    self.bump_rows();
                }
            }
            Msg::ShareRequested => self.begin_share(context),
            Msg::SharePrepared { items, name, result } => self.finish_share(items, name, result),
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_preview 收到不属于本域的消息"),
        }
    }

    fn begin_share(&mut self, context: &ComponentContext<Self>) {
        if self.dialog.is_some() {
            return;
        }
        if let Some(task) = self.share_load.take() {
            task.cancel();
        }
        let items = self.core.selected_ids();
        if items.is_empty() {
            self.notice = Some(share_hint(0));
            return;
        }
        let name = self.core.single_selected().map(|entry| entry.name().to_owned());
        let paths: Option<Vec<_>> = self.core.selection.iter()
            .map(|index| {
                let entry = self.core.visible_entries().get(index)?;
                if entry.is_dir {
                    return None;
                }
                entry.id.as_path().map(Path::to_path_buf)
            })
            .collect();
        let Some(paths) = paths else {
            let reason = share_hint(items.len());
            self.share_fallback(items, name, reason);
            return;
        };

        let title = name.clone().unwrap_or_else(|| tr_fill("共享 {} 个文件", &[&items.len().to_string()]));
        self.share_load = Some(context.spawn_background(move |cancel| Msg::SharePrepared {
            items,
            name,
            result: cabin_shell_win::prepare_share_files(title, &paths, || cancel.is_cancelled()),
        }));
    }

    fn finish_share(
        &mut self,
        items: Vec<EntryId>,
        name: Option<String>,
        result: Result<cabin_shell_win::PreparedShare, PortError>,
    ) {
        self.share_load = None;
        // 用户换了选中项时，延迟完成的解析不能弹出旧选择的共享面板。
        if self.dialog.is_some() || self.core.selected_ids() != items {
            return;
        }
        let result = result.and_then(|files| {
            if self.native_share.is_none() {
                self.native_share = Some(cabin_shell_win::NativeShare::new(self.hwnd)?);
            }
            self.native_share.as_ref().ok_or(PortError::NotFound)?.show(files)
        });
        match result {
            Ok(()) => self.notice = None,
            Err(PortError::InUse) => self.notice = Some(tr("共享面板正在读取文件").to_string()),
            Err(error) if error.is_cancelled() => {}
            Err(error) => self.share_fallback(items, name, tr_args("无法打开系统共享：{error}", &[("error", &error.to_string())])),
        }
    }

    pub(in crate::explorer) fn share_fallback(&mut self, items: Vec<EntryId>, name: Option<String>, reason: String) {
        self.dialog = Some(DialogState {
            kind: DialogKind::Share { items, name, reason },
            draft: String::new(),
        });
    }

    pub(in crate::explorer) fn toggle_preview(&mut self) {
        self.set_preview_pane(!self.preview.visible);
    }

    /// 直接设定预览窗格的开关（菜单开关与设置窗口共用这一个落点）。
    ///
    /// 两个窗格互斥：预览占右侧、详细信息占下方，同时开会把列表挤窄。
    pub(in crate::explorer) fn set_preview_pane(&mut self, visible: bool) {
        self.preview.visible = visible;
        self.core.settings.preview_pane = visible;
        if visible {
            self.core.settings.details_pane = false;
        }
        // 收起时把状态清干净：再展开要按当时的选择重新算，而不是贴回旧文件。
        if !visible {
            self.preview.clear();
        }
        self.bump_rows();
        self.persist_settings();
    }
    /// 当前选择该显示哪种预览。
    pub(in crate::explorer) fn preview_plan(&self) -> PreviewPlan {
        let selected = self.core.selection.len();
        if selected == 0 {
            return PreviewPlan::Message(tr("选择一个文件以预览").to_string());
        }
        if selected > 1 {
            return PreviewPlan::Message(tr_args("已选择 {selected} 个项目", &[("selected", &selected.to_string())]));
        }
        let Some(entry) = self.core.single_selected() else {
            return PreviewPlan::Message(tr("选择一个文件以预览").to_string());
        };
        if entry.is_dir {
            return PreviewPlan::Message(tr("不支持预览").to_owned());
        }

        let mut kind = preview::kind_for(&entry.name, false);
        let path = entry.id.as_path().map(Path::to_path_buf);
        if path.is_none() && kind != PreviewKind::Image {
            // 虚拟位置没有路径可交给文档处理程序，但 Shell 可直接从 PIDL 取图片。
            if preview::DocumentFallback::for_name(&entry.name) != preview::DocumentFallback::Thumbnail {
                return PreviewPlan::Message(tr("不支持预览").to_owned());
            }
            kind = PreviewKind::Image;
        }
        PreviewPlan::Request(PreviewRequest {
            id: entry.id.clone(),
            title: entry.name.to_string(),
            meta: preview_meta(entry),
            modified: entry.mtime,
            bytes: entry.size,
            kind,
            path,
        })
    }
    /// 把预览对齐到当前选择。判等键没变时什么都不做。
    pub(in crate::explorer) fn sync_preview(&mut self, context: &ComponentContext<Self>) {
        // 两个窗格各自独立：详细信息窗格也要跟着选择走。
        self.sync_details_icon(context);
        self.sync_details_size(context);
        if !self.preview.visible {
            return;
        }
        let plan = self.preview_plan();
        let key = match &plan {
            PreviewPlan::Message(text) => PreviewKey::Message(text.clone()),
            PreviewPlan::Request(request) => PreviewKey::Entry {
                tab: self.core.tabs.active_id(),
                id: request.id.clone(),
                modified: request.modified,
                bytes: request.bytes,
            },
        };
        let rejected = self.preview.task.as_ref().is_some_and(ComponentTask::is_rejected);
        if self.preview.key.as_ref() == Some(&key) {
            if !rejected {
                self.sync_shell_preview(context);
                return;
            }
            if let PreviewContent::Pdf(pdf) = &self.preview.content {
                self.load_pdf_page(pdf.page, context);
                return;
            }
        }
        self.preview.invalidate_request();
        let generation = self.preview.request_generation;
        self.preview.key = Some(key);
        self.preview.note = None;

        let request = match plan {
            PreviewPlan::Message(text) => {
                self.preview.title = None;
                self.preview.meta = None;
                self.preview.content = PreviewContent::Message(text);
                return;
            }
            PreviewPlan::Request(request) => request,
        };

        let fallback = preview::DocumentFallback::for_name(&request.title);
        self.preview.title = Some(request.title);
        self.preview.meta = Some(request.meta);
        self.preview.content = PreviewContent::Loading;

        match (request.kind, request.path) {
            (PreviewKind::Image, _) => self.load_preview_image(request.id, context),
            (_, None) => self.preview.content = PreviewContent::unsupported(),
            (PreviewKind::Text | PreviewKind::Markdown, Some(path)) => {
                let markdown = request.kind == PreviewKind::Markdown;
                self.preview.task = Some(context.spawn_background(move |_| Msg::PreviewText {
                    generation,
                    result: read_text_preview(&path, preview::MAX_TEXT_BYTES).map(|text| {
                        let mut doc = if markdown {
                            preview::markdown_document(&text.text)
                        } else {
                            preview::plain_document(&text.text)
                        };
                        doc.truncated |= text.truncated;
                        (doc, Some(text.encoding.label()))
                    }),
                }));
            }
            (PreviewKind::Audio | PreviewKind::Video, Some(path)) => {
                let audio_only = request.kind == PreviewKind::Audio;
                self.preview.task = Some(context.spawn_background(move |_| Msg::PreviewMedia {
                    generation,
                    audio_only,
                    uri: cabin_fs_win::media_preview_uri(&path),
                }));
            }
            (PreviewKind::Pdf | PreviewKind::Unsupported, Some(path)) => {
                self.preview.content = PreviewContent::Shell { path, fallback };
                self.sync_shell_preview(context);
            }
        }
    }

    pub(in crate::explorer) fn load_preview_image(&mut self, target: EntryId, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            self.preview.content = PreviewContent::unsupported();
            return;
        };
        self.preview.content = PreviewContent::Loading;
        let generation = self.preview.request_generation;
        let px = self.preview_image_px();
        self.preview.task = Some(context.spawn_background(move |_| Msg::PreviewImage {
            generation,
            result: host.thumbnail_for(&target, px).map(|bitmap| bitmap.map(|b| CachedIcon::new(b).png)),
        }));
    }

    /// 预览图按窗格宽度取一张；乘超采样只会让 PNG 体积翻四倍，预览没有这个必要。
    pub(in crate::explorer) fn preview_image_px(&self) -> u32 {
        self.side_pane_width()
            .max(self.theme.tokens.preview_width)
            .round() as u32
    }

    // —— 列宽持久化 ——
    /// 详细信息窗格顶部的预览图：文件优先用 Shell 缩略图（原生也这样显示图片 / 文档），
    /// 拿不到再退回类型图标。同一项只取一次，换选择时取消上一轮。
    ///
    /// 不能拿行里的图标放大：详细信息行只有 16 DIP 位图，拉到 48 糊成一片。
    pub(in crate::explorer) fn sync_details_icon(&mut self, context: &ComponentContext<Self>) {
        if !self.core.settings.details_pane {
            self.clear_details_icon();
            return;
        }
        // 多选 / 没有选择时窗格只有标题，不留预览图。
        let Some(entry) = self.core.single_selected() else {
            self.clear_details_icon();
            return;
        };
        let item = entry.id.clone();
        if self.details_icon_item.as_ref() == Some(&item) {
            return;
        }
        let Some(shell) = self.shell.clone() else {
            return;
        };
        let icon_key = entry.icon_key.clone();
        // 目录没有内容缩略图；`thumbnail_key` 对目录返回 `None`，直接走图标。
        let thumb = thumbnail_key(entry, DETAILS_THUMB_PX);
        let disk = self.thumb_disk.clone();
        let icons = Arc::clone(&self.icon_cache);
        self.clear_details_icon();
        self.details_icon_item = Some(item.clone());
        // 同一个任务句柄既负责过期判断，也在换选择时取消还没开始的 Shell 调用。
        self.details_icon_task = Some(context.spawn_background(move |cancel| {
            let mut thumbnail = false;
            let mut png = None;
            if let Some(key) = thumb.filter(|_| !cancel.is_cancelled()) {
                png = load_thumbnail(&shell, disk.as_ref(), &key);
                thumbnail = png.is_some();
            }
            if png.is_none() && !cancel.is_cancelled() {
                let task = IconTask {
                    shell,
                    icons,
                    icon_px: DETAILS_ICON_PX,
                };
                png = task
                    .lookup_or_load(&item, icon_key)
                    .and_then(|loaded| {
                        loaded
                            .overlaid
                            .or_else(|| loaded.shared.map(|(_, icon)| icon))
                    })
                    .map(|icon| icon.png);
            }
            Msg::DetailsIcon { item, png, thumbnail }
        }));
    }
    /// 收掉预览图并取消还没完成的那次取图。
    pub(in crate::explorer) fn clear_details_icon(&mut self) {
        if let Some(task) = self.details_icon_task.take() {
            task.cancel();
        }
        let had_icon = self.details_icon.take().is_some() || self.details_icon_item.take().is_some();
        if had_icon || std::mem::take(&mut self.details_icon_thumbnail) {
            self.bump_rows();
        }
    }
    /// 文件夹总大小：只对单个选中的**目录**算，且同一项只算一次。
    ///
    /// 扫描在后台线程跑，换选择时先取消上一轮——大目录要走几秒，不取消的话
    /// 用方向键连按会把磁盘队列塞满，窗格里显示的还是上一个目录的数字。
    pub(in crate::explorer) fn sync_details_size(&mut self, context: &ComponentContext<Self>) {
        if !self.core.settings.details_pane {
            self.clear_details_size();
            return;
        }
        let target = self.core.single_selected().and_then(|entry| {
            if !entry.is_dir {
                return None;
            }
            let path = entry.parent.as_path()?.join(entry.name());
            Some((entry.id.clone(), path))
        });
        let Some((item, path)) = target else {
            self.clear_details_size();
            return;
        };
        if self.details_size_item.as_ref() == Some(&item) {
            return;
        }
        self.details_size_cancel.cancel();
        let cancel = CancelToken::new();
        self.details_size_cancel = cancel.clone();
        self.details_size_item = Some(item.clone());
        self.details_size = None;
        self.details_size_ready = false;
        self.bump_rows();
        context.spawn_background(move |_| {
            // 失败（权限 / 被删 / 取消）统一给 `None`：窗格显示「—」，不假装是 0。
            let bytes = cabin_fs_win::folder_size(&path, &cancel)
                .ok()
                .map(|size| size.bytes);
            Msg::DetailsSize { item, bytes }
        });
    }

    /// 清空大小状态并停掉在途扫描。
    fn clear_details_size(&mut self) {
        let had = self.details_size.take().is_some()
            || self.details_size_item.take().is_some()
            || self.details_size_ready;
        if had {
            self.details_size_cancel.cancel();
            self.details_size_ready = false;
            self.bump_rows();
        }
    }

    /// 本地项目使用 Windows 属性表。虚拟选区由其 Shell 提供程序决定是否支持属性页。
    pub(in crate::explorer) fn begin_properties(&mut self, context: &ComponentContext<Self>) {
        let targets = self.property_targets();
        if targets.is_empty() && self.theme.family().is_win11() && self.is_this_pc() && !self.core.is_searching() {
            self.run_system_task(SystemTask::SystemProperties, context);
            return;
        }
        if targets.is_empty() && self.core.is_network() {
            self.run_system_task(SystemTask::NetworkSharingCenter, context);
            return;
        }
        if targets.is_empty() {
            self.notice = Some(tr("先选择要查看属性的项目").to_string());
            return;
        }
        if self.try_open_drive_properties(&targets, context) {
            return;
        }
        if targets.iter().any(|target| target.as_path().is_none()) {
            self.notice = None;
            let tab = self.core.tabs.active_id();
            let location = self.core.active_location();
            // 虚拟属性是经典 Shell 的模态命令。用所属窗口显示，避免占用唯一 Shell 队列。
            if !context.run_window(move |window| {
                let result = cabin_shell_win::invoke_namespace_command(
                    window.as_raw() as isize, &targets, cabin_shell_win::NamespaceCommand::Properties,
                );
                Msg::NamespacePropertiesDone { tab, location, targets, result }
            }) {
                self.notice = Some(tr("窗口尚未就绪，无法打开属性").to_string());
            }
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法读取属性").to_string());
            return;
        };
        self.notice = None;
        context.spawn_background(move |_| {
            let result = match targets.as_slice() {
                [id] => host.open_properties(id),
                _ => host.open_multi_properties(&targets),
            };
            Msg::OpDone {
                refresh: false,
                clear_clipboard: false,
                error: result.err().map(|error| tr_args("打开属性失败：{error}", &[("error", &error.to_string())])),
                undo: None,
            }
        });
    }

    /// 盘根的属性由所属窗口承载。排队失败也已处理，不能再回退到无主属性页。
    pub(in crate::explorer) fn try_open_drive_properties(
        &mut self,
        targets: &[EntryId],
        context: &ComponentContext<Self>,
    ) -> bool {
        let Some(drive) = drive_property_target(targets) else { return false };
        let drive = drive.to_owned();
        self.notice = None;
        // 和经典菜单一样，等当前更新提交再让系统泵消息，避免重入菜单回调。
        if !context.run_window(move |window| {
            let error = cabin_shell_win::open_drive_properties(&drive, window.as_raw() as isize)
                .err()
                .map(|error| tr_args("打开属性失败：{error}", &[("error", &error.to_string())]));
            // 关闭属性页不应消费正在进行的文件操作的提示或待选项。
            Msg::NavMenuActionDone(error)
        }) {
            self.notice = Some(tr("窗口尚未就绪，无法打开属性").to_string());
        }
        true
    }

    fn property_targets(&self) -> Vec<EntryId> {
        // 空白处 Alt+Enter 要打开系统属性，选中卷时只能发给这块卷，不能读上个目录的多选。
        if self.theme.family().is_win11() && self.is_this_pc() && !self.core.is_searching() {
            return self.selected_this_pc_location().into_iter().collect();
        }
        if self.core.selection.len() > 1 {
            return self.core.selected_ids();
        }
        self.selected_this_pc_location().map_or_else(|| self.core.selected_ids(), |item| vec![item])
    }

    fn show_readonly_properties(&mut self, targets: Vec<EntryId>, context: &ComponentContext<Self>) {
        let Some(id) = targets.first().cloned() else { return };
        if targets.len() > 1 {
            let directories = self.core.selection.iter().filter(|&index| {
                self.core.entry(index).is_some_and(|entry| entry.is_dir)
            }).count();
            let files = targets.len().saturating_sub(directories);
            self.dialog = Some(DialogState {
                kind: DialogKind::Properties {
                    item: id,
                    items: None,
                    error: None,
                    summary: Some(tr_args(
                        "选中 {files} 个文件和 {directories} 个文件夹。可逐项查看详细属性。",
                        &[
                            ("files", &files.to_string()),
                            ("directories", &directories.to_string()),
                        ],
                    )),
                },
                draft: String::new(),
            });
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法读取属性").to_string());
            return;
        };
        self.dialog = Some(DialogState {
            kind: DialogKind::Properties {
                item: id.clone(),
                items: None,
                error: None,
                summary: None,
            },
            draft: String::new(),
        });
        context.spawn_background(move |_| match host.properties(&id) {
            Ok(items) => Msg::PropertiesLoaded {
                target: id,
                items,
                error: None,
            },
            Err(error) => Msg::PropertiesLoaded {
                target: id,
                items: Vec::new(),
                error: Some(error.to_string()),
            },
        });
    }
    pub(in crate::explorer) fn reload_icons(&mut self, context: &ComponentContext<Self>) {
        let scan = if self.core.is_searching() {
            SEARCH_ICON_SCAN_LIMIT
        } else {
            usize::MAX
        };
        let requests = collect_icon_requests(
            self.core.visible_entries().iter().take(scan).map(Arc::as_ref),
        );
        self.load_icons(requests, context);
    }

    pub(in crate::explorer) fn load_icons(
        &mut self,
        requests: Vec<(IconKey, EntryId)>,
        context: &ComponentContext<Self>,
    ) {
        if let Some(task) = self.icon_load.take() {
            task.cancel();
        }
        let Some(shell) = self.shell.clone().filter(|_| !requests.is_empty()) else {
            return;
        };
        let task = IconTask {
            shell,
            icons: Arc::clone(&self.icon_cache),
            icon_px: self.icon_px,
        };
        let revision = self.revision;
        let px = self.icon_px;
        self.icon_load = Some(context.spawn_background(move |cancel| {
            let (icons, overlaid) = task.run(requests, || cancel.is_cancelled()).into_parts();
            Msg::IconsReloaded {
                revision,
                px,
                icons,
                overlaid,
            }
        }));
    }

    pub(in crate::explorer) fn cancel_listing_assets(&mut self) {
        if let Some(task) = self.icon_load.take() {
            task.cancel();
        }
        self.listing_thumbnails.reset();
    }

    /// 中图标及以上和平铺使用缩略图；小图标、详情、列表与内容沿用类型图标。
    pub(in crate::explorer) fn wants_thumbnails(&self) -> bool {
        !self.core.is_network() && self.shell.is_some() && self.listing_view_mode().icon_size() >= 48.0
    }

    pub(in crate::explorer) fn load_visible_thumbnails(&mut self, context: &ComponentContext<Self>) {
        if !self.wants_thumbnails() {
            return;
        }
        if let Some(shell) = &self.shell {
            self.listing_thumbnails.start(self.icon_px, shell, self.thumb_disk.as_ref(), context);
        }
    }
}

/// 只有单个盘根使用窗口所属线程，混合选区必须保留完整的多选属性。
fn drive_property_target(targets: &[EntryId]) -> Option<&Path> {
    let [item] = targets else { return None };
    item.as_path().filter(|path| is_drive_root(path))
}

#[test]
fn drive_properties_only_use_the_window_for_a_single_drive_root() {
    let root = EntryId::from(Path::new(r"F:\"));
    let folder = EntryId::from(Path::new(r"F:\data"));
    assert_eq!(drive_property_target(std::slice::from_ref(&root)), root.as_path());
    assert_eq!(drive_property_target(&[]), None);
    assert_eq!(drive_property_target(&[EntryId::ThisPc]), None);
    assert_eq!(drive_property_target(std::slice::from_ref(&folder)), None);
    assert_eq!(drive_property_target(&[root, folder]), None);
}

/// 共享面板或状态栏对当前选择的反馈。
///
/// 空选择提示先选项目。有选择时说明未接入系统共享的选择类型。
pub(in crate::explorer) fn share_hint(selected: usize) -> String {
    if selected == 0 {
        tr("先选择要共享的项目").to_string()
    } else {
        tr_args("已选择 {selected} 个项目。文件夹和虚拟位置的系统共享尚未接入。", &[("selected", &selected.to_string())])
    }
}

/// 共享面板的复制按钮使用现有文件剪贴板通路，需要实际路径。
pub(in crate::explorer) fn share_copy_supported(items: &[EntryId]) -> bool {
    !items.is_empty() && items.iter().all(|item| item.as_path().is_some())
}
