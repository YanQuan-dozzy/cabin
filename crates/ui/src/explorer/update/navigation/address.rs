use super::*;

impl ExplorerView {
    /// 地址栏编辑态草稿：本地目录用文件路径，虚拟位置用 Shell 的解析路径。
    ///
    /// 某些命名空间（个别 MTP 设备）拿不到解析路径，此时草稿为空——按 `Ctrl+L` 后
    /// 直接打字仍然是"重新输入一个地址"，不会把标题当成路径提交。
    pub(in crate::explorer) fn address_edit_text(
        path: Option<&Path>,
        virtual_address: Option<&str>,
    ) -> String {
        match path {
            Some(path) => path.to_string_lossy().into_owned(),
            None => virtual_address.unwrap_or_default().to_string(),
        }
    }
    pub(in crate::explorer) fn begin_address_edit(&mut self, context: &ComponentContext<Self>) {
        self.menu = None;
        self.address_editing = true;
        self.clear_address_suggestions();
        self.address_inline = None;
        self.address_inline_suppressed = false;
        let path = self.current_path();
        self.address_draft =
            Self::address_edit_text(path.as_deref(), self.virtual_address.as_deref());
        self.notice = None;
        self.queue_address_focus(context, 0);
    }

    pub(super) fn open_crumb_folders(
        &mut self,
        parent: EntryId,
        branch: Option<EntryId>,
        context: &ComponentContext<Self>,
    ) {
        if self.address_editing || self.core.is_searching() {
            return;
        }
        let (left, bottom) = self.address_suggestion_anchor();
        let address_height = self.theme.tokens.address_box_height;
        // 鼠标点开时贴住路径段，键盘弹出且鼠标不在地址栏时贴住地址框左端。
        let x = cursor_client_dip(self.hwnd)
            .filter(|&(x, y)| x >= left && (bottom - address_height..bottom).contains(&y))
            .map_or(left, |(x, _)| x);
        // 「此电脑」是命名空间节点，没有可枚举的 PIDL（`pidl_bytes` 对它返回 `Unsupported`），
        // 交给 Shell 枚举只会得到「尚未实现」。它的子项就是导航窗格 / 此电脑页用的同一份
        // 清单（Shell 命名空间的真实枚举），这里直接取缓存，也和原生一样列出已知文件夹 + 驱动器。
        if parent == EntryId::ThisPc {
            let folder_glyph = self.theme.glyph(IconRef::Folder);
            // 被隐藏的云存储入口不出现在下拉里；地址栏仍可直接输入路径打开。
            let places: Vec<ThisPcPlace> = self
                .this_pc_visible_places()
                .cloned()
                .collect();
            let extra: Vec<(String, EntryId)> = self
                .drives
                .iter()
                .filter(|drive| !self.cloud_hidden(drive.cloud))
                .map(|drive| {
                    (
                        drive.display_name(),
                        EntryId::from_path(Arc::from(drive.path.as_path())),
                    )
                })
                .collect();
            let rows = this_pc_crumb_rows(
                &places,
                &extra,
                branch.as_ref(),
                folder_glyph,
            );
            self.open_crumb_dropdown((x, bottom), rows);
            // 启动时那次枚举失败过（Shell 还没就绪、外接盘刚挂上）时清单是空的：
            // 下次打开菜单前补一次，别让用户永远只看到本地枚举出来的盘符。
            if self.this_pc_places.is_empty() {
                self.load_this_pc_places(context);
            }
            return;
        }
        let token = Arc::new(());
        let request = Arc::clone(&token);
        let cancel = CancelToken::new();
        let worker_cancel = cancel.clone();
        let shell = self.shell.clone();
        let show_hidden = self.core.settings.show_hidden;
        let show_system = self.core.settings.show_system;
        let task = context.spawn_background(move |_| Msg::CrumbFoldersRead {
            request,
            branch,
            entries: load_crumb_folders(
                &parent,
                shell.as_ref(),
                &worker_cancel,
                show_hidden,
                show_system,
            ),
        });
        self.menu = Some(OpenMenu::loading_crumbs((x, bottom), token, cancel, task));
    }

