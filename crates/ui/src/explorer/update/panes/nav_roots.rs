use super::*;

/// 只有 Shell 确认过服务器名的设备才有可浏览的 UNC 根，打印机等留在网络页。
fn network_children(entries: Vec<Entry>) -> Vec<(String, PathBuf)> {
    let mut seen = HashSet::new();
    let mut children: Vec<_> = entries.into_iter().filter_map(|entry| {
        let server = entry.network.as_ref()?.server.as_deref()?;
        if !seen.insert(server.to_lowercase()) {
            return None;
        }
        Some((entry.name().to_owned(), entry.navigation_target().as_path()?.to_owned()))
    }).collect();
    children.sort_by_cached_key(|(label, _)| label.to_lowercase());
    children
}

impl ExplorerView {
    /// 展开才请求网络发现。折叠时丢弃结果，再次展开可复用仍在进行的同一轮发现。
    pub(in crate::explorer) fn toggle_network_tree(&mut self, context: &ComponentContext<Self>) {
        use cabin_core::ShellPort;
        if self.nav_expanded.remove(NETWORK_KEY) {
            self.nav_children.remove(NETWORK_KEY);
            return;
        }
        self.nav_expanded.insert(NETWORK_KEY.to_owned());
        if self.nav_child_loads.contains_key(NETWORK_KEY) {
            return;
        }
        let shell = self.shell.clone();
        let task = context.spawn_background(move |_| {
            let cancel = CancelToken::new();
            let result = match shell {
                Some(host) => host.enum_folder(&EntryId::Network, &cancel)
                    .map(network_children).map_err(|error| error.to_string()),
                None => Ok(cabin_shell_win::network_servers(&cancel).into_iter().map(|name| {
                    let path = PathBuf::from(format!(r"\\{name}"));
                    (name, path)
                }).collect()),
            };
            Msg::NavChildren { key: NETWORK_KEY.to_owned(), result }
        });
        self.nav_child_loads.insert(NETWORK_KEY.to_owned(), task);
    }

    /// 展开导航树，把当前文件夹露出来（原生进入目录时默认这样做）。
    ///
    /// 只展开祖先、不展开当前目录本身：原生让当前文件夹处于选中态，
    /// 展开它反而会把它的子目录铺开。祖先的子项走与点击箭头同一条惰性加载。
    pub(in crate::explorer) fn expand_nav_to(
        &mut self,
        path: &Path,
        context: &ComponentContext<Self>,
    ) {
        // 相对路径在树里没有对应节点；盘根本身没有祖先，但仍要把「此电脑」展开，
        // 否则当前盘符那一行根本不可见。
        if !path.is_absolute() {
            return;
        }
        // 盘符行挂在「此电脑」下面，不展开它祖先链根本不可见。
        self.nav_this_pc_expanded = true;
        // WSL 的「Linux」节点不在 `Path::ancestors` 里：`\\wsl.localhost\Ubuntu` 对 Path 来说
        // 已经是 UNC 共享根（没有父目录），再上一级只有 Shell 认得。进发行版时手动展开。
        if self.wsl.root.as_deref().is_some_and(|root| path_within(root, path)) {
            self.nav_wsl_expanded = true;
        }
        let chain = nav_ancestors(path);
        for dir in chain {
            let key = Self::nav_key(&dir);
            self.nav_expanded.insert(key.clone());
            self.load_nav_children(key, dir, context);
        }
    }

    pub(in crate::explorer) fn load_nav_children(
        &mut self,
        key: String,
        path: PathBuf,
        context: &ComponentContext<Self>,
    ) {
        if self.nav_children.contains_key(&key) || self.nav_child_loads.contains_key(&key) {
            return;
        }
        let task_key = key.clone();
        let task = context.spawn_background(move |_| {
            let cancel = CancelToken::new();
            let result = enumerate_dir(&path, &cancel)
                .map(nav_children)
                .map_err(|error| error.to_string());
            Msg::NavChildren { key: task_key, result }
        });
        self.nav_child_loads.insert(key, task);
    }

    /// 是否用桌面命名空间镜像导航窗格：开关打开**且**枚举到内容。
    ///
    /// 枚举失败（空列表）时必须退回原来的固定五项，否则导航窗格会整个少掉
    /// 库 / 控制面板 / 回收站——用户看到的是"开关一开，导航变空了"。
    pub(in crate::explorer) fn desktop_mirror_active(all_folders: bool, places: usize) -> bool {
        all_folders && places > 0
    }

    /// 导航行 / 图标缓存里的键：真实目录用路径，命名空间项用「desktop:+GUID」。
    ///
    /// 前缀是为了不和路径键撞车（小写路径不会以 `desktop:` 开头），
    /// GUID 部分走 `normalize_namespace`，`shell:::{…}` 与 `::{…}` 得到同一个键。
    pub(in crate::explorer) fn desktop_place_key(place: &DesktopPlace) -> String {
        match (&place.path, &place.namespace) {
            (Some(path), _) => Self::nav_key(path),
            (None, Some(namespace)) => {
                format!("desktop:{}", cabin_core::ports::normalize_namespace(namespace))
            }
            (None, None) => String::new(),
        }
    }

