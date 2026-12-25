use super::*;

impl ExplorerView {
    /// 当前 Ribbon 页签里的分组。
    ///
    /// 分组顺序、组名与按钮分档照 Win10 22H2 的「主页 / 共享 / 查看」三页；
    pub(in crate::explorer) fn ribbon_groups(&self, context: &mut ViewContext<Self>) -> Vec<View> {
        use RibbonButtonKind::{Large, Medium, Small};

        let tokens = self.theme.tokens;
        let enabled = |id: CommandId| self.core.command_state(id).enabled;
        let sender = context.sender();
        // 小按钮的悬停 / 按下态按标签查；同一页签内标签唯一。
        let visual = |label: &str| self.ribbon_visual(label, false, &sender);
        let qat_button = |command, kind, dropdown| {
            let item = self.qat_item(command);
            let visual = RibbonVisual {
                active: item.active,
                command: Some(command),
                ..visual(&item.label)
            };
            // 带箭头的拆分按钮：主体执行主命令，箭头区（标签下方）展开各自的菜单。
            // 「组织」组五个带箭头的按钮（移动到 / 复制到 / 删除 / 重命名 / 更多）都要走
            // 拆分按钮的 Border 布局：Button 模板的额外内边距会把内容整体压低约 5 DIP。
            let split = ribbon_splits_dropdown(command)
                && dropdown
                && matches!(kind, RibbonButtonKind::Large | RibbonButtonKind::Medium);
            if split {
                let on_click = sender.callback(move |()| Msg::QatInvoke(command));
                let on_arrow = sender.callback(move |()| match command {
                    QatCommand::NavPane => Msg::NavOptionsMenu,
                    QatCommand::Delete => Msg::DeleteMenu,
                    QatCommand::Rename => Msg::RenameMenu,
                    _ => Msg::QatInvoke(command),
                });
                return ribbon_split_button(
                    &item.label,
                    item.icon,
                    item.enabled,
                    kind,
                    visual,
                    on_click,
                    on_arrow,
                    &tokens,
                );
            }
            ribbon_button(
                &item.label,
                item.icon,
                item.enabled,
                dropdown,
                kind,
                visual,
                sender.callback(move |()| Msg::QatInvoke(command)),
                &tokens,
            )
        };

        // 原生 Win10 的「打开」是下拉菜单：图标与文字仍保持小按钮外观，点击改为
        // 「应用列表」消息；没有应用列表可选的情况（文件夹 / 多选 / 虚拟项）由消息退回直接打开。
        let ribbon_open = || {
            let item = self.qat_item(QatCommand::Open);
            ribbon_button(
                &item.label,
                item.icon,
                item.enabled,
                true,
                Small,
                RibbonVisual {
                    active: item.active,
                    command: Some(QatCommand::Open),
                    ..visual(&item.label)
                },
                sender.callback(|()| Msg::OpenWithMenu),
                &tokens,
            )
        };

        match self.effective_ribbon_tab() {
            RibbonTab::Search => self.search_ribbon_groups(context),
            RibbonTab::Network => {
                let selected = self.core.single_selected().and_then(|entry| entry.network.as_deref());
                let computer = selected.is_some_and(|device| device.server.is_some());
                let webpage = selected.is_some_and(|device| device.webpage.is_some());
                let task = |action: SystemTask, icon, available, kind| {
                    let label = action.label();
                    ribbon_button(label, icon, available, false, kind, visual(label),
                        sender.callback(move |()| Msg::SystemTask(action)), &tokens)
                };
                let properties = sender.callback(|()| Msg::Properties);
                vec![
                    ribbon_group("位置", StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .children((
                            ribbon_button("属性", RibbonIcon::Symbol(IconRef::Properties), true, false,
                                Large, visual("属性"), properties, &tokens),
                            ribbon_button("打开", RibbonIcon::Symbol(IconRef::Open), selected.is_some(), false,
                                Large, visual("打开"), sender.callback(|()| Msg::OpenSelected), &tokens),
                            task(SystemTask::RemoteDesktop, RibbonIcon::Computer, computer, Large),
                        )).into(), &tokens),
                    ribbon_group("网络", StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .children((
                            task(SystemTask::AddNetworkDevice, RibbonIcon::Print, true, Large),
                            ribbon_column(vec![
                                task(SystemTask::NetworkPrinters, RibbonIcon::Print, computer, Small),
                                task(SystemTask::DeviceWebpage, RibbonIcon::Symbol(IconRef::Network), webpage, Small),
                            ]),
                        )).into(), &tokens),
                    ribbon_group("", task(SystemTask::NetworkSharingCenter,
                        RibbonIcon::Symbol(IconRef::Network), true, Large), &tokens),
                ]
            }
            // 「主页」与普通文件的命令组；普通文件 / 文件夹不再有通用「管理」页签。
            RibbonTab::Home => vec![
                ribbon_group(
                    "剪贴板",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(0.0)
                        .children((
                            qat_button(QatCommand::Pin, Large, false),
                            qat_button(QatCommand::Copy, Medium, false),
                            qat_button(QatCommand::Paste, Medium, false),
                            ribbon_column(vec![
                                qat_button(QatCommand::Cut, Small, false),
                                qat_button(QatCommand::CopyPath, Small, false),
                                qat_button(QatCommand::PasteShortcut, Small, false),
                            ]),
                        ))
                        .into(),
                    &tokens,
                ),
                ribbon_group(
                    "组织",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(0.0)
                        .children((
                            // 主体和箭头共用常用位置菜单，末项仍可自行选择位置。
                            qat_button(QatCommand::MoveTo, Medium, true),
                            qat_button(QatCommand::CopyTo, Medium, true),
                            qat_button(QatCommand::Delete, Medium, true),
                            qat_button(QatCommand::Rename, Medium, true),
                            // Win11 命令栏与观感里才有的功能收进「更多 ▾」；
                            // 批量重命名在「重命名 ▾」里，不再单占一个按钮。
                            // 与旁边四个按钮共用拆分按钮的 Border 布局（不套 Button 模板的
                            // 额外内边距），标签与下方箭头才能在同一基线上；主体和箭头都打开同一张菜单。
                            {
                                let more = sender.callback(|()| Msg::OrganizeMoreMenu);
                                ribbon_split_button(
                                    "更多",
                                    RibbonIcon::Symbol(IconRef::More),
                                    true,
                                    Medium,
                                    visual("更多"),
                                    more.clone(),
                                    more,
                                    &tokens,
                                )
                            },
                        ))
                        .into(),
                    &tokens,
                ),
                ribbon_group(
                    "新建",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(0.0)
                        .children((
                            qat_button(QatCommand::NewFolder, Large, false),
                            ribbon_column(vec![
                                qat_button(QatCommand::NewItem, Small, true),
                                qat_button(QatCommand::EaseOfAccess, Small, true),
                            ]),
                        ))
                        .into(),
                    &tokens,
                ),
                ribbon_group(
                    "打开",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(0.0)
                        .children((
                            qat_button(QatCommand::Properties, Large, true),
                            ribbon_column(vec![
                                ribbon_open(),
                                qat_button(QatCommand::Edit, Small, false),
                                qat_button(QatCommand::History, Small, false),
                            ]),
                        ))
                        .into(),
                    &tokens,
                ),
                ribbon_group(
                    "选择",
                    ribbon_column(vec![
                        qat_button(QatCommand::SelectAll, Small, false),
                        qat_button(QatCommand::SelectNone, Small, false),
                        qat_button(QatCommand::InvertSelection, Small, false),
                    ]),
                    &tokens,
                ),
            ],
            RibbonTab::View => {
                // 布局：原生是「每行三个、共三行」的网格（8 种视图按行填满）。
                // 用 Grid 按行排，列宽取该列最长的一项——每行单独做 StackPanel 的话，
                // 各行的列宽互不相干，图标和文字就上下错位。
                let modes = ViewMode::available_for(self.theme.family());
                let mut layout_cells: Vec<View> = Vec::with_capacity(modes.len());
                for (index, &mode) in modes.iter().enumerate() {
                    layout_cells.push(
                        Border::new()
                            .grid_row((index / 3) as i32)
                            .grid_column((index % 3) as i32)
                            .horizontal_alignment(HorizontalAlignment::Left)
                            .content(qat_button(QatCommand::Layout(mode), Small, false))
                            .into(),
                    );
                }
                let layout = Grid::new()
                    .columns([
                        GridLength::Auto,
                        GridLength::Auto,
                        GridLength::Auto,
                    ])
                    .rows(vec![GridLength::Auto; modes.len().div_ceil(3)])
                    .children(layout_cells);

                vec![
                    ribbon_group(
                        "窗格",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                qat_button(QatCommand::NavPane, Large, true),
                                ribbon_column(vec![
                                    qat_button(QatCommand::PreviewPane, Small, false),
                                    qat_button(QatCommand::DetailsPane, Small, false),
                                ]),
                            ))
                            .into(),
                        &tokens,
                    ),
                    ribbon_group("布局", layout.into(), &tokens),
                    ribbon_group(
                        "当前视图",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                qat_button(QatCommand::Sort, Large, false),
                                ribbon_column(vec![
                                    qat_button(QatCommand::Group, Small, true),
                                    qat_button(QatCommand::Columns, Small, true),
                                    qat_button(QatCommand::AutoFitColumns, Small, false),
                                ]),
                            ))
                            .into(),
                        &tokens,
                    ),
                    ribbon_group(
                        "显示/隐藏",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                ribbon_column(vec![
                                    qat_button(QatCommand::Checkboxes, Small, false),
                                    qat_button(QatCommand::Extensions, Small, false),
                                    qat_button(QatCommand::Hidden, Small, false),
                                ]),
                                // 原生的「隐藏所选项目」与左列底边对齐。
                                StackPanel::new()
                                    .orientation(Orientation::Vertical)
                                    .spacing(0.0)
                                    .vertical_alignment(VerticalAlignment::Bottom)
                                    .children((
                                        qat_button(QatCommand::System, Small, false),
                                        qat_button(QatCommand::HideSelected, Small, false),
                                    )),
                            ))
                            .into(),
                        &tokens,
                    ),
                    ribbon_group(
                        "选项",
                        qat_button(QatCommand::Options, Medium, false),
                        &tokens,
                    ),
                    // 命令面板：Win10 没有命令栏「…」，入口放进「查看」页签。
                    ribbon_group(
                        "命令",
                        ribbon_button(
                            "命令面板",
                            RibbonIcon::Symbol(IconRef::Search),
                            true,
                            false,
                            Medium,
                            visual("命令面板"),
                            sender.callback(|()| Msg::PaletteOpen),
                            &tokens,
                        ),
                        &tokens,
                    ),
                ]
            }

            RibbonTab::Share => vec![
                ribbon_group(
                    "发送",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(tokens.icon_gap)
                        .children((
                            qat_button(QatCommand::Share, Large, false),
                            ribbon_column(vec![
                                qat_button(QatCommand::Email, Small, false),
                                qat_button(QatCommand::Compress, Small, false),
                                qat_button(QatCommand::BurnDisc, Small, false),
                            ]),
                            ribbon_column(vec![
                                qat_button(QatCommand::Print, Small, false),
                                qat_button(QatCommand::Fax, Small, false),
                            ]),
                        ))
                        .into(),
                    &tokens,
                ),
                ribbon_group(
                    "共享对象",
                    ribbon_column(vec![
                        qat_button(QatCommand::ShareWith, Small, false),
                        qat_button(QatCommand::RemoveAccess, Small, false),
                        qat_button(QatCommand::AdvancedSecurity, Small, false),
                    ]),
                    &tokens,
                ),
            ],
            tab @ (RibbonTab::Computer | RibbonTab::DriveTools) => {
                let selected = self.selected_this_pc_location().is_some();
                let can_rename = self
                    .selected_this_pc_drive()
                    .is_some_and(DriveInfo::can_rename_volume);
                let properties = context.callback(|_: ()| Msg::Properties);
                let open = context.callback(|_: ()| Msg::OpenSelected);
                let rename = context.callback(|_: ()| Msg::Rename);
                let manage =
                    context.callback(|_: ()| Msg::SystemTask(SystemTask::ComputerManagement));
                let location = ribbon_group(
                    if tab == RibbonTab::DriveTools {
                        "驱动器"
                    } else {
                        "位置"
                    },
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .children((
                            ribbon_button(
                                "属性",
                                RibbonIcon::Symbol(IconRef::Properties),
                                selected,
                                false,
                                RibbonButtonKind::Large,
                                visual("属性"),
                                properties,
                                &tokens,
                            ),
                            ribbon_column(vec![
                                ribbon_button(
                                    "打开",
                                    RibbonIcon::Symbol(IconRef::Open),
                                    selected,
                                    false,
                                    RibbonButtonKind::Small,
                                    visual("打开"),
                                    open,
                                    &tokens,
                                ),
                                ribbon_button(
                                    "重命名",
                                    RibbonIcon::Symbol(IconRef::Rename),
                                    can_rename,
                                    false,
                                    RibbonButtonKind::Small,
                                    visual("重命名"),
                                    rename,
                                    &tokens,
                                ),
                            ]),
                        ))
                        .into(),
                    &tokens,
                );
                if tab == RibbonTab::DriveTools {
                    return vec![
                        location,
                        ribbon_group(
                            "系统工具",
                            ribbon_button(
                                "计算机管理",
                                RibbonIcon::Symbol(IconRef::View),
                                true,
                                false,
                                RibbonButtonKind::Large,
                                visual("计算机管理"),
                                manage,
                                &tokens,
                            ),
                            &tokens,
                        ),
                    ];
                }

                let map_drive = context.callback(|_: ()| Msg::MapDrive);
                let can_disconnect_media = self.selected_this_pc_media_server().is_some();
                let access_media = self.access_media_menu(&sender, can_disconnect_media);
                let add_network =
                    context.callback(|_: ()| Msg::SystemTask(SystemTask::NetworkPlace));
                // 「打开网络」就是导航到「网络」命名空间（与导航窗格同一个位置）。
                let open_network =
                    context.callback(|_: ()| Msg::OpenNamespace("shell:NetworkPlacesFolder".to_string()));
                let settings =
                    context.callback(|_: ()| Msg::SystemTask(SystemTask::WindowsSettings));
                let uninstall =
                    context.callback(|_: ()| Msg::SystemTask(SystemTask::ProgramsAndFeatures));
                let system =
                    context.callback(|_: ()| Msg::SystemTask(SystemTask::SystemProperties));
                vec![
                    location,
                    ribbon_group(
                        "网络",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                ribbon_button(
                                    "映射网络驱动器",
                                    RibbonIcon::Symbol(IconRef::Folder),
                                    true,
                                    false,
                                    RibbonButtonKind::Medium,
                                    visual("映射网络驱动器"),
                                    map_drive,
                                    &tokens,
                                ),
                                ribbon_column(vec![
                                    ribbon_menu_button(
                                        "访问媒体",
                                        RibbonIcon::Symbol(IconRef::View),
                                        self.can_connect_media || can_disconnect_media,
                                        RibbonButtonKind::Small,
                                        false,
                                        access_media,
                                        &tokens,
                                    ),
                                    ribbon_button(
                                        "添加网络位置",
                                        RibbonIcon::Symbol(IconRef::New),
                                        true,
                                        false,
                                        RibbonButtonKind::Small,
                                        visual("添加网络位置"),
                                        add_network,
                                        &tokens,
                                    ),
                                    ribbon_button(
                                        "打开网络",
                                        RibbonIcon::Symbol(IconRef::Open),
                                        true,
                                        false,
                                        RibbonButtonKind::Small,
                                        visual("打开网络"),
                                        open_network,
                                        &tokens,
                                    ),
                                ]),
                            ))
                            .into(),
                        &tokens,
                    ),
                    ribbon_group(
                        "系统",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                ribbon_button(
                                    "打开设置",
                                    RibbonIcon::Symbol(IconRef::Properties),
                                    true,
                                    false,
                                    RibbonButtonKind::Large,
                                    visual("打开设置"),
                                    settings,
                                    &tokens,
                                ),
                                ribbon_column(vec![
                                    ribbon_button(
                                        "卸载或更改程序",
                                        RibbonIcon::Symbol(IconRef::Properties),
                                        true,
                                        false,
                                        RibbonButtonKind::Small,
                                        visual("卸载或更改程序"),
                                        uninstall,
                                        &tokens,
                                    ),
                                    ribbon_button(
                                        "系统属性",
                                        RibbonIcon::Symbol(IconRef::Properties),
                                        true,
                                        false,
                                        RibbonButtonKind::Small,
                                        visual("系统属性"),
                                        system,
                                        &tokens,
                                    ),
                                    ribbon_button(
                                        "管理",
                                        RibbonIcon::Symbol(IconRef::View),
                                        true,
                                        false,
                                        RibbonButtonKind::Small,
                                        visual("管理"),
                                        manage,
                                        &tokens,
                                    ),
                                ]),
                            ))
                            .into(),
                        &tokens,
                    ),
                ]
            }
            // 应用程序工具：原生的「管理 / 应用程序工具」只有一组「运行」。
            // 以管理员身份运行与兼容性疑难解答都只接受单个程序。
            RibbonTab::ApplicationTools => {
                let single = self.core.single_selected().is_some();
                vec![ribbon_group(
                    "运行",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(0.0)
                        .children((
                            ribbon_button(
                                "以管理员身份运行",
                                RibbonIcon::Shield,
                                single,
                                false,
                                RibbonButtonKind::Large,
                                visual("以管理员身份运行"),
                                sender.callback(|()| Msg::RunAsAdmin),
                                &tokens,
                            ),
                            ribbon_button(
                                "兼容性疑难解答",
                                RibbonIcon::Troubleshoot,
                                single,
                                false,
                                RibbonButtonKind::Large,
                                visual("兼容性疑难解答"),
                                sender.callback(|()| Msg::TroubleshootCompatibility),
                                &tokens,
                            ),
                        ))
                        .into(),
                    &tokens,
                )]
            }
            // 图片文件夹 / 选中图片时的「图片工具」上下文页签。
            // 分组与按钮照 Win10 原生：旋转（向左旋转 / 向右旋转）+ 查看（放映幻灯片 / 设置为背景）；
            // 「编辑图片」原生没有这一组，但已有入口（第 86 条）保留在最后。
            RibbonTab::Pictures => {
                let generation = self.picture_commands.generation;
                let capabilities = self.picture_commands.capabilities;
                let rotate_left = context.callback(move |_: ()| Msg::PictureRotate {
                    generation,
                    direction: cabin_shell_win::PictureRotation::Left,
                });
                let rotate_right = context.callback(move |_: ()| Msg::PictureRotate {
                    generation,
                    direction: cabin_shell_win::PictureRotation::Right,
                });
                let wallpaper = context.callback(|_: ()| Msg::SetWallpaper);
                let slideshow = context.callback(|_: ()| Msg::PlayPictureSlideshow);
                let edit = context.callback(move |_: ()| Msg::PictureEdit { generation });

                vec![
                    ribbon_group(
                        "旋转",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                ribbon_button(
                                    "向左旋转",
                                    RibbonIcon::Symbol(IconRef::Refresh),
                                    capabilities.rotate_left,
                                    false,
                                    RibbonButtonKind::Large,
                                    visual("向左旋转"),
                                    rotate_left,
                                    &tokens,
                                ),
                                ribbon_button(
                                    "向右旋转",
                                    RibbonIcon::Symbol(IconRef::Refresh),
                                    capabilities.rotate_right,
                                    false,
                                    RibbonButtonKind::Large,
                                    visual("向右旋转"),
                                    rotate_right,
                                    &tokens,
                                ),
                            ))
                            .into(),
                        &tokens,
                    ),
                    ribbon_group(
                        "查看",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                ribbon_button(
                                    "放映幻灯片",
                                    RibbonIcon::Symbol(IconRef::Open),
                                    self.picture_slideshow_enabled(),
                                    false,
                                    RibbonButtonKind::Large,
                                    visual("放映幻灯片"),
                                    slideshow,
                                    &tokens,
                                ),
                                // 原生这一组是两枚大按钮；做成小按钮会悬在旁侧、与大按钮的图标行错位。
                                ribbon_button(
                                    "设置为背景",
                                    RibbonIcon::Symbol(IconRef::View),
                                    true,
                                    false,
                                    RibbonButtonKind::Large,
                                    visual("设置为背景"),
                                    wallpaper,
                                    &tokens,
                                ),
                            ))
                            .into(),
                        &tokens,
                    ),
                    ribbon_group(
                        "编辑",
                        ribbon_button(
                            "编辑图片",
                            RibbonIcon::Symbol(IconRef::Edit),
                            capabilities.edit,
                            false,
                            RibbonButtonKind::Medium,
                            visual("编辑图片"),
                            edit,
                            &tokens,
                        ),
                        &tokens,
                    ),
                ]
            }
            // 回收站的上下文页签：还原与清空。
            RibbonTab::RecycleBin => {
                let restore_selected =
                    context.callback(|_: ()| Msg::RestoreFromRecycle { all: false });
                let restore_all = context.callback(|_: ()| Msg::RestoreFromRecycle { all: true });
                let empty = context.callback(|_: ()| Msg::EmptyRecycleBin);

                vec![
                    ribbon_group(
                        "还原",
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(0.0)
                            .children((
                                ribbon_button(
                                    "还原选定的项目",
                                    RibbonIcon::Symbol(IconRef::Refresh),
                                    enabled(CommandId::Delete),
                                    false,
                                    RibbonButtonKind::Medium,
                                    visual("还原选定的项目"),
                                    restore_selected,
                                    &tokens,
                                ),
                                // 小按钮统一走竖列：直接并排会贴顶，与大按钮的图标行不齐。
                                ribbon_column(vec![ribbon_button(
                                    "还原所有项目",
                                    RibbonIcon::Symbol(IconRef::Refresh),
                                    self.recycle_actions_enabled(),
                                    false,
                                    RibbonButtonKind::Small,
                                    visual("还原所有项目"),
                                    restore_all,
                                    &tokens,
                                )]),
                            ))
                            .into(),
                        &tokens,
                    ),
                    ribbon_group(
                        "管理",
                        ribbon_button(
                            "清空回收站",
                            RibbonIcon::Symbol(IconRef::Delete),
                            self.recycle_actions_enabled(),
                            false,
                            RibbonButtonKind::Large,
                            visual("清空回收站"),
                            empty,
                            &tokens,
                        ),
                        &tokens,
                    ),
                ]
            }
            // 音乐工具：原生「播放」组里是播放（大）+ 全部播放 / 添加到播放列表（小）。
            RibbonTab::MusicTools => {
                let play = context.callback(|_: ()| Msg::PlayMedia { all: false });
                let play_all = context.callback(|_: ()| Msg::PlayMedia { all: true });
                let enqueue = context.callback(|_: ()| Msg::EnqueueMedia);
                vec![ribbon_group(
                    "播放",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(0.0)
                        .children((
                            ribbon_button(
                                "播放",
                                RibbonIcon::Symbol(IconRef::Play),
                                true,
                                false,
                                RibbonButtonKind::Large,
                                visual("播放"),
                                play,
                                &tokens,
                            ),
                            ribbon_column(vec![
                                ribbon_button(
                                    "全部播放",
                                    RibbonIcon::Symbol(IconRef::Play),
                                    true,
                                    false,
                                    RibbonButtonKind::Small,
                                    visual("全部播放"),
                                    play_all,
                                    &tokens,
                                ),
                                ribbon_button(
                                    "添加到播放列表",
                                    RibbonIcon::Playlist,
                                    self.enqueue_media_enabled(),
                                    false,
                                    RibbonButtonKind::Small,
                                    visual("添加到播放列表"),
                                    enqueue,
                                    &tokens,
                                ),
                            ]),
                        ))
                        .into(),
                    &tokens,
                )]
            }
            // 视频工具：只有播放与全部播放，原生没有「添加到播放列表」。
            RibbonTab::VideoTools => {
                let play = context.callback(|_: ()| Msg::PlayMedia { all: false });
                let play_all = context.callback(|_: ()| Msg::PlayMedia { all: true });
                vec![ribbon_group(
                    "播放",
                    StackPanel::new()
                        .orientation(Orientation::Horizontal)
                        .spacing(0.0)
                        .children((
                            ribbon_button(
                                "播放",
                                RibbonIcon::Symbol(IconRef::Play),
                                true,
                                false,
                                RibbonButtonKind::Large,
                                visual("播放"),
                                play,
                                &tokens,
                            ),
                            // 与音乐工具一致：小按钮进竖列，和左侧大按钮顶部对齐。
                            ribbon_column(vec![ribbon_button(
                                "全部播放",
                                RibbonIcon::Symbol(IconRef::Play),
                                true,
                                false,
                                RibbonButtonKind::Small,
                                visual("全部播放"),
                                play_all,
                                &tokens,
                            )]),
                        ))
                        .into(),
                    &tokens,
                )]
            }
        }
    }

    pub(super) fn access_media_menu(&self, sender: &LocalSender<Msg>, can_disconnect: bool) -> Menu {
        let commands = [
            ("connect", SystemTask::ConnectMediaServer, self.can_connect_media),
            ("disconnect", SystemTask::DisconnectMediaServer, can_disconnect),
        ];
        let entries = commands.map(|(key, task, enabled)| {
            if enabled {
                MenuItem::item(key, task.label())
            } else {
                MenuItem::disabled(key, task.label())
            }
        });
        let sender = sender.clone();
        Menu::new(entries, move |key: Key| {
            if let Some((_, task, _)) = commands
                .iter()
                .find(|(name, _, enabled)| *enabled && key.as_str() == Some(*name))
            {
                let _ = sender.send(Msg::SystemTask(*task));
            }
        })
    }
}
