//! 后台目录枚举与图标加载。两阶段独立交付，目录列表可以先显示。
use super::*;

/// 虚拟位置的面包屑：沿 Shell 父 PIDL 走到最上层，再反转成「根 → 当前」。
///
/// 最多 16 段：命名空间偶尔会给出成环的父级（设备根 / 特殊处理器的已知怪癖），
/// 去重 + 上限保证不会在加载线程里转圈。
pub(super) fn virtual_crumbs(
    host: &ShellHost,
    current: &EntryId,
    title: &str,
    cancel: &CancelToken,
) -> Vec<(String, EntryId)> {
    let mut chain: Vec<(String, EntryId)> = Vec::new();
    let mut node = Some(current.clone());
    while let Some(id) = node {
        if cancel.is_cancelled()
            || chain.len() >= 16
            || chain.iter().any(|(_, existing)| existing == &id)
        {
            break;
        }
        let label = if &id == current {
            title.to_string()
        } else {
            host.display_name(&id)
                .unwrap_or_else(|_| "…".to_string())
        };
        chain.push((label, id.clone()));
        if cancel.is_cancelled() {
            break;
        }
        node = host.parent(&id).ok().flatten();
    }
    chain.reverse();
    chain
}

/// 先枚举本地路径，必要时用 Shell 兜底。图标请求在枚举线程去重，避免 UI 再扫一遍大目录。
pub(super) fn load_directory(
    path: PathBuf,
    shell: Option<&ShellHost>,
    revision: u64,
    cancel: &CancelToken,
) -> Msg {
    let result = enumerate_path(&path, shell, cancel);
    let (mut entries, error) = match result {
        Ok(entries) => (entries, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    for entry in entries.iter_mut().take_while(|_| !cancel.is_cancelled()) {
        cabin_fs_win::cloud::annotate(entry);
    }
    let icon_requests = collect_icon_requests(entries.iter().take_while(|_| !cancel.is_cancelled()));
    Msg::Loaded {
        revision,
        location: path,
        entries,
        icon_requests,
        error,
    }
}

fn enumerate_path(path: &Path, shell: Option<&ShellHost>, cancel: &CancelToken) -> PortResult<Vec<Entry>> {
    enumerate_dir(path, cancel).or_else(|error| {
        cancel.check()?;
        let host = shell.ok_or(error)?;
        let id = host.resolve(path.to_string_lossy().as_ref())?;
        cancel.check()?;
        let entries = host.enum_folder(&id, cancel)?;
        Ok(rebase_server_shares(path, entries))
    })
}

/// 服务器根（`\\server`）经 Shell 枚举出来的是共享，身份是 PIDL。
///
/// 把共享改写成 `\\server\share` 的路径身份：双击后走本地目录通路（目录监听、快照、
/// 列与「向上」按路径算），与原生把共享当文件夹一致。Shell 对服务器根只返回目录，
/// 所以重建条目不会丢文件属性。
fn rebase_server_shares(path: &Path, entries: Vec<Entry>) -> Vec<Entry> {
    if cabin_shell_win::unc_server_root(&path.to_string_lossy()).is_none() {
        return entries;
    }
    let wsl = breadcrumb::is_wsl_root(path);
    let parent = Arc::new(EntryId::from_path(Arc::from(path)));
    entries
        .into_iter()
        .map(|entry| {
            // Linux 列表和导航树共用发行版名，不能把 Shell 追加的服务器名拼进共享路径。
            let name = if wsl { breadcrumb::wsl_distro_label(entry.name()) } else { entry.name() };
            let id = EntryId::from_path(path.join(name));
            Entry::new(id, name, Arc::clone(&parent), entry.attrs)
        })
        .collect()
}

/// 路径段菜单只读取一层子目录，和文件列表共用本地快路径及 Shell 回退。
pub(super) fn load_crumb_folders(
    parent: &EntryId,
    shell: Option<&ShellHost>,
    cancel: &CancelToken,
    show_hidden: bool,
    show_system: bool,
) -> PortResult<Vec<Entry>> {
    let entries = if let Some(path) = parent.as_path() {
        enumerate_path(path, shell, cancel)?
    } else {
        shell.ok_or(PortError::Unsupported("Shell 线程不可用"))?.enum_folder(parent, cancel)?
    };
    cancel.check()?;
    Ok(visible_crumb_folders(entries, show_hidden, show_system))
}

fn visible_crumb_folders(mut entries: Vec<Entry>, show_hidden: bool, show_system: bool) -> Vec<Entry> {
    use cabin_core::sort::NameOrder;

    entries.retain(|entry| entry.is_dir && entry.attrs.is_visible(show_hidden, show_system));
    let names: &dyn NameOrder = if entries.first().is_some_and(|entry| entry.network.is_some()) {
        &cabin_core::sort::NetworkNameOrder
    } else {
        &WindowsNameOrder
    };
    entries.sort_by(|left, right| names.compare(left.name(), right.name()));
    entries
}

/// 枚举虚拟位置：标题、条目、父级都由 Shell 提供。
pub(super) fn load_virtual_directory(
    id: EntryId,
    host: Option<&ShellHost>,
    revision: u64,
    cancel: &CancelToken,
) -> Msg {
    let active_host = || host.filter(|_| !cancel.is_cancelled());
    let address = active_host().and_then(|host| host.parsing_name(&id).ok());
    // 「网络」在原生里是顶层位置：地址栏只显示一段「网络」，向上不再回到桌面。
    let network = id == EntryId::Network || is_network_address(address.as_deref());
    let id = if network { EntryId::Network } else { id };
    let recycle_bin = id == EntryId::RecycleBin;
    let title = if recycle_bin {
        tr("回收站").to_string()
    } else {
        active_host()
            .and_then(|host| host.display_name(&id).ok())
            .unwrap_or_else(|| tr(if network { "网络" } else { "此电脑" }).to_string())
    };
    let disk_parent = address.as_deref().and_then(archive_container_parent);
    // 回收站在原生里是命名空间的根：Shell 给的父级是桌面，照着走会出现「桌面」面包屑、
    // 让「向上」跑进桌面命名空间。这里把它当作根，面包屑只留它自己。
    let parent = if recycle_bin || network {
        None
    } else {
        disk_parent
            .clone()
            .or_else(|| active_host().and_then(|host| host.parent(&id).ok().flatten()))
    };
    let mut crumbs = if recycle_bin || network {
        vec![(title.clone(), id.clone())]
    } else {
        active_host()
            .map(|host| virtual_crumbs(host, &id, &title, cancel))
            .unwrap_or_default()
    };
    if let (Some(disk_parent), Some(index)) = (disk_parent, crumbs.len().checked_sub(2)) {
        crumbs[index].1 = disk_parent;
    }
    let result = cancel.check().and_then(|()| {
        host.ok_or(PortError::Unsupported("Shell 线程不可用"))?
            .enum_folder(&id, cancel)
    });
    let (entries, error) = match result {
        Ok(entries) => (entries, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    let icon_requests = collect_icon_requests(entries.iter().take_while(|_| !cancel.is_cancelled()));
    let paste_target = !network && !recycle_bin && error.is_none()
        && active_host().is_some_and(|host| host.clipboard_target(&id).unwrap_or(false));
    Msg::LoadedVirtual {
        revision,
        location: id,
        title,
        parent,
        address,
        crumbs,
        paste_target,
        entries,
        icon_requests,
        error,
    }
}

fn archive_container_parent(address: &str) -> Option<EntryId> {
    let path = Path::new(address);
    // 压缩包内的解析名不是磁盘文件。只在归档根部切回普通文件夹。
    if path.is_absolute() && cabin_core::archive::is_archive_path(path) && path.is_file() {
        return path.parent().map(|parent| EntryId::from_path(Arc::from(parent)));
    }
    None
}

/// 普通类型优先，避免满目录的快捷方式把普通文件的图标挤出预算。
///
/// 文件夹图标按项收集：`IconKey::folder()` 只说明「这是文件夹」，同一目录里不同文件夹
/// 可以有自定义图标或不同的 WSL / OneDrive 角标。按语义键去重会让整目录共用第一个
/// 文件夹的图，所以逐个请求，并用独立的 `FOLDER_ICON_BUDGET`，不占普通类型的名额。
pub(super) fn collect_icon_requests<'a>(
    entries: impl Iterator<Item = &'a Entry>,
) -> Vec<(IconKey, EntryId)> {
    let mut seen = HashSet::new();
    let mut requests = Vec::new();
    let mut links = Vec::new();
    let mut folders = Vec::new();
    for entry in entries {
        let key = &entry.icon_key;
        if key.kind == cabin_core::IconKind::Folder {
            if folders.len() < FOLDER_ICON_BUDGET {
                folders.push((key.clone(), entry.id.clone()));
            }
            continue;
        }
        if requests.len() >= ICON_BUDGET {
            continue;
        }
        if let Some(fallback) = key.shortcut_fallback() {
            if links.len() < ICON_BUDGET {
                links.push((key.clone(), entry.id.clone()));
            }
            if seen.insert(fallback.clone()) {
                requests.push((fallback, entry.id.clone()));
            }
        } else if !seen.contains(key) {
            seen.insert(key.clone());
            requests.push((key.clone(), entry.id.clone()));
        }
    }
    requests.extend(links.into_iter().take(ICON_BUDGET - requests.len()));
    requests.extend(folders);
    requests
}

pub(super) struct IconTask {
    pub(super) shell: ShellHost,
    pub(super) icons: Arc<Mutex<IconCache>>,
    pub(super) icon_px: u32,
}

impl IconTask {
    pub(super) fn run(
        &self,
        items: Vec<(IconKey, EntryId)>,
        is_cancelled: impl Fn() -> bool,
    ) -> LoadedIcons {
        let mut icons = LoadedIcons::default();
        for (key, id) in items {
            if is_cancelled() {
                break;
            }
            match self.lookup_or_load(&id, key.clone()) {
                Some(loaded) => store_loaded_icon(&mut icons, id, &key, loaded),
                // 单个图标失败（Shell 扩展坏了、权限不足）只影响这一项或这一种类型。
                None => tracing::debug!(?key, "取图标失败，先用占位"),
            }
        }
        icons
    }

    pub(super) fn lookup_or_load(&self, id: &EntryId, key: IconKey) -> Option<LoadedIcon> {
        let px = self.icon_px;
        if key.kind == cabin_core::IconKind::Folder {
            // 文件夹图标逐项问 Shell：一次 `icon_with_overlay` 同时拿普通图与合成角标图，
            // 既不查也不写按类型共享的全局缓存。自定义图标与 WSL / OneDrive 角标只属于
            // 这一个目录，不能让同目录其它文件夹复用。
            let icon = self.shell.icon_with_overlay(id, px).ok()?;
            return Some(LoadedIcon {
                shared: None,
                overlaid: Some(CachedIcon::new(icon.badged.unwrap_or(icon.bitmap))),
            });
        }
        let generic_shortcut = key.kind == cabin_core::IconKind::Shortcut && key.shortcut.is_none();
        // 角标要在查缓存之前知道：带角标与不带角标是两张图，同一个键会把其中一张
        // 发给整类文件。这一步只读角标号，不取图。
        let overlay = self.shell.icon_overlay(id).ok().flatten();
        resolve_icon(
            &self.icons,
            key,
            px,
            overlay,
            || {
                if generic_shortcut {
                    let extension = id.as_path()?.extension()?.to_str()?;
                    self.shell.file_type_icon(extension, px).ok()
                } else {
                    self.shell.icon_for(id, px).ok()
                }
            },
            || {
                self.shell
                    .icon_with_overlay(id, px)
                    .ok()
                    .and_then(|icon| icon.badged)
            },
        )
    }
}

/// 把一次取图结果放进当前屏幕的图标快照。
///
/// 文件夹按项存：共享层的键只有 `IconKey::folder()`，混进去会让整目录的文件夹都显示
/// 第一个文件夹的图（自定义图标或角标会污染其它文件夹）。带角标的文件同样只属于该项。
fn store_loaded_icon(icons: &mut LoadedIcons, id: EntryId, key: &IconKey, loaded: LoadedIcon) {
    if key.kind == cabin_core::IconKind::Folder {
        if let Some(icon) = loaded.overlaid.or_else(|| loaded.shared.map(|(_, icon)| icon)) {
            icons.insert_overlaid(id, icon);
        }
        return;
    }
    if let Some((key, icon)) = loaded.shared {
        icons.insert_shared(key, icon);
    }
    if let Some(icon) = loaded.overlaid {
        icons.insert_overlaid(id, icon);
    }
}

/// 一次取图的结果。
///
/// `shared`（键 + 图）进「按类型共享」层；`overlaid` 只属于这一项——带角标的文件，
/// 以及图标随目录变化的文件夹（文件夹在 [`store_loaded_icon`] 里单独路由）。
pub(super) struct LoadedIcon {
    pub(super) shared: Option<(IconKey, CachedIcon)>,
    pub(super) overlaid: Option<CachedIcon>,
}

impl IconTask {
    /// 只有测试需要直接看缓存统计；生产路径统一走 [`resolve_icon`]。
    #[cfg(test)]
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, IconCache> {
        // 图标缓存是纯粹的加速结构：锁中毒（后台线程 panic）时按"不用缓存"继续，
        // 不该让整个窗口跟着挂掉。
        self.icons.lock().unwrap_or_else(|poison| poison.into_inner())
    }
}

/// 按语义键取一张按类型共享的图标：普通类型走全局 LRU。
///
/// 文件夹不走这里（见 [`IconTask::lookup_or_load`]）：`IconKey::folder()` 只说明
/// 「这是文件夹」，并不保证所有位置的文件夹图标相同——自定义图标、WSL 发行版的
/// WSL 角标、OneDrive 目录的同步状态角标都只属于那个目录。
///
/// 带角标的图（`overlay` 非空）另开一个缓存桶：「同扩展名」不代表「同角标」，
/// 混用会让一张联机文件的图发给整类本地文件。
fn resolve_icon(
    icons: &Mutex<IconCache>,
    key: IconKey,
    px: u32,
    overlay: Option<u8>,
    load_plain: impl FnOnce() -> Option<cabin_core::ports::IconBitmap>,
    load_badged: impl FnOnce() -> Option<cabin_core::ports::IconBitmap>,
) -> Option<LoadedIcon> {
    let badged_key = key.clone().with_overlay(overlay);
    // 查缓存要短锁；Shell 调用可能几十毫秒，必须放在锁外，否则整条图标流水线串行。
    {
        let cache = icons.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some(badged) = cache.peek(&CacheKey::new(badged_key.clone(), px)) {
            // 同扩展名的兜底图可能已被驱逐，那这一屏就只给带角标的那张。
            let shared = cache
                .peek(&CacheKey::new(key.clone(), px))
                .map(|icon| (key.clone(), icon));
            return Some(LoadedIcon {
                shared,
                overlaid: overlay.is_some().then_some(badged),
            });
        }
    }
    let bitmap = load_plain()?;
    let cached = icons
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .insert(CacheKey::new(key.clone(), px), bitmap);
    let shared = Some((key, cached));
    let badged = match overlay {
        Some(_) => load_badged().map(|bitmap| {
            icons
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .insert(CacheKey::new(badged_key, px), bitmap)
        }),
        None => None,
    };
    Some(LoadedIcon {
        shared,
        overlaid: badged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两个文件夹各有自己的图：文件夹结果必须按项存，不能落到只有 `IconKey::folder()`
    /// 的共享层，否则整目录都会显示第一个文件夹的图（自定义图标会污染其它文件夹）。
    #[test]
    fn folder_icons_are_stored_per_entry() {
        let dir = Path::new(r"C:\icons");
        let parent = Arc::new(EntryId::from(dir));
        let folder = |name: &str| {
            Entry::new(
                EntryId::from(dir.join(name)),
                name,
                Arc::clone(&parent),
                FileAttrs::DIRECTORY,
            )
        };
        let custom = folder("custom");
        let plain = folder("plain");
        let make = |value: u8| {
            CachedIcon::new(cabin_core::ports::IconBitmap {
                width: 1,
                height: 1,
                pixels: vec![value, value, value, 255],
            })
        };
        let mut icons = LoadedIcons::default();
        store_loaded_icon(
            &mut icons,
            custom.id.clone(),
            &custom.icon_key,
            LoadedIcon {
                shared: None,
                overlaid: Some(make(1)),
            },
        );
        assert_eq!(icons.len(), 1);
        assert_eq!(icons.iter_shared().count(), 0, "文件夹不能进按类型共享层");
        assert!(
            icons.get(&plain).is_none(),
            "还没取到图的文件夹不能借用同目录其它文件夹的图标"
        );
        store_loaded_icon(
            &mut icons,
            plain.id.clone(),
            &plain.icon_key,
            LoadedIcon {
                shared: None,
                overlaid: Some(make(2)),
            },
        );
        assert_ne!(
            icons.get(&custom).expect("自定义文件夹图标").png,
            icons.get(&plain).expect("普通文件夹图标").png
        );
        assert_eq!(icons.len(), 2);
    }

    /// 普通文件仍按扩展名共享：同扩展名第二次直接命中全局缓存。
    #[test]
    fn file_icons_still_share_the_type_layer() {
        let cache = Mutex::new(IconCache::new(8));
        let calls = std::cell::Cell::new(0);
        let make = |value: u8| cabin_core::ports::IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![value, value, value, 255],
        };
        let file = |value: u8| {
            resolve_icon(
                &cache,
                IconKey::file("report.txt"),
                48,
                None,
                || {
                    calls.set(calls.get() + 1);
                    Some(make(value))
                },
                || None,
            )
            .and_then(|loaded| loaded.shared)
            .map(|(_, icon)| icon)
            .expect("文件图标")
        };
        let first = file(3);
        let second = file(4);
        assert_eq!(calls.get(), 1, "同一扩展名仍按全局缓存复用");
        assert_eq!(first.png, second.png);
        assert_eq!(cache.lock().unwrap().len(), 1);
    }

    /// 同一目录的两个文件夹必须各发一条请求；同扩展名的文件仍只请求一次。
    #[test]
    fn folders_are_requested_individually() {
        let dir = Path::new(r"C:\icons");
        let parent = Arc::new(EntryId::from(dir));
        let folder = |name: &str| {
            Entry::new(
                EntryId::from(dir.join(name)),
                name,
                Arc::clone(&parent),
                FileAttrs::DIRECTORY,
            )
        };
        let file = |name: &str| {
            Entry::new(
                EntryId::from(dir.join(name)),
                name,
                Arc::clone(&parent),
                FileAttrs::default(),
            )
        };
        let entries = [
            folder("custom"),
            file("a.txt"),
            folder("plain"),
            file("b.TXT"),
        ];
        let requests = collect_icon_requests(entries.iter());
        let folder_ids: Vec<_> = requests
            .iter()
            .filter(|(key, _)| key.kind == cabin_core::IconKind::Folder)
            .map(|(_, id)| id.clone())
            .collect();
        assert_eq!(
            folder_ids,
            vec![entries[0].id.clone(), entries[2].id.clone()],
            "文件夹不能按 IconKey::folder() 去重成一条"
        );
        assert_eq!(
            requests
                .iter()
                .filter(|(key, _)| key.kind == cabin_core::IconKind::File)
                .count(),
            1,
            "同扩展名的文件仍共用一次请求"
        );
    }

    /// 文件夹再多也不能把普通文件类型的请求挤出预算。
    #[test]
    fn many_folders_do_not_starve_file_types() {
        let dir = Path::new(r"C:\icons");
        let parent = Arc::new(EntryId::from(dir));
        let mut entries: Vec<_> = (0..FOLDER_ICON_BUDGET + 5)
            .map(|n| {
                Entry::new(
                    EntryId::from(dir.join(format!("d{n}"))),
                    format!("d{n}"),
                    Arc::clone(&parent),
                    FileAttrs::DIRECTORY,
                )
            })
            .collect();
        entries.push(Entry::new(
            EntryId::from(dir.join("report.txt")),
            "report.txt",
            Arc::clone(&parent),
            FileAttrs::default(),
        ));
        let requests = collect_icon_requests(entries.iter());
        let folders = requests
            .iter()
            .filter(|(key, _)| key.kind == cabin_core::IconKind::Folder)
            .count();
        assert_eq!(folders, FOLDER_ICON_BUDGET);
        assert!(
            requests
                .iter()
                .any(|(key, _)| *key == IconKey::file("report.txt")),
            "文件类型请求不能被文件夹预算挤掉"
        );
    }

    /// 角标是每项的事实：带云角标的 `report.txt` 不能把自己那张图发给同扩展名的本地文件。
    #[test]
    fn overlaid_icons_stay_separate_from_plain_ones() {
        let cache = Mutex::new(IconCache::new(8));
        let make = |value: u8| cabin_core::ports::IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![value, value, value, 255],
        };
        let cloud = resolve_icon(
            &cache,
            IconKey::file("report.txt"),
            48,
            Some(3),
            || Some(make(1)),
            || Some(make(2)),
        )
        .expect("联机文件的图标");
        let plain = cloud.shared.as_ref().map(|(_, icon)| Arc::clone(&icon.png));
        assert_eq!(plain.as_deref(), Some(&CachedIcon::new(make(1)).png[..]));
        let badged = cloud.overlaid.as_ref().map(|icon| Arc::clone(&icon.png));
        assert_eq!(badged.as_deref(), Some(&CachedIcon::new(make(2)).png[..]));

        // 同扩展名、没有角标的本地文件：共享层命中，且不能拿到带角标的那张。
        let local = resolve_icon(
            &cache,
            IconKey::file("report.txt"),
            48,
            None,
            || panic!("不带角标的图应命中共享缓存"),
            || panic!("没有角标就不该取带角标的图"),
        )
        .expect("本地文件的图标");
        assert!(local.overlaid.is_none());
        assert_eq!(
            local.shared.as_ref().map(|(_, icon)| Arc::clone(&icon.png)).as_deref(),
            Some(&CachedIcon::new(make(1)).png[..])
        );
    }

    #[test]
    fn link_icons_cannot_starve_regular_file_types() {
        let dir = Path::new(r"C:\links");
        let make = |name: String| Entry::new(
            EntryId::from(dir.join(&name)), name, Arc::new(EntryId::from(dir)), cabin_core::FileAttrs::default(),
        );
        let mut entries: Vec<_> = (0..ICON_BUDGET + 1).map(|n| make(format!("{n}.lnk"))).collect();
        entries.push(make("report.txt".into()));
        let requests = collect_icon_requests(entries.iter());
        assert_eq!(requests.len(), ICON_BUDGET);
        assert_eq!(requests[0].0, entries[0].icon_key.shortcut_fallback().expect("快捷方式备用键"));
        assert_eq!(requests[1].0, IconKey::file("report.txt"));
        assert_ne!(requests[2].0, requests[3].0);
    }

    #[test]
    fn crumb_menu_lists_only_visible_child_folders_in_natural_order() {
        let dir = Path::new(r"C:\test");
        let parent = Arc::new(EntryId::from(dir));
        let entries = || [
            ("folder10", FileAttrs::DIRECTORY),
            ("readme.txt", FileAttrs::default()),
            ("folder2", FileAttrs::DIRECTORY),
            ("folder1", FileAttrs::DIRECTORY | FileAttrs::SYSTEM),
            ("folder3", FileAttrs::DIRECTORY | FileAttrs::HIDDEN),
        ]
        .map(|(name, attrs)| Entry::new(EntryId::from(dir.join(name)), name, Arc::clone(&parent), attrs));
        let visible = visible_crumb_folders(entries().into(), false, false);
        assert_eq!(visible.iter().map(Entry::name).collect::<Vec<_>>(), ["folder2", "folder10"]);
        let visible_with_hidden = visible_crumb_folders(entries().into(), true, false);
        assert_eq!(visible_with_hidden.iter().map(Entry::name).collect::<Vec<_>>(), ["folder2", "folder3", "folder10"]);
    }

    #[test]
    fn cancelled_directory_load_does_not_fall_back_to_shell() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));

        let Msg::Loaded { entries, icon_requests, error, .. } = load_directory(path, None, 1, &cancel) else {
            panic!("本地目录应产生 Loaded 消息");
        };
        assert!(entries.is_empty());
        assert!(icon_requests.is_empty());
        assert_eq!(error, Some(PortError::Cancelled.to_string()));
    }

    #[test]
    fn wsl_root_lists_plain_distro_names_and_keeps_the_unc_target() {
        for root in [r"\\wsl.localhost", r"\\wsl$"] {
            let path = Path::new(root);
            let entry = Entry::new(
                EntryId::ThisPc,
                format!("Ubuntu ({root})"),
                Arc::new(EntryId::from(path)),
                FileAttrs::DIRECTORY,
            );
            let entries = rebase_server_shares(path, vec![entry]);
            assert_eq!(entries[0].name(), "Ubuntu");
            assert_eq!(entries[0].id, EntryId::from(path.join("Ubuntu")));
        }
    }

    #[test]
    fn server_root_shares_are_rebased_to_unc_paths() {
        use cabin_core::id::Pidl;
        let path = Path::new(r"\\server");
        let shell_parent = Arc::new(EntryId::from_pidl(Pidl::from_bytes([1, 2, 0, 0].as_slice())));
        let entries: Vec<Entry> = ["kuo", "Ubuntu"]
            .into_iter()
            .map(|name| {
                Entry::new(
                    EntryId::from_pidl(Pidl::from_bytes([3, 0, 0].as_slice())),
                    name,
                    Arc::clone(&shell_parent),
                    FileAttrs::DIRECTORY,
                )
            })
            .collect();

        let rebased = rebase_server_shares(path, entries);
        assert_eq!(rebased[0].id, EntryId::from_path(Path::new(r"\\server\kuo")));
        assert_eq!(rebased[1].id, EntryId::from_path(Path::new(r"\\server\Ubuntu")));
        assert_eq!(rebased[0].parent.as_ref(), &EntryId::from_path(path));
        assert!(rebased.iter().all(|entry| entry.is_dir && !entry.is_virtual));

        // 普通目录保持 Shell 给的身份，不按名字重拼路径。
        let local = rebase_server_shares(
            Path::new(r"C:\test"),
            vec![Entry::new(
                EntryId::from_pidl(Pidl::from_bytes([4, 0, 0].as_slice())),
                "folder",
                Arc::clone(&shell_parent),
                FileAttrs::DIRECTORY,
            )],
        );
        assert!(matches!(&local[0].id, EntryId::Pidl(_)));
    }
}
