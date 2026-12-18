//! 端口（port）：core 与平台层之间的唯一接缝。
//!
//! 所有 `ShellPort` 的实现内部把请求投递到**唯一的 STA Shell 线程**，UI 层只看到同步调用
//! （由调用方决定放在哪个线程池上跑）。这样 core 与视图都能用 mock 端口单测，不需要 Windows。

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use crate::clipboard::ClipboardContent;
use crate::cloud::CloudTraits;
use crate::i18n::{tr, tr_args};
use crate::entry::{Entry, EntryState, FileTime};
use crate::id::EntryId;

/// 端口的统一错误类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PortError {
    NotFound,
    AccessDenied,
    /// 用户切走了目录 / 关掉了标签页，请求被主动放弃。
    Cancelled,
    /// 目标不是文本（预览时读到 NUL 等二进制特征）。
    NotText,
    /// 目标正被别的程序使用（打开的文件 / 正在写的卷）。调用方据此决定"问一句再强制"。
    InUse,
    /// 该能力尚未实现（`M1` / `M3` 的占位）。
    Unsupported(&'static str),
    /// Shell 返回的 HRESULT，保留原始值便于查 Win32 文档。
    Shell { hr: i32, message: String },
    Io(String),
}

impl PortError {
    pub fn shell(hr: i32, message: impl Into<String>) -> Self {
        Self::Shell {
            hr,
            message: message.into(),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    /// 是否因为"有打开的文件"被挡住（断开网络驱动器 1201 走这条）。
    pub fn is_in_use(&self) -> bool {
        matches!(self, Self::InUse)
    }
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str(tr("找不到该项目")),
            Self::AccessDenied => f.write_str(tr("拒绝访问")),
            Self::Cancelled => f.write_str(tr("操作已取消")),
            Self::NotText => f.write_str(tr("不是文本文件")),
            Self::InUse => f.write_str(tr("有打开的文件或程序正在使用它")),
            Self::Unsupported(what) => f.write_str(&tr_args(
                "尚未实现：{what}",
                &[("what", tr(what))],
            )),
            Self::Shell { hr, message } => {
                let hr = format!("{hr:08X}");
                f.write_str(&tr_args(
                    "Shell 错误 0x{hr}: {message}",
                    &[("hr", &hr), ("message", message)],
                ))
            }
            Self::Io(message) => {
                f.write_str(&tr_args("I/O 错误：{message}", &[("message", message)]))
            }
        }
    }
}

impl std::error::Error for PortError {}

pub type PortResult<T> = Result<T, PortError>;

/// 协作式取消令牌。目录枚举、缩略图批量加载都带一个，用户切目录时立刻置位。
#[derive(Clone, Debug, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// 在热循环里调用：已取消就提前返回 `Err(Cancelled)`。
    pub fn check(&self) -> PortResult<()> {
        if self.is_cancelled() {
            Err(PortError::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// 列定义。**列集合随文件夹类型变化**（视频夹多出"时长/帧宽/帧率"），所以不是常量表。
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnDef {
    /// 稳定标识：`System.ItemNameDisplay`、`System.Size` 这类 canonical name。
    pub key: String,
    pub title: String,
    /// 初始宽度（DIP）。列宽最终由用户拖动结果持久化覆盖。
    pub width: f32,
    pub align: Align,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
    Center,
}

/// 一格的属性值。刻意不用 `PROPVARIANT`：core 不该看见 COM 类型。
#[derive(Clone, Debug, PartialEq)]
pub enum PropValue {
    Text(String),
    Integer(i64),
    Size(u64),
    Time(FileTime),
    Flag(bool),
    Empty,
}

/// 属性对话框里的一行。键用枚举而不是字符串：顺序、标签与本地化都在 core 定，
/// 平台层只负责取值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PropertyKey {
    Name,
    Type,
    Location,
    Size,
    DateModified,
    DateCreated,
    Attributes,
}

impl PropertyKey {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "名称",
            Self::Type => "类型",
            Self::Location => "位置",
            Self::Size => "大小",
            Self::DateModified => "修改时间",
            Self::DateCreated => "创建时间",
            Self::Attributes => "属性",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PropertyItem {
    pub key: PropertyKey,
    pub value: PropValue,
}

/// 「快速访问 / 主页」里的一个本地位置：Shell 给出的显示名与文件系统路径。
///
/// 名字取 Shell 的
/// `SIGDN_NORMALDISPLAY`——OneDrive 重定向、用户改名、系统语言都体现在这里，自己拼只会
/// 得到与原生不一致的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NavPlace {
    pub name: String,
    pub path: PathBuf,
    /// `Some(true)` 是固定项，`Some(false)` 是常用文件夹。Shell 未提供属性时保留未知状态。
    pub pinned: Option<bool>,
    /// 云存储属性。设置要求隐藏时，这个入口从导航 / 快速访问里去掉；路径本身仍可打开。
    pub cloud: CloudTraits,
}

/// Explorer 主页中的文件收藏，以及当前系统是否提供这项功能。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileFavorites {
    pub available: bool,
    /// Shell 枚举到、明确标记为已收藏的文件系统路径。
    pub paths: Vec<PathBuf>,
}

/// Windows 主页明确标记的推荐项目。Shell 提供显示名、顺序和可打开的身份。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HomeRecommendation {
    pub id: EntryId,
    pub name: String,
    /// 系统只提供命名空间身份时没有文件系统路径。
    pub path: Option<PathBuf>,
    pub is_folder: bool,
}

