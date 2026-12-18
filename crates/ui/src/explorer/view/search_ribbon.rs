//! Win10 搜索工具的命令组。
use cabin_ui_kit::RibbonIcon;

use super::super::*;
use super::ribbon::ribbon_menu_button;

impl ExplorerView {
    /// 显示可以用于当前搜索的范围、筛选条件和结果操作。
    pub(super) fn search_ribbon_groups(&self, context: &mut ViewContext<Self>) -> Vec<View> {
        use RibbonButtonKind::{Large, Medium, Small};
        use RibbonIcon::Symbol;

        let Some(state) = self.search.as_ref() else {
            return Vec::new();
        };
        let mut tokens = self.theme.tokens;
        // 三行命令使用同一行高，为图标和文字留出上下空间。
        tokens.ribbon_small_height += tokens.hairline_width * 2.0;
        let sender = context.sender();
        let action = |label: &str, icon, enabled, active, kind, on_click| {
            ribbon_button(
                label,
                icon,
                enabled,
                false,
                kind,
                self.ribbon_visual(label, active, &sender),
                on_click,
                &tokens,
            )
        };
        let folder_scope = |label: &str, icon, scope| {
            action(
                label,
                icon,
                state.root_override.is_some() || self.current_path().is_some(),
                state.scope == scope,
                Small,
                sender.callback(move |()| Msg::SearchSetScope(scope)),
            )
        };
        let filter = |label, icon, group, kind| {
            let sender = sender.clone();
            let menu = Menu::new(state.filters.items(group, |index| index.to_string()), move |key: Key| {
                if let Some(choice) = key.as_str().and_then(|item| item.parse::<usize>().ok()) {
                    let _ = sender.send(Msg::SearchSetFilter(group, choice));
                }
            });
            ribbon_menu_button(
                label,
                icon,
                true,
                kind,
                state.filters.is_active(group),
                menu,
                &tokens,
            )
        };
        let can_open = self.core.is_searching()
            && self
                .core
                .selection
                .primary()
                .or_else(|| self.core.selection.iter().next())
                .and_then(|index| self.core.entry(index))
                .is_some_and(|entry| entry.id.as_path().is_some());
        let has_history = !self.search_recent.is_empty() || !self.search_saved.is_empty();

        vec![
            ribbon_group(
                "位置",
                search_ribbon_row((
                    action(
                        "此电脑",
                        RibbonIcon::Computer,
                        true,
                        state.scope == SearchScope::AllDrives,
                        Large,
                        sender.callback(|()| Msg::SearchSetScope(SearchScope::AllDrives)),
                    ),
                    ribbon_column(vec![
                        folder_scope(
                            "当前文件夹",
                            RibbonIcon::Folder,
                            SearchScope::CurrentFolderOnly,
                        ),
                        folder_scope(
                            "所有子文件夹",
                            RibbonIcon::FolderTree,
                            SearchScope::CurrentFolder,
                        ),
                        ribbon_menu_button(
                            "在以下位置再次搜索",
                            Symbol(IconRef::Search),
                            true,
                            Small,
                            false,
                            self.search_location_menu(&sender),
                            &tokens,
                        ),
                    ]),
                )),
                &tokens,
            ),
            ribbon_group(
                "优化",
                search_ribbon_row((
                    filter(
                        "修改日期",
                        RibbonIcon::Calendar,
                        SearchFilterGroup::Date,
                        Medium,
                    ),
                    ribbon_column(vec![
                        filter(
                            "类型",
                            Symbol(IconRef::ListView),
                            SearchFilterGroup::Kind,
                            Small,
                        ),
                        filter(
                            "大小",
                            Symbol(IconRef::Document),
                            SearchFilterGroup::Size,
                            Small,
                        ),
                        filter(
                            "其他属性",
                            Symbol(IconRef::Properties),
                            SearchFilterGroup::Property,
                            Small,
                        ),
                    ]),
                )),
                &tokens,
            ),
            ribbon_group(
                "选项",
                ribbon_column(vec![
                    ribbon_menu_button(
                        "最近的搜索内容",
                        RibbonIcon::History,
                        has_history,
                        Small,
                        false,
                        self.search_history_menu(&sender),
                        &tokens,
                    ),
                    ribbon_menu_button(
                        "高级选项",
                        Symbol(IconRef::Properties),
                        true,
                        Small,
                        state.refine,
                        self.search_advanced_menu(state, &sender),
                        &tokens,
                    ),
                    action(
                        "保存搜索",
                        RibbonIcon::Save,
                        !state.active_query.is_empty(),
                        false,
                        Small,
                        sender.callback(|()| Msg::SearchSave),
                    ),
                ]),
                &tokens,
            ),
            ribbon_group(
                "结果",
                search_ribbon_row((
                    action(
                        "打开文件位置",
                        RibbonIcon::MoveTo,
                        can_open,
                        false,
                        Large,
                        sender.callback(|()| Msg::OpenFileLocation),
                    ),
                    action(
                        "显示文件夹",
                        RibbonIcon::Folder,
                        true,
                        state.show_folders,
                        Large,
                        sender.callback(|()| Msg::SearchShowFolders),
                    ),
                )),
                &tokens,
            ),
            ribbon_group(
                "",
                action(
                    "关闭搜索",
                    RibbonIcon::Close,
                    true,
                    false,
                    Large,
                    sender.callback(|()| Msg::SearchCancel),
                ),
                &tokens,
            ),
        ]
    }

