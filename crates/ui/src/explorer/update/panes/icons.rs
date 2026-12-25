use super::*;

impl ExplorerView {
    /// 「Linux」节点的小企鹅来自 WSL 命名空间本身（`\\wsl.localhost` 的 Shell 图标）。
    ///
    /// 不自己画字形替代：原生这一项就是 WSL 提供程序注册的图标，换成 MDL2 字形既不像，
    /// 深浅主题下也对不上原生的配色。
    pub(in crate::explorer) fn load_wsl_icon(&self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        let Some(root) = self.wsl.root.clone() else {
            return;
        };
        context.spawn_background(move |_| {
            let id = EntryId::from_path(Arc::from(root.as_path()));
            let mut icons = HashMap::new();
            if let Ok(bitmap) = host.icon_for(&id, NAV_ICON_PX) {
                icons.insert(LINUX_KEY.to_string(), CachedIcon::new(bitmap).png);
            }
            Msg::NavIcons(icons)
        });
    }
    /// 导航图标的键：路径小写；「此电脑」用固定键。
    pub(in crate::explorer) fn nav_key(path: &Path) -> String {
        path.to_string_lossy().to_ascii_lowercase()
    }

    pub(in crate::explorer) fn nav_file_type_icon(&self, path: &Path) -> Option<&Arc<[u8]>> {
        self.nav_icons.get(&nav_file_type_key(&file_extension(path)))
    }