/// 系统处理一次文件收藏命令的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileFavoriteChange {
    /// Shell 已接收命令，调用方可重新读取快照确认结果。
    Changed,
    /// 让用户从指定主页收藏项的系统菜单选择移除命令。
    UseSystemMenu(EntryId),
}

/// Windows 最近文件中的一个本地文件目标，以及最近记录的时间。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemRecentFile {
    pub path: PathBuf,
    pub used: SystemTime,
}

/// 最近文件及其显示策略的快照。关闭显示时，列表为空。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemRecentFiles {
    pub show_recent: bool,
    /// 按记录时间从新到旧排列。
    pub files: Vec<SystemRecentFile>,
}

/// 「此电脑」中的分组，来自 Shell 项类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThisPcKind {
    Folder,
    Device,
}

/// 「此电脑」里的一个位置，没有文件系统路径时用绝对 PIDL 执行打开操作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThisPcPlace {
    pub name: String,
    pub location: EntryId,
    /// 图标优先从 Shell 命名空间项本身取，保留供应商或系统定义的外观。
    pub icon_location: EntryId,
    pub kind: ThisPcKind,
    /// 命名空间设备提供的平铺说明。普通文件夹和有盘符的卷没有这一行。
    pub tile_description: Option<String>,
    /// 系统当前允许对此设备执行「从媒体服务器断开连接」。
    pub can_disconnect_media: bool,
    /// 云存储属性。设置要求隐藏时，这个位置从此电脑 / 导航树的入口里去掉。
    pub cloud: CloudTraits,
}

/// 一个 WSL 发行版在 Shell 里的位置：导航窗格「Linux」节点下面的一行。
///
/// 名字用 Shell 的显示名（`Ubuntu`、`docker-desktop`），路径是能直接当目录用的 UNC 形式。
/// 两者都要：显示名与内部名不一定相同（`Ubuntu-24.04` 显示成 `Ubuntu`），而
/// `\\wsl.localhost\Ubuntu` 走 `std::fs` 就能读盘，不必为它开一条虚拟位置通路。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WslDistro {
    pub name: String,
    pub path: PathBuf,
}

/// WSL 的 Shell 根与它下面的发行版。
///
/// `root` 是发行版列表所在的 Shell 位置（`\\wsl.localhost`，老系统是 `\\wsl$`）。
/// 没装 WSL 时 `root` 为 `None`、`distros` 为空——导航窗格据此整块不画「Linux」，
/// 而不是留一个点开就报错的空节点。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WslPlaces {
    pub root: Option<PathBuf>,
    pub distros: Vec<WslDistro>,
}

impl WslPlaces {
    /// 有没有可显示的发行版。原生的「Linux」节点只在装了 WSL 时出现。
    pub fn is_empty(&self) -> bool {
        self.distros.is_empty()
    }
}

/// 一个 Shell 库（导航窗格「库」节点下面的一行）。
///
/// 名字用 Shell 的显示名（中文系统是「文档」「音乐」，不是 `Documents.library-ms`），
/// 路径是库的**默认保存位置**。原生点开库进的是聚合视图（一个库可以挂多个位置），
/// Cabin 没有聚合页，只能落到保存位置；拿不到文件系统路径的库（位置全在已拔出的
/// 可移动盘上）不列出来，免得画一个点了没反应的行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LibraryPlace {
    pub name: String,
    pub path: PathBuf,
}

/// 桌面上的一项。打开「显示所有文件夹」时，导航窗格用这份清单镜像桌面命名空间：
/// 用户文件夹、库、控制面板、回收站、网络位置以及第三方同步根都在里面。
///
/// 与 [`ThisPcPlace`] 同源（都是 Shell 命名空间的一次枚举），但不带设备语义：
/// 桌面上没有"可断开的媒体服务器"，也不需要容量信息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopPlace {
    pub name: String,
    /// 本地路径（用户文件夹、OneDrive 同步根、库目录等）。为空表示纯命名空间项。
    pub path: Option<PathBuf>,
    /// 命名空间项的解析名（`::{GUID}`）。`path` 为空时用它导航，也拿它做图标键。
    pub namespace: Option<String>,
    /// 这一项在 Shell 里的身份，用于与已经画出来的固定行去重。
    pub location: EntryId,
    /// 云存储属性。「显示所有文件夹」的镜像同样遵守隐藏开关。
    pub cloud: CloudTraits,
}

