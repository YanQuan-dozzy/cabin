//! 设置：主题、设置页、快捷键、窗口位置与会话。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use super::super::*;

impl ExplorerView {
    pub(in crate::explorer) fn update_settings(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::PersistPlacement => {
                self.placement_timer = None;
                // 位置同时属于"设置文件的最近矩形"和"本窗口的会话条目"：前者是会话文件被丢弃
                // 时的兜底，后者保证多窗口各恢复各的位置。
                self.persist_settings();
                self.persist_session();
            }
            Msg::FlushSession => {
                self.session_timer = None;
                crate::session_book::flush();
                // 导航期间「历史记录」只在内存里加了条目：跟着这次节拍一起落盘，
                // 不为每一次进目录单独写一遍 settings.txt。
                self.persist_settings();
            }
            Msg::SystemScheme(dark) => self.on_system_scheme(dark),
            Msg::SystemThemeChanged => self.on_system_theme_changed(),
            Msg::OpenSettings => self.open_settings(false, context),
            // 原生组件：系统自己的「文件夹选项」。和「文件 → 更改文件夹和搜索选项」同一条
            // 通路，同样放后台线程（`ShellExecuteW` 可能等对端响应）。
            Msg::OpenFolderOptions => {
                context.spawn_background(|_| {
                    Msg::BackstageResult(open_folder_options().map_err(|error| error.to_string()))
                });
            }
            Msg::SettingsSet(field) => self.edit_settings(field),
            Msg::ThumbCacheCleared { removed } => {
                self.notice = Some(tr_args(
                    "已清空缩略图缓存（{count} 个文件）",
                    &[("count", &removed.to_string())],
                ));
            }
            Msg::Backstage(open) => {
                self.backstage = open;
                self.backstage_hover = None;
            }
            Msg::BackstageHover { key, inside } => {
                if inside {
                    self.backstage_hover = Some(key);
                } else if self.backstage_hover == Some(key) {
                    self.backstage_hover = None;
                }
            }
            Msg::BackstageCommand(command) => self.run_backstage_command(command, context),
            Msg::BackstageResult(Ok(())) => {}
            Msg::BackstageResult(Err(error)) => {
                self.notice = Some(tr_args("启动外部程序失败：{error}", &[("error", &error.to_string())]));
            }
            Msg::Shortcuts => self.begin_shortcuts(),
            // 命令区右上角的「?」：打开 Windows 帮助（与「文件 → 帮助」同一入口）。
            // 帮助页走 ShellExecute，可能等浏览器 / 对端响应，放后台线程。
            Msg::OpenHelp => {
                context.spawn_background(|_| {
                    Msg::BackstageResult(open_windows_help().map_err(|error| error.to_string()))
                });
            }
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_settings 收到不属于本域的消息"),
        }
    }
    /// 把当前视图 / 排序 / 预览开关 / 列宽写回设置文件。
    /// 采样窗口位置 / 大小；真的变了才更新内存，并延迟落盘。
    ///
    /// 拖动 / 缩放会连续触发，每次写盘既慢又伤盘；这里只记内存，停手 500ms 后由
    /// `Msg::PersistPlacement` 写一次。纯移动不触发 `Resized`，由两秒的盘符轮询兜住。
    pub(in crate::explorer) fn remember_placement(&mut self, context: &ComponentContext<Self>) {
        if self.hwnd == 0 {
            return;
        }
        // 全屏时窗口矩形就是显示器矩形。把它当成"上一次的窗口位置"存下来，
        // 下次启动会得到一个和屏幕一样大的普通窗口（原生不会记住全屏尺寸）。
        // 退出全屏时 `Resized` 会再进一次这里，恢复后的矩形照常落盘。
        if self.fullscreen {
            return;
        }
        let Some(current) = cabin_shell_win::window_placement(self.hwnd) else {
            return;
        };
        if self.placement_snapshot == Some(current) {
            return;
        }
        self.placement_snapshot = Some(current);
        self.placement = Some(current);
        self.core.settings.window = Some(current);
        if self.placement_timer.is_none() {
            self.placement_timer = Some(context.set_timeout(
                PLACEMENT_PERSIST_DELAY,
                Msg::PersistPlacement,
            ));
        }
    }
    pub(in crate::explorer) fn persist_settings(&self) {
        let mut settings = self.core.settings.clone();
        // 回收站的列集合只属于那个位置：落盘时写进入前的全局列，重启 / 新窗口的普通目录
        // 才不会带着「原位置 / 删除日期」。回收站自己的列已按合成键记进 `folder_views`。
        settings.column_set = self.general_columns.clone();
        if self.recycle_columns.is_some() {
            // 在回收站里直接关窗口时也要把它的列记住，否则这次的调整会随进程消失。
            settings.folder_views.remember(
                super::layout::RECYCLE_VIEW_KEY,
                FolderView {
                    mode: self.core.view_mode(),
                    sort: self.core.sort_spec(),
                    group: self.core.settings.group_by,
                    columns: self.core.settings.columns,
                    column_set: Some(self.core.settings.column_set.clone()),
                },
            );
            // 回收站里的视图与排序同理：它们属于那个位置，不更新全局默认值。
        } else if !self.core.is_network() && !self.is_gallery() {
            // 图库的排序是固定语义（拍摄日期倒序），属于那个聚合页，不能当成
            // 新目录的默认排序写回设置。
            settings.default_view = self.core.view_mode();
            settings.default_sort = self.core.sort_spec();
        }
        // 这里不再用 `settings.default_sort.folder_order` 反写 `settings.folder_order`：
        // 文件夹与文件的排列顺序是全局开关，`default_sort` 里的同名字段只是副本。
        settings.preview_pane = self.preview.visible;
        settings.recent_files = self.cabin_recent_history();
        save_settings(&settings);
        let snapshot = self.session_snapshot();
        crate::session_book::persist_tab_views(self.session_slot, snapshot);
    }
    /// 把当前标签条写进**本窗口**的会话槽位，并立刻落盘。
    ///
    /// 保存本地标签、对齐后的活动下标和每个标签的视图。
    ///
    /// 用在不频繁、且"必须马上落盘"的时机：开 / 关 / 切 / 重排标签、关窗口前。
    /// 导航走 [`Self::schedule_persist_session`]。
    pub(in crate::explorer) fn persist_session(&self) {
        let snapshot = self.session_snapshot();
        crate::session_book::persist(self.session_slot, snapshot);
    }
    /// 导航后更新会话：内存立刻更新，磁盘按节拍写一次。
    ///
    /// 关窗口走 `session_book::window_closed`，它读的是内存里的快照——所以"最后一次
    /// 导航"不会因为还没到落盘节拍而丢，只是省掉了连续导航中间的几次写盘。
    pub(in crate::explorer) fn schedule_persist_session(&mut self, context: &ComponentContext<Self>) {
        let snapshot = self.session_snapshot();
        crate::session_book::remember(self.session_slot, snapshot);
        if self.session_timer.is_none() {
            self.session_timer =
                Some(context.set_timeout(SESSION_PERSIST_DELAY, Msg::FlushSession));
        }
    }

    // —— 快速访问 ——
    pub(in crate::explorer) fn begin_shortcuts(&mut self) {
        self.dialog = Some(DialogState {
            kind: DialogKind::Shortcuts,
            draft: String::new(),
        });
    }
    /// 打开设置窗口。草稿是当前设置的副本，取消即丢弃。
    pub(in crate::explorer) fn open_settings(&mut self, menu_only: bool, context: &ComponentContext<Self>) {
        self.notice = None;
        if menu_only {
            self.discover_shell_menu_items(context);
        }
        let mut draft = self.core.settings.clone();
        // 右键菜单是注册表状态：设置文件只记上次意图，外部移除或程序搬走后打开设置
        // 要按真实状态回显，否则用户看到的开关与实际菜单不一致。
        draft.explorer_context_menu = cabin_shell_win::explorer_menu_state()
            != cabin_shell_win::ExplorerMenuState::Missing;
        self.dialog = Some(DialogState {
            kind: DialogKind::Settings {
                menu_only,
                draft: Box::new(draft),
                clear_thumbnails: false,
            },
            draft: String::new(),
        });
        if !menu_only {
            // 后台可能在补建索引：设置页开着时按节拍刷新「建立中 / 就绪」。
            self.schedule_index_status_tick(context);
        }
    }

    /// 打开自定义菜单对话框时在后台枚举一次系统菜单，补全「其他应用的功能」清单。
    ///
    /// 一步模式自绘菜单会在右键时顺带枚举；Win10 样式走经典菜单、或未开一步模式时，
    /// 对话框此前只能显示已发现过的项。结果回来后仍按文案去重存进 `discovered_shell_items`。
    fn discover_shell_menu_items(&self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else { return };
        let owner = self.hwnd;
        if owner == 0 {
            return;
        }
        let items = self.core.selected_ids();
        let folder = self.current_path().map(EntryId::from);
        if items.is_empty() && folder.is_none() {
            return;
        }
        context.spawn_background(move |task| {
            if task.is_cancelled() {
                return Msg::ShellMenuDiscovered(None);
            }
            let entries = if items.is_empty() {
                folder.and_then(|folder| host.background_menu_entries(folder, owner).ok())
            } else {
                host.item_menu_entries(items, owner, false).ok()
            }
            .map(cabin_core::menu::ShellEntry::sanitize);
            Msg::ShellMenuDiscovered(entries)
        });
    }
    /// 改草稿里的一项。真实设置要等「确定」才动。
    pub(in crate::explorer) fn edit_settings(&mut self, field: SettingsField) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        let DialogKind::Settings { draft, clear_thumbnails, .. } = &mut dialog.kind else {
            return;
        };
        match field {
            SettingsField::Profile(choice) => draft.profile = choice,
            SettingsField::Theme(choice) => draft.theme = choice,
            SettingsField::Language(language) => draft.language = language,
            SettingsField::TextSize(size) => draft.text_size = size,
            SettingsField::ScanBudget(level) => draft.content_scan_budget = level,
            SettingsField::MenuStyle(style) => draft.menu_style = style,
            SettingsField::MenuHiddenItem(id, hidden) => draft.set_menu_item_hidden(id, hidden),
            SettingsField::MenuHiddenExtension(key, hidden) => {
                if hidden {
                    draft.menu_hidden_extensions.insert(key);
                } else {
                    draft.menu_hidden_extensions.remove(&key);
                }
            }
            SettingsField::ResetMenuDefaults => draft.reset_menu_defaults(),
            SettingsField::FolderOrder(order) => draft.folder_order = order,
            SettingsField::Toggle(toggle, value) => {
                draft.set_toggle(toggle, value);
                // 预览窗格与详细信息窗格互斥（原生也是单选关系）：开一个就关掉另一个，
                // 否则两个窗格会同时抢右侧空间，把列表挤成一条。
                if value {
                    match toggle {
                        Toggle::PreviewPane => draft.details_pane = false,
                        Toggle::DetailsPane => draft.preview_pane = false,
                        _ => {}
                    }
                }
            }
            // 两个「恢复」动作也落在草稿上：点「取消」应当整份丢弃，与其它项一致。
            SettingsField::ResetColumns => {
                draft.columns = ColumnWidths::default();
                // 每个文件夹记住的列宽一起清：只清全局那份，一进有记录的目录就被盖回去。
                draft.folder_views.reset_column_widths();
            }
            SettingsField::ClearFolderViews => draft.folder_views.clear(),
            SettingsField::ApplyColumnTemplate => {
                draft.folder_views.remember(self.column_template.key(), FolderView {
                    column_set: Some(draft.column_set.clone()),
                    ..FolderView::default()
                });
            }
            SettingsField::ResetColumnTemplate => {
                draft.folder_views.forget(self.column_template.key());
            }
            SettingsField::ResetDefaults => **draft = Settings::default(),
            SettingsField::ClearThumbnailCache => *clear_thumbnails = !*clear_thumbnails,
        }
    }

    /// 设置窗口里勾选「清空缩略图缓存」并在确定后执行。
    ///
    /// 内存里的图标与已解码缩略图一起清：只删磁盘的话，当前目录还挂着旧图，
    /// 而预算回收前旧图也不会被重写回磁盘，清了等于没清。
    pub(in crate::explorer) fn clear_thumbnail_cache(&mut self, context: &ComponentContext<Self>) {
        self.icons.clear();
        if let Ok(mut cache) = self.icon_cache.lock() {
            cache.clear();
        }
        self.listing_thumbnails.clear_cache();
        self.bump_assets();
        self.bump_rows();
        self.reload_icons(context);
        let Some(disk) = self.thumb_disk.clone() else {
            self.notice = Some(tr_args(
                "已清空缩略图缓存（{count} 个文件）",
                &[("count", "0")],
            ));
            return;
        };
        context.spawn_background(move |_| Msg::ThumbCacheCleared { removed: disk.clear() });
    }
    /// 应用设置草稿：写回、落盘，并让能立即生效的项立刻生效。
    ///
    /// 外观风格可能换视觉族（Win10 ↔ Win11），图标像素边长与缓存都要跟着重算；
    /// 主题只换调色板，不碰图标。
    pub(in crate::explorer) fn apply_settings(&mut self, draft: Settings, context: &ComponentContext<Self>) {
        let previous = self.core.settings.clone();
        self.core.settings = draft;
        // 语言与字号都通过「设置 → 确定」生效。语言先落全局：同一个 update 里后面
        // 重建的视图（以及下一次 render）就会用新语言取文案。
        cabin_core::i18n::set_lang(super::super::resolve_ui_language(&self.core.settings));
        // 右键菜单项要在语言切换之后写，菜单文案才会跟当前界面语言一致。
        let menu_notice = self.sync_explorer_menu(&previous);
        crate::format::set_date_only(self.core.settings.date_only);
        if self.core.settings == Settings::default() {
            self.general_columns = ColumnSet::standard();
        }
        if !self.core.is_searching() && !self.loading {
            if let Some(path) = self.current_path() {
                self.apply_template_columns(&path);
                self.schedule_property_scan(context);
            }
        }
        if !previous.nav_expand && self.core.settings.nav_expand {
            if let Some(path) = self.current_path() {
                self.expand_nav_to(&path, context);
            }
        }
        self.prune_hidden_column_filters();

        // 窗格三个开关既可以在菜单里点，也可以在设置窗口里改；两边必须落到同一套状态上
        // （预览窗格与详细信息窗格互斥、关掉预览要清掉旧内容），所以走 `set_*_pane`。
        if previous.preview_pane != self.core.settings.preview_pane {
            let visible = self.core.settings.preview_pane;
            self.set_preview_pane(visible);
        }
        if previous.details_pane != self.core.settings.details_pane {
            let visible = self.core.settings.details_pane;
            self.set_details_pane(visible);
        }
        // 隐藏云存储会整块增删导航行 / 此电脑格子：旧的 `ElementRef` 不能留给新行。
        if previous.hide_cloud_locations != self.core.settings.hide_cloud_locations {
            self.bump_navigation_rows();
        }

        let previous_px = self.icon_px;
        self.theme = Theme::from_profile(self.theme.profile, &self.core.settings);
        // 命令可用性和目录视图必须与同一份观感一起切换。
        self.core.family = self.theme.family();
        self.icon_px = self.theme.tokens.icon_px(self.listing_view_mode());
        let geometry_changed = self.icon_px != previous_px;
        if geometry_changed {
            self.icons.clear();
            self.listing_thumbnails.reset();
            self.bump_assets();
        }
        self.core.refilter();
        self.bump_rows();
        self.recompute_viewport_rows();
        if geometry_changed {
            self.reload_icons(context);
        }
        // 换了外观风格可能从自绘标题栏切到系统标题栏（或反过来），挖出来的矩形要重算。
        self.sync_qat_hit_area();
        self.persist_settings();
        if previous.restore_special != self.core.settings.restore_special
            || previous.restore_searches != self.core.settings.restore_searches
            || previous.restore_tabs_on_start != self.core.settings.restore_tabs_on_start
        {
            self.persist_session();
        }
        // 标签标题是导航时存下来的字符串：切语言后「图库 / 此电脑」这类内置位置
        // 不会自己变，这里按位置重写一遍。普通文件夹标题是文件系统名称，不动。
        if previous.language != self.core.settings.language {
            self.refresh_builtin_tab_titles();
        }
        // 保存成功后恢复项目统计，切换外观也不让提示一直占着状态栏；
        // 右键菜单注册失败时保留那条提示，别被清掉。
        self.notice = menu_notice;
        if self.search_preferences_changed() {
            self.refresh_search(context);
        }
    }

    /// 按设置里的开关安装 / 移除资源管理器右键菜单，返回要留在状态栏的提示。
    ///
    /// 实际状态以注册表为准：键在但命令指向旧路径 / 旧语言时视为 `Stale`，按“想开”
    /// 重新写一遍即可修正；键不在且用户也没开时不碰注册表（打开设置后直接点确定不会
    /// 意外安装）。失败时把草稿开关回滚成注册表实际状态，避免界面显示已开启而菜单没有。
    fn sync_explorer_menu(&mut self, previous: &Settings) -> Option<String> {
        use cabin_shell_win::ExplorerMenuState;
        let want = self.core.settings.explorer_context_menu;
        let state = cabin_shell_win::explorer_menu_state();
        let relabel = previous.language != self.core.settings.language;
        let mut notice = None;
        if want && (state != ExplorerMenuState::Current || relabel) {
            match cabin_shell_win::install_explorer_menu() {
                Ok(()) => {
                    if !previous.explorer_context_menu {
                        notice = Some(tr("已加入资源管理器右键菜单").to_string());
                    }
                }
                Err(error) => {
                    self.core.settings.explorer_context_menu =
                        cabin_shell_win::explorer_menu_state() != ExplorerMenuState::Missing;
                    notice = Some(tr_args(
                        "资源管理器右键菜单更新失败：{error}",
                        &[("error", &error.to_string())],
                    ));
                }
            }
        } else if !want && state != ExplorerMenuState::Missing {
            match cabin_shell_win::uninstall_explorer_menu() {
                Ok(()) => {
                    if previous.explorer_context_menu {
                        notice = Some(tr("已从资源管理器右键菜单移除").to_string());
                    }
                }
                Err(error) => {
                    self.core.settings.explorer_context_menu = true;
                    notice = Some(tr_args(
                        "资源管理器右键菜单更新失败：{error}",
                        &[("error", &error.to_string())],
                    ));
                }
            }
        }
        notice
    }

    /// 按当前语言重写内置位置的标签标题（主页 / 图库 / 此电脑 / 回收站 / 网络）。
    pub(in crate::explorer) fn refresh_builtin_tab_titles(&mut self) {
        let family = self.theme.family();
        for tab in self.core.tabs.tabs_mut() {
            let title = match tab.location {
                EntryId::Home => Some(crate::explorer::home_title(family)),
                EntryId::Gallery => Some(tr("图库")),
                EntryId::ThisPc => Some(tr("此电脑")),
                EntryId::RecycleBin => Some(tr("回收站")),
                EntryId::Network => Some(tr("网络")),
                _ => None,
            };
            if let Some(title) = title {
                tab.title = title.to_string();
            }
        }
    }

    // —— 主题 ——
    /// 系统亮暗变化：只有"跟随系统"才跟。
    ///
    /// 这个回调在我们自己改窗口主题时也会触发（设置窗口里把 `RequestedTheme` 从 System
    /// 改成 Light / Dark），所以非跟随模式必须直接返回，否则会把用户刚选的值覆盖回系统值。
    pub(in crate::explorer) fn on_system_scheme(&mut self, system_dark: bool) {
        if self.core.settings.theme != ThemeChoice::FollowSystem {
            return;
        }
        let theme =
            Theme::with_system_scheme(self.theme.profile, &self.core.settings, system_dark);
        if theme.tokens.scheme == self.theme.tokens.scheme && !theme.tokens.high_contrast {
            return;
        }
        self.theme = theme;
        self.bump_rows();
    }

    /// 系统强调色 / 高对比度 / 主题包变化：按当前设置整份重装 token。
    ///
    /// 与 [`Self::on_system_scheme`] 的区别：那边只跟"亮 / 暗"，且「强制浅色 / 深色」时
    /// 直接返回；这条不论主题选择都要读一遍系统强调色与高对比度，否则改完系统设置得重启。
    /// 只有真的变了才重排，避免鼠标速度之类无关的 `WM_SETTINGCHANGE` 触发整表重绘。
    pub(in crate::explorer) fn on_system_theme_changed(&mut self) {
        let next = Theme::from_profile(self.theme.profile, &self.core.settings);
        let old = self.theme.tokens;
        let new = next.tokens;
        let unchanged = old.scheme == new.scheme
            && old.high_contrast == new.high_contrast
            && old.palette.accent == new.palette.accent
            && old.palette.accent_hover == new.palette.accent_hover
            && old.palette.accent_bar == new.palette.accent_bar
            && old.palette.window == new.palette.window
            && old.palette.list == new.palette.list
            && old.palette.text_primary == new.palette.text_primary
            && old.palette.row_selected == new.palette.row_selected;
        if unchanged {
            return;
        }
        self.theme = next;
        self.bump_rows();
    }

    // —— 视图模式 ——
}
