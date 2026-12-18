//! 功能区与快速访问工具栏共用的命令外观和动作。
use cabin_shell_win::SharingPermissionCommand;
use cabin_ui_kit::RibbonIcon;

use super::super::*;

pub(in crate::explorer) struct QatItem {
    pub label: String,
    pub icon: RibbonIcon,
    pub enabled: bool,
    pub active: bool,
    pub message: Msg,
}

impl QatItem {
    fn new(label: &'static str, icon: RibbonIcon, message: Msg) -> Self {
        Self {
            // 工具栏菜单、按钮标签、无障碍名称都读这一份，翻译放在构造处最省事；
            // 命令的持久化用的是 `QatCommand::key()`，与文案无关。
            label: crate::menu::menu_label(label),
            icon,
            enabled: true,
            active: false,
            message,
        }
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

impl ExplorerView {
    /// 命令固定后仍按当前选择、文件夹和视图状态更新。
    pub(in crate::explorer) fn qat_item(&self, command: QatCommand) -> QatItem {
        use QatCommand::*;
        use RibbonIcon::Symbol;

        let enabled = |id| self.core.command_state(id).enabled;
        let item = QatItem::new;
        let symbol = |label, icon, message| item(label, Symbol(icon), message);
        let permission = |command, icon| {
            item(
                sharing_permissions::label(command),
                icon,
                Msg::SharingPermissionSelected {
                    generation: self.sharing_permissions.generation,
                    command,
                },
            )
            .enabled(self.sharing_permission_enabled(command))
        };
        let settings = &self.core.settings;

        match command {
            Undo => symbol("撤销", IconRef::Undo, Msg::Undo).enabled(enabled(CommandId::Undo)),
            Redo => symbol("重做", IconRef::Redo, Msg::Redo).enabled(enabled(CommandId::Redo)),
            Refresh => symbol("刷新", IconRef::Refresh, Msg::Refresh),
            View => symbol("查看", IconRef::View, Msg::ViewMenu),
            Pin => symbol("固定到快速访问", IconRef::Pin, Msg::TogglePin)
                .enabled(self.current_path().is_some()),
            Copy => symbol("复制", IconRef::Copy, Msg::Clip(ClipMode::Copy))
                .enabled(enabled(CommandId::Copy)),
            Paste => symbol("粘贴", IconRef::Paste, Msg::Paste).enabled(enabled(CommandId::Paste)),
            Cut => symbol("剪切", IconRef::Cut, Msg::Clip(ClipMode::Cut))
                .enabled(enabled(CommandId::Cut)),
            CopyPath => symbol("复制路径", IconRef::Copy, Msg::CopyPath),
            PasteShortcut => symbol("粘贴快捷方式", IconRef::Paste, Msg::PasteShortcut)
                .enabled(self.core.clipboard_has_files() && self.current_path().is_some()),
            // 功能区的下拉按钮与工具栏快捷入口打开同一个位置菜单。
            MoveTo => item("移动到", RibbonIcon::MoveTo, Msg::TransferMenu(ClipMode::Cut))
                .enabled(enabled(CommandId::Cut)),
            CopyTo => item("复制到", RibbonIcon::CopyTo, Msg::TransferMenu(ClipMode::Copy))
                .enabled(enabled(CommandId::Copy)),
            Delete => symbol("删除", IconRef::Delete, Msg::Delete).enabled(enabled(CommandId::Delete)),
            Rename => symbol("重命名", IconRef::Rename, Msg::Rename)
                .enabled(self.rename_enabled()),
            BatchRename => symbol("批量重命名", IconRef::Rename, Msg::BatchRename)
                .enabled(self.batch_tools_enabled()),
            // 查重自己选目录，所以不依赖当前选区是否为本地路径。
            FindDuplicates => symbol("查找重复文件…", IconRef::Search, Msg::FindDuplicates),
            Workspaces => symbol("工作区…", IconRef::ListView, Msg::OpenWorkspaces),
            Activity => symbol("活动时间线…", IconRef::Clock, Msg::OpenActivity),
            Hashes => symbol("文件哈希…", IconRef::Copy, Msg::OpenHashes)
                .enabled(self.hashes_enabled()),
            DataStreams => symbol("数据流…", IconRef::ListView, Msg::OpenDataStreams)
                .enabled(self.data_streams_enabled()),
            RunAsAnotherUser => symbol("以其他用户身份运行", IconRef::Open, Msg::RunAsAnotherUser)
                .enabled(self.run_as_another_user_enabled()),
            StorageSense => symbol(
                "存储感知",
                IconRef::Properties,
                Msg::SystemTask(SystemTask::StorageSense),
            ),
            InstallFont => symbol("安装字体", IconRef::Properties, Msg::InstallFont)
                .enabled(self.install_font_enabled()),
            InstallCertificate => symbol(
                "安装证书",
                IconRef::Properties,
                Msg::InstallCertificate,
            )
            .enabled(self.install_certificate_enabled()),
            InstallDriver => symbol("安装驱动", IconRef::Properties, Msg::InstallDriver)
                .enabled(self.install_driver_enabled()),
            SetLockScreen => symbol("设为锁屏背景", IconRef::Preview, Msg::SetLockScreen)
                .enabled(self.set_lockscreen_enabled()),
            SetSlideshow => symbol("设为幻灯片背景", IconRef::Preview, Msg::SetSlideshow)
                .enabled(self.set_slideshow_enabled()),
            TerminalAsAdmin => symbol(
                "以管理员身份打开终端",
                IconRef::Terminal,
                Msg::TerminalAsAdmin,
            )
            .enabled(self.terminal_as_admin_enabled()),
            CreateFolderWithSelection => symbol(
                "用所选项目新建文件夹",
                IconRef::New,
                Msg::CreateFolderWithSelection,
            )
            .enabled(self.create_folder_with_selection_enabled()),
            FlattenFolder => symbol("展平文件夹", IconRef::Folder, Msg::FlattenFolder)
                .enabled(self.flatten_enabled()),
            CalculateFolderSize => symbol(
                "计算文件夹大小",
                IconRef::ListView,
                Msg::CalculateFolderSize,
            )
            .enabled(self.calculate_folder_size_enabled()),
            FormatDrive => symbol("格式化…", IconRef::Properties, Msg::FormatDrive)
                .enabled(self.format_drive_enabled()),
            OpenInVSCode => symbol("在 VS Code 中打开", IconRef::Edit, Msg::OpenInVSCode)
                .enabled(self.open_in_vscode_enabled()),
            PinToStart => symbol("固定到「开始」菜单", IconRef::Pin, Msg::PinToStart)
                .enabled(self.pin_to_start_enabled()),
            UnpinFromStart => {
                symbol("从「开始」菜单取消固定", IconRef::Pin, Msg::UnpinFromStart)
                    .enabled(self.pin_to_start_enabled())
            }
            SortFoldersFirst => symbol(
                "文件夹优先",
                IconRef::Sort,
                Msg::SetFolderOrder(cabin_core::sort::FolderOrder::FoldersFirst),
            )
            .active(settings.folder_order == cabin_core::sort::FolderOrder::FoldersFirst),
            SortFilesFirst => symbol(
                "文件优先",
                IconRef::Sort,
                Msg::SetFolderOrder(cabin_core::sort::FolderOrder::FilesFirst),
            )
            .active(settings.folder_order == cabin_core::sort::FolderOrder::FilesFirst),
            SortMixed => symbol(
                "混合排列",
                IconRef::Sort,
                Msg::SetFolderOrder(cabin_core::sort::FolderOrder::Mixed),
            )
            .active(settings.folder_order == cabin_core::sort::FolderOrder::Mixed),
            NewFolder => item("新建文件夹", RibbonIcon::Folder, Msg::NewFolder)
                .enabled(enabled(CommandId::NewFolder)),
            NewItem => symbol("新建项目", IconRef::New, Msg::NewItemMenu),
            EaseOfAccess => symbol(
                "轻松访问",
                IconRef::Home,
                Msg::SystemTask(SystemTask::EaseOfAccess),
            ),
            Properties => symbol("属性", IconRef::Properties, Msg::Properties)
                .enabled(enabled(CommandId::Properties)),
            Open => symbol("打开", IconRef::Open, Msg::OpenSelected)
                .enabled(enabled(CommandId::Open)),
            Edit => symbol("编辑", IconRef::Edit, Msg::EditSelected).enabled(enabled(CommandId::Open)),
            History => symbol("历史记录", IconRef::Refresh, Msg::RecentMenu),
            SelectAll => item("全部选择", RibbonIcon::SelectAll, Msg::SelectAll),
            SelectNone => item("全部取消", RibbonIcon::SelectNone, Msg::SelectNone)
                .enabled(enabled(CommandId::SelectNone)),
            InvertSelection => item("反向选择", RibbonIcon::InvertSelection, Msg::InvertSelection)
                .enabled(enabled(CommandId::InvertSelection)),
            NavPane => symbol("导航窗格", IconRef::Panel, Msg::ToggleNavPane)
                .active(settings.nav_pane),
            PreviewPane => symbol("预览窗格", IconRef::Preview, Msg::PreviewToggle)
                .active(self.preview.visible),
            DetailsPane => symbol("详细信息窗格", IconRef::ListView, Msg::ToggleDetailsPane)
                .active(settings.details_pane),
            Layout(mode) => symbol(mode.label(), layout_icon(mode), Msg::SetView(mode))
                .active(self.listing_view_mode() == mode),
            Sort => symbol("排序方式", IconRef::Sort, Msg::SortMenu),
            Group => symbol("分组依据", IconRef::Sort, Msg::GroupMenu)
                .active(self.core.group_by().is_some()),
            Columns => symbol("添加到列", IconRef::ListView, Msg::ColumnChooser)
                .active(settings.column_set.contains(ColumnId::Path)),
            AutoFitColumns => symbol(
                "将所有列调整为合适的大小",
                IconRef::GridView,
                Msg::AutoFitColumns,
            ),
            Checkboxes => symbol(
                "项目复选框",
                IconRef::Checkbox,
                Msg::ToggleView(ViewToggle::Checkboxes),
            )
            .active(settings.checkboxes),
            Extensions => symbol(
                "文件扩展名",
                IconRef::Rename,
                Msg::ToggleView(ViewToggle::Extensions),
            )
            .active(settings.show_known_extensions),
            Hidden => symbol("隐藏的项目", IconRef::View, Msg::ToggleView(ViewToggle::Hidden))
                .active(settings.show_hidden),
            System => symbol("系统文件", IconRef::Properties, Msg::ToggleView(ViewToggle::System))
                .active(settings.show_system),
            HideSelected => symbol("隐藏所选项目", IconRef::Hide, Msg::HideSelected)
                .enabled(enabled(CommandId::Delete)),
            Options => symbol("选项", IconRef::Properties, Msg::OpenFolderOptions),
            Share => symbol("共享", IconRef::Share, Msg::ShareRequested)
                .enabled(enabled(CommandId::Share)),
            Compress => item("压缩为 ZIP", RibbonIcon::Archive, Msg::Compress)
                .enabled(enabled(CommandId::Compress)),
            Email => item("电子邮件", RibbonIcon::Email, Msg::ComposeRecipient(cabin_shell_win::Recipient::Email))
                .enabled(self.recipient_enabled(cabin_shell_win::Recipient::Email)),
            BurnDisc => item("刻录到光盘", RibbonIcon::Disc, Msg::BurnSelected(self.burn_disc.generation))
                .enabled(self.burn_disc_enabled()),
            Print => item("打印", RibbonIcon::Print, Msg::PrintSelected(self.print_command_generation()))
                .enabled(self.print_command_enabled()),
            Fax => item("传真", RibbonIcon::Fax, Msg::ComposeRecipient(cabin_shell_win::Recipient::Fax))
                .enabled(self.recipient_enabled(cabin_shell_win::Recipient::Fax)),
            ShareWith => permission(SharingPermissionCommand::SpecificPeople, RibbonIcon::Person),
            RemoveAccess => permission(SharingPermissionCommand::RemoveAccess, RibbonIcon::RemoveAccess),
            AdvancedSecurity => permission(SharingPermissionCommand::AdvancedSecurity, RibbonIcon::Security),
        }
    }
}