/// 固定行已经占掉的桌面项：此电脑、网络、桌面自己。
///
/// 「库 / 控制面板 / 回收站」不在此列——开关打开时它们**由**桌面命名空间给出，
/// 所以固定行要撤掉，否则会画两遍。
const DESKTOP_ANCHORS: [&str; 3] = [
    // 此电脑
    "20d04fe0-3aea-1069-a2d8-08002b30309d",
    // 网络
    "f02c1a0d-be21-4350-88b0-7367fc96ef3c",
    // 桌面（虚拟文件夹根）
    "00021400-0000-0000-c000-000000000046",
];

/// 命名空间解析名的比较形式：去掉花括号、忽略大小写。
///
/// `::{20D04FE0-...}`、`{20d04fe0-...}` 与本机可能给出的 `shell:::{...}` 都指同一项，
/// 直接按字符串比会把同一项认成两项，于是导航里出现两个「此电脑」。
pub fn normalize_namespace(name: &str) -> String {
    let text = name.trim();
    // `shell:::{…}` 与 `::{…}` 都指同一项：丢掉前缀，只留 GUID 文本。
    let text = text.rsplit(":::").next().unwrap_or(text);
    let text = text.trim_start_matches("::");
    text.trim_matches(|ch| ch == '{' || ch == '}').to_ascii_lowercase()
}

/// 「显示所有文件夹」要追加到导航窗格的桌面项：去掉固定行已经占掉的锚点，
/// 其余按 Shell 给出的顺序保留。
pub fn desktop_extras(places: &[DesktopPlace]) -> Vec<&DesktopPlace> {
    places
        .iter()
        .filter(|place| {
            place
                .namespace
                .as_deref()
                .map(normalize_namespace)
                .is_none_or(|name| !DESKTOP_ANCHORS.contains(&name.as_str()))
        })
        .collect()
}

/// 「打开方式」里的一个应用：系统为该扩展名推荐的关联处理程序。
///
/// `handler` 是处理程序自己报的名字（`IAssocHandler::GetName`）。UI 只持有这个名字，
/// 点击时回到 Shell 侧重新枚举一次再按名字找回：COM 对象不能跨线程保存，而菜单是全
/// 同步构造的，只能拿值。`icon` 由 Shell 在枚举时按处理程序的图标位置取出——原生菜单
/// 的应用列表带各自的应用图标；取不到时保持 `None`，菜单照常只画文字。
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct OpenWithApp {
    pub name: String,
    pub handler: String,
    pub icon: Option<IconBitmap>,
}

/// 「打开方式」列表的上限。
///
/// 原生菜单也把这条列表控制在一屏之内；推荐处理程序再多也只需要前几个，
/// 剩下的入口是末尾的「选择其他应用…」。
pub const OPEN_WITH_LIMIT: usize = 8;

/// 把 Shell 给出的处理程序整理成菜单能直接用的一份：去空、忽略大小写去重、截断。
///
/// 纯函数，放在 core 是因为它决定"菜单里到底有几个应用"这条契约；
/// `cabin-shell-win` 只负责把枚举结果原样交上来。
pub fn normalize_open_with(apps: impl IntoIterator<Item = OpenWithApp>) -> Vec<OpenWithApp> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for app in apps {
        let name = app.name.trim();
        let handler = app.handler.trim();
        if name.is_empty() || handler.is_empty() {
            continue;
        }
        // 同一个程序可能注册了多个处理程序（例如 Microsoft Edge 的多个版本），
        // 菜单里出现两行同名项只会让人困惑。
        if !seen.insert(name.to_lowercase()) {
            continue;
        }
        let name = name.to_string();
        let handler = handler.to_string();
        out.push(OpenWithApp {
            name,
            handler,
            icon: app.icon,
        });
        if out.len() == OPEN_WITH_LIMIT {
            break;
        }
    }
    out
}

/// 32bpp **BGRA、非预乘 alpha**。
///
/// 为什么不是预乘：Shell 的 `IShellItemImageFactory` 给的是预乘位图，但它的下游全都是直通
/// alpha——PNG 的 IDAT 通道是直通的，`WriteableBitmap` 也按直通解释。预乘在这里留一手
/// 只会让每个消费者各自去乘一次，所以平台层（`cabin-shell-win::icon`）在交出位图前就除掉了。
#[derive(Clone, PartialEq, Eq)]
pub struct IconBitmap {
    pub width: u32,
    pub height: u32,
    /// 长度必须是 `width * height * 4`，逐行 top-down（第一行是最上面那行）。
    pub pixels: Vec<u8>,
}

impl fmt::Debug for IconBitmap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IconBitmap({}x{})", self.width, self.height)
    }
}

/// 系统图标位图 + 它的角标身份。
///
/// 角标（`SHGFI_OVERLAYINDEX` 的高字节）是**每个项**的属性，不属于扩展名：
/// 同一目录里的「联机 .docx」带云角标，本地 `.docx` 不带。调用方要把它编进
/// 缓存键（`IconKey::with_overlay`），否则一张带角标的图会发给同扩展名的所有文件。
#[derive(Clone, PartialEq, Eq)]
pub struct ShellIcon {
    /// 不带角标的图标：按扩展名共享的那一层用它。
    pub bitmap: IconBitmap,
    /// 带角标的合成图。没有角标、或系统图像列表给不出时为 `None`。
    pub badged: Option<IconBitmap>,
    /// `1..=15` 是一基的角标号；`None` = 这一项没有角标。
    pub overlay: Option<u8>,
}

