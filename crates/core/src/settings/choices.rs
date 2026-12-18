use super::*;

/// 主题选择：跟随系统 / 强制浅色 / 强制深色。
///
/// 与 `ProfileChoice` 分开：profile 决定"画 Win10 还是 Win11 的样子"，主题决定"亮还是暗"，
/// 两者正交（Win10 深色、Win11 浅色都合法）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeChoice {
    #[default]
    FollowSystem,
    Light,
    Dark,
}

impl ThemeChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::FollowSystem => tr("跟随系统"),
            Self::Light => tr("浅色"),
            Self::Dark => tr("深色"),
        }
    }

    /// 在"系统当前是否偏好深色"的前提下，这个选择最终是不是深色。
    ///
    /// core 不知道系统偏好，所以由调用方传进来——这样这个函数是纯的，可以单测。
    pub fn is_dark(self, system_prefers_dark: bool) -> bool {
        match self {
            Self::FollowSystem => system_prefers_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::FollowSystem => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        match key {
            "system" => Some(Self::FollowSystem),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// 「跟随系统 / 强制 Win11 / 强制 Win10」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProfileChoice {
    #[default]
    FollowSystem,
    ForceWin11,
    ForceWin10,
}

impl ProfileChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::FollowSystem => tr("跟随系统"),
            Self::ForceWin11 => tr("Windows 11 风格"),
            Self::ForceWin10 => tr("Windows 10 风格"),
        }
    }

    /// 把"系统探测结果"折成"实际使用的视觉族"。第三档不是洁癖——大量 Win11 用户就想用紧凑直角界面。
    pub fn resolve(self, detected: ThemeFamily) -> ThemeFamily {
        match self {
            Self::FollowSystem => detected,
            Self::ForceWin11 => ThemeFamily::Win11,
            Self::ForceWin10 => ThemeFamily::Win10,
        }
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::FollowSystem => "follow",
            Self::ForceWin11 => "win11",
            Self::ForceWin10 => "win10",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        match key {
            "follow" => Some(Self::FollowSystem),
            "win11" => Some(Self::ForceWin11),
            "win10" => Some(Self::ForceWin10),
            _ => None,
        }
    }
}

/// 界面字号档位。
///
/// 为什么是档位而不是任意像素：整个界面是按 96 DPI、12–14px 的字体调出来的，字高会带动
/// 行高、按钮高度、列宽与图标位置。给一个连续滑块，用户拖到 137% 时放不下的标签折行
/// 就不再是"字体大小"的问题，而会变成布局 bug。四档覆盖了"嫌小 / 嫌大"的实际诉求，
/// 每一档都能保证列表、功能区和对话框不被裁掉。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextSize {
    Small,
    #[default]
    Standard,
    Large,
    ExtraLarge,
}

impl TextSize {
    pub const ALL: [Self; 4] = [Self::Small, Self::Standard, Self::Large, Self::ExtraLarge];

    /// 相对基准字号的倍率。`1.0` 是设计基准（96 DPI 下的 12/14px）。
    pub fn scale(self) -> f64 {
        match self {
            Self::Small => 0.9,
            Self::Standard => 1.0,
            Self::Large => 1.15,
            Self::ExtraLarge => 1.3,
        }
    }

    /// 设置窗口里的标签。
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => tr("小"),
            Self::Standard => tr("标准"),
            Self::Large => tr("大"),
            Self::ExtraLarge => tr("特大"),
        }
    }

    /// 百分比文案（「115%」），用于让用户确知自己选了什么。
    pub fn percent(self) -> u32 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let percent = (self.scale() * 100.0).round() as u32;
        percent
    }

    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Standard => "standard",
            Self::Large => "large",
            Self::ExtraLarge => "extra_large",
        }
    }

    pub(super) fn from_key(key: &str) -> Option<Self> {
        match key {
            "small" => Some(Self::Small),
            "standard" | "default" => Some(Self::Standard),
            "large" => Some(Self::Large),
            "extra_large" | "xlarge" => Some(Self::ExtraLarge),
            _ => None,
        }
    }
}

/// 右键菜单样式。
///
/// Win11 = 自绘圆角弹层（可选一步内联系统项）；Win10 = 直接弹系统经典菜单。
/// 选择入口在「自定义菜单」对话框里，写盘后下次启动仍生效。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MenuStyle {
    #[default]
    Win11,
    Win10,
}

impl MenuStyle {
    /// 落盘用的键。
    pub fn as_key(self) -> &'static str {
        match self {
            Self::Win11 => "win11",
            Self::Win10 => "win10",
        }
    }

    /// 从落盘值解析；认不出返回 `None`，调用方保留旧值。
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "win11" => Some(Self::Win11),
            "win10" => Some(Self::Win10),
            _ => None,
        }
    }

    /// 设置页里显示的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Win11 => "Win11 样式",
            Self::Win10 => "Win10 样式",
        }
    }
}

/// Win11 自绘右键菜单里可以单独隐藏的内置项。
///
/// 键名写进设置文件（`menu_hidden_items`），所以是稳定英文名；显示文案才用 `tr`。
/// 只有自绘弹层能按项过滤——Win10 经典菜单由系统建，不经过这里。
/// 「自定义菜单」与「显示更多选项」故意不在这里：它们是重新打开本对话框和系统菜单的入口，
/// 藏掉之后没有别的可见入口把它们找回来。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MenuItemId {
    Cut,
    Copy,
    Rename,
    Share,
    Delete,
    RestoreRecycle,
    Open,
    OpenInNewTab,
    OpenInNewWindow,
    OpenWith,
    Extract,
    OpenShortcutTarget,
    OpenLocation,
    PinSelected,
    Favorite,
    PinToStart,
    CloudKeep,
    CloudFree,
    Transfer,
    CreateShortcut,
    Print,
    SendTo,
    OpenTerminal,
    Compress,
    CopyPath,
    Properties,
    BackgroundView,
    BackgroundSort,
    BackgroundGroup,
    BackgroundRefresh,
    BackgroundPaste,
    BackgroundPasteShortcut,
    BackgroundUndo,
    BackgroundNew,
    FolderProperties,
    FolderCustomize,
}

