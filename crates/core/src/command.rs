//! 命令表。
//!
//! 命令的**可用性**是纯函数：由"选中了什么、在哪儿、剪贴板有没有东西"决定。
//! 命令的**执行**是 M1 的事（要接 `IFileOperation`）。先把表建好，是为了让 UI 的
//! 按钮禁用态从第一天起就是对的——按钮该灰的时候不灰，是"不像原生"的重灾区。

use crate::i18n::tr;
use crate::view_mode::{ThemeFamily, ViewMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    Open,
    /// 「打开方式」：单选一个文件，交给系统的应用选择对话框。
    OpenWith,
    OpenInNewWindow,
    NewFolder,
    NewTab,
    CloseTab,
    Cut,
    Copy,
    Paste,
    Rename,
    Share,
    Delete,
    Properties,
    CopyPath,
    /// 「压缩为 ZIP 文件」：在当前目录建一个 zip，内容是选中的项。
    Compress,
    Sort,
    View,
    Refresh,
    Undo,
    Redo,
    SelectAll,
    SelectNone,
    InvertSelection,
}

/// 快速访问工具栏（QAT）上可以放的命令。
///
/// 工具栏下拉菜单提供常用命令，主页、共享、查看页也能逐项添加。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QatCommand {
    NewFolder,
    Undo,
    Redo,
    Delete,
    Properties,
    Refresh,
    View,
    Pin,
    Copy,
    Paste,
    Cut,
    CopyPath,
    PasteShortcut,
    MoveTo,
    CopyTo,
    Rename,
    /// 批量重命名 / 规则批处理（对话框）。
    BatchRename,
    /// 查找重复文件（对话框）。
    FindDuplicates,
    /// 命名工作区（对话框）。
    Workspaces,
    /// 本应用内的文件变更时间线。
    Activity,
    /// 计算选中文件的哈希（CRC32 / MD5 / SHA1 / SHA256 / SHA384 / SHA512）。
    Hashes,
    /// 查看 / 新建选中文件的数据流（NTFS 备用数据流）。
    DataStreams,
    /// 以其他用户身份运行选中的程序或快捷方式。
    RunAsAnotherUser,
    /// 打开 Windows 的存储感知设置页。
    StorageSense,
    /// 安装选中的字体文件（当前用户）。
    InstallFont,
    /// 安装选中的证书文件（系统证书导入向导）。
    InstallCertificate,
    /// 安装选中的 INF 驱动（提权启动系统安装程序）。
    InstallDriver,
    /// 把选中的图片设为锁屏背景。
    SetLockScreen,
    /// 把选中的多张图片设为桌面幻灯片背景。
    SetSlideshow,
    /// 以管理员身份在当前目录打开终端。
    TerminalAsAdmin,
    /// 用所选项目新建文件夹（建目录后把选中项移进去）。
    CreateFolderWithSelection,
    /// 展平选中的文件夹（子项上移一层，删掉变空的子目录）。
    FlattenFolder,
    /// 计算选中文件夹的总大小并写回「大小」列。
    CalculateFolderSize,
    /// 格式化此电脑页选中的驱动器。
    FormatDrive,
    /// 用 Visual Studio Code 打开当前文件夹。
    OpenInVSCode,
    /// 把选中的文件夹 / 程序 / 快捷方式固定到「开始」菜单。
    PinToStart,
    /// 把选中项从「开始」菜单取消固定。
    UnpinFromStart,
    /// 排列方式：文件夹整组排在文件前面。
    SortFoldersFirst,
    /// 排列方式：文件整组排在文件夹前面。
    SortFilesFirst,
    /// 排列方式：文件与文件夹混合按主键排序。
    SortMixed,
    NewItem,
    EaseOfAccess,
    Open,
    Edit,
    History,
    SelectAll,
    SelectNone,
    InvertSelection,
    NavPane,
    PreviewPane,
    DetailsPane,
    Layout(ViewMode),
    Sort,
    Group,
    Columns,
    AutoFitColumns,
    Checkboxes,
    Extensions,
    Hidden,
    System,
    HideSelected,
    Options,
    Share,
    Email,
    Compress,
    BurnDisc,
    Print,
    Fax,
    ShareWith,
    RemoveAccess,
    AdvancedSecurity,
}

