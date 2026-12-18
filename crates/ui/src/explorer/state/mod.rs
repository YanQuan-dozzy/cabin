//! 视图状态类型：行、对话框、搜索、预览、列与页签。
//!
//! 从 `explorer::mod` 机械切出，行为不变。
use cabin_core::entry::FileTime;

use super::*;

mod dialog;
mod pane;
mod preview;
mod rows;
mod search;

pub(in crate::explorer) use dialog::*;
pub(in crate::explorer) use pane::*;
pub(in crate::explorer) use preview::*;
pub(in crate::explorer) use rows::*;
pub(in crate::explorer) use search::*;


/// 批量工具的三种动作。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BatchActionKind {
    #[default]
    Rename,
    Move,
    Attributes,
}

/// 批量工具里的一次编辑。
///
/// `pub` 是因为它挂在公开的 `Msg` 上（组件消息要能被宿主线程投递）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchEdit {
    Find(String),
    Replace(String),
    MatchCase(bool),
    /// 把查找词当正则表达式（默认关闭：字面量替换）。
    Regex(bool),
    Action(BatchActionKind),
    Destination(String),
    /// 勾选 / 取消预览表里的一行（下标对应 `BatchPreview::rows`）。
    SelectRow { index: usize, selected: bool },
    Extensions(String),
    NameContains(String),
    MinSize(String),
    MaxSize(String),
    ModifiedDays(String),
    MatchReadonly(bool),
    MatchHidden(bool),
    IncludeDirs(bool),
    SetReadonly(bool),
    SetHidden(bool),
    ClearReadonly(bool),
    ClearHidden(bool),
}

/// 「映射网络驱动器」对话框里改的一项。
///
/// `pub` 是因为它挂在公开的 `Msg` 上（组件消息要能被宿主线程投递）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MapDriveEdit {
    Drive(String),
    Remote(String),
    User(String),
    Password(String),
    Persistent(bool),
}

/// 「选择详细信息」里的一次操作。
///
/// `pub` 是因为它挂在公开的 `Msg` 上（组件消息要能被宿主线程投递）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnEdit {
    Toggle(ColumnId),
    Up(ColumnId),
    Down(ColumnId),
}

/// 一个正在显示的输入框对话框。
///
/// 为什么自绘：`IFileOperation` 的系统确认框要求调用线程泵消息，而 Shell 调用都在不泵的
/// STA 线程上，走系统对话框会把 UI 冻到超时。
#[derive(Debug)]
pub(super) struct DialogState {
    pub(super) kind: DialogKind,
    pub(super) draft: String,
}

/// 一次已经完成冲突预检的复制 / 移动。
///
/// 把参数收进结构体，是因为「预检 → 用户选择 → 执行」要在三个消息之间传递同一组值，
/// 摊开成六个参数既过不了 clippy，也容易在某个分支漏掉一项。
#[derive(Debug)]
pub struct TransferOp {
    pub(super) mode: ClipMode,
    pub(super) items: Vec<EntryId>,
    pub(super) dest: EntryId,
    /// 目标已有同名项时自动改名（`FOF_RENAMEONCOLLISION`），对应「保留两者」。
    pub(super) rename_on_collision: bool,
    /// 剪切粘贴成功后只清除此版本的系统剪贴板。
    pub(super) cut_sequence: Option<u32>,
    pub(super) undo: Option<UndoAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RibbonTab {
    Home,
    Share,
    View,
    /// 此电脑的「计算机」：替代主页 / 共享，只留查看。
    Computer,
    /// 仅网络根显示，服务器内部仍使用文件命令。
    Network,
    /// 此电脑里选中驱动器时的上下文页签。原生主标签是「管理」，Cabin 按单行
    /// 只显示工具名；不再加「管理」色带。
    DriveTools,
    /// 图片文件夹或选中图片时的上下文页签。
    Pictures,
    /// 回收站的上下文页签。
    RecycleBin,
    /// 选中音乐文件时的上下文页签（Win10）。
    MusicTools,
    /// 选中视频文件时的上下文页签（Win10）。
    VideoTools,
    /// 选中应用程序文件（`.exe` / `.bat` / `.cmd` 等）时的上下文页签（Win10）。
    ApplicationTools,
    /// 搜索框打开时显示的上下文页签。
    Search,
}

/// 「查看」页签里的显示开关。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewToggle {
    Checkboxes,
    Extensions,
    Hidden,
    System,
    /// 紧凑视图（原生 26H2「查看 → 显示 → 紧凑视图」）。
    Compact,
}

