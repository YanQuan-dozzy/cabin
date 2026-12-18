//! 设置 / 会话 / 固定项等小文件的读写与路径辅助。
//!
//! 从 `explorer::mod` 机械切出，行为不变。
use super::*;
use cabin_core::gallery::GalleryRoots;
use cabin_core::session::{SessionFallback, SessionLocation, TabRestore, TabView};

pub(super) fn default_location() -> PathBuf {
    // M1 换成 SHGetKnownFolderPath(FOLDERID_Profile) + 上次会话恢复
    std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .filter(|path| path.is_dir())
        .unwrap_or_else(|| PathBuf::from("C:\\"))
}

pub(super) fn load_settings() -> Settings {
    let Some(path) = config_file("settings.txt") else {
        return Settings::default();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => Settings::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Settings::default(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "读取设置失败，使用默认值");
            Settings::default()
        }
    }
}

pub(super) fn save_settings(settings: &Settings) {
    let Some(path) = config_file("settings.txt") else {
        return;
    };
    // 原子写：这份文件丢了就是"我的设置全没了"，不能留半个文件的机会。
    if let Err(error) = config::write_atomic(&path, settings.serialize().as_bytes()) {
        tracing::warn!(%error, path = %path.display(), "写入设置失败");
    }
}

#[derive(Clone)]
pub(super) struct RestoredTab {
    pub location: EntryId,
    pub view: Option<TabView>,
    pub search: Option<SavedSearch>,
    /// 视口锚点与选区。旧版文件里是 `None`，按默认位置打开。
    pub restore: Option<TabRestore>,
}

/// 纯逻辑路径（单测）：虚拟位置只按语义回退位置恢复，不经过 Shell。
#[cfg(test)]
pub(super) fn restored_tabs(
    session: &Session,
    restore_searches: bool,
    hide_cloud: bool,
) -> (Vec<RestoredTab>, Option<usize>) {
    restored_tabs_with(session, restore_searches, hide_cloud, &mut |_| None)
}

/// 会话里还能打开的位置，以及活动标签在**过滤后**的下标。
///
/// 目录可能已经被删除 / 改名（U 盘拔了、盘符换了）：直接跳过，不让启动落到错误页。
/// 活动标签被跳过时退回第一个——`TabManager` 的不变式是"总有一个活动标签"。
/// 视图与路径必须一起过滤：只算路径的话，跳过一个失效目录后视图就会整体错位一格。
///
/// `resolve_virtual` 返回 `None` 表示命名空间已经不可用（MTP 拔掉、压缩包删掉、
/// Shell 扩展缺失）。这时按会话里记的语义位置静默退回默认视图；没有语义位置就跳过，
/// 绝不在这里枚举或重试——恢复发生在建窗之前，任何等待都会拖住启动。
pub(super) fn restored_tabs_with(
    session: &Session,
    restore_searches: bool,
    hide_cloud: bool,
    resolve_virtual: &mut dyn FnMut(&[u8]) -> Option<EntryId>,
) -> (Vec<RestoredTab>, Option<usize>) {
    let mut tabs = Vec::new();
    let mut active = None;
    for (index, location) in session.locations().enumerate() {
        let location = match location {
            SessionLocation::Home => EntryId::Home,
            SessionLocation::ThisPc => EntryId::ThisPc,
            SessionLocation::Gallery => EntryId::Gallery,
            SessionLocation::RecycleBin => EntryId::RecycleBin,
            // 网络根只做乐观恢复：这里绝不能 `is_dir()` 或枚举，断线共享会卡到 SMB 超时，
            // 而恢复是在窗口创建前同步跑的（批次 F 决策卡 R6）。
            SessionLocation::Network => EntryId::Network,
            SessionLocation::Virtual { pidl, fallback } => match resolve_virtual(&pidl) {
                Some(location) => location,
                None => match fallback.map(SessionFallback::location) {
                    Some(location) => match fallback_entry(&location) {
                        Some(location) => location,
                        None => continue,
                    },
                    None => continue,
                },
            },
            // 打开「隐藏云存储位置」后，指向 OneDrive / 云盘的标签同样跳过：判定用位置的真实属性
            // （CfAPI 同步根），不看路径里的名字，避免把普通目录当成 OneDrive。
            SessionLocation::Path(path)
                if hide_cloud && cabin_fs_win::path_cloud_traits(path.as_path()).is_cloud() =>
            {
                continue;
            }
            SessionLocation::Path(path) if path.is_dir() => EntryId::from(path),
            SessionLocation::Path(_) => continue,
        };
        if index == session.active {
            active = Some(tabs.len());
        }
        // 必须按过滤前的下标取查询，同一路径也可能有多个不同搜索。
        let search = if restore_searches { session.search(index).cloned() } else { None };
        tabs.push(RestoredTab {
            location,
            view: session.view(index),
            search,
            restore: session.restore(index).cloned(),
        });
    }
    if tabs.is_empty() {
        return (tabs, None);
    }
    (tabs, Some(active.unwrap_or(0)))
}