impl fmt::Debug for ShellIcon {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ShellIcon({:?}, badged={}, overlay={:?})",
            self.bitmap,
            self.badged.is_some(),
            self.overlay
        )
    }
}

/// 右键菜单的执行结果。
///
/// Shell 的默认菜单里，「删除」「重命名」「属性」这三项**不能交给 Shell 执行**：
/// `SHCreateDefaultContextMenu` 是靠宿主实现 `IFolderView` / site 来落地的，
/// 我们不是 Shell 视图，重命名会静默失败；删除 / 属性则会在 Shell STA 线程上开
/// 模态框，而那条线程从不泵消息，菜单关掉后它会一直卡在框上（表现就是"点了没反应、
/// 整个界面卡住"）。所以这三项只取出语义，交给宿主自己的实现。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextMenuOutcome {
    /// 用户取消（点空白 / Esc）。
    Cancelled,
    /// Shell 自己执行了（打开、复制、剪切、发送到、第三方扩展…），调用方刷新即可。
    Invoked,
    /// 打开混合父目录选区中的全部项目。
    OpenSelection,
    /// 将整组选区写入剪贴板。
    Clipboard(crate::clipboard::ClipMode),
    /// 复制整组选区的路径。
    CopyPaths,
    /// 「删除」：走宿主的回收站删除。
    Delete,
    /// 「重命名」：走宿主的就地重命名。
    Rename,
    /// 「属性」：走宿主的属性表（后台线程承载模态）。
    Properties,
    /// 经典菜单里的「自定义菜单…」：打开本程序的自定义菜单对话框（切换 Win11 / Win10 样式）。
    CustomizeMenu,
}

impl ContextMenuOutcome {
    /// 标准命令谓词（`IContextMenu::GetCommandString` 的 `GCS_VERBW`）映射到宿主命令。
    ///
    /// 只认全小写的规范谓词：Shell 对内置项给出的是 `delete` / `rename` / `properties`，
    /// 第三方扩展可能给同名但大小写不同的自定义命令，不在这里拦。
    pub fn from_verb(verb: &str) -> Option<Self> {
        match verb {
            "delete" => Some(Self::Delete),
            "rename" => Some(Self::Rename),
            "properties" => Some(Self::Properties),
            _ => None,
        }
    }
}

/// 文件夹空白处右键菜单需要的外部状态。
///
/// 原生这张菜单的前半截（查看 / 排序方式 / 分组依据 / 刷新 / 粘贴 / 撤销）是**视图**提供的，
/// Shell 只给后半截（第三方扩展 / 授予访问权限 / 新建 / 属性）。所以宿主得把这几个
/// 当前值传进菜单构建，才能画出带勾选状态的子菜单。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundMenuState {
    pub view: crate::view_mode::ViewMode,
    pub family: crate::view_mode::ThemeFamily,
    pub sort: crate::sort::SortSpec,
    pub group_by: Option<crate::sort::SortKey>,
    /// 剪贴板里有文件（粘贴可用）。
    pub can_paste: bool,
    /// 剪贴板里有文件且选择非空（粘贴快捷方式可用）。
    pub can_paste_shortcut: bool,
    /// 最近一次可撤销操作的描述；`None` 表示撤销栈空。
    pub undo: Option<String>,
    /// 当前位置是回收站：排序子菜单要换成原生的名称 / 原位置 / 删除日期 / 类型 / 大小。
    pub in_recycle_bin: bool,
}

/// 文件夹空白处右键菜单的选择结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackgroundMenuChoice {
    Cancelled,
    View(crate::view_mode::ViewMode),
    /// 按某一列排序（方向取该列的默认方向）。
    Sort(crate::sort::SortKey),
    /// 只翻转当前排序方向。
    SortDirection(crate::sort::SortDirection),
    /// 分组依据；`None` 是「(无)」。
    Group(Option<crate::sort::SortKey>),
    Refresh,
    Paste,
    PasteShortcut,
    Undo,
    /// 「在终端中打开」：由宿主提供当前目录并启动终端。
    OpenTerminal,
    /// 「属性」：Shell 那份会在 STA 线程上开模态属性表，所以只回语义。
    Properties,
    /// 经典菜单里的「自定义菜单…」：打开自定义菜单对话框（Win10 样式也能切回 Win11）。
    CustomizeMenu,
    /// Shell 已经执行过（第三方扩展 / 新建 / 授予访问权限…），调用方刷新即可。
    Shell,
}

