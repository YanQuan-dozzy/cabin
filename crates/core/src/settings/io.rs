use super::*;

impl Settings {
    /// 行式设置文件。字段顺序固定，便于人工查看与 diff。
    pub fn serialize(&self) -> String {
        let mut text = String::from(FILE_HEADER);
        text.push('\n');
        text.push_str(&format!("profile={}\n", self.profile.key()));
        text.push_str(&format!("theme={}\n", self.theme.key()));
        text.push_str(&format!("language={}\n", self.language.key()));
        text.push_str(&format!("textsize={}\n", self.text_size.key()));
        text.push_str(&format!("view={}\n", self.default_view.key()));
        text.push_str(&format!("sort_key={}\n", self.default_sort.key.key()));
        text.push_str(&format!("sort_dir={}\n", self.default_sort.direction.key()));
        text.push_str(&format!("this_pc_order={}\n", self.this_pc_order.encode()));
        // 旧版本只认 `folders_first`：继续写这一行，新版本另外读 `folder_order` 的三档值。
        text.push_str(&format!(
            "folders_first={}\n",
            bool_key(self.folder_order == FolderOrder::FoldersFirst)
        ));
        text.push_str(&format!("folder_order={}\n", self.folder_order.key()));
        text.push_str(&format!("hidden={}\n", bool_key(self.show_hidden)));
        text.push_str(&format!("system={}\n", bool_key(self.show_system)));
        text.push_str(&format!(
            "extensions={}\n",
            bool_key(self.show_known_extensions)
        ));
        text.push_str(&format!("checkboxes={}\n", bool_key(self.checkboxes)));
        text.push_str(&format!("delete_confirm={}\n", bool_key(self.delete_confirm)));
        text.push_str(&format!("compact={}\n", bool_key(self.compact)));
        text.push_str(&format!("date_only={}\n", bool_key(self.date_only)));
        text.push_str(&format!(
            "auto_size_units={}\n",
            bool_key(self.auto_size_units)
        ));
        text.push_str(&format!("fuzzysearch={}\n", bool_key(self.fuzzy_search)));
        text.push_str(&format!("scanbudget={}\n", self.content_scan_budget.key()));
        text.push_str(&format!("preview={}\n", bool_key(self.preview_pane)));
        text.push_str(&format!("navpane={}\n", bool_key(self.nav_pane)));
        text.push_str(&format!("nav_all_folders={}\n", bool_key(self.nav_all_folders)));
        text.push_str(&format!("nav_libraries={}\n", bool_key(self.nav_libraries)));
        text.push_str(&format!("nav_expand={}\n", bool_key(self.nav_expand)));
        text.push_str(&format!(
            "hide_cloud={}\n",
            bool_key(self.hide_cloud_locations)
        ));
        text.push_str(&format!(
            "explorer_context_menu={}\n",
            bool_key(self.explorer_context_menu)
        ));
        text.push_str(&format!("menu_text={}\n", bool_key(self.menu_text)));
        text.push_str(&format!("menu_send_to={}\n", bool_key(self.menu_send_to)));
        text.push_str(&format!("menu_shortcut={}\n", bool_key(self.menu_shortcut)));
        text.push_str(&format!("menu_print={}\n", bool_key(self.menu_print)));
        text.push_str(&format!("menu_properties_last={}\n", bool_key(self.menu_properties_last)));
        text.push_str(&format!("menu_style={}\n", self.menu_style.as_key()));
        text.push_str(&format!("menu_one_step={}\n", bool_key(self.menu_one_step)));
        text.push_str(&format!(
            "menu_hidden_items={}\n",
            self.menu_hidden_items
                .iter()
                .map(|id| id.key())
                .collect::<Vec<_>>()
                .join(",")
        ));
        // 扩展项一个一行：名称里可能有逗号，行格式又只按第一个 `=` 切分。
        for label in &self.menu_hidden_extensions {
            text.push_str(&format!("menu_hidden_ext={label}\n"));
        }
        text.push_str(&format!("restore_searches={}\n", bool_key(self.restore_searches)));
        text.push_str(&format!("restore_special={}\n", bool_key(self.restore_special)));
        text.push_str(&format!("details={}\n", bool_key(self.details_pane)));
        if let Some(width) = self.nav_pane_width {
            text.push_str(&format!("navpane_width={width}\n"));
        }
        if let Some(width) = self.side_pane_width {
            text.push_str(&format!("sidepane_width={width}\n"));
        }
        // 列集合：`colorder` 是当前格式（可见列 + 顺序）。后面四行是旧版键，
        // 仍然写出来，让降级回旧版本时至少不会把列全部打开。
        text.push_str(&format!("colorder={}\n", self.column_set.encode()));
        text.push_str(&format!(
            "pathcol={}\n",
            bool_key(self.column_set.contains(ColumnId::Path))
        ));
        text.push_str(&format!(
            "datecol={}\n",
            bool_key(self.column_set.contains(ColumnId::DateModified))
        ));
        text.push_str(&format!(
            "typecol={}\n",
            bool_key(self.column_set.contains(ColumnId::Type))
        ));
        text.push_str(&format!(
            "sizecol={}\n",
            bool_key(self.column_set.contains(ColumnId::Size))
        ));
        text.push_str(&format!("restore={}\n", bool_key(self.restore_tabs_on_start)));
        text.push_str(&format!(
            "group={}\n",
            self.group_by.map(SortKey::key).unwrap_or("none")
        ));
        let qat: Vec<_> = self.qat.iter().map(|command| command.key()).collect();
        text.push_str(&format!("qat={}\n", qat.join(",")));
        text.push_str(&format!(
            "qat_below_ribbon={}\n",
            bool_key(self.qat_below_ribbon)
        ));
        // 列宽逐列一行。键名与列键分开：`col_date` 这类历史键必须保持不变，
        // 否则老设置文件里的列宽会被静默丢掉。顺序与 `ColumnSet::ALL` 一致。
        for column in crate::columns::ColumnSet::ALL {
            text.push_str(&format!(
                "{}={}\n",
                width_key(column),
                self.columns.get(column)
            ));
        }
        // 每个记住的文件夹 / 最近访问各占一行；没有就整段不写。
        text.push_str(&self.folder_views.encode());
        text.push_str(&self.recent.encode());
        text.push_str(&self.recent_files.encode_with_key("recentfile"));
        text.push_str(&self.recent_files.encode_timestamps("recentfiletime"));
        // 从来没有保存过就不写这几行；坏值也不写，免得下次启动被无效矩形挡住。
        if let Some(window) = self.window.filter(|window| window.is_valid()) {
            text.push_str(&format!("window_x={}\n", window.x));
            text.push_str(&format!("window_y={}\n", window.y));
            text.push_str(&format!("window_w={}\n", window.width));
            text.push_str(&format!("window_h={}\n", window.height));
            text.push_str(&format!("window_max={}\n", bool_key(window.maximized)));
        }
        text
    }