/// 语义位置 → `EntryId`。虚拟位置没有语义回退，返回 `None`。
fn fallback_entry(location: &SessionLocation) -> Option<EntryId> {
    Some(match location {
        SessionLocation::Home => EntryId::Home,
        SessionLocation::ThisPc => EntryId::ThisPc,
        SessionLocation::Gallery => EntryId::Gallery,
        SessionLocation::RecycleBin => EntryId::RecycleBin,
        SessionLocation::Network => EntryId::Network,
        SessionLocation::Path(path) => EntryId::from_path(Arc::from(path.as_path())),
        SessionLocation::Virtual { .. } => return None,
    })
}

#[cfg(test)]
fn resumable_targets(session: &Session) -> (Vec<(EntryId, Option<TabView>)>, Option<usize>) {
    let (tabs, active) = restored_tabs(session, false, false);
    (tabs.into_iter().map(|tab| (tab.location, tab.view)).collect(), active)
}

/// 启动位置被设置隐藏时退回「此电脑」。
///
/// `LaunchTo=3`（下载）的已知文件夹可能被 OneDrive 重定向；隐藏云存储后直接打开它
/// 会让用户一启动就落到一个“不该存在”的位置，退回此电脑比开一个空壳窗口合理。
pub(super) fn visible_startup_location(location: EntryId, hide_cloud: bool) -> EntryId {
    match &location {
        EntryId::Path(path)
            if hide_cloud && cabin_fs_win::path_cloud_traits(path.as_ref()).is_cloud() =>
        {
            EntryId::ThisPc
        }
        _ => location,
    }
}

#[cfg(test)]
pub(super) fn resumable(session: &Session) -> (Vec<(PathBuf, Option<TabView>)>, Option<usize>) {
    let (tabs, active) = resumable_targets(session);
    let paths = tabs
        .into_iter()
        .filter_map(|(id, view)| id.as_path().map(|path| (path.to_path_buf(), view)))
        .collect();
    (paths, active)
}

/// 当前窗口可恢复的标签快照。
///
/// `placement` 与标签一起写进本窗口的会话条目：恢复时两者必须成对出现，
/// 否则会出现"位置是 A 窗口、标签是 B 窗口"的错配。
/// 当前窗口可恢复的标签快照。
///
/// `placement` 与标签一起写进本窗口的会话条目：恢复时两者必须成对出现，
/// 否则会出现"位置是 A 窗口、标签是 B 窗口"的错配。
impl ExplorerView {
    /// 取本窗口的会话快照，虚拟位置先走 `IPersistIDList`。
    ///
    /// Shell 调用失败或超时时退回 `EntryId` 自带的 PIDL 字节：序列化不能因为
    /// 一个设备拔掉就丢掉整份会话。结果按位置缓存，避免每次导航都敲一次 Shell 线程。
    pub(in crate::explorer) fn session_snapshot(&self) -> Session {
        let mut persist = |id: &EntryId| -> Option<Vec<u8>> {
            let EntryId::Pidl(pidl) = id else {
                return None;
            };
            let mut cache = self.pidl_persist.borrow_mut();
            if let Some(cached) = cache.get(id) {
                return cached.clone().or_else(|| Some(pidl.as_bytes().to_vec()));
            }
            let persisted = self
                .shell
                .as_ref()
                .and_then(|host| host.persist_virtual_location(id).ok().flatten());
            cache.insert(id.clone(), persisted.clone());
            persisted.or_else(|| Some(pidl.as_bytes().to_vec()))
        };
        session_snapshot_with(&self.core, self.placement, &mut persist)
    }
}