/// 文件操作请求。平台层负责调用系统文件操作和对应的创建接口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileOp {
    Copy {
        items: Vec<EntryId>,
        dest: EntryId,
        /// 目标是同名项时自动改名（`FOF_RENAMEONCOLLISION`）。
        ///
        /// 只在用户明确选择「保留两者」时为 `true`；默认 `false` 会由 Shell 直接覆盖，
        /// 所以调用方**必须**先做冲突预检并让用户确认，见 `naming::conflicting_names`。
        rename_on_collision: bool,
    },
    Move {
        items: Vec<EntryId>,
        dest: EntryId,
        rename_on_collision: bool,
    },
    Delete {
        items: Vec<EntryId>,
        permanent: bool,
    },
    /// 撤销「删除到回收站」：把这些**原路径**从回收站找回。
    ///
    /// 为什么不能直接记回收站里的 `$R` 名：名字由系统分配、同名项还可能被删过多次。
    /// 平台层按 `System.Recycle.DeletedFrom` 匹配原路径，匹配不到就报错而不是静默跳过。
    RestoreDeleted { items: Vec<EntryId> },
    Rename {
        item: EntryId,
        new_name: String,
    },
    /// 批量改名的明确映射，用于按实际改名结果撤销或重做。
    RenameMany {
        dir: PathBuf,
        changes: Vec<crate::naming::RenameChange>,
    },
    /// 撤销或重做已经落盘的一组快捷方式。
    ReplayShortcuts {
        changes: Vec<crate::undo::ShortcutChange>,
        redo: bool,
    },
    /// 撤销或重做批量属性修改；`redo` 为假时恢复到 before，为真时恢复到 after。
    SetAttributes {
        changes: Vec<crate::undo::AttributeChange>,
        redo: bool,
    },
    NewFolder {
        parent: EntryId,
        name: String,
    },
    /// 按注册类型新建文件。
    NewFile {
        parent: EntryId,
        name: String,
        contents: NewFileContents,
    },
}

/// 「新建」菜单为文件提供的初始内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewFileContents {
    Empty,
    Template(PathBuf),
    Data(Vec<u8>),
    Library,
}

/// 进度回调。实现方负责把进度合流到自绘的进度中心，而不是弹系统的对话框。
pub trait ProgressSink: Send {
    fn on_progress(&mut self, done: u64, total: u64);
    fn on_item_done(&mut self, item: &EntryId);
    /// 返回 `true` 继续，`false` 中止。名字冲突也在这里决策（覆盖/跳过/重命名）。
    fn on_conflict(&mut self, _item: &EntryId, _existing: &EntryId) -> ConflictChoice {
        ConflictChoice::Skip
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    Replace,
    Skip,
    KeepBoth,
    Cancel,
}

/// 取消句柄：长操作（复制、批量缩略图）返回它，UI 的"取消"按钮调 `cancel()`。
#[derive(Clone, Debug, Default)]
pub struct AbortHandle(Arc<AtomicBool>);

impl AbortHandle {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// 共享同一个取消位的 `CancelToken`。
    ///
    /// 有些通路只接受 `CancelToken`（`enum_folder` 就是），而调用方手里只有
    /// `AbortHandle`。每次新建一个 token 等于那段枚举完全无法取消——解压一个
    /// 上万项的包时，用户按下 Esc 只能等枚举跑完。
    pub fn token(&self) -> CancelToken {
        CancelToken(Arc::clone(&self.0))
    }
}

/// Shell 端口。**唯一的平台接缝**：换 Reactor → 裸 WinRT 投影时，这一层不动。
///
/// M0 只实现了 `resolve` / `enum_folder`；其余带默认实现返回 `Unsupported`，
/// 让 M1 逐个填而不是现在写空壳。
pub trait ShellPort: Send + Sync {
    /// 把用户输入 / 已知路径解析成 `EntryId`。PIDL 优先。
    fn resolve(&self, target: &str) -> PortResult<EntryId>;

    /// 枚举一个位置。必须响应取消：大目录下用户切走时要能立刻停。
    fn enum_folder(&self, id: &EntryId, cancel: &CancelToken) -> PortResult<Vec<Entry>>;

    /// 该文件夹的列集合（随文件夹类型变化）。
    fn columns_for(&self, _id: &EntryId) -> PortResult<Vec<ColumnDef>> {
        Err(PortError::Unsupported("列集合（M1）"))
    }

    /// 批量取某一列的显示值。一次调用取整页，避免 N 次跨线程往返。
    fn detail_values(&self, _items: &[EntryId], _column: &ColumnDef) -> PortResult<Vec<PropValue>> {
        Err(PortError::Unsupported("详细属性（M1）"))
    }

    fn icon(&self, _entry: &Entry, _px: u32) -> PortResult<IconBitmap> {
        Err(PortError::Unsupported("Shell 图标（M1）"))
    }

    fn thumbnail(&self, _entry: &Entry, _px: u32) -> PortResult<Option<IconBitmap>> {
        Err(PortError::Unsupported("缩略图（M1）"))
    }