    /// 解析设置文件。未知键、坏值都跳过，保留默认值。
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        // v1 文件里的 `folders_first` 是落盘时反写出来的（见 `FILE_HEADER`），不能当真。
        let mut folders_first_trusted = false;
        // `colorder` 是当前格式；四个旧布尔键只在它缺失时生效（老版本写出的文件）。
        let mut column_order: Option<ColumnSet> = None;
        // 顺序固定为 path / date / type / size，与下面的 match 分支一致。
        let mut legacy_columns: [Option<bool>; 4] = [None; 4];
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('#') {
                folders_first_trusted |= line == FILE_HEADER;
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "profile" => {
                    if let Some(profile) = ProfileChoice::from_key(value) {
                        settings.profile = profile;
                    }
                }
                "theme" => {
                    if let Some(theme) = ThemeChoice::from_key(value) {
                        settings.theme = theme;
                    }
                }
                "language" => {
                    if let Some(language) = Language::from_key(value) {
                        settings.language = language;
                    }
                }
                "textsize" => {
                    if let Some(size) = TextSize::from_key(value) {
                        settings.text_size = size;
                    }
                }
                "view" => {
                    if let Some(mode) = ViewMode::from_key(value) {
                        settings.default_view = mode;
                    }
                }
                "sort_key" => {
                    if let Some(sort) = SortKey::from_key(value) {
                        settings.default_sort.key = sort;
                    }
                }
                "sort_dir" => {
                    if let Some(direction) = SortDirection::from_key(value) {
                        settings.default_sort.direction = direction;
                    }
                }
                "folders_first" => {
                    if let Some(flag) = parse_bool(value) {
                        // v1 文件里 `folders_first=0` 是旧实现反写的，按默认「文件夹优先」处理。
                        if folders_first_trusted || flag {
                            let order = if flag {
                                FolderOrder::FoldersFirst
                            } else {
                                FolderOrder::Mixed
                            };
                            settings.folder_order = order;
                            settings.default_sort.folder_order = order;
                        }
                    }
                }
                "folder_order" => {
                    // 三档是后加的：老版本写出的 v2 文件没有这一行，沿用 `folders_first` 的结果。
                    if folders_first_trusted {
                        if let Some(order) = FolderOrder::from_key(value) {
                            settings.folder_order = order;
                            settings.default_sort.folder_order = order;
                        }
                    }
                }
                "hidden" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.show_hidden = flag;
                    }
                }
                "system" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.show_system = flag;
                    }
                }
                "extensions" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.show_known_extensions = flag;
                    }
                }
                "checkboxes" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.checkboxes = flag;
                    }
                }
                "delete_confirm" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.delete_confirm = flag;
                    }
                }
                "compact" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.compact = flag;
                    }
                }
                "date_only" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.date_only = flag;
                    }
                }
                "auto_size_units" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.auto_size_units = flag;
                    }
                }
                "fuzzysearch" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.fuzzy_search = flag;
                    }
                }
                "scanbudget" => {
                    if let Some(level) = ScanBudgetLevel::from_key(value) {
                        settings.content_scan_budget = level;
                    }
                }
                "preview" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.preview_pane = flag;
                    }
                }
                "navpane" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.nav_pane = flag;
                    }
                }
                "navpane_width" => settings.nav_pane_width = parse_pane_width(value),
                "nav_all_folders" => settings.nav_all_folders = parse_bool(value).unwrap_or(settings.nav_all_folders),
                "nav_libraries" => settings.nav_libraries = parse_bool(value).unwrap_or(settings.nav_libraries),
                "nav_expand" => settings.nav_expand = parse_bool(value).unwrap_or(settings.nav_expand),
                "this_pc_order" => {
                    if let Some(order) = crate::this_pc::ThisPcOrder::decode(value) {
                        settings.this_pc_order = order;
                    }
                }
                "hide_cloud" => {
                    settings.hide_cloud_locations =
                        parse_bool(value).unwrap_or(settings.hide_cloud_locations);
                }
                "explorer_context_menu" => {
                    settings.explorer_context_menu =
                        parse_bool(value).unwrap_or(settings.explorer_context_menu);
                }
                "menu_text" => settings.menu_text = parse_bool(value).unwrap_or(settings.menu_text),
                "menu_send_to" => settings.menu_send_to = parse_bool(value).unwrap_or(settings.menu_send_to),
                "menu_shortcut" => settings.menu_shortcut = parse_bool(value).unwrap_or(settings.menu_shortcut),
                "menu_print" => settings.menu_print = parse_bool(value).unwrap_or(settings.menu_print),
                "menu_properties_last" => settings.menu_properties_last = parse_bool(value).unwrap_or(settings.menu_properties_last),
                "menu_style" => settings.menu_style = MenuStyle::parse(value).unwrap_or(settings.menu_style),
                "menu_one_step" => settings.menu_one_step = parse_bool(value).unwrap_or(settings.menu_one_step),
                "menu_hidden_items" => {
                    settings.menu_hidden_items = value
                        .split(',')
                        .filter_map(|key| MenuItemId::from_key(key.trim()))
                        .collect();
                }
                "menu_hidden_ext" => {
                    if !value.is_empty() {
                        settings.menu_hidden_extensions.insert(value.to_string());
                    }
                }
                "restore_searches" => settings.restore_searches = parse_bool(value).unwrap_or(settings.restore_searches),
                "restore_special" => settings.restore_special = parse_bool(value).unwrap_or(settings.restore_special),
                "sidepane_width" => settings.side_pane_width = parse_pane_width(value),
                "details" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.details_pane = flag;
                    }
                }
                "pathcol" => {
                    if let Some(flag) = parse_bool(value) {
                        legacy_columns[0] = Some(flag);
                    }
                }
                "datecol" => {
                    if let Some(flag) = parse_bool(value) {
                        legacy_columns[1] = Some(flag);
                    }
                }
                "typecol" => {
                    if let Some(flag) = parse_bool(value) {
                        legacy_columns[2] = Some(flag);
                    }
                }
                "sizecol" => {
                    if let Some(flag) = parse_bool(value) {
                        legacy_columns[3] = Some(flag);
                    }
                }
                "colorder" => {
                    column_order = Some(ColumnSet::parse(value));
                }
                "restore" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.restore_tabs_on_start = flag;
                    }
                }
                "group" => {
                    settings.group_by = SortKey::from_key(value);
                }
                "qat" => {
                    // 未知键跳过；空值表示用户把按钮全删了（只剩下拉箭头）。
                    let mut seen = HashSet::new();
                    settings.qat = value
                        .split(',')
                        .filter_map(QatCommand::from_key)
                        .filter(|&command| seen.insert(command))
                        .collect();
                }
                "qat_below_ribbon" => {
                    if let Some(flag) = parse_bool(value) {
                        settings.qat_below_ribbon = flag;
                    }
                }
                "folder_view" => {
                    if let Some((path, view)) = FolderViews::parse_line(value) {
                        settings.folder_views.insert_parsed(path, view);
                    }
                }
                "recent" => {
                    if let Some(path) = RecentPlaces::parse_line(value) {
                        settings.recent.insert_parsed(path);
                    }
                }
                "recentfile" => {
                    if let Some(path) = RecentPlaces::parse_line(value) {
                        settings.recent_files.insert_parsed(path);
                    }
                }
                "window_x" | "window_y" | "window_w" | "window_h" => {
                    if let Ok(number) = value.parse::<i32>() {
                        let window = settings
                            .window
                            .get_or_insert_with(WindowPlacement::default);
                        match key.trim() {
                            "window_x" => window.x = number,
                            "window_y" => window.y = number,
                            "window_w" => window.width = number,
                            _ => window.height = number,
                        }
                    }
                }
                "window_max" => {
                    if let Some(flag) = parse_bool(value) {
                        settings
                            .window
                            .get_or_insert_with(WindowPlacement::default)
                            .maximized = flag;
                    }
                }
                // 列宽：`col_` 后接列键（`col_dimensions`），历史键名由
                // `width_column_from_key` 兜住。未知键自然落到这里被忽略。
                _ => {
                    if let Some(column) = key
                        .trim()
                        .strip_prefix("col_")
                        .and_then(width_column_from_key)
                    {
                        set_column(&mut settings.columns, column, value);
                    }
                }
            }
        }
        // 时间只附加到已加载的最近文件，放在路径前后的元数据都能读取。
        for value in text.lines().filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "recentfiletime").then_some(value.trim())
        }) {
            settings.recent_files.restore_timestamp(value);
        }
        // 缺字段（老版本文件 / 只写了一部分）或宽高不合法时整体丢弃，回退默认尺寸。
        if !settings.window.is_some_and(WindowPlacement::is_valid) {
            settings.window = None;
        }
        // 列集合：新格式优先；只有旧键时从出厂集合出发逐项覆盖，顺序保持出厂顺序。
        settings.column_set = column_order.unwrap_or_else(|| {
            let mut set = ColumnSet::standard();
            for (flag, column) in legacy_columns.into_iter().zip([
                ColumnId::Path,
                ColumnId::DateModified,
                ColumnId::Type,
                ColumnId::Size,
            ]) {
                if let Some(flag) = flag {
                    set.set_visible(column, flag);
                }
            }
            set
        });
        settings
    }
}