impl QatCommand {
    /// 工具栏下拉里的常用命令，顺序与原生菜单接近。
    pub const CUSTOMIZE: [Self; 7] = [
        Self::NewFolder,
        Self::Undo,
        Self::Redo,
        Self::Delete,
        Self::Properties,
        Self::Refresh,
        Self::View,
    ];

    const KEYS: &[(Self, &str)] = &[
        (Self::NewFolder, "newfolder"),
        (Self::Undo, "undo"),
        (Self::Redo, "redo"),
        (Self::Delete, "delete"),
        (Self::Properties, "properties"),
        (Self::Refresh, "refresh"),
        (Self::View, "view"),
        (Self::Pin, "pin"),
        (Self::Copy, "copy"),
        (Self::Paste, "paste"),
        (Self::Cut, "cut"),
        (Self::CopyPath, "copy_path"),
        (Self::PasteShortcut, "paste_shortcut"),
        (Self::MoveTo, "move_to"),
        (Self::CopyTo, "copy_to"),
        (Self::Rename, "rename"),
        (Self::BatchRename, "batch_rename"),
        (Self::FindDuplicates, "find_duplicates"),
        (Self::Workspaces, "workspaces"),
        (Self::Activity, "activity"),
        (Self::Hashes, "hashes"),
        (Self::DataStreams, "data_streams"),
        (Self::RunAsAnotherUser, "run_as_another_user"),
        (Self::StorageSense, "storage_sense"),
        (Self::InstallFont, "install_font"),
        (Self::InstallCertificate, "install_certificate"),
        (Self::InstallDriver, "install_driver"),
        (Self::SetLockScreen, "set_lockscreen"),
        (Self::SetSlideshow, "set_slideshow"),
        (Self::TerminalAsAdmin, "terminal_as_admin"),
        (Self::CreateFolderWithSelection, "create_folder_with_selection"),
        (Self::FlattenFolder, "flatten_folder"),
        (Self::CalculateFolderSize, "calculate_folder_size"),
        (Self::FormatDrive, "format_drive"),
        (Self::OpenInVSCode, "open_in_vscode"),
        (Self::PinToStart, "pin_to_start"),
        (Self::UnpinFromStart, "unpin_from_start"),
        (Self::SortFoldersFirst, "sort_folders_first"),
        (Self::SortFilesFirst, "sort_files_first"),
        (Self::SortMixed, "sort_mixed"),
        (Self::NewItem, "new_item"),
        (Self::EaseOfAccess, "ease_of_access"),
        (Self::Open, "open"),
        (Self::Edit, "edit"),
        (Self::History, "history"),
        (Self::SelectAll, "select_all"),
        (Self::SelectNone, "select_none"),
        (Self::InvertSelection, "invert_selection"),
        (Self::NavPane, "nav_pane"),
        (Self::PreviewPane, "preview_pane"),
        (Self::DetailsPane, "details_pane"),
        (Self::Sort, "sort"),
        (Self::Group, "group"),
        (Self::Columns, "columns"),
        (Self::AutoFitColumns, "auto_fit_columns"),
        (Self::Checkboxes, "checkboxes"),
        (Self::Extensions, "extensions"),
        (Self::Hidden, "hidden"),
        (Self::System, "system"),
        (Self::HideSelected, "hide_selected"),
        (Self::Options, "options"),
        (Self::Share, "share"),
        (Self::Email, "email"),
        (Self::Compress, "compress"),
        (Self::BurnDisc, "burn_disc"),
        (Self::Print, "print"),
        (Self::Fax, "fax"),
        (Self::ShareWith, "share_with"),
        (Self::RemoveAccess, "remove_access"),
        (Self::AdvancedSecurity, "advanced_security"),
    ];

