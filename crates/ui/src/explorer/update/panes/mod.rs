//! 窗格：导航树、快速访问、此电脑页。
//!
//! 从 `explorer::mod` 的 `update` 机械切出：只换文件边界，行为不变。
use super::super::*;

/// 图库每批回传多少条媒体。
///
/// 太大要等很久才出第一屏；太小会把 4096 条的消息队列塞满（大库一次扫描能出几万项）。
const GALLERY_BATCH: usize = 64;

impl ExplorerView {
    pub(in crate::explorer) fn update_panes(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::GalleryLoaded { revision, result } => {
                self.accept_gallery_loaded(revision, result, context);
            }
            Msg::GallerySelect(root) => {
                if self.is_gallery() && !self.core.is_searching() {
                    let changed = match (&self.gallery_selected, &root) {
                        (None, None) => false,
                        (Some(current), Some(next)) => !same_folder(current, next),
                        _ => true,
                    };
                    if changed {
                        self.gallery_selected = root;
                        // 换集锦时旧照片不属于新范围；`show_gallery` 会先清空，
                        // 让占位显示「正在读取…」，否则用户会以为点了没反应。
                        self.show_gallery(context);
                    }
                }
            }
            Msg::GalleryManage => self.open_gallery_manager(),
            Msg::GalleryManageAdd => {
                context.spawn_background(move |_| Msg::GalleryFoldersPicked {
                    result: cabin_shell_win::pick_folder_titled(tr("选择要添加到集锦的文件夹"))
                        .map_err(|error| error.to_string()),
                });
            }
            Msg::GalleryFoldersPicked { result } => self.add_gallery_folder(result),
            Msg::GalleryManageRemove(index) => self.remove_gallery_folder(index),
            Msg::QuickAccess(result, roots) => {
                let roots_changed = roots != self.onedrive_roots;
                let mut changed = roots_changed;
                self.onedrive_roots = roots;
                match result {
                    Ok(items) => {
                        changed |= items != self.quick_access;
                        self.quick_access = items;
                        self.prune_hidden_quick_access();
                    }
                    Err(error) => tracing::warn!(%error, "快速访问枚举失败，保留原列表"),
                }
                if changed {
                    if roots_changed {
                        // OneDrive 行的增删会改变导航行的集合；行缓存必须跟着换。
                        self.bump_navigation_rows();
                    }
                    self.load_nav_icons(context);
                }
                // 再次进入主页或 F5 时，列表不变也可能已有新的文件夹封面。
                self.load_quick_tiles(context);
            }
            Msg::OneDriveRoots(roots) => {
                if roots != self.onedrive_roots {
                    self.onedrive_roots = roots;
                    // 同步根行的增删会改变导航行的集合；行缓存必须跟着换。
                    self.load_nav_icons(context);
                    self.bump_navigation_rows();
                }
            }
            Msg::ThisPcLoaded { items, can_connect_media } => {
                self.can_connect_media = can_connect_media;
                match items {
                    Ok(items) => {
                        let changed = items != self.this_pc_places;
                        self.this_pc_places = items;
                        if changed {
                            self.load_nav_icons(context);
                            if self.is_this_pc() {
                                self.load_this_pc_icons(context);
                            }
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "此电脑枚举失败，导航里只保留盘符枚举结果");
                    }
                }
            }
            Msg::NavIcons(icons) => {
                // 顶层和各级子树独立取图，某一批完成后要保留其他批次的图标。
                self.nav_icons.extend(icons);
                self.prune_nav_icons();
            }
            Msg::NavDragOver {
                key,
                path,
                collapsed,
                inside,
            } => {
                // 换目标 / 离开都先取消上一轮弹簧计时，避免旧节点在别处被展开。
                self.nav_spring = None;
                if inside {
                    self.nav_drop_hover = Some(key.clone());
                    if let (true, Some(path)) = (collapsed, path) {
                        self.nav_spring = Some((
                            key,
                            context.set_timeout(NAV_SPRING_DELAY, Msg::NavSpring(path)),
                        ));
                    }
                } else if self.nav_drop_hover.as_deref() == Some(key.as_str()) {
                    self.nav_drop_hover = None;
                }
            }
            Msg::NavSpring(path) => {
                self.nav_spring = None;
                // 计时到点时指针可能已经离开这一行：只有它仍是本次拖动目标才展开。
                let key = Self::nav_key(&path);
                if self.nav_drop_hover.as_deref() == Some(key.as_str()) {
                    self.expand_nav_node(key, path, context);
                }
            }
            Msg::NavToggleThisPc => {
                self.nav_this_pc_expanded = !self.nav_this_pc_expanded;
            }
            Msg::NavToggleNetwork => self.toggle_network_tree(context),
            Msg::NavToggleWsl => {
                self.nav_wsl_expanded = !self.nav_wsl_expanded;
            }
            Msg::NavToggleLibraries => {
                self.nav_libraries_expanded = !self.nav_libraries_expanded;
                if self.nav_libraries_expanded {
                    self.load_library_places(context);
                }
            }
            Msg::LibraryPlacesLoaded(result) => self.accept_library_places(result, context),
            Msg::WslPlacesLoaded(result) => self.accept_wsl_places(result, context),
            Msg::NavToggle(path) => {
                let key = Self::nav_key(&path);
                if self.nav_expanded.remove(&key) {
                    if let Some(task) = self.nav_child_loads.remove(&key) {
                        task.cancel();
                    }
                    // 折叠时丢掉缓存：下次展开重新读盘，避免长期显示过期子目录。
                    if self.nav_children.remove(&key).is_some() {
                        self.prune_nav_icons();
                    }
                } else {
                    self.expand_nav_node(key, path, context);
                }
            }
            Msg::NavChildren { key, result } => {
                self.nav_child_loads.remove(&key);
                if key == NETWORK_KEY && !self.nav_expanded.contains(NETWORK_KEY) {
                    return;
                }
                match result {
                    // UNC 服务器根不能逐台探测图标，使用统一的计算机图标。
                    Ok(children) if key == NETWORK_KEY && !children.is_empty() => {
                        self.nav_children.insert(key, children);
                    }
                    Ok(children) if !children.is_empty() => {
                        // 先显示子目录，Shell 图标异步回来后替换同一行的占位图标。
                        self.load_nav_icon_batch(
                            children.iter().map(|(_, path)| path.as_path()),
                            &[],
                            context,
                        );
                        self.nav_children.insert(key, children);
                    }
                    Ok(_) => {
                        // 收起空分支，下次点击可以重新枚举后来创建的子目录。
                        self.nav_expanded.remove(&key);
                    }
                    Err(error) => {
                        self.nav_expanded.remove(&key);
                        self.notice = Some(tr_args("无法展开目录：{error}", &[("error", &error.to_string())]));
                    }
                }
            }
            Msg::PinDropped(data) => {
                let DroppedData::StorageItems(items) = data else {
                    self.notice = Some(tr("只能把文件夹固定到快速访问").to_string());
                    return;
                };
                let mut pinned = 0;
                let mut unhidden = false;
                for item in items {
                    let path = PathBuf::from(item.path.as_str());
                    if path.is_dir() && self.pinned.pin(path.clone()) {
                        pinned += 1;
                        if self.hidden_quick_access.unpin(&path) {
                            unhidden = true;
                        }
                    }
                }
                if unhidden {
                    save_hidden_quick_access(&self.hidden_quick_access);
                }
                if pinned > 0 {
                    save_pinned_folders(&self.pinned);
                    self.load_nav_icons(context);
                    self.load_quick_tiles(context);
                    self.notice = Some(tr_args("已固定 {pinned} 个文件夹到快速访问", &[("pinned", &pinned.to_string())]));
                } else {
                    self.notice = Some(tr("没有新的文件夹可固定").to_string());
                }
            }
            Msg::ThisPcIcons { icons, bitlocker } => {
                self.this_pc_icon_load = None;
                let visible: HashSet<_> = self.this_pc_icon_requests().map(|(location, _)| location).collect();
                self.this_pc_icons.extend(icons);
                self.this_pc_icons.retain(|location, _| visible.contains(location));
                self.this_pc_bitlocker = bitlocker;
                self.this_pc_bitlocker.retain(|path, _| self.drives.iter().any(|drive| &drive.path == path));
            }
            Msg::ThisPcHover { location, inside } => {
                if inside {
                    if self.this_pc_hover.as_ref() != Some(&location) {
                        self.this_pc_hover = Some(location);
                    }
                } else if self.this_pc_hover.as_ref() == Some(&location) {
                    self.this_pc_hover = None;
                }
            }
            Msg::ThisPcContext {
                location,
                window_x,
                window_y,
            } => {
                // 记下坐标：同一次右键会冒泡到页面背景，那里要靠它去重。
                self.this_pc_press_at = Some((window_x, window_y));
                self.queue_this_pc_menu(location, context);
            }
            Msg::ThisPcKeyboardFocus(location) => {
                if self.this_pc_item_present(&location) {
                    self.select_this_pc_tile(&location);
                }
            }
            Msg::ThisPcKeyboardOpen(location) => {
                if self.this_pc_item_present(&location) {
                    self.this_pc_last_press = None;
                    self.open_location(location, context);
                }
            }
            Msg::ThisPcKeyboardContext(location) => self.open_this_pc_keyboard_menu(location, context),
            Msg::ThisPcKeyboardClear => {
                if self.is_this_pc() && !self.core.is_searching() {
                    self.clear_this_pc_selection();
                }
            }
            Msg::ThisPcClassicDone { tab, location, outcome } => {
                if self.core.tabs.active_id() != Some(tab) || !self.this_pc_item_present(&location)
                    || self.this_pc_selected.as_ref() != Some(&location)
                {
                    return;
                }
                match outcome {
                    Ok(ContextMenuOutcome::Cancelled) => {}
                    Ok(ContextMenuOutcome::Invoked) => self.reload(context),
                    Ok(ContextMenuOutcome::Properties) => self.begin_properties(context),
                    Ok(ContextMenuOutcome::CustomizeMenu) => self.open_settings(true, context),
                    Ok(ContextMenuOutcome::OpenSelection) => self.open_location(location, context),
                    Ok(ContextMenuOutcome::Rename) if self.this_pc_drive_for(&location).is_some() => {
                        self.run_folder_target_command(location, crate::menu::MenuCommand::Rename, context);
                    }
                    Ok(ContextMenuOutcome::Clipboard(mode)) => {
                        self.copy_items_to_clipboard(mode, vec![location], context);
                    }
                    // 列表删除和行内重命名只认行号，不得让格子操作误用旧选区。
                    Ok(_) => self.notice = Some(tr("此电脑格子不支持该操作").to_string()),
                    Err(error) => self.notice = Some(tr_args("无法打开经典菜单：{error}", &[("error", &error.to_string())])),
                }
            }
            Msg::ThisPcMenuDone { tab, location, result } => {
                if self.core.tabs.active().is_some_and(|active| active.id == tab) {
                    self.apply_this_pc_menu(location, result, context);
                }
            }
            Msg::ThisPcBackgroundPressed {
                window_x,
                window_y,
                right,
            } => {
                // 这一下如果先在格子上处理过，坐标会完全一样：吃掉，不重复弹菜单。
                let on_tile = same_press(
                    self.this_pc_press_at.take(),
                    (window_x, window_y),
                );
                if on_tile {
                    return;
                }
                // 空白处（左键或右键）都取消格子的选中，与原生一致。
                self.clear_this_pc_selection();
                if right {
                    self.queue_this_pc_background_menu(context);
                }
            }
            Msg::ThisPcBackgroundMenuDone { tab, result } => {
                if !self.is_this_pc() || self.core.is_searching()
                    || !self.core.tabs.active().is_some_and(|active| active.id == tab)
                {
                    return;
                }
                match result {
                    Err(error) => self.notice = Some(tr_args("打开菜单失败：{error}", &[("error", &error.to_string())])),
                    Ok(None) => {}
                    Ok(Some(cabin_shell_win::ThisPcBackgroundChoice::Refresh)) => {
                        let _ = context.sender().send(Msg::Refresh);
                    }
                    Ok(Some(cabin_shell_win::ThisPcBackgroundChoice::SystemProperties)) => {
                        self.run_system_task(SystemTask::SystemProperties, context);
                    }
                    Ok(Some(cabin_shell_win::ThisPcBackgroundChoice::DisplaySettings)) => {
                        self.run_system_task(SystemTask::DisplaySettings, context);
                    }
                    Ok(Some(cabin_shell_win::ThisPcBackgroundChoice::Personalization)) => {
                        self.run_system_task(SystemTask::Personalization, context);
                    }
                }
            }
            Msg::ThisPcPress {
                location,
                window_x,
                window_y,
                modifiers,
            } => {
                // 左键也会冒泡到背景（那里负责"点空白取消选中"），同样要能认出这一下。
                self.this_pc_press_at = Some((window_x, window_y));
                // 点击即选中：原生单击就高亮，双击才进入。之前这里没有视觉反馈，
                // 点一下像是没反应。
                self.select_this_pc_tile(&location);
                // 键盘锚点跟着点击走：焦点由格子的 focus_on_pointer_release 挪过来，
                // 方向键 / 菜单键随后从被点的格子开始，而不是从页面上次留下的焦点开始。
                *self.focus_area.this_pc_focused.borrow_mut() = Some(location.clone());
                let now = Instant::now();
                let double = matches!(
                    &self.this_pc_last_press,
                    Some((last, at)) if last == &location && now.duration_since(*at).as_millis() < double_click_window_ms()
                );
                if double {
                    self.this_pc_last_press = None;
                    // 原生 Alt+双击 = 属性；Ctrl+双击在新窗口打开；其余进入该位置。
                    if modifiers.contains(InputModifiers::ALT) {
                        self.begin_properties(context);
                        return;
                    }
                    // 原生「Ctrl + 双击文件夹」在新窗口打开；此电脑页的格子同样是文件夹。
                    // 只有带本地路径的位置（盘符 / 用户文件夹）能交给新窗口启动。
                    let new_window = modifiers
                        .contains(InputModifiers::CONTROL)
                        .then(|| location.as_path().map(Path::to_path_buf))
                        .flatten();
                    if let Some(path) = new_window {
                        self.open_new_window_at(Some(path), context);
                    } else {
                        self.open_location(location, context);
                    }
                } else {
                    self.this_pc_last_press = Some((location, now));
                }
            }
            Msg::ThisPcToggle {
                devices,
                window_x,
                window_y,
            } => {
                // 组标题也是可点元素：记下坐标，别让冒泡上来的"点空白"顺手取消选中。
                self.this_pc_press_at = Some((window_x, window_y));
                let index = usize::from(devices);
                self.this_pc_collapsed[index] = !self.this_pc_collapsed[index];
            }
            Msg::TogglePin => self.toggle_pin(context),
            Msg::ToggleNavPane => self.toggle_nav_pane(),
            Msg::ToggleDetailsPane => {
                self.toggle_details_pane();
                // 打开时补取选中项的大图标与文件夹大小；关掉时把上一次的丢掉。
                self.sync_details_icon(context);
                self.sync_details_size(context);
                self.bump_rows();
            }
            // 分派器保证只投递本域消息；真漏了说明分类表写错，直接炸在测试里。
            _ => debug_assert!(false, "update_panes 收到不属于本域的消息"),
        }
    }
}

