use super::*;

impl ExplorerView {
    /// 导航窗格点「图库」：写入历史后渲染聚合页。
    pub(in crate::explorer) fn enter_gallery(&mut self, context: &ComponentContext<Self>) {
        if self.is_gallery() && !self.core.is_searching() {
            self.show_gallery(context);
            return;
        }
        self.remember_departure_state();
        if self.search.is_some() {
            self.clear_search_state();
        }
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.navigate(EntryId::Gallery, tr("图库"));
        }
        // 从别处进来时回到「全部照片」：上次选的集锦可能已经不在集锦列表里。
        self.gallery_selected = None;
        self.show_gallery(context);
        self.schedule_persist_session(context);
    }

    /// 进入图库或切换集锦时清空列表，让占位先显示「正在读取…」。
    pub(in crate::explorer) fn clear_gallery_listing(&mut self) {
        self.core.apply_snapshot(Vec::new());
        self.core.type_ahead_reset();
        self.pending_selection = None;
        self.bump_rows();
    }

    /// 图库里可选的集锦：系统「图片」在首位，其余是用户添加的目录。
    pub(in crate::explorer) fn gallery_collections(&self) -> Vec<(PathBuf, String)> {
        let mut collections = Vec::new();
        if let Some(root) = &self.gallery_root {
            collections.push((root.clone(), tr("图片").to_string()));
        }
        for path in self.gallery_roots.paths() {
            if collections
                .iter()
                .any(|(known, _)| same_folder(known, path))
            {
                continue;
            }
            let label = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_string)
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            collections.push((path.clone(), label));
        }
        collections
    }

    /// 当前集锦的名字（顶部的下拉按钮）。`None` = 全部照片。
    pub(in crate::explorer) fn gallery_selection_label(&self) -> String {
        match &self.gallery_selected {
            None => tr("所有照片").to_string(),
            Some(selected) => self
                .gallery_collections()
                .into_iter()
                .find(|(path, _)| same_folder(path, selected))
                .map(|(_, label)| label)
                .or_else(|| {
                    selected
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| selected.to_string_lossy().into_owned()),
        }
    }

    /// 渲染 / 刷新「图库」聚合页：递归读取「图片」已知文件夹与用户添加的集锦。
    ///
    /// 图库的排序与视图是固定语义（按拍摄日期倒序、大图标）：Cabin 不提供列头 /
    /// 其它视图切换，也不会把别的目录的详细信息视图带进来。原生图库是否提供列头
    /// 尚未实机核对（Win11 26300 及以上），核对前保持现状。离开图库后目标目录会按
    /// 自己的 `folder_view` 重新套用，未记录过的目录沿用当前视图（与 Cabin 其他目录一致）。
    ///
    /// 扫描**分批回传**（见 `gallery_entries_streaming`）：先扫到的照片先显示，
    /// 不再等整棵「图片」树扫完才出第一屏；批次按 `revision` 过滤，切走即作废。
    pub(in crate::explorer) fn show_gallery(&mut self, context: &ComponentContext<Self>) {
        // 旧位置 / 上一轮的照片不属于这次扫描；先清空让占位显示「正在读取…」。
        self.clear_gallery_listing();
        self.prepare_aggregate_page();
        self.cancel_gallery_scan();
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.title = tr("图库").to_string();
            tab.view.mode = ViewMode::LargeIcons;
            tab.view.sort = SortSpec {
                key: SortKey::DateTaken,
                direction: SortDirection::Descending,
                folder_order: FolderOrder::Mixed,
            };
        }
        // 直接从详细信息切进图库时，缓存里的 16px 图标不够大；按大图标边长重取。
        self.icon_px = self.theme.tokens.icon_px(ViewMode::LargeIcons);
        self.icons.clear();
        self.listing_thumbnails.reset();
        self.bump_assets();
        let revision = self.bump_revision();
        self.loading = true;
        self.error = None;
        let cancel = CancelToken::new();
        self.gallery_cancel = cancel.clone();
        let extras = self.gallery_roots.clone();
        let selected = self.gallery_selected.clone();
        let Some(host) = self.shell.clone() else {
            self.loading = false;
            self.error = Some(tr("Shell 线程不可用，无法读取图库").to_string());
            self.bump_rows();
            return;
        };
        let completion = context.completion();
        context.spawn_background(move |_| {
            let pictures = host.pictures_folder();
            let pictures_error = pictures.as_ref().err().map(|error| error.to_string());
            let pictures = pictures.ok();
            // 选中某个集锦时只扫它：原生也只显示该集锦里的照片。
            // 「所有照片」才把「图片」和所有集锦合并。
            let roots: Vec<PathBuf> = match &selected {
                Some(root) => vec![root.clone()],
                None => {
                    let mut roots: Vec<PathBuf> = Vec::new();
                    if let Some(root) = &pictures {
                        roots.push(root.clone());
                    }
                    for extra in extras.paths() {
                        // 手改过的集锦文件可能把「图片」又列了一遍，不必重复扫。
                        if pictures
                            .as_deref()
                            .is_some_and(|root| same_folder(root, extra))
                        {
                            continue;
                        }
                        roots.push(extra.clone());
                    }
                    roots
                }
            };
            // 同一条目可能同时落在「图片」和用户添加的父 / 子集锦里。
            // Windows 路径不区分大小写，用折叠后的路径跨批次去重。
            let mut seen: HashSet<String> = HashSet::new();
            let mut failed = 0usize;
            let mut sent = false;
            for root in &roots {
                let mut emit = |found: Vec<Entry>| -> bool {
                    let batch: Vec<Entry> = found
                        .into_iter()
                        .filter(|entry| {
                            let Some(path) = entry.id.as_path() else {
                                return false;
                            };
                            seen.insert(path.to_string_lossy().to_lowercase())
                        })
                        .collect();
                    if batch.is_empty() {
                        return true;
                    }
                    sent = true;
                    completion.clone().complete(Msg::GalleryLoaded {
                        revision,
                        result: Ok(GalleryScan {
                            pictures: pictures.clone(),
                            entries: batch,
                            failed: 0,
                            partial: true,
                        }),
                    })
                };
                match cabin_fs_win::gallery_entries_streaming(
                    root,
                    &cancel,
                    GALLERY_BATCH,
                    &mut emit,
                ) {
                    Ok(()) => {}
                    // 取消是用户意图，结果会被 revision 丢弃，不必报错给用户看。
                    Err(error) if error.is_cancelled() => {
                        return Msg::GalleryLoaded {
                            revision,
                            result: Err(tr("图库扫描已取消").to_string()),
                        };
                    }
                    Err(_) => failed += 1,
                }
            }
            let result = if roots.is_empty() {
                let reason = pictures_error
                    .unwrap_or_else(|| tr("找不到「图片」文件夹，也没有添加集锦").to_string());
                Err(tr_args("无法读取图库：{error}", &[("error", &reason)]))
            } else if failed == roots.len() && !sent {
                Err(tr("无法读取图库中的任何文件夹").to_string())
            } else {
                Ok(GalleryScan {
                    pictures,
                    entries: Vec::new(),
                    failed,
                    partial: false,
                })
            };
            Msg::GalleryLoaded { revision, result }
        });
    }

    /// 一批扫描结果回来。按 revision / 当前位置 / 搜索态三重过滤，旧结果直接丢。
    ///
    /// `partial = true` 只追加条目并保持加载态；最终回执才结束加载、提示失败目录，
    /// 并应用历史带回的待选项目。
    pub(in crate::explorer) fn accept_gallery_loaded(
        &mut self,
        revision: u64,
        result: Result<GalleryScan, String>,
        context: &ComponentContext<Self>,
    ) {
        if revision != self.revision || !self.is_gallery() || self.core.is_searching() {
            return;
        }
        match result {
            Ok(scan) if scan.partial => {
                // 「图片」可能系统没给出；有值时尽早让顶部集锦列表完整。
                self.gallery_root = scan.pictures;
                if !scan.entries.is_empty() {
                    self.core.append_snapshot(scan.entries);
                    self.bump_rows();
                    // 拍摄日期决定排序与月份分组，批次到了就补读。
                    self.schedule_property_scan(context);
                }
            }
            Ok(scan) => {
                self.loading = false;
                self.gallery_root = scan.pictures;
                self.displayed_location = Some(EntryId::Gallery);
                self.error = None;
                if scan.failed > 0 {
                    self.notice = Some(tr_args("有 {count} 个集锦无法读取，已跳过", &[("count", &scan.failed.to_string())]));
                }
                if !scan.entries.is_empty() {
                    self.core.append_snapshot(scan.entries);
                }
                self.select_pending_listing_entries();
                self.bump_rows();
                self.schedule_property_scan(context);
            }
            Err(error) => {
                self.loading = false;
                self.gallery_root = None;
                self.pending_selection = None;
                self.error = Some(error);
                self.core.apply_snapshot(Vec::new());
                self.bump_rows();
            }
        }
    }

    /// 打开「管理集锦」对话框。草稿在点「完成」前不落盘。
    pub(in crate::explorer) fn open_gallery_manager(&mut self) {
        self.dialog = Some(DialogState {
            kind: DialogKind::Gallery {
                draft: self.gallery_roots.clone(),
            },
            draft: String::new(),
        });
    }

    /// 系统文件夹选择器回来：只把路径加进对话框草稿。
    pub(in crate::explorer) fn add_gallery_folder(&mut self, result: Result<Option<PathBuf>, String>) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let DialogKind::Gallery { draft } = &mut dialog.kind else {
            return;
        };
        match result {
            Ok(Some(path)) => {
                let duplicate = draft.contains(&path)
                    || self
                        .gallery_root
                        .as_deref()
                        .is_some_and(|pictures| same_folder(pictures, &path));
                if duplicate {
                    self.notice = Some(tr("这个文件夹已经在集锦里").to_string());
                } else if !draft.add(path) {
                    self.notice = Some(tr_args(
                        "集锦最多添加 {max} 个文件夹",
                        &[("max", &cabin_core::gallery::MAX_COLLECTIONS.to_string())],
                    ));
                }
            }
            Ok(None) => {}
            Err(error) => self.notice = Some(tr_args("打开文件夹选择器失败：{error}", &[("error", &error.to_string())])),
        }
    }

    pub(in crate::explorer) fn remove_gallery_folder(&mut self, index: usize) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let DialogKind::Gallery { draft } = &mut dialog.kind else {
            return;
        };
        let Some(path) = draft.paths().get(index).cloned() else {
            return;
        };
        draft.remove(&path);
    }

    /// 作废在途的图库扫描。离开图库、切标签或重新扫描前调用。
    pub(in crate::explorer) fn cancel_gallery_scan(&mut self) {
        self.gallery_cancel.cancel();
        self.gallery_cancel = CancelToken::new();
    }

    pub(in crate::explorer) fn enter_this_pc(&mut self, context: &ComponentContext<Self>) {
        // 「此电脑」也会写入后退历史：先记住离开目录时的视口与选区。
        // 必须在退出搜索之前记：搜索命中的选区不属于当前目录。
        self.remember_departure_state();
        if self.search.is_some() {
            self.clear_search_state();
        }
        if let Some(tab) = self.core.tabs.active_mut() {
            tab.navigate(EntryId::ThisPc, tr("此电脑"));
        }
        self.show_this_pc(context);
        self.schedule_persist_session(context);
    }
    /// 渲染 / 刷新「此电脑」聚合页。内容不是目录枚举结果，因此不启动目录监听。
    pub(in crate::explorer) fn show_this_pc(&mut self, context: &ComponentContext<Self>) {
        self.prepare_aggregate_page();
        // 这一页没有文件系统路径，但地址栏仍要留一段「此电脑」和它右侧的箭头：
        // 原生在这一页也能展开子项。`prepare_aggregate_page` 刚清空过面包屑，放在它后面。
        self.virtual_crumbs = vec![(tr("此电脑").to_string(), EntryId::ThisPc)];
        self.drives = drives();
        self.load_this_pc_places(context);
        self.load_this_pc_icons(context);
    }
}