pub(super) fn session_snapshot(core: &AppCore, placement: Option<WindowPlacement>) -> Session {
    // 没有 Shell 的纯逻辑路径：直接使用 `EntryId` 里携带的 PIDL 字节。
    session_snapshot_with(core, placement, &mut |_| None)
}

/// 同上，但允许调用方用 `IPersistIDList` 重新序列化虚拟位置。
///
/// `persist_virtual` 返回 `None` 时退回 `EntryId` 自带的 PIDL 字节：虚拟位置打不开
/// 只影响那一个标签，不能让整份会话丢标签。
pub(super) fn session_snapshot_with(
    core: &AppCore,
    placement: Option<WindowPlacement>,
    persist_virtual: &mut dyn FnMut(&EntryId) -> Option<Vec<u8>>,
) -> Session {
    let active_tab = core.tabs.active_id();
    let mut active = 0;
    let mut locations = Vec::new();
    let mut views = Vec::new();
    let mut searches = Vec::new();
    let mut restores = Vec::new();
    let include_searches = core.settings.restore_tabs_on_start && core.settings.restore_searches;
    let include_restore = core.settings.restore_tabs_on_start;
    for tab in core.tabs.tabs() {
        let location = match &tab.location {
            EntryId::Home => SessionLocation::Home,
            EntryId::ThisPc if core.settings.restore_special => SessionLocation::ThisPc,
            EntryId::Gallery if core.settings.restore_special => SessionLocation::Gallery,
            EntryId::RecycleBin if core.settings.restore_special => SessionLocation::RecycleBin,
            // 网络根跟其他特殊位置同一个开关：不记 UNC 地址，也就没什么隐私代价。
            EntryId::Network if core.settings.restore_special => SessionLocation::Network,
            // 非文件系统位置（MTP / 压缩包内 / 库）：存 PIDL，恢复时交回 Shell 验证。
            // 也走「特殊位置」开关——这些位置往往带着设备名 / 压缩包名。
            EntryId::Pidl(pidl) if core.settings.restore_special => {
                let pidl = persist_virtual(&tab.location)
                    .unwrap_or_else(|| pidl.as_bytes().to_vec());
                SessionLocation::Virtual { pidl, fallback: None }
            }
            EntryId::Path(path) => SessionLocation::Path(path.to_path_buf()),
            _ => continue,
        };
        if active_tab.as_ref() == Some(&tab.id) {
            active = locations.len();
        }
        views.push(match location {
            SessionLocation::Home => None,
            _ => Some(TabView {
                mode: tab.view.mode,
                sort: tab.view.sort.key,
                direction: tab.view.sort.direction,
            }),
        });
        searches.push(if include_searches { tab.search().cloned() } else { None });
        // 视口锚点与选区按身份记：条目增删后锚点失效，恢复时退回列表顶部。
        restores.push(if include_restore {
            Some(TabRestore::new(
                tab.view.restore_anchor.clone(),
                tab.view.restore_remainder,
                tab.selection.clone(),
            ))
        } else {
            None
        });
        locations.push(location);
    }
    // 没有可恢复的位置时也交一份空快照，以覆盖之前已经关掉的本地标签。
    Session::from_locations(locations, active)
        .with_views(views)
        .with_searches(searches)
        .with_restores(restores)
        .with_placement(placement)
}

pub(super) fn load_pinned_folders() -> PinnedFolders {
    load_path_list("quick-access.txt")
}

pub(super) fn save_pinned_folders(pinned: &PinnedFolders) {
    save_path_list("quick-access.txt", pinned, "快速访问固定项");
}

pub(super) fn load_hidden_quick_access() -> PinnedFolders {
    load_path_list("quick-access-hidden.txt")
}

pub(super) fn save_hidden_quick_access(hidden: &PinnedFolders) {
    save_path_list("quick-access-hidden.txt", hidden, "快速访问移除项");
}

/// 「图库 → 管理集锦」添加的额外目录。
pub(super) fn load_gallery_roots() -> GalleryRoots {
    let Some(path) = config_file("gallery-collections.txt") else {
        return GalleryRoots::default();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => GalleryRoots::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => GalleryRoots::default(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "读取 gallery-collections.txt 失败");
            GalleryRoots::default()
        }
    }
}