    fn search_location_menu(&self, sender: &LocalSender<Msg>) -> Menu {
        let mut items = Vec::new();
        let mut paths = Vec::new();
        for path in self.pinned.paths() {
            // 被隐藏的云存储固定项不列进搜索位置；地址栏 / 选择文件夹仍可定位。
            if self.cloud_hidden(self.pinned_path_cloud(path)) {
                continue;
            }
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            items.push(MenuItem::item(paths.len().to_string(), name.as_ref()));
            paths.push(path.clone());
        }
        for drive in self
            .drives
            .iter()
            .filter(|drive| drive.is_search_scope() && !self.cloud_hidden(drive.cloud))
        {
            if !paths.contains(&drive.path) {
                items.push(MenuItem::item(
                    paths.len().to_string(),
                    self.this_pc_drive_label(drive),
                ));
                paths.push(drive.path.clone());
            }
        }
        if !items.is_empty() {
            items.push(MenuItem::separator("locations-divider"));
        }
        items.push(MenuItem::item("choose-folder", crate::menu::menu_label("选择文件夹…")));
        let sender = sender.clone();
        Menu::new(items, move |key: Key| match key.as_str() {
            Some("choose-folder") => {
                let _ = sender.send(Msg::SearchPickFolder);
            }
            Some(key) => {
                if let Some(path) = key.parse::<usize>().ok().and_then(|index| paths.get(index)) {
                    let _ = sender.send(Msg::SearchIn(path.clone()));
                }
            }
            None => {}
        })
    }

    fn search_history_menu(&self, sender: &LocalSender<Msg>) -> Menu {
        let recent = self.search_recent.clone();
        let saved = self.search_saved.clone();
        let mut items: Vec<_> = recent
            .iter()
            .enumerate()
            .map(|(index, query)| MenuItem::item(index.to_string(), query.as_str()))
            .collect();
        if !saved.is_empty() {
            if !items.is_empty() {
                items.push(MenuItem::separator("saved-divider"));
            }
            items.push(MenuItem::submenu(
                "saved",
                tr("已保存的搜索"),
                saved.iter().enumerate().map(|(index, search)| {
                    let location = search.root.as_deref().map_or_else(
                        || search.scope.label().to_string(),
                        |path| {
                            path.file_name()
                                .unwrap_or(path.as_os_str())
                                .to_string_lossy()
                                .into_owned()
                        },
                    );
                    MenuItem::item(
                        format!("saved-{index}"),
                        format!("{} · {location}", search.query),
                    )
                }),
            ));
        }
        let sender = sender.clone();
        Menu::new(items, move |key: Key| {
            if let Some(key) = key.as_str() {
                if let Some(index) = key.strip_prefix("saved-") {
                    if let Some(search) = index
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| saved.get(index))
                    {
                        let _ = sender.send(Msg::SearchUseSaved(search.clone()));
                    }
                } else if let Some(query) = key
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| recent.get(index))
                {
                    let _ = sender.send(Msg::SearchUseRecent(query.clone()));
                }
            }
        })
    }

    fn search_advanced_menu(&self, state: &SearchState, sender: &LocalSender<Msg>) -> Menu {
        let refine = state.refine;
        let filter_label = if refine {
            "取消在结果中搜索"
        } else {
            "在结果中搜索"
        };
        let can_refine = refine || !state.hits.is_empty() || !state.base_hits.is_empty();
        let contents = super::super::search_filters::content_clause(&state.draft).is_ok_and(|clause| clause.is_some());
        let items = [
            search_menu_item("contents", if contents { "✓ 文件内容" } else { "文件内容" },
                super::super::search_filters::content_toggle(&state.draft).is_some()),
            search_menu_item("refine", filter_label, can_refine),
            search_menu_item("relevance", "按相关性排序", self.core.search_sort_enabled()),
        ];
        let sender = sender.clone();
        Menu::new(items, move |key: Key| {
            let message = match key.as_str() {
                Some("contents") => Msg::SearchToggleContents,
                Some("refine") => Msg::SearchRefine(!refine),
                Some("relevance") => Msg::SearchRelevance,
                _ => return,
            };
            let _ = sender.send(message);
        })
    }
}

fn search_ribbon_row(children: impl IntoViews) -> View {
    StackPanel::new()
        .orientation(Orientation::Horizontal)
        .vertical_alignment(VerticalAlignment::Top)
        .children(children)
        .into()
}

fn search_menu_item(key: &'static str, label: &'static str, enabled: bool) -> MenuItem {
    let label = tr(label);
    if enabled {
        MenuItem::item(key, label)
    } else {
        MenuItem::disabled(key, label)
    }
}