    /// 用系统默认程序打开一个项。
    ///
    /// 只对本地路径实现：虚拟位置的 `open` 谓词要走 `IContextMenu`，属于 M2 后续。
    fn open(&self, _id: &EntryId) -> PortResult<()> {
        Err(PortError::Unsupported("打开（M2）"))
    }

    /// 用指定谓词打开（`edit` / `print` 等）。没有注册该谓词时由平台层返回错误。
    fn open_with(&self, _id: &EntryId, _verb: &str) -> PortResult<()> {
        Err(PortError::Unsupported("按谓词打开（P1）"))
    }

    /// 读一个项的常用属性（属性对话框用）。虚拟位置也应当能读。
    fn properties(&self, _id: &EntryId) -> PortResult<Vec<PropertyItem>> {
        Err(PortError::Unsupported("属性（M2）"))
    }

    /// 打开系统属性表（原生「常规 / 安全 / 详细信息 / 以前的版本」四页）。
    ///
    /// 模态，调用线程会被占用到用户关闭；调用方应放在后台线程上。
    fn open_properties(&self, _id: &EntryId) -> PortResult<()> {
        Err(PortError::Unsupported("系统属性表（P1）"))
    }

    /// 打开文件夹属性表的「自定义」页（原生背景菜单的「自定义文件夹…」）。
    ///
    /// `desktop.ini` 由系统那一页写，本层不自己拼 INI。与 [`Self::open_properties`]
    /// 一样是模态的，调用方应放在后台线程上。
    fn customize_folder(&self, _id: &EntryId) -> PortResult<()> {
        Err(PortError::Unsupported("文件夹自定义（SH-7）"))
    }

    /// 枚举系统的「快速访问」（Explorer 的固定项 + 常用文件夹）。
    ///
    /// 平台层只返回本地目录，最近使用的文件通过独立端口读取。
    fn quick_access(&self) -> PortResult<Vec<NavPlace>> {
        Err(PortError::Unsupported("快速访问（M2）"))
    }

    /// 读取系统文件收藏。没有相应功能的平台返回 `available = false`。
    fn file_favorites(&self) -> PortResult<FileFavorites> {
        Ok(FileFavorites::default())
    }

    /// 当前用户的「图片」已知文件夹。图库从它递归取照片和视频。
    ///
    /// 必须走 `SHGetKnownFolderPath` 而不是拼 `%USERPROFILE%\Pictures`：OneDrive
    /// 重定向后两者不是同一个目录。
    fn pictures_folder(&self) -> PortResult<PathBuf> {
        Err(PortError::Unsupported("图片文件夹（图库）"))
    }

    /// 只读系统主页的明确推荐项。没有推荐能力时返回空列表。
    fn home_recommendations(&self) -> PortResult<Vec<HomeRecommendation>> {
        Ok(Vec::new())
    }

    /// 把文件加入系统收藏，或从系统收藏移除。
    fn set_file_favorite(
        &self,
        _owner: isize,
        _path: &Path,
        _favorite: bool,
    ) -> PortResult<FileFavoriteChange> {
        Err(PortError::Unsupported("系统文件收藏"))
    }

    /// 读取 Windows 的最近文件，遵循 Explorer 选项和最近文档组策略。
    fn recent_files(&self) -> PortResult<SystemRecentFiles> {
        Err(PortError::Unsupported("系统最近文件"))
    }

    /// 枚举「此电脑」的真实子项，包括没有文件系统路径的设备，保留 Shell 枚举顺序。
    ///
    /// 不能用 `FOLDERID_*` 拼一个固定列表：哪些已知文件夹出现在此电脑、显示成什么名字、
    /// 顺序如何，都由本机 Shell 决定（Win10 默认有「3D 对象」与用户文件夹，Win11 24H2
    /// 默认只有「设备和驱动器」）。照抄列表必然与原生不一致。
    fn this_pc(&self) -> PortResult<Vec<ThisPcPlace>> {
        Err(PortError::Unsupported("此电脑枚举（P1）"))
    }

    /// 枚举 WSL 的「Linux」根和它下面的发行版。
    ///
    /// 默认返回空表：平台没有 WSL 时导航窗格不画「Linux」节点。这与"枚举失败"是两件事，
    /// 所以空表不是 `Unsupported`——任何一台没装 WSL 的机器都会走到这个默认实现。
    fn wsl_places(&self) -> PortResult<WslPlaces> {
        Ok(WslPlaces::default())
    }

    /// 弹出**真正的** Shell 右键菜单（含第三方扩展）。M1。
    ///
    /// 返回值把「删除 / 重命名 / 属性」交回调用方——Shell 那一份靠宿主 view 落地，
    /// 在外部宿主里要么静默失败，要么在 STA 上开模态框把整条 Shell 线程挂住。
    fn context_menu(&self, _items: &[EntryId], _screen_x: i32, _screen_y: i32) -> PortResult<ContextMenuOutcome> {
        Err(PortError::Unsupported("Shell 右键菜单（M1）"))
    }

    fn operate(&self, _op: FileOp, _sink: Box<dyn ProgressSink>) -> PortResult<AbortHandle> {
        Err(PortError::Unsupported("文件操作（M1）"))
    }