    pub(in crate::explorer) fn home_file_extensions(&self) -> impl Iterator<Item = String> + '_ {
        self.recent_file_paths()
            .chain(self.file_favorite_icon_paths())
            .chain(self.recommended_items().iter().filter(|item| !item.is_folder)
                .filter_map(|item| item.path.as_deref()))
            .map(file_extension)
    }

    pub(in crate::explorer) fn nav_root_icon_paths(&self) -> impl Iterator<Item = &Path> {
        let hide_cloud = self.core.settings.hide_cloud_locations;
        let onedrive = self
            .onedrive_roots
            .iter()
            .filter(move |_| !hide_cloud)
            .map(PathBuf::as_path);
        let quick = self
            .quick_access
            .iter()
            .filter(|item| !self.cloud_hidden(item.cloud))
            .map(|item| item.path.as_path());
        let places = self
            .this_pc_places
            .iter()
            .filter(|place| !self.cloud_hidden(place.cloud))
            .filter_map(|place| place.location.as_path());
        let drives = self
            .drives
            .iter()
            .filter(|drive| !self.cloud_hidden(drive.cloud))
            .map(|drive| drive.path.as_path());
        self.pinned
            .paths()
            .iter()
            .map(PathBuf::as_path)
            .chain(onedrive)
            .chain(quick)
            .chain(places)
            .chain(self.wsl.distros.iter().map(|distro| distro.path.as_path()))
            .chain(drives)
            .chain(self.recent_icon_paths())
    }

    pub(in crate::explorer) fn prune_nav_icons(&mut self) {
        // 自动展开时多级枚举并行，深层子目录可能比祖先先到，暂未渲染也要保留。
        let retained: HashSet<_> = self
            .nav_root_icon_paths()
            .chain(self.nav_children.values().flatten().map(|(_, path)| path.as_path()))
            .map(Self::nav_key)
            .chain(self.navigation_items().iter().map(|place| Self::quick_tile_key(&place.path, self.theme.family())))
            .chain(self.home_file_extensions().map(|extension| nav_file_type_key(&extension)))
            .collect();
        let desktop_keys: HashSet<String> = self
            .desktop_places
            .iter()
            .map(Self::desktop_place_key)
            .collect();
        self.nav_icons.retain(|key, _| {
            matches!(key.as_str(), HOME_KEY | THIS_PC_KEY | LIBRARIES_KEY | NETWORK_KEY | DESKTOP_KEY | CONTROL_KEY | RECYCLE_KEY | LINUX_KEY)
                || retained.contains(key)
                || desktop_keys.contains(key)
        });
    }

    /// 为导航窗格的顶层条目取一轮原生图标（16px 图标 @ 32px 位图）。
    ///
    /// 这些图标必须和列表里的一样来自 Shell：盘符、桌面、下载、OneDrive 的颜色与形状
    /// 是 Explorer 观感的一部分，MDL2 单色字形替代不了。
    pub(in crate::explorer) fn load_nav_icons(&self, context: &ComponentContext<Self>) {
        self.load_nav_icon_batch(
            self.nav_root_icon_paths(),
            &[
                ("shell:::{679f85cb-0220-4080-b29b-5540cc05aab6}", HOME_KEY),
                ("shell:MyComputerFolder", THIS_PC_KEY),
                ("shell:Libraries", LIBRARIES_KEY),
                ("shell:Desktop", DESKTOP_KEY),
                ("shell:ControlPanelFolder", CONTROL_KEY),
                ("shell:RecycleBinFolder", RECYCLE_KEY),
                ("shell:NetworkPlacesFolder", NETWORK_KEY),
            ],
            context,
        );
    }

    pub(in crate::explorer) fn quick_tile_key(path: &Path, family: ThemeFamily) -> String {
        // 切换观感后，旧任务返回的 Win10 文件夹封面不能覆盖 Win11 的系统图标。
        format!("quick-tile:{family:?}:{}", Self::nav_key(path))
    }

    /// 平铺卡片使用较大的系统图标，Win10 优先取文件夹封面。网络目录仍复用导航图标。
    pub(in crate::explorer) fn load_quick_tiles(&self, context: &ComponentContext<Self>) {
        let family = self.theme.family();
        if !self.is_home() || self.core.is_searching()
            || (family.is_win11() && self.core.view_mode() != ViewMode::Tiles)
        {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let mut places = self.navigation_items();
        if family.is_win11() {
            places.retain(|place| !self.nav_icons.contains_key(&Self::quick_tile_key(&place.path, family)));
        }
        if places.is_empty() {
            return;
        }
        context.spawn_background(move |cancel| {
            let mut icons = HashMap::new();
            for place in places {
                if cancel.is_cancelled() {
                    break;
                }
                let path = place.path.as_path();
                let id = EntryId::from(path);
                let local = cabin_shell_win::is_local_file_path(path);
                if !local && path.parent().is_some() {
                    continue;
                }
                let bitmap = if local && !family.is_win11() {
                    host.thumbnail_for(&id, DETAILS_ICON_PX).ok().flatten()
                } else {
                    None
                };
                if let Some(bitmap) = bitmap.or_else(|| host.icon_for(&id, DETAILS_ICON_PX).ok()) {
                    icons.insert(Self::quick_tile_key(path, family), CachedIcon::new(bitmap).png);
                }
            }
            Msg::NavIcons(icons)
        });
    }

    pub(in crate::explorer) fn load_recent_icons(&self, context: &ComponentContext<Self>) {
        let missing = self.recent_icon_paths().filter(|path| !self.nav_icons.contains_key(&Self::nav_key(path)));
        self.load_nav_icon_batch(missing, &[], context);
        self.load_home_file_type_icons(context);
    }

    pub(in crate::explorer) fn load_home_file_type_icons(&self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        let missing: HashSet<_> = self.home_file_extensions()
            .filter(|extension| !self.nav_icons.contains_key(&nav_file_type_key(extension)))
            .collect();
        if missing.is_empty() {
            return;
        }

        // 只把扩展名交给 Shell，系统导入的记录可能指向离线文件。
        context.spawn_background(move |cancel| {
            let mut icons = HashMap::new();
            for extension in missing {
                if cancel.is_cancelled() {
                    break;
                }
                if let Ok(bitmap) = host.file_type_icon(&extension, NAV_ICON_PX) {
                    icons.insert(nav_file_type_key(&extension), CachedIcon::new(bitmap).png);
                }
            }
            Msg::NavIcons(icons)
        });
    }

    pub(in crate::explorer) fn load_nav_icon_batch<'a>(
        &self,
        paths: impl Iterator<Item = &'a Path>,
        namespaces: &'static [(&str, &str)],
        context: &ComponentContext<Self>,
    ) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        let mut seen = HashSet::new();
        let paths: Vec<_> = paths
            .filter_map(|path| {
                let key = Self::nav_key(path);
                seen.insert(key.clone()).then(|| (key, path.to_path_buf()))
            })
            .collect();
        if paths.is_empty() && namespaces.is_empty() {
            return;
        }

        context.spawn_background(move |_| {
            let mut icons: HashMap<String, Arc<[u8]>> = HashMap::new();
            for (key, path) in paths {
                let id = EntryId::from_path(Arc::from(path.as_path()));
                if let Ok(bitmap) = host.icon_for(&id, NAV_ICON_PX) {
                    icons.insert(key, CachedIcon::new(bitmap).png);
                }
            }
            // 「此电脑」、库和网络要先解析命名空间才能取图。
            for &(namespace, key) in namespaces {
                if let Ok(id) = host.resolve(namespace) {
                    if let Ok(bitmap) = host.icon_for(&id, NAV_ICON_PX) {
                        icons.insert(key.to_string(), CachedIcon::new(bitmap).png);
                    }
                }
            }
            Msg::NavIcons(icons)
        });
    }
    /// 为此电脑页取一轮 48 DIP 图标。
    ///
    /// 与导航图标分开取：导航要 16 DIP，直接放大到 48 会糊；这里按 96px 位图请求。
    pub(in crate::explorer) fn load_this_pc_icons(&mut self, context: &ComponentContext<Self>) {
        let Some(host) = self.shell.clone() else {
            return;
        };
        // 盘符刷新和 Shell 枚举各自完成，较早的取图任务可能仍持有旧卷的信息。
        if let Some(task) = self.this_pc_icon_load.take() {
            task.cancel();
        }
        let mut seen = HashSet::new();
        let requests: Vec<_> = self.this_pc_icon_requests()
            .filter(|(location, _)| seen.insert(location.clone()))
            .collect();
        let storage: Vec<_> = self.drives.iter()
            .filter(|drive| drive.is_search_scope())
            .map(|drive| drive.path.clone())
            .collect();

        self.this_pc_icon_load = Some(context.spawn_background(move |cancel| {
            let mut icons = HashMap::new();
            for (location, icon) in requests {
                if cancel.is_cancelled() {
                    break;
                }
                let mut bitmap = host.icon_for(&icon, THIS_PC_ICON_PX);
                if bitmap.is_err() && icon != location {
                    bitmap = host.icon_for(&location, THIS_PC_ICON_PX);
                }
                if let Ok(bitmap) = bitmap {
                    icons.insert(location, CachedIcon::new(bitmap).png);
                }
            }
            let bitlocker = storage.into_iter().take_while(|_| !cancel.is_cancelled()).filter_map(|path| {
                let status = host.bitlocker_status(&EntryId::from(path.as_path())).ok().flatten()?;
                Some((path, status))
            }).collect();
            Msg::ThisPcIcons { icons, bitlocker }
        }));
    }

    pub(in crate::explorer) fn this_pc_bitlocker_status(&self, drive: &DriveInfo) -> Option<&'static str> {
        self.this_pc_bitlocker.get(&drive.path).copied()
    }

    pub(in crate::explorer) fn this_pc_icon_requests(&self) -> impl Iterator<Item = (EntryId, EntryId)> + '_ {
        self.this_pc_visible_places()
            .map(|place| (place.location.clone(), place.icon_location.clone()))
            .chain(self.drives.iter().filter(|drive| !self.cloud_hidden(drive.cloud)).map(|drive| {
                let location = EntryId::from(drive.path.as_path());
                (location.clone(), location)
            }))
    }
    /// 设置要求隐藏时，这个云存储入口是否从导航 / 此电脑 / 快速访问里去掉。
    ///
    /// 只影响入口：地址栏直接输入路径、命令行打开与已经打开的标签都不受影响。
    pub(in crate::explorer) fn cloud_hidden(&self, cloud: cabin_core::cloud::CloudTraits) -> bool {
        cabin_core::cloud::hidden(self.core.settings.hide_cloud_locations, cloud)
    }
}
