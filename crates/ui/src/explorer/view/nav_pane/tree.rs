use super::*;

impl ExplorerView {
    /// 一个可展开的导航目录 + 它已展开的子树。
    #[allow(clippy::too_many_arguments)]
    pub(in crate::explorer) fn nav_tree_row(
        &self,
        context: &mut ViewContext<Self>,
        rows: &mut NavRows,
        label: &str,
        path: &Path,
        depth: usize,
        branch: NavBranch<'_>,
        expandable: bool,
    ) {
        let tokens = self.theme.tokens;
        let key = Self::nav_key(path);
        let selected = self
            .current_path()
            .as_deref()
            .is_some_and(|current| same_path(current, path));
        let expanded = expandable && self.nav_expanded.contains(&key);
        let indent = tokens.nav_indent + depth as f64 * tokens.nav_child_indent;
        self.push_nav_item(
            context,
            rows,
            branch.row_key(&key),
            depth,
            NavItem {
                label,
                path: Some(path),
                icon_key: &key,
                indent,
                selected,
                pinned: matches!(branch, NavBranch::QuickAccess(root, true) if root == key),
                // 只有可展开的节点才画箭头：快速访问项在两种观感下都和原生一样是叶节点。
                chevron: expandable.then_some(expanded),
                expandable,
                namespace: None,
            },
        );
        if !expanded {
            return;
        }
        let Some(children) = self.nav_children.get(&key) else {
            return;
        };
        for (child_label, child_path) in children {
            self.nav_tree_row(
                context,
                rows,
                child_label,
                child_path,
                depth + 1,
                branch,
                expandable,
            );
        }
    }
    /// 「Linux」节点与它下面已安装的发行版。
    ///
    /// 节点本身像「此电脑」那样是一个可展开的分组行（`\\wsl.localhost` 没有可枚举的目录内容，
    /// `std::fs` 读它报「找不到路径」），子项来自启动时问 Shell 的那份发行版快照。
    /// 发行版自己是能正常读盘的目录，所以仍然走 [`Self::nav_tree_row`]，展开、图标、
    /// 弹簧文件夹都与普通目录节点一样。
    pub(in crate::explorer) fn nav_wsl(
        &self,
        context: &mut ViewContext<Self>,
        rows: &mut NavRows,
        section_indent: f64,
    ) {
        if self.wsl.is_empty() {
            return;
        }
        let Some(root) = self.wsl.root.as_deref() else {
            return;
        };
        let selected = self
            .current_path()
            .as_deref()
            .is_some_and(|current| same_path(current, root));
        self.push_nav_item(
            context,
            rows,
            LINUX_KEY.to_string(),
            0,
            NavItem {
                label: tr("Linux"),
                path: Some(root),
                icon_key: LINUX_KEY,
                indent: section_indent,
                selected,
                pinned: false,
                chevron: Some(self.nav_wsl_expanded),
                expandable: true,
                namespace: None,
            },
        );
        if !self.nav_wsl_expanded {
            return;
        }
        let root_key = Self::nav_key(root);
        for distro in &self.wsl.distros {
            self.nav_tree_row(
                context,
                rows,
                &distro.name,
                &distro.path,
                1,
                NavBranch::Wsl(&root_key),
                true,
            );
        }
    }