    /// 配置文件里的稳定键名。保留已有工具栏命令的键以兼容旧设置。
    pub fn key(self) -> std::borrow::Cow<'static, str> {
        if let Self::Layout(mode) = self {
            return format!("layout:{}", mode.key()).into();
        }
        Self::KEYS
            .iter()
            .find(|(command, _)| *command == self)
            .expect("快速访问工具栏命令需要稳定的设置键")
            .1
            .into()
    }

    /// 读取设置里的命令，遇到未知键则跳过。
    pub fn from_key(key: &str) -> Option<Self> {
        let key = key.trim();
        if let Some((prefix, mode)) = key.split_once(':') {
            if prefix.eq_ignore_ascii_case("layout") {
                return ViewMode::ALL
                    .into_iter()
                    .find(|candidate| candidate.key().eq_ignore_ascii_case(mode))
                    .map(Self::Layout);
            }
        }
        Self::KEYS
            .iter()
            .find(|(_, candidate)| candidate.eq_ignore_ascii_case(key))
            .map(|(command, _)| *command)
    }

    /// 命令面板遍历用的完整清单。
    ///
    /// 与内部 `KEYS` 表同源，避免再维护一份命令清单；`Layout` 不在 `KEYS` 里
    /// （它的键是 `layout:<档位>`），这里按视图档位展开。顺序也是空输入时的兜底顺序。
    pub fn all() -> Vec<Self> {
        let mut commands: Vec<Self> = Self::KEYS
            .iter()
            .map(|(command, _)| *command)
            .collect();
        commands.extend(ViewMode::ALL.into_iter().map(Self::Layout));
        commands
    }
}

/// 判定可用性所需的全部状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandContext {
    pub selection_len: usize,
    pub selection_count_known: bool,
    /// 唯一的选中项是文件夹（决定"打开"的语义是进入还是启动）。
    pub single_is_dir: bool,
    /// 当前位置可写（虚拟位置 / 只读介质 / 无权限时为假）。
    pub location_writable: bool,
    /// 当前位置是可写的虚拟命名空间（压缩包内、MTP 设备、库视图）。
    ///
    /// 这类位置没有本地路径，但 Shell 的 `IFileOperation` 能删除其中的条目，
    /// 剪切后粘到别处等于把条目移出（实测压缩包内可用）。新建 / 改名不在此列：
    /// 压缩包的 `NewItem` / `RenameItem` / `SetNameOf` 都不可用。
    pub virtual_writable: bool,
    /// 由系统确认可接受粘贴的非文件系统目录。
    pub virtual_paste_target: bool,
    pub clipboard_has_files: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    /// 当前位置是回收站：此时"删除"变成"永久删除"，"新建"被禁用。
    pub in_recycle_bin: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandState {
    pub enabled: bool,
    /// 该命令是否属于**当前 profile 的命令区**（Win10 用 Ribbon、"共享"在卡片里；Win11 命令栏含"共享"）。
    pub visible: bool,
}

impl CommandState {
    const ENABLED: Self = Self {
        enabled: true,
        visible: true,
    };
    const DISABLED: Self = Self {
        enabled: false,
        visible: true,
    };
    const HIDDEN: Self = Self {
        enabled: false,
        visible: false,
    };

    fn of(enabled: bool) -> Self {
        if enabled {
            Self::ENABLED
        } else {
            Self::DISABLED
        }
    }
}