    /// 「显示所有文件夹」的桌面命名空间：懒加载一次。
    ///
    /// 只在开关打开时才问 Shell（不开的用户白付一次枚举），失败后不再重试；
    /// 关掉开关会把"已问过"复位，再打开时重新试一次。
    pub(in crate::explorer) fn sync_desktop_places(&mut self, context: &ComponentContext<Self>) {
        if !self.core.settings.nav_all_folders {
            self.desktop_places_requested = false;
            return;
        }
        if self.desktop_places_requested || self.desktop_places_load.is_some() {
            return;
        }
        let Some(host) = self.shell.clone() else {
            return;
        };
        self.desktop_places_requested = true;
        self.desktop_places_load = Some(context.spawn_background(move |_| {
            Msg::DesktopPlacesLoaded(host.desktop_places().unwrap_or_default())
        }));
    }

    /// 按原因位重读导航根。
    ///
    /// 只有被点名的根才付出代价：Shell 枚举与注册表读取都不是免费的。
    /// `WslDistros` 的枚举由 `cabin_shell_win::wsl` 按注册表签名门控，集合没变时
    /// 只读几个键，不会唤醒 WSL 服务。
    pub(in crate::explorer) fn refresh_nav_roots(
        &mut self,
        reasons: NavRootReasons,
        context: &ComponentContext<Self>,
    ) {
        if reasons.contains(NavRootReasons::QUICK_ACCESS) {
            self.load_quick_access(context);
        }
        if reasons.contains(NavRootReasons::THIS_PC) {
            self.load_this_pc_places(context);
        }
        if reasons.contains(NavRootReasons::DESKTOP_PLACES) && self.core.settings.nav_all_folders {
            self.desktop_places_requested = false;
            self.sync_desktop_places(context);
        }
        // 快速访问的回执已经捎带 OneDrive 根；同一轮里不再重读一次注册表。
        if reasons.contains(NavRootReasons::ONEDRIVE_ROOTS)
            && !reasons.contains(NavRootReasons::QUICK_ACCESS)
        {
            self.load_onedrive_roots(context);
        }
        if reasons.contains(NavRootReasons::WSL_DISTROS) {
            self.load_wsl_places(context);
        }
        // 库清单也是 Shell 命名空间的一部分：展开着就跟着重读，新建 / 删除库会在
        // 通知到达后约 600ms 内反映到导航窗格。
        if self.nav_libraries_expanded {
            self.load_library_places(context);
        }
    }

    /// Shell 命名空间变化后的全量重读：保留旧入口，等价于 [`Self::refresh_nav_roots`]
    /// 传全部原因。
    pub(in crate::explorer) fn refresh_namespace_roots(
        &mut self,
        context: &ComponentContext<Self>,
    ) {
        self.refresh_nav_roots(NavRootReasons::ALL, context);
    }

    pub(in crate::explorer) fn accept_desktop_places(
        &mut self,
        places: Vec<DesktopPlace>,
        context: &ComponentContext<Self>,
    ) {
        self.desktop_places_load = None;
        if places == self.desktop_places {
            return;
        }
        self.desktop_places = places;
        self.load_desktop_place_icons(context);
        self.bump_rows();
    }

    /// 为桌面镜像项取一轮导航图标（16 DIP）。键与 `desktop_place_key` 一致。
    pub(in crate::explorer) fn load_desktop_place_icons(&self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        let requests: Vec<(String, EntryId)> = self
            .desktop_places
            .iter()
            .map(|place| (Self::desktop_place_key(place), place.location.clone()))
            .filter(|(key, _)| !key.is_empty())
            .collect();
        if requests.is_empty() {
            return;
        }
        context.spawn_background(move |_| {
            let icons = requests
                .iter()
                .filter_map(|(key, id)| {
                    let bitmap = host.icon_for(id, NAV_ICON_PX).ok()?;
                    Some((key.clone(), CachedIcon::new(bitmap).png))
                })
                .collect();
            Msg::NavIcons(icons)
        });
    }

    pub(in crate::explorer) fn quick_access_loaded(host: &cabin_shell_win::ShellHost) -> Msg {
        Msg::QuickAccess(
            host.quick_access().map_err(|error| error.to_string()),
            cabin_fs_win::onedrive_roots(),
        )
    }

    /// 重新问 Shell 要系统快速访问（固定项 + 常用文件夹）。
    pub(in crate::explorer) fn load_quick_access(&self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        context.spawn_background(move |_| {
            Self::quick_access_loaded(&host)
        });
    }