    /// 导航窗格：快速访问 + 此电脑树 + 库 / 网络。
    pub(in crate::explorer) fn navigation_pane(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
        width: f64,
    ) -> View {
        let tokens = self.theme.tokens;
        let fluent = tokens.family.is_win11();
        let section_indent = if fluent {
            tokens.nav_indent
        } else {
            tokens.nav_indent - tokens.icon_gap / 1.5
        };
        let mut rows = NavRows {
            pane_width: width,
            views: Vec::with_capacity(32),
            focus: Rc::default(),
            previous_refs: self.focus_area.navigation_rows.take(),
            visible_refs: HashMap::new(),
        };

        self.push_nav_item(
            context,
            &mut rows,
            HOME_KEY.to_string(),
            0,
            NavItem {
                label: self.home_label(),
                path: None,
                icon_key: HOME_KEY,
                indent: section_indent,
                selected: self.is_home(),
                pinned: false,
                chevron: (!fluent).then_some(self.home_nav_expanded),
                expandable: !fluent,
                namespace: None,
            },
        );

        // 原生 Win11 在「主页」分组之后直列「图库」；Win10 没有这个入口。
        if fluent {
            self.push_nav_item(
                context,
                &mut rows,
                GALLERY_KEY.to_string(),
                0,
                NavItem {
                    label: tr("图库"),
                    path: None,
                    icon_key: GALLERY_KEY,
                    indent: section_indent,
                    selected: self.is_gallery(),
                    pinned: false,
                    chevron: None,
                    expandable: false,
                    namespace: None,
                },
            );
        }

        if fluent {
            self.nav_onedrive(context, &mut rows);
        }

        // Win11 固定项与主页同级。Win10 的左右键仍能在快速访问和子目录之间移动。
        if fluent || self.home_nav_expanded {
            let items = self.navigation_items();
            if fluent && !items.is_empty() {
                rows.views.push(keyed("quick-divider", nav_divider(&tokens)));
            }
            for item in items {
                let branch = Self::nav_key(&item.path);
                // 快速访问项在 Win11 与 Win10 两种观感下都不画展开箭头、不展开子树：
                // 原生两边的快速访问固定项都是叶节点（只有「此电脑 / 库 / 桌面镜像」才有箭头）。
                self.nav_tree_row(
                    context, &mut rows, &item.name, &item.path, usize::from(!fluent),
                    NavBranch::QuickAccess(&branch, item.pinned == Some(true)),
                    false,
                );
            }
        }

        if !fluent {
            self.nav_onedrive(context, &mut rows);
        }
        rows.views.push(keyed("tree-divider", nav_divider(&tokens)));

        self.push_nav_item(
            context,
            &mut rows,
            THIS_PC_KEY.to_string(),
            0,
            NavItem {
                label: tr("此电脑"),
                path: None,
                icon_key: THIS_PC_KEY,
                indent: section_indent,
                selected: self.is_this_pc(),
                pinned: false,
                chevron: Some(self.nav_this_pc_expanded),
                expandable: true,
                namespace: None,
            },
        );
        if self.nav_this_pc_expanded {
            // 子项来自 Shell 的「此电脑」命名空间（已知文件夹 + 驱动器），名字与顺序直接照搬。
            for place in self.this_pc_visible_places() {
                // 原生 Win11 的导航树在「此电脑」下只列驱动器；百度网盘 / 夸克这类同步客户端
                // 会把自己注册进这个命名空间并带一个普通目录路径，不能被画成盘符。
                if !nav_this_pc_child_visible(fluent, place.location.as_path()) {
                    continue;
                }
                if let Some(path) = place.location.as_path() {
                    let root = Self::nav_key(path);
                    self.nav_tree_row(context, &mut rows, &place.name, path, 1, NavBranch::ThisPc(&root), true);
                }
            }
            // Shell 没给出的盘符（例如刚插入、命名空间还没刷新）用本地枚举补上。
            for drive in &self.drives {
                if self.cloud_hidden(drive.cloud) {
                    continue;
                }
                if self
                    .this_pc_places
                    .iter()
                    .any(|place| place.location.as_path().is_some_and(|path| same_path(path, &drive.path)))
                {
                    continue;
                }
                let label = drive.display_name();
                let root = Self::nav_key(&drive.path);
                self.nav_tree_row(context, &mut rows, &label, &drive.path, 1, NavBranch::ThisPc(&root), true);
            }
        }

        // WSL：「Linux」节点在「此电脑」之后（与原生一致），没装 WSL 时整块不画。
        self.nav_wsl(context, &mut rows, section_indent);

        let settings = &self.core.settings;
        // 「显示所有文件夹」：导航树里出现的是桌面上的东西（用户文件夹、库、控制面板、
        // 回收站、同步根……）。枚举成功时用真实清单替换固定三项；还没回来或失败时
        // 仍按原来的固定列表画，不能让导航窗格少东西。
        let mirrored =
            Self::desktop_mirror_active(settings.nav_all_folders, self.desktop_places.len());
        if mirrored {
            self.nav_desktop_mirror(context, &mut rows, section_indent);
        }
        for (key, label, namespace, visible) in [
            (DESKTOP_KEY, tr("桌面"), "shell:Desktop", settings.nav_all_folders),
            (LIBRARIES_KEY, tr("库"), "shell:Libraries", settings.nav_libraries || settings.nav_all_folders),
            (NETWORK_KEY, tr("网络"), NETWORK_NAMESPACE, true),
            (CONTROL_KEY, tr("控制面板"), "shell:ControlPanelFolder", settings.nav_all_folders),
            (RECYCLE_KEY, tr("回收站"), "shell:RecycleBinFolder", settings.nav_all_folders),
        ] {
            // 镜像时桌面（连同它的子项）与其余固定项都由桌面命名空间给出；
            // 只保留「网络」——它要从导航窗格直接进网络页，比桌面子项多一层语义。
            if mirrored && key != NETWORK_KEY {
                continue;
            }
            if !visible {
                continue;
            }
            let address = self.virtual_address.as_deref();
            let selected = match key {
                NETWORK_KEY => self.core.is_network() || is_network_address(address),
                RECYCLE_KEY => self.core.folder_kind() == FolderKind::RecycleBin,
                _ => address.is_some_and(|text| text.eq_ignore_ascii_case(namespace)),
            };
            // 虚拟根的子项分别来自库快照和网络发现，不能按本地路径展开。
            let libraries = key == LIBRARIES_KEY;
            let network = key == NETWORK_KEY;
            let expanded = (libraries && self.nav_libraries_expanded)
                || (network && self.nav_expanded.contains(NETWORK_KEY));
            self.push_nav_item(
                context,
                &mut rows,
                key.to_string(),
                0,
                NavItem {
                    label,
                    path: None,
                    icon_key: key,
                    indent: section_indent,
                    selected,
                    pinned: false,
                    chevron: (libraries || network).then_some(expanded),
                    expandable: libraries || network,
                    namespace: Some(namespace.to_string()),
                },
            );
            if !expanded {
                continue;
            }
            if network {
                // 服务器根通过 Shell 浏览共享，展开本身不逐台连接或读取共享目录。
                if let Some(servers) = self.nav_children.get(NETWORK_KEY) {
                    for (name, path) in servers {
                        self.nav_tree_row(context, &mut rows, name, path, 1, NavBranch::Network, false);
                    }
                }
                continue;
            }
            for (name, path) in library_child_rows(&self.library_places) {
                self.nav_tree_row(context, &mut rows, name, path, 1, NavBranch::Libraries, true);
            }
        }

        *self.focus_area.navigation_rows.borrow_mut() = rows.visible_refs;

        let scroller = ScrollViewer::new()
            .horizontal_scroll_bar_visibility(ScrollBarVisibility::Disabled)
            .vertical_scroll_bar_visibility(scrollbar_visibility(&tokens))
            .content(
                // 滚动条覆盖视口边缘，给悬停展开后的滑块和导航项分别留出命中区。
                Border::new()
                    .padding(Thickness::new(
                        tokens.row_inset,
                        tokens.nav_top_padding,
                        tokens.scroll_overlay_gutter(),
                        tokens.icon_gap,
                    ))
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Vertical)
                            .spacing(if fluent {
                                tokens.hairline_width * 2.0
                            } else {
                                0.0
                            })
                            .keyed_children(rows.views),
                    ),
            );
        let content: View = if fluent {
            scroller.into()
        } else {
            // 给右侧预留带加底色，滚轮、滑块与辅助功能仍由 ScrollViewer 处理。
            Grid::new()
                .children((
                    Border::new()
                        .width(tokens.scroll_overlay_gutter())
                        .horizontal_alignment(HorizontalAlignment::Right)
                        .background(color(tokens.palette.ribbon)),
                    scroller,
                ))
                .into()
        };

        let pane = Border::new()
            .grid_column(column)
            .max_width(width)
            .background(color(tokens.palette.nav_surface))
            .content(content);
        self.focus_area.track(pane, FocusRegion::Navigation).into()
    }
}