mod aggregate;
mod gallery;
mod helpers;
mod icons;
mod nav_roots;
mod quick_access;
mod this_pc;

pub(in crate::explorer) use helpers::*;

#[cfg(test)]
mod quick_access_tests {
    use super::*;

    fn place(name: &str, path: &str, pinned: Option<bool>) -> NavPlace {
        NavPlace {
            name: name.to_owned(),
            path: PathBuf::from(path),
            pinned,
            cloud: cabin_core::cloud::CloudTraits::LOCAL,
        }
    }

    #[test]
    fn quick_access_preserves_shell_order_and_status_after_local_overrides() {
        let local = PinnedFolders::new([PathBuf::from(r"C:\Local")]);
        let hidden = PinnedFolders::new([PathBuf::from(r"C:\Hidden")]);
        let system = [
            place("常用", r"C:\Frequent", Some(false)),
            place("固定", r"C:\Pinned", Some(true)),
            place("隐藏", r"c:\hidden", Some(false)),
            place("Shell 显示名", r"c:\local", None),
            place("未知", r"C:\Unknown", None),
        ];

        assert_eq!(
            merge_navigation_items(&local, &system, &hidden),
            [
                place("Shell 显示名", r"C:\Local", Some(true)),
                system[0].clone(),
                system[1].clone(),
                system[4].clone(),
            ]
        );
    }