    /// 读系统剪贴板里的文件列表（`CF_HDROP`）。
    ///
    /// 返回 `Ok(None)` 表示"剪贴板里没有文件"——这与"读失败"是两件事：前者命令不可用，
    /// 后者要报错。故不把空态揉进 `PortError`。
    fn clipboard_get(&self) -> PortResult<Option<ClipboardContent>> {
        Err(PortError::Unsupported("剪贴板读取（M1）"))
    }

    /// 写系统剪贴板（`CF_HDROP` + `Preferred DropEffect`）。
    fn clipboard_set(&self, _content: &ClipboardContent) -> PortResult<()> {
        Err(PortError::Unsupported("剪贴板写入（M1）"))
    }

    /// 清空剪贴板里的**文件列表**（剪切粘贴成功后调用）。
    ///
    /// 实现方必须只在剪贴板里确实有文件时清空：用户可能刚复制了一段文字，
    /// 因为一次文件移动就把它抹掉是不可接受的。
    fn clipboard_clear(&self) -> PortResult<()> {
        Err(PortError::Unsupported("剪贴板清空（M1）"))
    }
}

/// 目录监听端口。虚拟位置（MTP / 压缩包）没有 watcher，所以返回 `Option`。
pub trait WatchPort: Send + Sync {
    /// 开始监听，返回变更事件流。`None` 表示该位置不可监听，调用方只能手动刷新。
    fn watch(&self, _id: &EntryId) -> PortResult<Option<Box<dyn ChangeStream>>> {
        Ok(None)
    }
}

/// 变更事件。只报"哪里变了"，不报"变成什么"——重扫由调用方决定粒度。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeEvent {
    Added(Vec<String>),
    Removed(Vec<String>),
    Modified(Vec<String>),
    Renamed { from: String, to: String },
    /// 缓冲区溢出（`FILE_NOTIFY_OVERFLOWED`）：该目录必须全量重扫。
    Rescan,
}

pub trait ChangeStream: Send {
    fn next_batch(&mut self) -> PortResult<Option<Vec<ChangeEvent>>>;
}

/// 一次加载的结果。`Entry` 不实现 `Clone`，共享靠 `Arc`。
#[derive(Clone, Debug)]
pub struct FolderSnapshot {
    pub location: EntryId,
    pub entries: Vec<Arc<Entry>>,
    /// 一次枚举就带回来的详细属性覆盖情况，供 UI 决定哪些格子先显示占位符。
    pub known: EntryState,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「有打开的文件」是一个**类型化**的失败：UI 靠它决定"问一句再强制"，
    /// 不能靠错误文案去匹配（文案随时会改）。
    #[test]
    fn in_use_is_a_typed_failure() {
        assert!(PortError::InUse.is_in_use());
        assert!(!PortError::Cancelled.is_in_use());
        assert!(PortError::Cancelled.is_cancelled());
        assert!(
            PortError::InUse.to_string().contains("使用"),
            "文案要能直接进状态栏"
        );
    }

    /// 右键菜单的标准谓词只认这三项，其余一律交给 Shell 自己执行。
    #[test]
    fn context_menu_verbs_map_to_host_commands() {        use ContextMenuOutcome::{Delete, Properties, Rename};

        assert_eq!(ContextMenuOutcome::from_verb("delete"), Some(Delete));
        assert_eq!(ContextMenuOutcome::from_verb("rename"), Some(Rename));
        assert_eq!(ContextMenuOutcome::from_verb("properties"), Some(Properties));
        // 打开 / 复制 / 剪切照旧走 Shell；大小写不同的自定义命令不拦。
        assert_eq!(ContextMenuOutcome::from_verb("open"), None);
        assert_eq!(ContextMenuOutcome::from_verb("copy"), None);
        assert_eq!(ContextMenuOutcome::from_verb("Delete"), None);
        assert_eq!(ContextMenuOutcome::from_verb(""), None);
    }