/// 窗口启动参数：初始目录，或属于这个窗口的一份完整会话。
///
/// 为什么不是裸 `Vec<PathBuf>`：崩溃后恢复多个窗口时，每个窗口要拿回**自己**的矩形。
/// `Component::Input` 是唯一能跨窗口传参的通道，位置只能跟着目录一起进来。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Startup {
    pub paths: Vec<PathBuf>,
    /// `/select,` 的目标：打开它所在目录并选中它。
    pub select: Vec<PathBuf>,
    /// 命令行里认不出 / 写不完整的开关。开窗后由状态栏说明，不静默吞掉。
    pub issues: Vec<cabin_core::cli::LaunchIssue>,
    /// 恢复会话时使用保存的矩形，拖出标签时按释放位置计算。
    /// 其它新建窗口使用系统默认位置。
    pub placement: Option<WindowPlacement>,
    pub(super) session: Option<Session>,
    pub(super) tab: Option<StartupTab>,
}

impl RibbonTab {
    /// 页签文字。上下文页签单行显示工具名（「图片工具」「应用程序工具」等），
    /// 不再像原生那样在上方叠一条写着「管理」的色带。
    pub(in crate::explorer) fn label(self) -> &'static str {
        match self {
            Self::Home => tr("主页"),
            Self::Share => tr("共享"),
            Self::View => tr("查看"),
            Self::Computer => tr("计算机"),
            Self::Network => tr("网络"),
            Self::DriveTools => tr("驱动器工具"),
            Self::Pictures => tr("图片工具"),
            Self::RecycleBin => tr("回收站工具"),
            Self::MusicTools => tr("音乐工具"),
            Self::VideoTools => tr("视频工具"),
            Self::ApplicationTools => tr("应用程序工具"),
            Self::Search => tr("搜索工具"),
        }
    }

    /// 上下文页签用强调色（或工具说明带色）底；标准页签保持白底。
    pub(in crate::explorer) fn is_contextual(self) -> bool {
        matches!(
            self,
            Self::DriveTools
                | Self::Pictures
                | Self::RecycleBin
                | Self::MusicTools
                | Self::VideoTools
                | Self::ApplicationTools
                | Self::Search
        )
    }
}
/// Shell 的「网络」命名空间（导航窗格「网络」行与地址栏 `\\` 共用同一条入口）。
pub(in crate::explorer) const NETWORK_NAMESPACE: &str = "shell:NetworkPlacesFolder";

/// 「网络」命名空间的解析名。虚拟位置加载后用它把当前页认成「网络」。
pub(in crate::explorer) const NETWORK_ADDRESS: &str = "::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}";

/// 当前虚拟位置的解析路径是不是「网络」。
pub(in crate::explorer) fn is_network_address(address: Option<&str>) -> bool {
    address.is_some_and(|text| text.eq_ignore_ascii_case(NETWORK_ADDRESS))
}

/// 选择变化时 Ribbon 页签的自动切换。返回 `None` 表示保持不动。
///
/// 原生 Win10：选中项目后功能区自动切到上下文页签——图片与图片文件夹是「图片工具」，
/// 音乐 / 视频文件是「音乐工具 / 视频工具」，应用程序文件是「应用程序工具」。
/// 普通文件夹 / 普通文件没有上下文页签，留在当前页签不动；清空选择后回到「主页」。
/// 只在「空 → 非空」这一下切换——用户选中后手动点回主页 / 查看，不应该被
/// 下一次无关重绘又抢回去。
pub(in crate::explorer) fn manage_ribbon_target(
    had_selection: bool,
    selected: bool,
    tab: RibbonTab,
    folder_kind: FolderKind,
    media: Option<MediaKind>,
    selection_is_pictures: bool,
    selection_is_applications: bool,
) -> Option<RibbonTab> {
    if selected && !had_selection && folder_kind != FolderKind::ThisPc {
        if matches!(tab, RibbonTab::Home | RibbonTab::Share | RibbonTab::View) {
            return match media {
                Some(MediaKind::Audio) => Some(RibbonTab::MusicTools),
                Some(MediaKind::Video) => Some(RibbonTab::VideoTools),
                None if folder_kind == FolderKind::Pictures || selection_is_pictures => {
                    Some(RibbonTab::Pictures)
                }
                None if selection_is_applications => Some(RibbonTab::ApplicationTools),
                // 普通文件 / 文件夹没有通用「管理」页签，不抢当前页签。
                None => None,
            };
        }
        return None;
    }
    // 只有选区从「有」变成「空」才从自动切过去的上下文页签回到主页；没有选中时
    // 手动点图片 / 搜索工具页签也必须能停在那里。
    (had_selection
        && !selected
        && matches!(
            tab,
            RibbonTab::Pictures
                | RibbonTab::MusicTools
                | RibbonTab::VideoTools
                | RibbonTab::ApplicationTools
        ))
    .then_some(RibbonTab::Home)
}