pub(super) fn save_gallery_roots(roots: &GalleryRoots) {
    let Some(path) = config_file("gallery-collections.txt") else {
        return;
    };
    if let Err(error) = config::write_atomic(&path, roots.serialize().as_bytes()) {
        tracing::warn!(%error, path = %path.display(), "写入图库集锦失败");
    }
}

pub(super) fn load_path_list(name: &str) -> PinnedFolders {
    let Some(path) = config_file(name) else {
        return PinnedFolders::default();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => PinnedFolders::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => PinnedFolders::default(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "读取 {name} 失败");
            PinnedFolders::default()
        }
    }
}

/// 命名工作区（B4）。文件不存在或损坏时按空表处理，对话框照常能新建。
pub(super) fn load_workspace_book() -> cabin_core::workspace::WorkspaceBook {
    let Some(path) = config_file(cabin_core::workspace::workspace_file_name()) else {
        return cabin_core::workspace::WorkspaceBook::default();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => cabin_core::workspace::WorkspaceBook::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            cabin_core::workspace::WorkspaceBook::default()
        }
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "读取工作区失败");
            cabin_core::workspace::WorkspaceBook::default()
        }
    }
}

pub(super) fn save_workspace_book(book: &cabin_core::workspace::WorkspaceBook) {
    let Some(path) = config_file(cabin_core::workspace::workspace_file_name()) else {
        return;
    };
    if let Err(error) = config::write_atomic(&path, book.serialize().as_bytes()) {
        tracing::warn!(%error, path = %path.display(), "写入工作区失败");
    }
}

/// 命令面板的最近使用记录。文件损坏时按空记录处理，面板照常可用。
pub(super) fn load_palette_recent() -> cabin_core::palette::CommandHistory {
    let Some(path) = config_file("palette-recent.txt") else {
        return cabin_core::palette::CommandHistory::new();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => cabin_core::palette::CommandHistory::parse(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            cabin_core::palette::CommandHistory::new()
        }
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "读取命令面板最近使用记录失败");
            cabin_core::palette::CommandHistory::new()
        }
    }
}

pub(super) fn save_palette_recent(history: &cabin_core::palette::CommandHistory) {
    let Some(path) = config_file("palette-recent.txt") else {
        return;
    };
    if let Err(error) = config::write_atomic(&path, history.encode().as_bytes()) {
        tracing::warn!(%error, path = %path.display(), "写入命令面板最近使用记录失败");
    }
}

pub(super) fn save_path_list(name: &str, list: &PinnedFolders, what: &str) {
    let Some(path) = config_file(name) else {
        return;
    };
    if let Err(error) = config::write_atomic(&path, list.serialize().as_bytes()) {
        tracing::warn!(%error, path = %path.display(), "写入{what}失败");
    }
}

/// Windows 路径比较忽略大小写（与 core 的 `PinnedFolders` 保持一致）。
pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    left.to_string_lossy()
        .eq_ignore_ascii_case(&right.to_string_lossy())
}

