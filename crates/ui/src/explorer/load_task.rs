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
    let parent = Arc::new(EntryId::from_path(Arc::from(path)));
    entries
        .into_iter()
        .map(|entry| {
            let id = EntryId::from_path(path.join(entry.name()));
            Entry::new(id, entry.name().to_string(), Arc::clone(&parent), entry.attrs)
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
    let title = active_host()
        .and_then(|host| host.display_name(&id).ok())
        .unwrap_or_else(|| {
            if network {
                tr("网络").to_string()
            } else {
                tr("此电脑").to_string()
            }
        });
    let disk_parent = address.as_deref().and_then(archive_container_parent);
    // 回收站在原生里是命名空间的根：Shell 给的父级是桌面，照着走会出现「桌面」面包屑、
    // 让「向上」跑进桌面命名空间。这里把它当作根，面包屑只留它自己。
    let recycle_bin = id == EntryId::RecycleBin;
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
    let paste_target = !network && error.is_none()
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

/// 普通类型优先，避免满目录的快捷方式把文件夹和普通文件的图标挤出预算。
pub(super) fn collect_icon_requests<'a>(
    entries: impl Iterator<Item = &'a Entry>,
) -> Vec<(IconKey, EntryId)> {
    let mut seen = HashSet::new();
    let mut requests = Vec::new();
    let mut links = Vec::new();
    for entry in entries {
        if requests.len() >= ICON_BUDGET {
            break;
        }
        let key = &entry.icon_key;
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
                Some(loaded) => {
                    if let Some((key, icon)) = loaded.shared {
                        icons.insert_shared(key, icon);
                    }
                    if let Some(icon) = loaded.overlaid {
                        icons.insert_overlaid(id, icon);
                    }
                }
                // 单个图标失败（Shell 扩展坏了、权限不足）只影响这一种类型。
                None => tracing::debug!(?key, "取图标失败，先用占位"),
            }
        }
        icons
    }

    pub(super) fn lookup_or_load(&self, id: &EntryId, key: IconKey) -> Option<LoadedIcon> {
        let generic_shortcut = key.kind == cabin_core::IconKind::Shortcut && key.shortcut.is_none();
        let px = self.icon_px;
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

/// 一次取图的两层结果。
///
/// `shared`（键 + 图）进「按扩展名共享」的那一层；`overlaid` 只属于这一项。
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

/// 按语义键取一张图标：普通类型走全局 LRU，文件夹不进共享缓存。
///
/// `IconKey::folder()` 只说明「这是文件夹」，并不保证所有位置的文件夹图标相同：
/// WSL 发行版在 Shell 里带 WSL 角标，OneDrive 目录带同步状态角标。一旦把其中任意
/// 一张写进全局缓存，之后所有普通磁盘的文件夹都会复用那张图。
/// 同一目录的文件夹请求在 `collect_icon_requests` 里已按语义键去重成一次 Shell
/// 往返，每个目录各取一次不会放大开销。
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
    let shared_cache = key.kind != cabin_core::IconKind::Folder;
    let badged_key = key.clone().with_overlay(overlay);
    if shared_cache {
        // 查缓存要短锁；Shell 调用可能几十毫秒，必须放在锁外，否则整条图标流水线串行。
        let cache = icons.lock().unwrap_or_else(|poison| poison.into_inner());
        if let Some(badged) = cache.peek(&CacheKey::new(badged_key.clone(), px)) {
            // 同扩展名的兜底图可能已被驱逐，那这一屏就只给带角标的那张。
            let shared = cache
                .peek(&CacheKey::new(key.clone(), px))
                .map(|icon| (key, icon));
            return Some(LoadedIcon {
                shared,
                overlaid: overlay.is_some().then_some(badged),
            });
        }
    }
    let bitmap = load_plain()?;
    let shared = if shared_cache {
        let cached = icons
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .insert(CacheKey::new(key.clone(), px), bitmap);
        Some((key, cached))
    } else {
        Some((key, CachedIcon::new(bitmap)))
    };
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

    /// WSL 的发行版文件夹在 Shell 里带 WSL 角标。它若按 `IconKey::folder()` 进了全局
    /// 缓存，之后再进普通磁盘目录，所有文件夹都会变成那张带角标的图。
    #[test]
    fn folder_icons_are_never_shared_between_directories() {
        let cache = Mutex::new(IconCache::new(8));
        let calls = std::cell::Cell::new(0);
        let make = |value: u8| cabin_core::ports::IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![value, value, value, 255],
        };
        let shared_of = |loaded: LoadedIcon| loaded.shared.map(|(_, icon)| icon).expect("共享图标");
        let folder = |value: u8| {
            shared_of(
                resolve_icon(&cache, IconKey::folder(), 48, None, || {
                    calls.set(calls.get() + 1);
                    Some(make(value))
                }, || None)
                .expect("文件夹图标"),
            )
        };
        let wsl = folder(1);
        let local = folder(2);
        assert_eq!(calls.get(), 2, "每个目录的文件夹都应重新问 Shell");
        assert_ne!(wsl.png, local.png);
        assert!(cache.lock().unwrap().is_empty(), "文件夹图标不能写进全局缓存");

        let file = |value: u8| {
            shared_of(
                resolve_icon(&cache, IconKey::file("report.txt"), 48, None, || {
                    calls.set(calls.get() + 1);
                    Some(make(value))
                }, || None)
                .expect("文件图标"),
            )
        };
        let first = file(3);
        let second = file(4);
        assert_eq!(calls.get(), 3, "同一扩展名仍按全局缓存复用");
        assert_eq!(first.png, second.png);
        assert_eq!(cache.lock().unwrap().len(), 1);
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