/// 停在媒体工具页签时，选区换成别的媒体类型（或不再是媒体）就跟着换。
///
/// 与 [`manage_ribbon_target`] 分开：后者只在「空 → 非空」时切页签，这里处理
/// 已有选中项直接跳到另一种媒体的情况（如从音乐文件改点为视频文件）。
/// 用户手动停在主页 / 查看 / 管理时不介入，避免把页签抢回去。
pub(in crate::explorer) fn media_ribbon_target(
    tab: RibbonTab,
    media: Option<MediaKind>,
) -> Option<RibbonTab> {
    let current = match tab {
        RibbonTab::MusicTools => Some(MediaKind::Audio),
        RibbonTab::VideoTools => Some(MediaKind::Video),
        _ => return None,
    };
    if current == media {
        return None;
    }
    Some(match media {
        Some(MediaKind::Audio) => RibbonTab::MusicTools,
        Some(MediaKind::Video) => RibbonTab::VideoTools,
        None => RibbonTab::Home,
    })
}

impl From<Vec<PathBuf>> for Startup {
    fn from(paths: Vec<PathBuf>) -> Self {
        Self {
            paths,
            ..Self::default()
        }
    }
}

impl Startup {
    /// 命令行 / 外部启动：打开哪些位置、选中哪些项，以及解析命令行时留下的提示。
    pub fn launch(
        request: cabin_core::cli::OpenRequest,
        issues: Vec<cabin_core::cli::LaunchIssue>,
    ) -> Self {
        Self {
            paths: request.paths,
            select: request.select,
            issues,
            ..Self::default()
        }
    }

    /// 只恢复仍有可用位置的窗口。
    pub(super) fn from_session(session: Session) -> Option<Self> {
        use cabin_core::session::SessionLocation;
        let can_restore = session.locations().any(|location| match location {
            SessionLocation::Home | SessionLocation::ThisPc | SessionLocation::Gallery
            | SessionLocation::RecycleBin | SessionLocation::Network => true,
            // 虚拟位置只做乐观恢复：PIDL 是否还有效要等 Shell 验证，
            // 这里探测会把设备 / 压缩包命名空间拖进启动路径。
            SessionLocation::Virtual { .. } => true,
            // 只有真实目录才在这里探测：网络根走乐观恢复，`is_dir()` 会卡住启动。
            SessionLocation::Path(path) => path.is_dir(),
        });
        can_restore.then_some(Self {
            placement: session.placement,
            session: Some(session),
            ..Self::default()
        })
    }
}

// —— 撤销记录 ——

#[cfg(test)]
mod group_header_tests {
    use super::*;

    /// 只有按「属性」分组时组名才拆属性词元；标记 / 作者组名是用户数据。
    #[test]
    fn only_attribute_groups_translate_attribute_words() {
        use cabin_core::i18n::Lang;

        assert_eq!(
            group_header_display_in(Lang::English, Some(SortKey::Attributes), "只读、隐藏"),
            "Read-only, Hidden"
        );
        assert_eq!(
            group_header_display_in(Lang::English, Some(SortKey::Tags), "只读、隐藏"),
            "只读、隐藏"
        );
        assert_eq!(
            group_header_display_in(Lang::English, Some(SortKey::Name), "只读、隐藏"),
            "只读、隐藏"
        );
    }
}
