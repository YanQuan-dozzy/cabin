use super::*;

impl ExplorerView {
    /// 命令区按 profile 分派：Win10 是自绘 Ribbon，Win11 是单行命令栏。
    pub(in crate::explorer) fn command_area(&self, context: &mut ViewContext<Self>, row: i32) -> View {
        match self.theme.tokens.command_area {
            CommandArea::Ribbon => self.ribbon(context, row),
            CommandArea::CommandBar => self.command_bar(context, row),
        }
    }
    /// 当前上下文下可用的页签。
    ///
    /// 此电脑用「计算机 / 查看」替换主页和共享，选中驱动器时显示驱动器工具页签。
    /// 普通文件 / 文件夹只有标准三页签；图片、音乐 / 视频、应用程序文件分别给对应的
    /// 单行上下文页签（「图片工具」「应用程序工具」等），不再叠一条「管理」色带。
    pub(super) fn ribbon_tabs(&self) -> impl Iterator<Item = RibbonTab> {
        if self.core.is_network() {
            let mut tabs = vec![RibbonTab::Network, RibbonTab::View];
            if self.search_tools_visible() {
                tabs.push(RibbonTab::Search);
            }
            return tabs.into_iter();
        }
        let folder_kind = self.core.folder_kind();
        let picture_tools = folder_kind == FolderKind::Pictures || self.core.selection_is_pictures();
        let mut tabs: Vec<RibbonTab> = match folder_kind {
            FolderKind::ThisPc => vec![RibbonTab::Computer, RibbonTab::View],
            FolderKind::Files | FolderKind::Home | FolderKind::Gallery
            | FolderKind::Pictures | FolderKind::RecycleBin => {
                vec![RibbonTab::Home, RibbonTab::Share, RibbonTab::View]
            }
        };
        if folder_kind != FolderKind::ThisPc
            && !picture_tools
            && self.core.selection_is_applications()
        {
            tabs.push(RibbonTab::ApplicationTools);
        }
        // 原生在选中音乐 / 视频文件时给出对应的上下文页签，排在应用程序工具之后。
        match self.core.media_selection() {
            Some(MediaKind::Audio) => tabs.push(RibbonTab::MusicTools),
            Some(MediaKind::Video) => tabs.push(RibbonTab::VideoTools),
            None => {}
        }
        if picture_tools {
            // 图片文件夹即使没有选中项也显示「图片工具」（原生 D06）。
            tabs.push(RibbonTab::Pictures);
        } else {
            match folder_kind {
                FolderKind::RecycleBin => tabs.push(RibbonTab::RecycleBin),
                FolderKind::ThisPc if self.selected_this_pc_drive().is_some() => {
                    tabs.push(RibbonTab::DriveTools);
                }
                _ => {}
            }
        }
        if self.search_tools_visible() {
            tabs.push(RibbonTab::Search);
        }
        tabs.into_iter()
    }
    /// 实际要渲染的页签。上下文切换后（例如从图片目录退出来）旧页签可能已经不可用，
    /// 这里回退到当前上下文的第一页，避免把「图片工具」留在普通目录上。
    pub(in crate::explorer) fn effective_ribbon_tab(&self) -> RibbonTab {
        let mut tabs = self.ribbon_tabs();
        let first = tabs.next().unwrap_or(RibbonTab::Home);
        if first == self.ribbon_tab || tabs.any(|tab| tab == self.ribbon_tab) {
            self.ribbon_tab
        } else {
            first
        }
    }
    /// 当前页签分组内容的总宽（DIP）。
    ///
    /// 和 `ribbon_groups` 用同一份文案 / 按钮档位 / 排列算式；英文改两行标签后，
    /// 横向滚动条出现与否仍按这个真实内容宽判断，才能把滚动条放到组名下方而不是盖住组名。
    pub(in crate::explorer) fn ribbon_groups_width(&self, tokens: &cabin_ui_kit::Tokens) -> f64 {
        use RibbonButtonKind::{Large, Medium, Small};

        let english = is_english_ui();
        let button_w = |label: &str, kind: RibbonButtonKind, dropdown: bool| {
            ribbon_button_metrics(label, kind, dropdown, english, tokens).1
        };
        let key_w = |key: &str, kind: RibbonButtonKind, dropdown: bool| {
            button_w(tr(key), kind, dropdown)
        };
        let menu_w = |key: &str, kind: RibbonButtonKind| {
            ribbon_menu_metrics(tr(key), kind, english, tokens).1
        };
        let qat_w = |command: QatCommand, kind: RibbonButtonKind, dropdown: bool| {
            button_w(&self.qat_item(command).label, kind, dropdown)
        };
        let task_w = |task: SystemTask, kind: RibbonButtonKind| {
            button_w(task.label(), kind, false)
        };
        let col = |items: &[f64]| items.iter().copied().fold(0.0_f64, f64::max);
        let row = |items: &[f64]| items.iter().sum::<f64>();
        let spaced_row = |items: &[f64], spacing: f64| {
            if items.len() <= 1 {
                row(items)
            } else {
                row(items) + spacing * (items.len() - 1) as f64
            }
        };
        let group = |label: &str, content: f64| {
            let shown = tr(label);
            let label_w = if shown.is_empty() {
                0.0
            } else {
                measure_text_width(shown, tokens.font_size_secondary, tokens)
            };
            label_w.max(content).ceil() + tokens.icon_gap + tokens.hairline_width
        };

        match self.effective_ribbon_tab() {
            RibbonTab::Network => {
                let location = group(
                    "位置",
                    row(&[
                        key_w("属性", Large, false),
                        key_w("打开", Large, false),
                        task_w(SystemTask::RemoteDesktop, Large),
                    ]),
                );
                let network = group(
                    "网络",
                    row(&[
                        task_w(SystemTask::AddNetworkDevice, Large),
                        col(&[
                            task_w(SystemTask::NetworkPrinters, Small),
                            task_w(SystemTask::DeviceWebpage, Small),
                        ]),
                    ]),
                );
                let sharing = group(
                    "",
                    task_w(SystemTask::NetworkSharingCenter, Large),
                );
                location + network + sharing
            }
            RibbonTab::Home => {
                let clipboard = group(
                    "剪贴板",
                    row(&[
                        qat_w(QatCommand::Pin, Large, false),
                        qat_w(QatCommand::Copy, Medium, false),
                        qat_w(QatCommand::Paste, Medium, false),
                        col(&[
                            qat_w(QatCommand::Cut, Small, false),
                            qat_w(QatCommand::CopyPath, Small, false),
                            qat_w(QatCommand::PasteShortcut, Small, false),
                        ]),
                    ]),
                );
                let organize = group(
                    "组织",
                    row(&[
                        qat_w(QatCommand::MoveTo, Medium, true),
                        qat_w(QatCommand::CopyTo, Medium, true),
                        qat_w(QatCommand::Delete, Medium, true),
                        qat_w(QatCommand::Rename, Medium, true),
                        key_w("更多", Medium, true),
                    ]),
                );
                let new_group = group(
                    "新建",
                    row(&[
                        qat_w(QatCommand::NewFolder, Large, false),
                        col(&[
                            qat_w(QatCommand::NewItem, Small, true),
                            qat_w(QatCommand::EaseOfAccess, Small, true),
                        ]),
                    ]),
                );
                let open = group(
                    "打开",
                    row(&[
                        qat_w(QatCommand::Properties, Large, true),
                        col(&[
                            qat_w(QatCommand::Open, Small, true),
                            qat_w(QatCommand::Edit, Small, false),
                            qat_w(QatCommand::History, Small, false),
                        ]),
                    ]),
                );
                let select = group(
                    "选择",
                    col(&[
                        qat_w(QatCommand::SelectAll, Small, false),
                        qat_w(QatCommand::SelectNone, Small, false),
                        qat_w(QatCommand::InvertSelection, Small, false),
                    ]),
                );
                clipboard + organize + new_group + open + select
            }
            RibbonTab::View => {
                let modes = ViewMode::available_for(self.theme.family());
                let mut layout_columns = [0.0_f64; 3];
                for (index, &mode) in modes.iter().enumerate() {
                    let width = qat_w(QatCommand::Layout(mode), Small, false);
                    let column = index % 3;
                    layout_columns[column] = layout_columns[column].max(width);
                }
                let panes = group(
                    "窗格",
                    row(&[
                        qat_w(QatCommand::NavPane, Large, true),
                        col(&[
                            qat_w(QatCommand::PreviewPane, Small, false),
                            qat_w(QatCommand::DetailsPane, Small, false),
                        ]),
                    ]),
                );
                let layout = group("布局", row(&layout_columns));
                let current_view = group(
                    "当前视图",
                    row(&[
                        qat_w(QatCommand::Sort, Large, false),
                        col(&[
                            qat_w(QatCommand::Group, Small, true),
                            qat_w(QatCommand::Columns, Small, true),
                            qat_w(QatCommand::AutoFitColumns, Small, false),
                        ]),
                    ]),
                );
                let show_hide = group(
                    "显示/隐藏",
                    row(&[
                        col(&[
                            qat_w(QatCommand::Checkboxes, Small, false),
                            qat_w(QatCommand::Extensions, Small, false),
                            qat_w(QatCommand::Hidden, Small, false),
                        ]),
                        col(&[
                            qat_w(QatCommand::System, Small, false),
                            qat_w(QatCommand::HideSelected, Small, false),
                        ]),
                    ]),
                );
                let options = group("选项", qat_w(QatCommand::Options, Medium, false));
                let commands = group("命令", key_w("命令面板", Medium, false));
                panes + layout + current_view + show_hide + options + commands
            }
            RibbonTab::Share => {
                let send = group(
                    "发送",
                    spaced_row(
                        &[
                            qat_w(QatCommand::Share, Large, false),
                            col(&[
                                qat_w(QatCommand::Email, Small, false),
                                qat_w(QatCommand::Compress, Small, false),
                                qat_w(QatCommand::BurnDisc, Small, false),
                            ]),
                            col(&[
                                qat_w(QatCommand::Print, Small, false),
                                qat_w(QatCommand::Fax, Small, false),
                            ]),
                        ],
                        tokens.icon_gap,
                    ),
                );
                let recipients = group(
                    "共享对象",
                    col(&[
                        qat_w(QatCommand::ShareWith, Small, false),
                        qat_w(QatCommand::RemoveAccess, Small, false),
                        qat_w(QatCommand::AdvancedSecurity, Small, false),
                    ]),
                );
                send + recipients
            }
            tab @ (RibbonTab::Computer | RibbonTab::DriveTools) => {
                let location = group(
                    if tab == RibbonTab::DriveTools {
                        "驱动器"
                    } else {
                        "位置"
                    },
                    row(&[
                        key_w("属性", Large, false),
                        col(&[
                            key_w("打开", Small, false),
                            key_w("重命名", Small, false),
                        ]),
                    ]),
                );
                if tab == RibbonTab::DriveTools {
                    location + group("系统工具", key_w("计算机管理", Large, false))
                } else {
                    let network = group(
                        "网络",
                        row(&[
                            key_w("映射网络驱动器", Medium, false),
                            col(&[
                                menu_w("访问媒体", Small),
                                key_w("添加网络位置", Small, false),
                                key_w("打开网络", Small, false),
                            ]),
                        ]),
                    );
                    let system = group(
                        "系统",
                        row(&[
                            key_w("打开设置", Large, false),
                            col(&[
                                key_w("卸载或更改程序", Small, false),
                                key_w("系统属性", Small, false),
                                key_w("管理", Small, false),
                            ]),
                        ]),
                    );
                    location + network + system
                }
            }
            RibbonTab::ApplicationTools => group(
                "运行",
                row(&[
                    key_w("以管理员身份运行", Large, false),
                    key_w("兼容性疑难解答", Large, false),
                ]),
            ),
            RibbonTab::Pictures => {
                let rotate = group(
                    "旋转",
                    row(&[
                        key_w("向左旋转", Large, false),
                        key_w("向右旋转", Large, false),
                    ]),
                );
                let view = group(
                    "查看",
                    row(&[
                        key_w("放映幻灯片", Large, false),
                        key_w("设置为背景", Large, false),
                    ]),
                );
                let edit = group("编辑", key_w("编辑图片", Medium, false));
                rotate + view + edit
            }
            RibbonTab::RecycleBin => {
                let restore = group(
                    "还原",
                    row(&[
                        key_w("还原选定的项目", Medium, false),
                        col(&[key_w("还原所有项目", Small, false)]),
                    ]),
                );
                let manage = group("管理", key_w("清空回收站", Large, false));
                restore + manage
            }
            RibbonTab::MusicTools => group(
                "播放",
                row(&[
                    key_w("播放", Large, false),
                    col(&[
                        key_w("全部播放", Small, false),
                        key_w("添加到播放列表", Small, false),
                    ]),
                ]),
            ),
            RibbonTab::VideoTools => group(
                "播放",
                row(&[
                    key_w("播放", Large, false),
                    col(&[key_w("全部播放", Small, false)]),
                ]),
            ),
            RibbonTab::Search => {
                if self.search.is_none() {
                    0.0
                } else {
                    let location = group(
                        "位置",
                        row(&[
                            key_w("此电脑", Large, false),
                            col(&[
                                key_w("当前文件夹", Small, false),
                                key_w("所有子文件夹", Small, false),
                                menu_w("在以下位置再次搜索", Small),
                            ]),
                        ]),
                    );
                    let refine = group(
                        "优化",
                        row(&[
                            menu_w("修改日期", Medium),
                            col(&[
                                menu_w("类型", Small),
                                menu_w("大小", Small),
                                menu_w("其他属性", Small),
                            ]),
                        ]),
                    );
                    let options = group(
                        "选项",
                        col(&[
                            menu_w("最近的搜索内容", Small),
                            menu_w("高级选项", Small),
                            key_w("保存搜索", Small, false),
                        ]),
                    );
                    let results = group(
                        "结果",
                        row(&[
                            key_w("打开文件位置", Large, false),
                            key_w("显示文件夹", Large, false),
                        ]),
                    );
                    let close = group("", key_w("关闭搜索", Large, false));
                    location + refine + options + results + close
                }
            }
        }
    }

    /// 窄窗口下 Ribbon 横向滚动条在底部占用的高度。
    ///
    /// WinUI ScrollViewer 的滚动条覆盖在视口底边，不额外占布局；不预留这一条，
    /// 滚动条就会压在组名上。只在展开且确实出现横向溢出时加高命令区，
    /// 中文正常宽度下的几何保持原生 130 DIP 不变。
    pub(in crate::explorer) fn ribbon_scroll_gutter(&self) -> f64 {
        let tokens = &self.theme.tokens;
        if tokens.command_area != CommandArea::Ribbon
            || self.command_area_collapsed
            || self.fullscreen
        {
            return 0.0;
        }
        if self.ribbon_groups_width(tokens) > self.viewport_width {
            tokens.scroll_overlay_gutter()
        } else {
            0.0
        }
    }
}