    /// 重读 OneDrive 同步根。
    ///
    /// 账户信息在注册表里随登录 / 切换账户变化，环境变量是进程启动时的快照；
    /// 不经过 Shell 线程，注册表读取本来就是本地快路径。
    pub(in crate::explorer) fn load_onedrive_roots(&self, context: &ComponentContext<Self>) {
        context.spawn_background(|_| Msg::OneDriveRoots(cabin_fs_win::onedrive_roots()));
    }
    /// 重新问 Shell 要「此电脑」的真实子项（盘符变化 / 手动刷新时）。
    pub(in crate::explorer) fn load_this_pc_places(&self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        context.spawn_background(move |_| {
            Self::this_pc_loaded(&host)
        });
    }

    pub(in crate::explorer) fn this_pc_loaded(host: &cabin_shell_win::ShellHost) -> Msg {
        Msg::ThisPcLoaded {
            items: host.this_pc().map_err(|error| error.to_string()),
            can_connect_media: host.can_connect_media_server().unwrap_or(false),
        }
    }

    /// 问 Shell 要 WSL 的「Linux」节点（根位置 + 发行版列表）。
    ///
    /// 可以跟着导航根刷新反复调用：`wsl::read` 先用注册表签名门控，发行版集合没变
    /// 时直接返回上次结果，只有装了 / 卸了发行版才会真的枚举 `\\wsl.localhost`
    /// （枚举可能把休眠的 WSL 服务叫起来）。
    pub(in crate::explorer) fn load_wsl_places(&self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        context.spawn_background(move |_| {
            Msg::WslPlacesLoaded(host.wsl_places().map_err(|error| error.to_string()))
        });
    }

    /// 问 Shell 要导航窗格「库」节点的子项（显示名 + 默认保存位置）。
    ///
    /// 每次展开、以及展开状态下收到 Shell 命名空间变化时重读：库是用户可以在资源管理器里
    /// 新建 / 删除的，只读一次会让清单一直停在首次展开那一刻。重读期间保留上一次的清单，
    /// 新结果到达后再整份替换，不会先空一下。失败后保持空列表，下次展开再试。
    pub(in crate::explorer) fn load_library_places(&mut self, context: &ComponentContext<Self>) {
        if self.library_places_load.is_some() {
            return;
        }
        let Some(host) = self.shell.clone() else {
            return;
        };
        self.library_places_load = Some(context.spawn_background(move |_| {
            Msg::LibraryPlacesLoaded(host.library_places().map_err(|error| error.to_string()))
        }));
    }

    pub(in crate::explorer) fn accept_library_places(
        &mut self,
        result: Result<Vec<LibraryPlace>, String>,
        context: &ComponentContext<Self>,
    ) {
        self.library_places_load = None;
        match result {
            Ok(places) if places == self.library_places && !places.is_empty() => {}
            Ok(places) if !places.is_empty() => {
                self.load_nav_icon_batch(places.iter().map(|place| place.path.as_path()), &[], context);
                self.library_places = places;
            }
            // 一个库都取不到文件系统路径：收起节点，不留一个永远空的展开态。
            Ok(_) => self.nav_libraries_expanded = false,
            Err(error) => {
                self.nav_libraries_expanded = false;
                self.notice = Some(tr_args("无法读取库：{error}", &[("error", &error)]));
            }
        }
    }

    pub(in crate::explorer) fn accept_wsl_places(
        &mut self,
        result: Result<WslPlaces, String>,
        context: &ComponentContext<Self>,
    ) {
        match result {
            Ok(places) => {
                if places == self.wsl {
                    return;
                }
                self.wsl = places;
                // 发行版行的图标和其它导航根同一批取；节点自己的小企鹅单独取（键是固定的）。
                self.load_nav_icons(context);
                self.load_wsl_icon(context);
                self.bump_rows();
            }
            Err(error) => tracing::warn!(%error, "WSL 枚举失败，导航窗格不显示 Linux 节点"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::entry::{FileAttrs, NetworkDevice};

    #[test]
    fn network_tree_uses_only_distinct_confirmed_servers() {
        let entry = |label: &str, server: Option<&str>| {
            Entry::new(EntryId::Network, label, Arc::new(EntryId::Network), FileAttrs::DIRECTORY)
                .with_network_device(NetworkDevice {
                    category: "设备".into(), server: server.map(str::to_owned), webpage: None,
                })
        };
        let children = network_children(vec![
            entry("Office", Some("PC-2")), entry("Printer", None),
            entry("duplicate", Some("pc-2")), entry("Desk", Some("PC-1")),
        ]);
        assert_eq!(children, [
            ("Desk".to_owned(), PathBuf::from(r"\\PC-1")),
            ("Office".to_owned(), PathBuf::from(r"\\PC-2")),
        ]);
    }
}
