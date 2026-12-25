use super::*;

/// Shell 线程主循环：取任务、泵窗口消息、等待下一个任务。///
/// **空闲也必须泵消息。** 这条线程上的窗口不止菜单 owner：第一次建窗之后，TSF 与
/// 部分第三方输入法会给线程补上 `Default IME` / `MSCTFIME UI` /
/// 自己的通知窗口，菜单 owner 销毁了它们还在。别的线程给这些窗口发同步消息时，
/// 接收线程不泵消息就会把发送方永久卡住——发送方常常是 UI 线程，于是窗口显示
/// 「未响应」。仅靠「菜单 owner 用完即销毁」治不到这一层。
pub(crate) fn run_loop(rx: Receiver<Ticket>, abandoned: Arc<Mutex<std::collections::HashSet<u64>>>) {
    let mut previews = preview_handler::Sessions::default();
    loop {
        let mut disconnected = false;
        loop {
            match rx.try_recv() {
                Ok(ticket) => {
                    let was_abandoned = abandoned
                        .lock()
                        .is_ok_and(|mut abandoned| abandoned.remove(&ticket.generation));
                    if skip_abandoned(was_abandoned, ticket.job.changes_files()) {
                        // 调用方已超时返回并可能让用户重试。这条任务还没开始跑，
                        // 再执行一次会造成"失败之后又真的落地"（重复复制 / 删除后报错）。
                        // 回复通道随超时一起丢弃，不需要 send。
                        continue;
                    }
                    handle(ticket.job, &mut previews)
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }
        if disconnected || !pump_messages() {
            return;
        }
        // 任务可能在 try_recv 看见空队列之后入队，其唤醒消息会被上面的泵取走。
        // 泵结束再读一次队列，避免忘了处理该任务就进入无限等待。
        if !rx.is_empty() {
            continue;
        }
        // 既没有任务也没有窗口消息：睡到「任务入队（WM_CABIN_WAKE）」或「有窗口消息
        // （含别的线程发来的同步消息）」为止。`QS_ALLINPUT` 包含 `QS_SENDMESSAGE`，
        // 所以同步消息一到就会醒，不会让发送方干等。
        // SAFETY: 没有句柄数组、无限等待；只依赖本线程的消息队列。
        let waited = unsafe {
            MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        // 等待本身失败说明线程状态已经坏了：继续循环只会空转。
        if waited == WAIT_FAILED {
            return;
        }
    }
}

/// 执行一个任务。全部 Shell / COM 调用都发生在这里（Shell 线程上）。
pub(crate) fn handle(job: Job, previews: &mut preview_handler::Sessions) {
    match job {
        Job::InvokeArchiveWizard { items, owner, reply } => {
            let _ = reply.send(archive_wizard::invoke(&items, owner));
        }
        Job::CanExtractArchive { item, reply } => {
            let _ = reply.send(context_menu::can_extract_archive(&item));
        }
        Job::ItemMenuEntries { items, owner, extended, reply } => {
            let _ = reply.send(context_menu::item_menu_entries(&items, owner, extended));
        }
        Job::NetworkMenuEntries { item, owner, one_step, reply } => {
            let _ = reply.send(context_menu::network_menu_entries(&item, owner, one_step));
        }
        Job::BackgroundMenuEntries { folder, owner, reply } => {
            let _ = reply.send(context_menu::background_menu_entries(&folder, owner));
        }
        Job::ResolveArchiveFolder { item, reply } => {
            let _ = reply.send(archive_folder::resolve_archive_folder(&item));
        }
        Job::PreviewHandler(job) => previews.handle(job),
        Job::SharingPermissionCapabilities { items, reply } => {
            let _ = reply.send(Ok(sharing_permissions::capabilities(&items)));
        }
        Job::InvokeSharingPermission { owner, items, command, reply } => {
            let _ = reply.send(sharing_permissions::invoke(owner, &items, command));
        }
        Job::RecipientAvailability { reply } => {
            let _ = reply.send(Ok(recipient::available()));
        }
        Job::ComposeRecipient { recipient, items, reply } => {
            let _ = reply.send(recipient::compose(recipient, &items));
        }
        Job::SendToDrop { target, items, reply } => {
            let _ = reply.send(sendto::drop_selection(&target, &items));
        }
        #[cfg(test)]
        Job::QuerySendToAttachments { items, reply } => {
            let _ = reply.send(sendto::query_attachments(&items));
        }
        Job::PrintSelection { items, execute, reply } => {
            let _ = reply.send(context_menu::print_selection(&items, execute));
        }
        Job::DownloadsStartPath { reply } => {
            let _ = reply.send(Ok(startup::downloads_start_path()));
        }
        Job::PicturesFolder { reply } => {
            let _ = reply.send(
                startup::pictures_folder().ok_or(cabin_core::ports::PortError::NotFound),
            );
        }
        Job::Resolve { target, reply } => {
            let _ = reply.send(com::resolve(&target));
        }
        Job::Enumerate { id, cancel, reply } => {
            let _ = reply.send(com::enumerate(&id, &cancel));
        }
        Job::NetworkDevices { cancel, px, reply } => {
            // 图标也要走唯一 STA。等下一次 Next 返回后再排队取图会让首屏长时间只有占位。
            let mut seen = std::collections::HashSet::new();
            let result = com::enumerate_into(&EntryId::Network, &cancel, |entry| {
                cancel.check()?;
                let bitmap = if seen.insert(entry.icon_key.clone()) {
                    icon::load(&entry.id, px).ok().map(|icon| icon.bitmap)
                } else {
                    None
                };
                reply.send(Ok(Some((entry, bitmap)))).map_err(|_| PortError::Cancelled)
            });
            let _ = reply.send(result.map(|()| None));
        }
        Job::SearchFileContents { roots, recursive, phrase, cancel, reply } => {
            let _ = reply.send(content_search::search(&roots, recursive, &phrase, &cancel));
        }
        Job::InfoTip { item, cancel, reply } => {
            let _ = reply.send(cancel.check().and_then(|()| info_tip::query(&item)));
        }
        Job::Icon { id, px, reply } => {
            let _ = reply.send(icon::load(&id, px));
        }
        Job::IconOverlay { id, reply } => {
            let _ = reply.send(Ok(icon::overlay(&id)));
        }
        Job::FileTypeIcon {
            extension,
            px,
            reply,
        } => {
            let _ = reply.send(icon::load_file_type(&extension, px));
        }
        Job::RegisteredIcon {
            location,
            px,
            reply,
        } => {
            let _ = reply.send(icon::load_registered(&location, px));
        }
        Job::Thumbnail { id, px, reply } => {
            let _ = reply.send(icon::load_thumbnail(&id, px));
        }
        Job::Open { id, reply } => {
            let _ = reply.send(open::launch_virtual(&id));
        }
        Job::PersistVirtualLocation { id, reply } => {
            let _ = reply.send(com::persist_id_list(&id));
        }
        Job::RestoreVirtualLocation { bytes, reply } => {
            let _ = reply.send(Ok(com::restore_id_list(&bytes)));
        }
        Job::PictureCapabilities { id, reply } => {
            let _ = reply.send(Ok(pictures::capabilities(&id)));
        }
        Job::RotatePicture { id, direction, reply } => {
            let _ = reply.send(pictures::rotate(&id, direction));
        }
        Job::PictureSlideshowAvailable { reply } => {
            let _ = reply.send(Ok(slideshow::available()));
        }
        Job::PlayPictureSlideshow { items, reply } => {
            let _ = reply.send(slideshow::invoke(&items));
        }
        Job::MediaCapabilities { id, reply } => {
            let _ = reply.send(Ok(media::capabilities(&id)));
        }
        Job::PlayMedia { items, reply } => {
            let _ = reply.send(media::play(&items));
        }
        Job::EnqueueMedia { items, reply } => {
            let _ = reply.send(media::enqueue(&items));
        }
        Job::TroubleshootCompatibility { items, owner, reply } => {
            let _ = reply.send(open::troubleshoot_compatibility(
                &items,
                owner.unwrap_or(0),
            ));
        }
        Job::MediaServer { target, owner, reply } => {
            let _ = reply.send(media_server::command(&target, owner));
        }
        Job::BurnDisc { items, owner, reply } => {
            let _ = reply.send(burn_disc::selected(&items, owner));
        }
        #[cfg(test)]
        Job::CheckPictureSlideshow { items, reply } => {
            let _ = reply.send(slideshow::check(&items));
        }
        Job::DisplayName { id, reply } => {
            let _ = reply.send(com::display_name_of(&id));
        }
        Job::Parent { id, reply } => {
            let _ = reply.send(com::parent(&id));
        }
        Job::ParsingName { id, reply } => {
            let _ = reply.send(com::parsing_name(&id));
        }
        Job::PathText { ids, reply } => {
            let _ = reply.send(Ok(path_text(&ids)));
        }
        Job::Operate { owner, op, reply } => {
            let _ = reply.send(fileop::perform(owner, &op));
        }
        Job::OperateWithProgress { owner, op, sink, abort, trust_new_destination, reply } => {
            let _ = reply.send(if trust_new_destination {
                fileop::perform_with_progress_trusting_new_destination(owner, &op, sink, abort)
            } else {
                fileop::perform_with_progress(owner, &op, sink, abort)
            });
        }
        Job::RenameBatch { owner, dir, request, reply } => {
            let _ = reply.send(rename_batch::run(owner, &dir, request));
        }
        Job::ClipboardGet { reply } => {
            let _ = reply.send(clipboard::read());
        }
        Job::ClipboardSet { content, reply } => {
            let _ = reply.send(clipboard::write(&content));
        }
        Job::ClipboardClear { sequence, reply } => {
            let _ = reply.send(clipboard::clear(sequence));
        }
        Job::ClipboardTarget { id, reply } => {
            let _ = reply.send(clipboard::can_paste_into(&id));
        }
        Job::PasteVirtual { owner, dest, sequence, reply } => {
            let _ = reply.send(native_paste::paste(owner, &dest, sequence));
        }
        #[cfg(test)]
        Job::TestVirtualPasteView { dest, reply } => {
            let _ = reply.send(native_paste::query_background_menu(&dest));
        }
        #[cfg(test)]
        Job::TestClipboardNamespace { content, reply } => {
            let _ = reply.send(clipboard::test_namespace_selection(&content));
        }
        Job::ClipboardText { text, reply } => {
            let _ = reply.send(clipboard::write_text(&text));
        }
        Job::Properties { id, reply } => {
            let _ = reply.send(props::read(&id));
        }
        Job::EntryProperties { ids, mode, reply } => {
            let _ = reply.send(Ok(props::entry_property_texts(&ids, mode)));
        }
        Job::JumpListVisit(path) => {
            if let Err(error) = jump_list::visit(&path) {
                tracing::debug!(%error, "任务栏最近位置不可用");
            }
        }
        Job::JumpListClear => {
            if let Err(error) = jump_list::clear() {
                tracing::warn!(%error, "未能清除 Cabin 的任务栏最近位置");
            }
        }
        Job::SelectedSharing { id, reply } => {
            let _ = reply.send(details_metadata::selected_sharing(&id));
        }
        Job::BitLockerStatus { id, reply } => {
            let _ = reply.send(props::bitlocker_status(&id));
        }
        Job::ReadDetailsMetadata { path, cancel, reply } => {
            let _ = reply.send(details_metadata::read(&path, &cancel));
        }
        Job::WriteDetailsMetadata { path, original, change, reply } => {
            let _ = reply.send(details_metadata::write(&path, &original, &change));
        }
        Job::QuickAccess { reply } => {
            let _ = reply.send(quick::read());
        }
        Job::FileFavorites { reply } => {
            let _ = reply.send(favorites::read());
        }
        Job::HomeRecommendations { reply } => {
            let _ = reply.send(favorites::read_recommendations());
        }
        Job::SetFileFavorite { owner, path, favorite, reply } => {
            let _ = reply.send(favorites::set(owner, &path, favorite));
        }
        Job::RecentFiles { reply } => {
            let _ = reply.send(Ok(recent::read()));
        }
        Job::ThisPc { reply } => {
            let _ = reply.send(thispc::read());
        }
        Job::WslPlaces { reply } => {
            let _ = reply.send(wsl::read());
        }
        Job::DesktopPlaces { reply } => {
            let _ = reply.send(desktop::read());
        }
        Job::LibraryPlaces { reply } => {
            let _ = reply.send(libraries::read());
        }
        Job::ShellWatchRoots { reply } => {
            let _ = reply.send(Ok(shellnotify::watch_roots()));
        }
        Job::OpenWithApps { id, reply } => {
            let _ = reply.send(openwith::apps(&id));
        }
        Job::OpenWithApp { id, handler, reply } => {
            let _ = reply.send(openwith::invoke(&id, &handler));
        }
        Job::Shortcut {
            items,
            dest,
            reply,
        } => {
            let _ = reply.send(shortcut::create(&items, &dest));
        }
        Job::ShortcutTarget { path, reply } => {
            let _ = reply.send(shortcut::read_file_target(&path));
        }
        Job::ShortcutBatch { items, dest, reply } => {
            let _ = reply.send(shortcut::create_with_history(&items, &dest));
        }
        Job::ShortcutReplay { changes, redo, reply } => {
            let _ = reply.send(Ok(shortcut::replay(&changes, redo)));
        }
        Job::RecycleRestore {
            owner,
            items,
            reply,
        } => {
            let _ = reply.send(recycle::restore(owner, &items));
        }
        Job::RecycleEmpty { reply } => {
            let _ = reply.send(recycle::empty());
        }
        Job::SetHidden {
            items,
            hidden,
            reply,
        } => {
            let _ = reply.send(attrs::set_hidden(&items, hidden));
        }
        Job::SetAttrs {
            items,
            set,
            clear,
            reply,
        } => {
            let _ = reply.send(attrs::set_bits(&items, set, clear));
        }
    }
}

/// 把本线程队列里的窗口消息全部转掉；返回 `false` 表示收到 `WM_QUIT`，该退出了。
///
/// 这里必须「全部转掉」而不是像菜单收尾那样数 64 条：积压里可能有别的线程正等着
/// 返回的同步消息（`SendMessage`），漏一条就把对方卡住。
/// 「复制路径」的文本：能解析出路径的项都保留，解析不出来的跳过。
///
/// 与资源管理器一致：每行一个、双引号包住；虚拟项用 `SIGDN_DESKTOPABSOLUTEPARSING`
/// （压缩包内是 `C:\a.zip\item`，MTP 是命名空间字符串）。
pub(crate) fn path_text(ids: &[EntryId]) -> Option<String> {
    let lines: Vec<String> = ids
        .iter()
        .filter_map(|id| {
            if let Some(path) = id.as_path() {
                return Some(format!("\"{}\"", path.display()));
            }
            com::parsing_name(id)
                .ok()
                .map(|text| format!("\"{text}\""))
        })
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\r\n"))
    }
}

pub(crate) fn pump_messages() -> bool {
    let mut message = MSG::default();
    loop {
        // SAFETY: message 是本函数的局部变量；`PM_REMOVE` 表示取走。
        let has = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) };
        if !has.as_bool() {
            return true;
        }
        if message.message == WM_QUIT {
            return false;
        }
        // SAFETY: message 由 PeekMessageW 填好；Translate / Dispatch 是标准搭配。
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