impl MenuItemId {
    /// 条目菜单里的内置项（对话框第一组，按展示顺序）。
    pub const ITEM_ALL: [Self; 26] = [
        Self::Cut,
        Self::Copy,
        Self::Rename,
        Self::Share,
        Self::Delete,
        Self::RestoreRecycle,
        Self::Open,
        Self::OpenInNewTab,
        Self::OpenInNewWindow,
        Self::OpenWith,
        Self::Extract,
        Self::OpenShortcutTarget,
        Self::OpenLocation,
        Self::PinSelected,
        Self::Favorite,
        Self::PinToStart,
        Self::CloudKeep,
        Self::CloudFree,
        Self::Transfer,
        Self::CreateShortcut,
        Self::Print,
        Self::SendTo,
        Self::OpenTerminal,
        Self::Compress,
        Self::CopyPath,
        Self::Properties,
    ];

    /// 文件夹空白处菜单里的内置项（对话框第二组，按展示顺序）。
    pub const BACKGROUND_ALL: [Self; 10] = [
        Self::BackgroundView,
        Self::BackgroundSort,
        Self::BackgroundGroup,
        Self::BackgroundRefresh,
        Self::BackgroundPaste,
        Self::BackgroundPasteShortcut,
        Self::BackgroundUndo,
        Self::BackgroundNew,
        Self::FolderProperties,
        Self::FolderCustomize,
    ];

    /// 落盘用的稳定键。
    pub fn key(self) -> &'static str {
        match self {
            Self::Cut => "cut",
            Self::Copy => "copy",
            Self::Rename => "rename",
            Self::Share => "share",
            Self::Delete => "delete",
            Self::RestoreRecycle => "restore_recycle",
            Self::Open => "open",
            Self::OpenInNewTab => "open_new_tab",
            Self::OpenInNewWindow => "open_new_window",
            Self::OpenWith => "open_with",
            Self::Extract => "extract",
            Self::OpenShortcutTarget => "open_shortcut_target",
            Self::OpenLocation => "open_location",
            Self::PinSelected => "pin_selected",
            Self::Favorite => "favorite",
            Self::PinToStart => "pin_to_start",
            Self::CloudKeep => "cloud_keep",
            Self::CloudFree => "cloud_free",
            Self::Transfer => "transfer",
            Self::CreateShortcut => "create_shortcut",
            Self::Print => "print",
            Self::SendTo => "send_to",
            Self::OpenTerminal => "open_terminal",
            Self::Compress => "compress",
            Self::CopyPath => "copy_path",
            Self::Properties => "properties",
            Self::BackgroundView => "bg_view",
            Self::BackgroundSort => "bg_sort",
            Self::BackgroundGroup => "bg_group",
            Self::BackgroundRefresh => "bg_refresh",
            Self::BackgroundPaste => "bg_paste",
            Self::BackgroundPasteShortcut => "bg_paste_shortcut",
            Self::BackgroundUndo => "bg_undo",
            Self::BackgroundNew => "bg_new",
            Self::FolderProperties => "folder_properties",
            Self::FolderCustomize => "folder_customize",
        }
    }

    /// 从落盘值解析；认不出返回 `None`。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ITEM_ALL
            .into_iter()
            .chain(Self::BACKGROUND_ALL)
            .find(|id| id.key() == key)
    }

    /// 不随界面语言变化的原始文案（中文键）：用于与 Shell 返回的系统项文案比对。
    pub fn raw_label(self) -> &'static str {
        match self {
            Self::Cut => "剪切",
            Self::Copy => "复制",
            Self::Rename => "重命名",
            Self::Share => "共享",
            Self::Delete => "删除",
            Self::RestoreRecycle => "还原（回收站）",
            Self::Open => "打开",
            Self::OpenInNewTab => "在新标签页中打开",
            Self::OpenInNewWindow => "在新窗口中打开",
            Self::OpenWith => "打开方式",
            Self::Extract => "解压",
            Self::OpenShortcutTarget => "打开目标文件位置",
            Self::OpenLocation => "打开文件位置",
            Self::PinSelected => "固定到快速访问",
            Self::Favorite => "收藏夹",
            Self::PinToStart => "固定到「开始」菜单",
            Self::CloudKeep => "始终保留在此设备上",
            Self::CloudFree => "释放空间",
            Self::Transfer => "移动到 / 复制到",
            Self::CreateShortcut => "创建快捷方式",
            Self::Print => "打印",
            Self::SendTo => "发送到",
            Self::OpenTerminal => "在终端中打开",
            Self::Compress => "压缩",
            Self::CopyPath => "复制路径",
            Self::Properties => "属性",
            Self::BackgroundView => "查看",
            Self::BackgroundSort => "排序方式",
            Self::BackgroundGroup => "分组依据",
            Self::BackgroundRefresh => "刷新",
            Self::BackgroundPaste => "粘贴",
            Self::BackgroundPasteShortcut => "粘贴快捷方式",
            Self::BackgroundUndo => "撤销",
            Self::BackgroundNew => "新建",
            Self::FolderProperties => "属性（文件夹）",
            Self::FolderCustomize => "自定义文件夹",
        }
    }

    /// 对话框里的名字。
    pub fn label(self) -> &'static str {
        tr(self.raw_label())
    }
}