    pub(super) fn finish_crumb_folders(
        &mut self,
        request: &Arc<()>,
        branch: Option<&EntryId>,
        result: PortResult<Vec<Entry>>,
    ) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let folder_glyph = self.theme.glyph(IconRef::Folder);
        let network_glyph = self.theme.glyph(IconRef::Network);
        let rows = match result {
            Ok(entries) if entries.is_empty() => vec![MenuRow::status("没有可显示的子文件夹")],
            Ok(entries) => {
                let checked = branch.and_then(|id| crumb_branch_index(&entries, id));
                entries.into_iter().enumerate().map(|(index, entry)| {
                    let label = entry.name().to_string();
                    MenuRow::item(label, MenuCommand::OpenCrumbFolder(entry.navigation_target()))
                        .glyph(if entry.network.is_some() { network_glyph } else { folder_glyph })
                        .checked(checked == Some(index))
                }).collect()
            }
            Err(error) => vec![MenuRow::status(tr_args(
                "读取子文件夹失败：{error}",
                &[("error", &error.to_string())],
            ))],
        };
        menu.set_crumbs(request, rows);
    }
    /// 等编辑框进入可视树后再请求焦点。
    ///
    /// 元素引用在绑定之前入队会直接失败，所以失败就重排一次定时器（上限见调用处）；
    /// 编辑态已经结束（回车 / Esc / 失焦）时不再打扰焦点。
    pub(in crate::explorer) fn focus_address_editor(&mut self, attempt: u8, context: &ComponentContext<Self>) {
        const MAX_ATTEMPTS: u8 = 10;
        if !self.address_editing {
            self.address_focus_timer = None;
            return;
        }
        if self.address_editor.request_focus() {
            // 原生进编辑态时整条路径是选中的：直接打字就是替换，不会插在中间。
            // 排在 focus 之后，同一个队列里按顺序执行。
            let _ = self.address_editor.request_select_all();
            self.address_focus_timer = None;
        } else if attempt < MAX_ATTEMPTS {
            self.queue_address_focus(context, attempt + 1);
        } else {
            // 拿不到焦点不是错误：用户点一下输入框即可，状态栏不该为此报错。
            tracing::debug!("地址栏编辑框未能在重试上限内获得焦点");
            self.address_focus_timer = None;
        }
    }
    pub(in crate::explorer) fn queue_address_focus(&mut self, context: &ComponentContext<Self>, attempt: u8) {
        self.address_focus_timer = Some(context.set_timeout(
            std::time::Duration::from_millis(10),
            Msg::FocusAddressEditor { attempt },
        ));
    }

    /// 同一父目录的敲键只重新筛选名称，目录变化后才启动新的后台枚举。
    ///
    /// 顺便刷新输入框里的内联补全：候选变了，预览的完整路径也要跟着变。
    pub(in crate::explorer) fn request_address_suggestions(
        &mut self,
        context: &ComponentContext<Self>,
    ) {
        self.refresh_address_suggestions(context);
        // 重新筛选后 Tab 默认接受第一项，不能还停在上一批候选的末尾。
        if !self.address_suggestions.is_empty() {
            let _ = self.address_suggestion_rows.request_item_into_view(0);
        }
        self.update_address_inline(context);
    }

    /// 输入框里应当显示的文本：有内联补全时是补全后的完整路径。
    pub(in crate::explorer) fn address_display(&self) -> &str {
        self.address_inline
            .as_ref()
            .map_or(self.address_draft.as_str(), |inline| inline.text.as_str())
    }

    /// 按当前草稿与候选重算内联补全，变了才重新选中后缀。
    pub(super) fn update_address_inline(&mut self, context: &ComponentContext<Self>) {
        if !self.address_editing || self.address_inline_suppressed {
            self.address_inline = None;
            return;
        }
        let Some(inline) =
            cabin_fs_win::inline_completion(&self.address_draft, &self.address_suggestions)
        else {
            self.address_inline = None;
            return;
        };
        if self.address_inline.as_ref() == Some(&inline) {
            return;
        }
        self.address_inline = Some(inline);
        self.queue_address_inline_select(context);
    }

    pub(super) fn queue_address_inline_select(&mut self, context: &ComponentContext<Self>) {
        self.address_inline_timer = Some(context.set_timeout(
            std::time::Duration::from_millis(10),
            Msg::AddressInlineSelect { attempt: 0 },
        ));
    }

    /// 选中内联补全的后缀。
    ///
    /// 与光标定位同一个原因用短定时器重试：输入框的文本是状态驱动的，改完
    /// `address_inline` 要等下一次渲染才写进 `.text()`，立刻设选区会落在旧文本上。
    pub(super) fn focus_address_inline(&mut self, attempt: u8, context: &ComponentContext<Self>) {
        const MAX_ATTEMPTS: u8 = 10;
        let Some(inline) = &self.address_inline else {
            self.address_inline_timer = None;
            return;
        };
        let start = self.address_draft.encode_utf16().count() as u32;
        if self.address_editor.request_select_range(start, inline.suffix) {
            self.address_inline_timer = None;
        } else if attempt < MAX_ATTEMPTS {
            self.address_inline_timer = Some(context.set_timeout(
                std::time::Duration::from_millis(10),
                Msg::AddressInlineSelect {
                    attempt: attempt + 1,
                },
            ));
        } else {
            // 拿不到输入框不是错误：用户继续打字时字符会插在末尾，回车仍按草稿解析。
            tracing::debug!("地址栏内联补全未能在重试上限内选中");
            self.address_inline_timer = None;
        }
    }

    pub(super) fn refresh_address_suggestions(
        &mut self,
        context: &ComponentContext<Self>,
    ) {
        if !self.address_editing {
            return;
        }
        self.address_suggest_index = None;
        let Some((parent, prefix)) = cabin_fs_win::split_completion(&self.address_draft) else {
            self.clear_address_suggestions();
            return;
        };
        // UNC 的服务器 / 共享层走 WNet 枚举；同一层换前缀只过滤缓存。
        if cabin_shell_win::unc_level(&parent, &prefix).is_some() {
            match &self.address_suggest_source {
                AddressSuggestionSource::Network {
                    parent: cached,
                    entries,
                } if cached == &parent => {
                    self.address_suggestions =
                        filter_network_suggestions(entries, &prefix, ADDRESS_SUGGEST_LIMIT);
                    return;
                }
                AddressSuggestionSource::Loading {
                    parent: pending,
                    task,
                    ..
                } if pending == &parent && !task.is_rejected() => return,
                _ => {}
            }
            self.start_address_suggestions(parent, prefix, context);
            return;
        }
        match &self.address_suggest_source {
            AddressSuggestionSource::Ready(snapshot) if snapshot.parent() == parent.as_str() => {
                self.address_suggestions = snapshot.complete(&prefix, ADDRESS_SUGGEST_LIMIT);
                return;
            }
            AddressSuggestionSource::Loading { parent: pending, task, .. }
                if pending == &parent && !task.is_rejected() =>
            {
                return;
            }
            _ => {}
        }
        self.start_address_suggestions(parent, prefix, context);
    }

    pub(super) fn start_address_suggestions(
        &mut self,
        parent: String,
        prefix: String,
        context: &ComponentContext<Self>,
    ) {
        self.clear_address_suggestions();
        let token = self.address_suggest_token;
        let cancel = CancelToken::new();
        let task = match cabin_shell_win::unc_level(&parent, &prefix) {
            Some(level) => {
                let scan_parent = parent.clone();
                let network_cancel = cancel.clone();
                context.spawn_background(move |_| Msg::NetworkSuggestions {
                    token,
                    parent: scan_parent,
                    entries: network_suggestion_entries(&level, &network_cancel),
                })
            }
            None => {
                let scan_parent = parent.clone();
                let scan_cancel = cancel.clone();
                context.spawn_background(move |_| {
                    let scan = cabin_fs_win::CompletionSnapshot::scan(
                        scan_parent,
                        &prefix,
                        ADDRESS_SUGGEST_LIMIT,
                        &scan_cancel,
                    );
                    Msg::AddressSuggestions {
                        token,
                        prefix,
                        scan,
                    }
                })
            }
        };
        self.address_suggest_source = AddressSuggestionSource::Loading { parent, cancel, task };
    }

    pub(super) fn refresh_watched_address_suggestions(&mut self, context: &ComponentContext<Self>) {
        if !self.address_editing
            || matches!(self.address_suggest_source, AddressSuggestionSource::Empty)
        {
            return;
        }
        let Some((parent, prefix)) = cabin_fs_win::split_completion(&self.address_draft) else {
            return;
        };
        let Some(watched) = self.current_path() else {
            return;
        };
        if same_completion_parent(&watched, Path::new(&parent)) {
            self.start_address_suggestions(parent, prefix, context);
        }
    }

    pub(super) fn apply_address_suggestions(
        &mut self,
        token: u64,
        scanned_prefix: String,
        scan: cabin_fs_win::CompletionScan,
        context: &ComponentContext<Self>,
    ) {
        if token != self.address_suggest_token || !self.address_editing {
            return;
        }
        let Some((_, current_prefix)) = cabin_fs_win::split_completion(&self.address_draft) else {
            return;
        };
        match scan {
            cabin_fs_win::CompletionScan::Snapshot(snapshot) => {
                self.address_suggestions = snapshot.complete(&current_prefix, ADDRESS_SUGGEST_LIMIT);
                self.address_suggest_source = AddressSuggestionSource::Ready(snapshot);
            }
            cabin_fs_win::CompletionScan::Prefix(items) => {
                self.address_suggest_source = AddressSuggestionSource::Prefix;
                if current_prefix == scanned_prefix {
                    self.address_suggestions = items;
                } else {
                    // 超大目录只保留了发起枚举时的匹配项，现在补一次最新前缀。
                    self.request_address_suggestions(context);
                    return;
                }
            }
        }
        self.update_address_inline(context);
    }

    /// 网络补全回执：缓存这一层的名字，并按当前草稿前缀过滤。
    pub(super) fn apply_network_suggestions(
        &mut self,
        token: u64,
        parent: String,
        entries: Vec<cabin_fs_win::PathCompletion>,
        context: &ComponentContext<Self>,
    ) {
        if token != self.address_suggest_token || !self.address_editing {
            return;
        }
        let Some((_, prefix)) = cabin_fs_win::split_completion(&self.address_draft) else {
            return;
        };
        self.address_suggestions =
            filter_network_suggestions(&entries, &prefix, ADDRESS_SUGGEST_LIMIT);
        self.address_suggest_source = AddressSuggestionSource::Network { parent, entries };
        self.update_address_inline(context);
    }

    /// 收起补全下拉，并让在飞的请求作废。
    ///
    /// 内联补全也一起收：没有候选就没有可预览的完整路径。
    pub(in crate::explorer) fn clear_address_suggestions(&mut self) {
        if let AddressSuggestionSource::Loading { cancel, task, .. } = &self.address_suggest_source {
            cancel.cancel();
            task.cancel();
        }
        self.address_suggest_source = AddressSuggestionSource::Empty;
        self.address_suggest_token = self.address_suggest_token.wrapping_add(1);
        self.address_suggestions.clear();
        self.address_suggest_index = None;
        self.address_inline = None;
    }

    /// 键盘在候选里上下移动：从"没有高亮"开始时，向下选第一项、向上选最后一项。
    ///
    /// 高亮换了就收回内联预览：框里继续显示第一条补全、回车却认高亮那一条，会自相矛盾。
    pub(super) fn step_address_suggestion(&mut self, step: i32) {
        self.address_suggest_index =
            step_suggestion(self.address_suggest_index, step, self.address_suggestions.len());
        if let Some(index) = self.address_suggest_index {
            let _ = self.address_suggestion_rows.request_item_into_view(index);
        }
        self.address_inline = None;
    }

    /// `Tab`：把下一个候选填进草稿，保持编辑态并把光标放到末尾。
    ///
    /// 目录补上尾部反斜杠，下一次 `Tab` 就能接着补下一级（与原生手感和一致）。
    pub(super) fn accept_address_suggestion(&mut self, context: &ComponentContext<Self>) {
        if self.address_suggestions.is_empty() {
            return;
        }
        let index = self
            .address_suggest_index
            .unwrap_or(0)
            .min(self.address_suggestions.len() - 1);
        let entry = self.address_suggestions[index].clone();
        // 只有盘符时 `Tab` 先补成盘根（原生行为），否则按候选补全。
        self.address_inline = None;
        self.address_draft =
            cabin_fs_win::completed_draft(&self.address_draft, &entry.path, entry.is_dir);
        self.request_address_suggestions(context);
        self.queue_address_caret(context, 0);
    }

    /// 打开一个 Shell 命名空间（库 / 网络）：解析成 PIDL 后按虚拟位置加载。
    pub(in crate::explorer) fn open_namespace(
        &mut self,
        namespace: String,
        context: &ComponentContext<Self>,
    ) {
        // 已知的网络根不必等待上一轮设备枚举完成才能切页。
        if namespace == NETWORK_NAMESPACE {
            self.open_location(EntryId::Network, context);
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法打开该位置").to_string());
            return;
        };
        context.spawn_background(move |_| match host.resolve(&namespace) {
            Ok(id) => Msg::OpenLocation(id),
            Err(error) => Msg::Notice(tr_args(
                "打开 {namespace} 失败：{error}",
                &[("namespace", &namespace), ("error", &error.to_string())],
            )),
        });
    }

    /// 打开「网络」：地址栏 `\\` 与服务器页「向上」共用，和导航窗格那一行同一个入口。
    pub(in crate::explorer) fn open_network_place(&mut self, context: &ComponentContext<Self>) {
        self.open_namespace(NETWORK_NAMESPACE.to_string(), context);
    }

    /// 选中一条候选：目录直接导航，文件跳到所在目录并选中它。
    pub(in crate::explorer) fn choose_address_suggestion(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        context: &ComponentContext<Self>,
    ) {
        self.address_editing = false;
        self.clear_address_suggestions();
        if is_dir {
            self.navigate(path, context);
        } else {
            self.reveal_path(path, context);
        }
    }

    pub(super) fn queue_address_caret(&mut self, context: &ComponentContext<Self>, attempt: u8) {
        self.address_caret_timer = Some(context.set_timeout(
            std::time::Duration::from_millis(10),
            Msg::AddressCaretToEnd { attempt },
        ));
    }

    /// 把光标放到草稿末尾。
    ///
    /// `TextBox` 的文本是状态驱动的：改完 `address_draft` 要等下一次渲染把 `.text()` 写进去，
    /// 立刻设选区会落在旧文本上。所以和聚焦一样用短定时器重试（上限 10 次）。
    pub(super) fn focus_address_caret(&mut self, attempt: u8, context: &ComponentContext<Self>) {
        const MAX_ATTEMPTS: u8 = 10;
        if !self.address_editing {
            self.address_caret_timer = None;
            return;
        }
        let caret = self.address_display().encode_utf16().count() as u32;
        if self.address_editor.request_select_range(caret, 0) {
            self.address_caret_timer = None;
        } else if attempt < MAX_ATTEMPTS {
            self.queue_address_caret(context, attempt + 1);
        } else {
            self.address_caret_timer = None;
        }
    }
    /// 地址栏回车：本地目录进入浏览，本地文件按默认程序打开，`shell:` 这类交给 Shell 解析。
    ///
    /// 相对路径按当前目录展开；`C:` 补成 `C:\`（与 Explorer 一致）。文件 / 目录的探测
    /// 放到后台线程：UI 线程不碰磁盘，网络路径也不会把窗口卡住。
    pub(in crate::explorer) fn submit_address(&mut self, context: &ComponentContext<Self>) {
        if !self.address_editing {
            return;
        }
        // 补全下拉里有键盘高亮时，回车先认它（与原生一致），否则才解析草稿。
        if let Some(entry) = self
            .address_suggest_index
            .and_then(|index| self.address_suggestions.get(index).cloned())
        {
            self.choose_address_suggestion(entry.path, entry.is_dir, context);
            return;
        }
        // 回车认输入框里显示的内容：有内联补全时那就是补全后的完整路径
        // （与系统「运行」对话框一致，选中后缀不等于放弃它）。
        let text = self.address_display().trim().to_string();
        self.address_inline = None;
        if let Some(server) = cabin_shell_win::unc_server_root(&text) {
            // 服务器根在 Shell 里是可枚举的命名空间（共享列表），按目录导航。
            self.navigate(PathBuf::from(format!(r"\\{server}")), context);
            return;
        }
        if text == r"\\" || text == "//" {
            // 原生把 `\\` 当作「网络」：打开 Shell 网络命名空间，那里列出域 / 服务器。
            self.address_editing = false;
            self.clear_address_suggestions();
            self.open_network_place(context);
            return;
        }
        self.address_editing = false;
        self.clear_address_suggestions();
        if text.is_empty() {
            return;
        }
        if is_home_address(&text) {
            self.open_location(EntryId::Home, context);
            return;
        }

        let Some(mut path) = breadcrumb::parse_input(&text) else {
            // 带 scheme 的输入（shell:、库、网络位置）只能问 Shell。
            let Some(host) = self.shell.clone() else {
                self.notice = Some(tr("Shell 线程不可用，无法解析该地址").to_string());
                return;
            };
            context.spawn_background(move |_| {
                Msg::AddressResolved(host.resolve(&text).map_err(|error| error.to_string()))
            });
            return;
        };

        if path.is_relative() {
            if let Some(current) = self.current_path() {
                path = current.join(path);
            }
        }
        // `C:` 是「C 盘的当前目录」，Explorer 也会补成盘根。
        if path.to_string_lossy().len() == 2 && path.to_string_lossy().ends_with(':') {
            path.push("\\");
        }
        // 压缩包按目录进入（与双击条目一致），不走"打开文件"的默认程序。
        if address_local_route(&path) == AddressLocalRoute::BrowseArchive {
            self.navigate(path, context);
            return;
        }
        // 原生地址栏接受文件路径：回车按默认程序打开文件。类型探测放到后台，
        // 网络路径的元数据查询不会卡住 UI。
        //
        // 探测失败时不要直接报"找不到目录"：原生把地址栏里的非路径输入当程序名，
        // 在当前目录里启动（`cmd`、`notepad` 都是这么用的）。
        let probe = path;
        let command = text;
        let working_dir = self.current_path();
        context.spawn_background(move |_| match std::fs::metadata(&probe) {
            Ok(meta) => Msg::AddressPathClassified {
                path: probe,
                is_dir: meta.is_dir(),
            },
            Err(_) => {
                // 只有"裸名字"（可带参数）才当程序：带分隔符或盘符的输入是用户写错的路径，
                // 沿用旧的目录加载错误，不要拿一个不存在的路径去启动程序。
                let bare_name = cabin_core::cli::split_bare_command(&command).is_some();
                match working_dir.filter(|_| bare_name) {
                    Some(dir) => Msg::AddressCommandLaunched {
                        command: command.clone(),
                        error: cabin_shell_win::launch_command(&command, &dir)
                            .err()
                            .map(|error| error.to_string()),
                    },
                    // 虚拟位置没有可用的工作目录：沿用"当目录加载"的旧行为，
                    // 让加载链路给出该位置的错误提示。
                    None => Msg::AddressPathClassified {
                        path: probe,
                        is_dir: true,
                    },
                }
            }
        });
    }

}