    #[test]
    fn removed_items_stay_hidden_past_the_pin_cap() {
        // 「已移除」清单不是固定项，超过 20 条后仍要继续生效。
        let mut hidden = PinnedFolders::new(
            (0..cabin_core::quick_access::MAX_PINS)
                .map(|index| PathBuf::from(format!(r"C:\Removed{index}"))),
        );
        assert!(hidden.insert(PathBuf::from(r"C:\RemovedLast")));
        let system = [place("最后一项", r"C:\RemovedLast", Some(false))];
        assert!(merge_navigation_items(&PinnedFolders::default(), &system, &hidden).is_empty());
    }
}


#[cfg(test)]
mod activation_tests {
    use super::*;

    #[test]
    fn this_pc_is_only_rescanned_when_its_drives_are_visible() {
        // 导航窗格开着且「此电脑」展开：看得见盘符，值得重扫。
        assert!(wants_this_pc_on_activation(true, true, false, false));
        // 折起来了：盘符不在屏幕上。
        assert!(!wants_this_pc_on_activation(true, false, false, false));
        // 导航窗格整个收着：同样看不见。
        assert!(!wants_this_pc_on_activation(false, true, false, false));
        // 主页与「此电脑」页本身就要显示盘符。
        assert!(wants_this_pc_on_activation(false, false, true, false));
        assert!(wants_this_pc_on_activation(false, false, false, true));
    }
}

#[cfg(test)]
mod wsl_path_tests {
    use super::*;

    /// WSL 根与它下面的发行版是 UNC 的「服务器」与「共享 + 路径」关系，
    /// 按分量比包含关系会得出错误答案，只能按段比。
    #[test]
    fn path_within_matches_the_wsl_root_and_its_children() {
        let root = Path::new(r"\\wsl.localhost");
        assert!(path_within(root, Path::new(r"\\wsl.localhost\Ubuntu")));
        assert!(path_within(root, Path::new(r"\\wsl.localhost\Ubuntu\etc\hosts")));
        assert!(path_within(root, Path::new(r"\\WSL.LOCALHOST\Ubuntu")));
        assert!(path_within(root, root));
        // 名字只是前缀相近、或在别的根下面，都不算。
        assert!(!path_within(root, Path::new(r"\\wsl.localhost2\Ubuntu")));
        assert!(!path_within(root, Path::new(r"\\other\share")));
        assert!(!path_within(root, Path::new(r"C:\wsl.localhost\Ubuntu")));
    }
}