    #[test]
    fn desktop_extras_drop_the_anchors_already_drawn_as_fixed_rows() {
        let place = |name: &str, namespace: &str| DesktopPlace {
            name: name.to_string(),
            path: None,
            namespace: Some(namespace.to_string()),
            location: EntryId::Path(Arc::from(std::path::Path::new("C:\\"))),
            cloud: CloudTraits::LOCAL,
        };
        let places = [
            place("用户文件夹", "::{59031A47-3F72-44A7-89C5-5595FE6B30EE}"),
            // 这一项已经有固定行（导航窗格里的「此电脑」），不能再画一遍。
            place("此电脑", "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
            place("控制面板", "::{21EC2020-3AEA-1069-A2DD-08002B30309D}"),
            // 小写、带 `shell:::` 前缀的写法也要认出来。
            place("网络", "shell:::{f02c1a0d-be21-4350-88b0-7367fc96ef3c}"),
            place("库", "::{031E4825-7B94-4DC3-B131-E946B44C8DD5}"),
        ];
        let kept: Vec<&str> = desktop_extras(&places)
            .iter()
            .map(|place| place.name.as_str())
            .collect();
        assert_eq!(kept, ["用户文件夹", "控制面板", "库"]);
    }

    #[test]
    fn namespace_comparison_ignores_braces_prefix_and_case() {
        assert_eq!(
            normalize_namespace("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
            "20d04fe0-3aea-1069-a2d8-08002b30309d"
        );
        assert_eq!(
            normalize_namespace("shell:::{20d04fe0-3aea-1069-a2d8-08002b30309d}"),
            "20d04fe0-3aea-1069-a2d8-08002b30309d"
        );
        assert_eq!(
            normalize_namespace("{20d04fe0-3aea-1069-a2d8-08002b30309d}"),
            "20d04fe0-3aea-1069-a2d8-08002b30309d"
        );
    }

    #[test]
    fn entries_without_a_namespace_are_always_kept() {
        // 桌面上的真实目录（用户文件夹、同步根）没有解析名，不能被当成锚点丢掉。
        let places = [DesktopPlace {
            name: "用户".to_string(),
            path: Some(std::path::PathBuf::from("C:\\Users\\me")),
            namespace: None,
            location: EntryId::Path(Arc::from(std::path::Path::new("C:\\Users\\me"))),
            cloud: CloudTraits::LOCAL,
        }];
        assert_eq!(desktop_extras(&places).len(), 1);
    }

    #[test]
    fn open_with_list_drops_blank_duplicate_and_overflowing_handlers() {
        let app = |name: &str, handler: &str| OpenWithApp {
            name: name.to_string(),
            handler: handler.to_string(),
            icon: None,
        };
        // 空白项与同名项（大小写不同）都不能占菜单位置。
        let kept = normalize_open_with([
            app("记事本", "notepad.exe"),
            app("   ", "empty.exe"),
            app("记事本", "notepad2.exe"),
            app("写字板", "  "),
            app("画图", "mspaint.exe"),
        ]);
        assert_eq!(
            kept.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(),
            ["记事本", "画图"]
        );
        // 名字与处理程序都去掉了首尾空白。
        assert_eq!(kept[0].handler, "notepad.exe");

        // 超出上限时保留前面的（Shell 已按推荐顺序给出），不能无限撑开菜单。
        let many = (0..OPEN_WITH_LIMIT + 4).map(|index| app(&format!("应用{index}"), "a.exe"));
        assert_eq!(normalize_open_with(many).len(), OPEN_WITH_LIMIT);
    }

    /// 同名去重保留第一个处理程序时，它的图标也要一起保留（菜单行不能丢掉先到者的图）。
    #[test]
    fn open_with_keeps_the_first_handlers_icon() {
        let icon = IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![9, 8, 7, 255],
        };
        let kept = normalize_open_with([
            OpenWithApp {
                name: "记事本".to_string(),
                handler: "notepad.exe".to_string(),
                icon: Some(icon.clone()),
            },
            OpenWithApp {
                name: "记事本".to_string(),
                handler: "notepad2.exe".to_string(),
                icon: None,
            },
        ]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].handler, "notepad.exe");
        assert_eq!(kept[0].icon, Some(icon));
    }

    #[test]
    fn cancel_token_is_shared_between_clones() {        let a = CancelToken::new();
        let b = a.clone();
        assert!(b.check().is_ok());
        a.cancel();
        assert!(b.is_cancelled());
        assert_eq!(b.check().unwrap_err(), PortError::Cancelled);
    }

    #[test]
    fn unsupported_is_explicit_not_silent() {
        struct Null;
        impl ShellPort for Null {
            fn resolve(&self, _target: &str) -> PortResult<EntryId> {
                Err(PortError::NotFound)
            }
            fn enum_folder(&self, _id: &EntryId, _cancel: &CancelToken) -> PortResult<Vec<Entry>> {
                Ok(Vec::new())
            }
        }
        let err = Null.icon(&Entry::new(
            EntryId::from_path(std::path::Path::new("C:/x")),
            "x",
            Arc::new(EntryId::from_path(std::path::Path::new("C:/"))),
            crate::entry::FileAttrs::default(),
        ), 16)
        .unwrap_err();
        assert!(matches!(err, PortError::Unsupported(_)));
    }

    /// 没有 WSL 的机器上「Linux」节点必须整块消失，而且这不是错误。
    #[test]
    fn platforms_without_wsl_report_no_linux_node() {
        struct Null;
        impl ShellPort for Null {
            fn resolve(&self, _target: &str) -> PortResult<EntryId> {
                Err(PortError::NotFound)
            }
            fn enum_folder(&self, _id: &EntryId, _cancel: &CancelToken) -> PortResult<Vec<Entry>> {
                Ok(Vec::new())
            }
        }
        let places = Null.wsl_places().expect("没有 WSL 不该当失败上报");
        assert!(places.is_empty(), "默认实现不能凭空造出发行版");
        assert_eq!(places.root, None);
    }
}