/// 窗口标题 / 标签标题。
pub(super) fn title_for(path: &Path) -> String {
    // WSL 的命名空间根在原生里叫「Linux」，不是 UNC 服务器名 `wsl.localhost`。
    // 发行版仍按路径最后一段显示（`Ubuntu`），与原生标签一致。
    if cabin_core::breadcrumb::is_wsl_root(path) {
        return cabin_core::tr("Linux").to_string();
    }
    let text = path.to_string_lossy();
    // 盘根显示成 "本地磁盘 (C:)"，与 Explorer 一致
    if text.len() <= 3 && text.ends_with(':') {
        return format!("本地磁盘 ({text})");
    }
    // UNC 的服务器 / 共享根没有 `file_name()` 分量：取最后一段（`\\server` → server、
    // `\\server\share` → share），与原生标签一致。`\\?\` / `\\.\` 设备路径不参与。
    if let Some(rest) = text.strip_prefix("\\\\").or_else(|| text.strip_prefix("//")) {
        if !rest.starts_with('?') && !rest.starts_with('.') {
            if let Some(name) = rest
                .trim_end_matches(['\\', '/'])
                .rsplit(['\\', '/'])
                .next()
                .filter(|name| !name.is_empty())
            {
                return name.to_string();
            }
        }
    }
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| text.into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_survives_missing_directories_and_other_virtual_tabs_are_skipped() {
        let existing = std::env::temp_dir();
        let missing = existing.join("cabin-no-such-home-session-dir-19a7");
        let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
        core.open_tab(EntryId::from(missing), "Missing");
        core.open_tab(EntryId::ThisPc, "此电脑");
        core.open_tab(EntryId::Home, "主页");
        core.open_tab(EntryId::from(existing.clone()), "Local");
        core.switch_tab(2);
        let snapshot = session_snapshot(&core, None);

        let (tabs, active) = resumable_targets(&snapshot);
        assert_eq!(active, Some(0));
        assert_eq!(tabs[0], (EntryId::Home, None));
        assert_eq!(tabs[1].0, EntryId::from(existing));
        assert_eq!(tabs.len(), 2);
    }

    #[test]
    fn opted_in_special_tabs_remap_after_missing_directories() {
        let settings = Settings { restore_special: true, ..Settings::default() };
        let mut core = AppCore::new(ThemeFamily::Win11, settings);
        core.open_tab(EntryId::from(std::env::temp_dir().join("cabin-no-such-special-19a7")), "Missing");
        core.open_tab(EntryId::ThisPc, "此电脑");
        core.open_tab(EntryId::Gallery, "图库");
        core.open_tab(EntryId::RecycleBin, "回收站");
        core.switch_tab(2);
        let snapshot = Session::parse(&session_snapshot(&core, None).serialize());
        let (tabs, active) = resumable_targets(&snapshot);
        assert_eq!(active, Some(1));
        assert_eq!(tabs.into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
            [EntryId::ThisPc, EntryId::Gallery, EntryId::RecycleBin]);
        assert!(Startup::from_session(snapshot).is_some());
    }

    #[test]
    fn network_tab_is_restored_only_when_special_tabs_are_opted_in() {
        let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
        core.open_tab(EntryId::Network, "网络");
        // 默认不记特殊位置：网络根也不写。
        assert!(!session_snapshot(&core, None).serialize().contains("tabnetwork"));

        core.settings.restore_special = true;
        let snapshot = Session::parse(&session_snapshot(&core, None).serialize());
        let (tabs, _) = resumable_targets(&snapshot);
        assert!(tabs.iter().any(|(id, _)| *id == EntryId::Network));
        assert!(Startup::from_session(snapshot).is_some());
    }

    #[test]
    fn search_restore_is_gated_at_both_snapshot_and_startup() {
        let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
        core.open_tab(EntryId::Home, "主页");
        let saved = SavedSearch {
            query: "financial".into(),
            scope: SearchScope::AllDrives,
            root: None,
            show_folders: false,
        };
        core.tabs.active_mut().unwrap().record_search(saved.clone());
        assert!(!session_snapshot(&core, None).serialize().contains("financial"));
        core.settings.restore_searches = true;
        let snapshot = Session::parse(&session_snapshot(&core, None).serialize());
        assert_eq!(restored_tabs(&snapshot, true, false).0[0].search, Some(saved));
        assert!(restored_tabs(&snapshot, false, false).0[0].search.is_none());
        core.settings.restore_tabs_on_start = false;
        assert!(session_snapshot(&core, None).search(0).is_none());
    }

    #[test]
    fn repeated_paths_keep_distinct_queries_after_missing_tabs_are_skipped() {
        let dir = std::env::temp_dir();
        let mut core = AppCore::new(ThemeFamily::Win11, Settings {
            restore_searches: true, ..Settings::default()
        });
        core.open_tab(EntryId::from(dir.join("cabin-no-such-search-19a7")), "missing");
        for query in ["first", "second"] {
            core.open_tab(EntryId::from(dir.clone()), "docs");
            core.tabs.active_mut().unwrap().record_search(SavedSearch {
                query: query.into(),
                scope: SearchScope::CurrentFolderOnly,
                root: Some(dir.clone()),
                show_folders: true,
            });
        }
        let snapshot = Session::parse(&session_snapshot(&core, None).serialize());
        let (tabs, active) = restored_tabs(&snapshot, true, false);
        assert_eq!(active, Some(1));
        assert_eq!(tabs.len(), 2);
        for (tab, query) in tabs.iter().zip(["first", "second"]) {
            let saved = tab.search.as_ref().unwrap();
            assert_eq!(saved.query, query);
            assert_eq!(saved.root.as_ref(), Some(&dir));
            assert!(saved.show_folders);
            assert_eq!(saved.scope, SearchScope::CurrentFolderOnly);
        }
    }

    #[test]
    fn a_secondary_window_with_only_home_is_restorable() {
        let session = Session::from_locations([SessionLocation::Home], 0);
        let startup = Startup::from_session(session.clone()).expect("主页窗口可以恢复");
        assert_eq!(startup.session, Some(session));
    }

    #[test]
    fn server_root_titles_use_the_server_name() {
        assert_eq!(title_for(Path::new(r"\\server")), "server");
        assert_eq!(title_for(Path::new(r"\\server\")), "server");
        // 共享仍按最后一段显示。
        assert_eq!(title_for(Path::new(r"\\server\share")), "share");
        assert_eq!(title_for(Path::new(r"\\server\share\dir")), "dir");
    }

    #[test]
    fn wsl_root_title_is_linux_and_distro_keeps_its_name() {
        assert_eq!(title_for(Path::new(r"\\wsl.localhost")), "Linux");
        assert_eq!(title_for(Path::new(r"\\wsl.localhost\")), "Linux");
        assert_eq!(title_for(Path::new(r"\\wsl$")), "Linux");
        assert_eq!(title_for(Path::new(r"\\wsl.localhost\Ubuntu")), "Ubuntu");
        assert_eq!(title_for(Path::new(r"\\wsl.localhost\Ubuntu\home")), "home");
    }

    /// PIDL 还原失败时按语义位置退回；没有语义位置就跳过，不造空标签。
    #[test]
    fn a_failed_virtual_restore_falls_back_or_is_skipped() {
        let session = Session::from_locations(
            [
                SessionLocation::Virtual {
                    pidl: vec![4u8, 0, 1, 2, 0, 0],
                    fallback: Some(SessionFallback::ThisPc),
                },
                SessionLocation::Virtual {
                    pidl: vec![4u8, 0, 3, 4, 0, 0],
                    fallback: None,
                },
            ],
            0,
        );
        let (tabs, active) = restored_tabs_with(&session, false, false, &mut |_| None);
        assert_eq!(active, Some(0));
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[0].location, EntryId::ThisPc);
    }

    /// Shell 能还原的 PIDL 原样留下，失败路径不影响其它标签。
    #[test]
    fn a_resolvable_virtual_tab_keeps_its_pidl() {
        let pidl = vec![4u8, 0, 9, 9, 0, 0];
        let session = Session::from_locations(
            [
                SessionLocation::Path(std::env::temp_dir()),
                SessionLocation::Virtual { pidl: pidl.clone(), fallback: Some(SessionFallback::Home) },
            ],
            1,
        );
        let (tabs, active) = restored_tabs_with(&session, false, false, &mut |bytes| {
            Some(EntryId::from_pidl(cabin_core::Pidl::from_bytes(bytes.to_vec())))
        });
        assert_eq!(active, Some(1));
        assert_eq!(tabs.len(), 2);
        assert!(matches!(tabs[1].location, EntryId::Pidl(_)));
        assert_ne!(tabs[1].location, EntryId::Home, "能还原时不该退回语义位置");
    }

    /// 快照带上视口锚点、余量与选区，读回来落在同一个标签上。
    #[test]
    fn session_snapshot_records_anchor_remainder_and_selection() {
        let mut core = AppCore::new(ThemeFamily::Win11, Settings::default());
        core.open_tab(EntryId::from(std::env::temp_dir()), "Local");
        let anchor = EntryId::from_path(Path::new("C:/docs/report.pdf"));
        if let Some(tab) = core.tabs.active_mut() {
            tab.view.restore_anchor = Some(anchor.clone());
            tab.view.restore_remainder = 7;
            tab.selection = vec![anchor.clone()];
        }
        let snapshot = Session::parse(&session_snapshot(&core, None).serialize());
        let restore = snapshot.restore(0).expect("应记下恢复状态");
        assert_eq!(restore.anchor, Some(anchor));
        assert_eq!(restore.remainder, 7);
        assert_eq!(restore.selection.len(), 1);
    }
}