impl CommandId {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => tr("打开"),
            Self::OpenWith => tr("打开方式"),
            Self::OpenInNewWindow => tr("在新窗口中打开"),
            Self::NewFolder => tr("新建文件夹"),
            Self::NewTab => tr("新建标签页"),
            Self::CloseTab => tr("关闭标签页"),
            Self::Cut => tr("剪切"),
            Self::Copy => tr("复制"),
            Self::Paste => tr("粘贴"),
            Self::Rename => tr("重命名"),
            Self::Share => tr("共享"),
            Self::Delete => tr("删除"),
            Self::Properties => tr("属性"),
            Self::CopyPath => tr("复制路径"),
            Self::Compress => tr("压缩为 ZIP 文件"),
            Self::Sort => tr("排序"),
            Self::View => tr("查看"),
            Self::Refresh => tr("刷新"),
            Self::Undo => tr("撤销"),
            Self::Redo => tr("重做"),
            Self::SelectAll => tr("全选"),
            Self::SelectNone => tr("全部不选"),
            Self::InvertSelection => tr("反向选择"),
        }
    }

    /// 该命令在给定 profile 下是否出现在命令区。
    pub fn visible_in(self, family: ThemeFamily) -> bool {
        match self {
            // 标签页是 Win11 23H2 起才有的形态；Win10 profile 下整组隐藏（靠开窗口）。
            Self::NewTab | Self::CloseTab => family.is_win11(),
            _ => true,
        }
    }

    pub fn state(self, context: &CommandContext, family: ThemeFamily) -> CommandState {
        if !self.visible_in(family) {
            return CommandState::HIDDEN;
        }
        let has_selection = context.selection_len > 0;
        let single = context.selection_len == 1;

        match self {
            Self::Open => CommandState::of(has_selection),
            // 原生只对**文件**给「打开方式」：文件夹没有"用别的程序打开"这回事。
            Self::OpenWith => CommandState::of(single && !context.single_is_dir),
            Self::OpenInNewWindow => CommandState::of(single && context.single_is_dir),
            Self::NewFolder => CommandState::of(context.location_writable && !context.in_recycle_bin),
            Self::NewTab => CommandState::ENABLED,
            Self::CloseTab => CommandState::ENABLED,
            Self::Cut => CommandState::of(has_selection && (context.location_writable || context.virtual_writable)),
            Self::Copy => CommandState::of(has_selection),
            Self::Paste => CommandState::of(context.clipboard_has_files
                && (context.location_writable || context.virtual_paste_target)),
            Self::Rename => CommandState::of(single && context.location_writable),
            // "共享"对多选也可用（Windows 支持共享多个项目）
            Self::Share => CommandState::of(has_selection),
            Self::Delete => CommandState::of(
                has_selection
                    && (context.in_recycle_bin
                        || context.location_writable
                        || context.virtual_writable),
            ),
            Self::Properties => CommandState::of(has_selection),
            Self::CopyPath => CommandState::of(has_selection),
            // 压缩包建在**当前目录**里：位置只读或在回收站里就无处落地。
            Self::Compress => {
                CommandState::of(has_selection && context.location_writable && !context.in_recycle_bin)
            }
            Self::Sort => CommandState::ENABLED,
            Self::View => CommandState::ENABLED,
            Self::Refresh => CommandState::ENABLED,
            Self::Undo => CommandState::of(context.can_undo),
            Self::Redo => CommandState::of(context.can_redo),
            Self::SelectAll => CommandState::ENABLED,
            Self::SelectNone => CommandState::of(has_selection),
            Self::InvertSelection => CommandState::of(context.selection_count_known),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> CommandContext {
        CommandContext {
            selection_len: 0,
            selection_count_known: true,
            single_is_dir: false,
            location_writable: true,
            virtual_writable: false,
            clipboard_has_files: false,
            virtual_paste_target: false,
            can_undo: false,
            can_redo: false,
            in_recycle_bin: false,
        }
    }

    #[test]
    fn nothing_selected_disables_item_commands() {
        let state = CommandId::Rename.state(&ctx(), ThemeFamily::Win11);
        assert!(!state.enabled);
        assert!(state.visible);
        assert!(CommandId::NewFolder.state(&ctx(), ThemeFamily::Win11).enabled);
    }

    #[test]
    fn rename_requires_exactly_one_item() {
        let mut context = ctx();
        context.selection_len = 1;
        assert!(CommandId::Rename.state(&context, ThemeFamily::Win11).enabled);
        context.selection_len = 2;
        assert!(!CommandId::Rename.state(&context, ThemeFamily::Win11).enabled);
    }

    #[test]
    fn paste_needs_clipboard_and_writable_location() {
        let mut context = ctx();
        context.clipboard_has_files = true;
        assert!(CommandId::Paste.state(&context, ThemeFamily::Win11).enabled);
        context.location_writable = false;
        assert!(!CommandId::Paste.state(&context, ThemeFamily::Win11).enabled);
    }

    #[test]
    fn delete_is_allowed_in_recycle_bin_even_if_not_writable() {
        let mut context = ctx();
        context.selection_len = 1;
        context.location_writable = false;
        context.in_recycle_bin = true;
        assert!(CommandId::Delete.state(&context, ThemeFamily::Win11).enabled);
        assert!(!CommandId::NewFolder.state(&context, ThemeFamily::Win11).enabled);
    }

    /// 可写的虚拟命名空间（压缩包 / MTP / 库）：删除与剪切放行，新建与改名不放。
    #[test]
    fn virtual_location_allows_delete_and_cut_but_not_new_or_rename() {
        let mut context = ctx();
        context.selection_len = 1;
        context.location_writable = false;
        context.virtual_writable = true;

        assert!(CommandId::Delete.state(&context, ThemeFamily::Win11).enabled);
        assert!(CommandId::Cut.state(&context, ThemeFamily::Win11).enabled);
        // 压缩包的 NewItem / RenameItem / SetNameOf 都不可用，入口保持关闭。
        assert!(!CommandId::NewFolder.state(&context, ThemeFamily::Win11).enabled);
        assert!(!CommandId::Rename.state(&context, ThemeFamily::Win11).enabled);
        // 压缩包内不能就地建压缩包。
        assert!(!CommandId::Compress.state(&context, ThemeFamily::Win11).enabled);
    }

    #[test]
    fn tabs_are_hidden_on_win10_profile() {
        let state = CommandId::NewTab.state(&ctx(), ThemeFamily::Win10);
        assert!(!state.visible);
        assert!(!state.enabled);
        assert!(CommandId::NewTab.state(&ctx(), ThemeFamily::Win11).visible);
    }

    #[test]
    fn open_with_needs_one_file() {
        let mut context = ctx();
        context.selection_len = 1;
        assert!(CommandId::OpenWith.state(&context, ThemeFamily::Win11).enabled);
        // 文件夹没有「打开方式」；多选也不行（系统的应用选择框只收一个文件）。
        context.single_is_dir = true;
        assert!(!CommandId::OpenWith.state(&context, ThemeFamily::Win11).enabled);
        context.single_is_dir = false;
        context.selection_len = 2;
        assert!(!CommandId::OpenWith.state(&context, ThemeFamily::Win11).enabled);
    }

    #[test]
    fn compress_needs_a_selection_and_a_writable_location() {
        let mut context = ctx();
        assert!(!CommandId::Compress.state(&context, ThemeFamily::Win11).enabled);
        context.selection_len = 1;
        assert!(CommandId::Compress.state(&context, ThemeFamily::Win11).enabled);
        // 回收站里无处落压缩包；只读位置同理。
        context.in_recycle_bin = true;
        assert!(!CommandId::Compress.state(&context, ThemeFamily::Win11).enabled);
        context.in_recycle_bin = false;
        context.location_writable = false;
        assert!(!CommandId::Compress.state(&context, ThemeFamily::Win11).enabled);
    }

    /// 命令面板只能有一份命令源：`all()` 必须覆盖 `KEYS` 的每一项，键还要能读回来。
    #[test]
    fn palette_command_table_is_complete_and_round_trips_keys() {
        let commands = QatCommand::all();
        assert_eq!(commands.len(), QatCommand::KEYS.len() + ViewMode::ALL.len());
        let mut keys: Vec<String> = commands.iter().map(|command| command.key().into_owned()).collect();
        keys.sort_unstable();
        let total = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), total, "命令面板里有重复的命令键");
        for command in commands {
            assert_eq!(
                QatCommand::from_key(&command.key()),
                Some(command),
                "{} 的键读不回来",
                command.key()
            );
        }
    }

    /// `KEYS` 是手工维护的。漏登记一个变体时 `key()` 会 `expect` 失败——那是
    /// `Settings::serialize` 的必经路径，等于"打开设置 / 关窗落盘必崩"。
    ///
    /// `match` 穷举所有变体：新增变体先变成编译错误，逼着把它补进 `every`；
    /// 补了变体忘补键则由下面的断言报出来，而不是等用户关窗。
    #[test]
    fn every_qat_variant_has_a_setting_key() {
        let every = [
            QatCommand::NewFolder,
            QatCommand::Undo,
            QatCommand::Redo,
            QatCommand::Delete,
            QatCommand::Properties,
            QatCommand::Refresh,
            QatCommand::View,
            QatCommand::Pin,
            QatCommand::Copy,
            QatCommand::Paste,
            QatCommand::Cut,
            QatCommand::CopyPath,
            QatCommand::PasteShortcut,
            QatCommand::MoveTo,
            QatCommand::CopyTo,
            QatCommand::Rename,
            QatCommand::BatchRename,
            QatCommand::FindDuplicates,
            QatCommand::Workspaces,
            QatCommand::Activity,
            QatCommand::Hashes,
            QatCommand::DataStreams,
            QatCommand::RunAsAnotherUser,
            QatCommand::StorageSense,
            QatCommand::InstallFont,
            QatCommand::InstallCertificate,
            QatCommand::InstallDriver,
            QatCommand::SetLockScreen,
            QatCommand::SetSlideshow,
            QatCommand::TerminalAsAdmin,
            QatCommand::CreateFolderWithSelection,
            QatCommand::FlattenFolder,
            QatCommand::CalculateFolderSize,
            QatCommand::FormatDrive,
            QatCommand::OpenInVSCode,
            QatCommand::PinToStart,
            QatCommand::UnpinFromStart,
            QatCommand::SortFoldersFirst,
            QatCommand::SortFilesFirst,
            QatCommand::SortMixed,
            QatCommand::NewItem,
            QatCommand::EaseOfAccess,
            QatCommand::Open,
            QatCommand::Edit,
            QatCommand::History,
            QatCommand::SelectAll,
            QatCommand::SelectNone,
            QatCommand::InvertSelection,
            QatCommand::NavPane,
            QatCommand::PreviewPane,
            QatCommand::DetailsPane,
            QatCommand::Sort,
            QatCommand::Group,
            QatCommand::Columns,
            QatCommand::AutoFitColumns,
            QatCommand::Checkboxes,
            QatCommand::Extensions,
            QatCommand::Hidden,
            QatCommand::System,
            QatCommand::HideSelected,
            QatCommand::Options,
            QatCommand::Share,
            QatCommand::Email,
            QatCommand::Compress,
            QatCommand::BurnDisc,
            QatCommand::Print,
            QatCommand::Fax,
            QatCommand::ShareWith,
            QatCommand::RemoveAccess,
            QatCommand::AdvancedSecurity,
        ];
        for command in every {
            match command {
                // `Layout` 的键是 `layout:<档位>`，不放在 `KEYS` 里。
                QatCommand::Layout(_) => panic!("`Layout` 不该出现在这份清单里"),
                QatCommand::NewFolder
                | QatCommand::Undo
                | QatCommand::Redo
                | QatCommand::Delete
                | QatCommand::Properties
                | QatCommand::Refresh
                | QatCommand::View
                | QatCommand::Pin
                | QatCommand::Copy
                | QatCommand::Paste
                | QatCommand::Cut
                | QatCommand::CopyPath
                | QatCommand::PasteShortcut
                | QatCommand::MoveTo
                | QatCommand::CopyTo
                | QatCommand::Rename
                | QatCommand::BatchRename
                | QatCommand::FindDuplicates
                | QatCommand::Workspaces
                | QatCommand::Activity
                | QatCommand::Hashes
                | QatCommand::DataStreams
                | QatCommand::RunAsAnotherUser
                | QatCommand::StorageSense
                | QatCommand::InstallFont
                | QatCommand::InstallCertificate
                | QatCommand::InstallDriver
                | QatCommand::SetLockScreen
                | QatCommand::SetSlideshow
                | QatCommand::TerminalAsAdmin
                | QatCommand::CreateFolderWithSelection
                | QatCommand::FlattenFolder
                | QatCommand::CalculateFolderSize
                | QatCommand::FormatDrive
                | QatCommand::OpenInVSCode
                | QatCommand::PinToStart
                | QatCommand::UnpinFromStart
                | QatCommand::SortFoldersFirst
                | QatCommand::SortFilesFirst
                | QatCommand::SortMixed
                | QatCommand::NewItem
                | QatCommand::EaseOfAccess
                | QatCommand::Open
                | QatCommand::Edit
                | QatCommand::History
                | QatCommand::SelectAll
                | QatCommand::SelectNone
                | QatCommand::InvertSelection
                | QatCommand::NavPane
                | QatCommand::PreviewPane
                | QatCommand::DetailsPane
                | QatCommand::Sort
                | QatCommand::Group
                | QatCommand::Columns
                | QatCommand::AutoFitColumns
                | QatCommand::Checkboxes
                | QatCommand::Extensions
                | QatCommand::Hidden
                | QatCommand::System
                | QatCommand::HideSelected
                | QatCommand::Options
                | QatCommand::Share
                | QatCommand::Email
                | QatCommand::Compress
                | QatCommand::BurnDisc
                | QatCommand::Print
                | QatCommand::Fax
                | QatCommand::ShareWith
                | QatCommand::RemoveAccess
                | QatCommand::AdvancedSecurity => {}
            }
            assert!(
                QatCommand::KEYS.iter().any(|(listed, _)| *listed == command),
                "{command:?} 没有登记设置键"
            );
        }
    }
}
