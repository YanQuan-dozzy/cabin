//! 目录项模型。

use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::columns::ExtraValue;
use crate::i18n::{Lang, lang, tr_in};
use crate::id::EntryId;
use crate::settings::ColumnId;

/// Win32 文件属性位。
///
/// core 不依赖 `windows` crate，所以这里自带一份与 `FILE_ATTRIBUTE_*` 一致的常量。
/// `cabin-fs-win` 直接透传系统位，虚拟 Shell 项由 `cabin-shell-win` 转换。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct FileAttrs(pub u32);

impl FileAttrs {
    pub const READONLY: Self = Self(0x0000_0001);
    pub const HIDDEN: Self = Self(0x0000_0002);
    pub const SYSTEM: Self = Self(0x0000_0004);
    pub const DIRECTORY: Self = Self(0x0000_0010);
    pub const ARCHIVE: Self = Self(0x0000_0020);
    pub const REPARSE_POINT: Self = Self(0x0000_0400);
    pub const COMPRESSED: Self = Self(0x0000_0800);
    pub const OFFLINE: Self = Self(0x0000_1000);
    pub const ENCRYPTED: Self = Self(0x0000_4000);
    /// `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`：读内容会把云端占位符水合下载。
    pub const RECALL_ON_DATA_ACCESS: Self = Self(0x0040_0000);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// 云端占位符：`OFFLINE`（仅联机可用）或 `RECALL_ON_DATA_ACCESS`（读一下就下载）。
    ///
    /// 正文回退扫描用它决定"别读"——读一次占位符等于替用户悄悄下载整个文件，
    /// 在大目录 / 全盘范围下会变成一场不受控的网络与磁盘 IO。
    pub fn is_cloud_placeholder(self) -> bool {
        self.contains(Self::OFFLINE) || self.contains(Self::RECALL_ON_DATA_ACCESS)
    }

    pub fn is_hidden(self) -> bool {
        self.contains(Self::HIDDEN)
    }

    pub fn is_system(self) -> bool {
        self.contains(Self::SYSTEM)
    }

    pub fn is_readonly(self) -> bool {
        self.contains(Self::READONLY)
    }

    /// 隐藏项与系统项是否应当从视图里滤掉（对应 Explorer 的两个"显示"选项）。
    pub fn is_visible(self, show_hidden: bool, show_system: bool) -> bool {
        (show_hidden || !self.is_hidden()) && (show_system || !self.is_system())
    }
}

impl std::ops::BitOr for FileAttrs {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

/// `FILE_ATTRIBUTE_*` → 资源管理器「属性」一栏那种文字。
///
/// 下沉到 core 是为了让属性对话框（`shell-win::props`）与详细信息「属性」列
/// （`ui` 直接用内存里的 [`FileAttrs`] 拼，不经 Shell）共用同一套词，
/// 两处文案不会各写一遍后走样。
pub fn attributes_text(attrs: FileAttrs) -> String {
    let mut names = Vec::new();
    if attrs.contains(FileAttrs::READONLY) {
        names.push("只读");
    }
    if attrs.contains(FileAttrs::HIDDEN) {
        names.push("隐藏");
    }
    if attrs.contains(FileAttrs::SYSTEM) {
        names.push("系统");
    }
    if attrs.contains(FileAttrs::ARCHIVE) {
        names.push("存档");
    }
    if attrs.contains(FileAttrs::REPARSE_POINT) {
        names.push("链接");
    }
    if names.is_empty() {
        "普通".to_string()
    } else {
        names.join(ATTRIBUTE_SEPARATOR)
    }
}

/// `attributes_text` 里可能出现的词元。判断"这串是不是属性组合串"用。
const ATTRIBUTE_WORDS: [&str; 6] = ["只读", "隐藏", "系统", "存档", "链接", "普通"];

/// 属性组合串里的分隔符，同时也是 `tr` 的键（英文界面替换成「, 」）。
///
/// 公开出来是为了让「作者」之类的列表显示用同一个分隔符：UI 里再写一份字面量，
/// 中英混排时分隔符就可能一个翻一个不翻。
pub const ATTRIBUTE_SEPARATOR: &str = "、";

/// 属性组合串的**显示**文本：`"只读、隐藏"` → `"Read-only, Hidden"`。
///
/// 为什么下沉到 core：属性列单元格、分组标题、详细信息窗格、属性对话框四处都要显示
/// 这串文字，各写一遍必然漏一处（英文界面里就只剩中文）。规范值仍由
/// [`attributes_text`] 提供——分组折叠键与筛选桶必须继续用中文规范值，翻译只发生在
/// 显示这一刻。
///
/// 不是纯属性串时退回整串 `tr`：标记 / 作者等用户数据里也可能出现「、」，按属性词元
/// 逐个翻译会把用户自己的文字改掉。
pub fn attributes_display_text(text: &str) -> String {
    attributes_display_text_in(lang(), text)
}

/// 指定语言版本。全局语言是进程级状态，并行测试里改它会互相干扰，所以留这个入口。
pub fn attributes_display_text_in(language: Lang, text: &str) -> String {
    let tokens: Vec<&str> = text.split(ATTRIBUTE_SEPARATOR).collect();
    if tokens
        .iter()
        .all(|token| ATTRIBUTE_WORDS.contains(token))
    {
        tokens
            .iter()
            .map(|token| tr_in(language, token))
            .collect::<Vec<_>>()
            .join(tr_in(language, ATTRIBUTE_SEPARATOR))
    } else {
        tr_in(language, text).to_string()
    }
}

/// 自 1601-01-01 UTC 起的 100ns 计数——即 `FILETIME` 的原样值。
///
/// 不做时区转换：Explorer 的"修改日期"列是本地时间，但**排序与比较**必须用原始值。
/// 转本地时间的格式化留给视图层，避免 core 依赖系统区域设置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileTime(pub i64);

impl FileTime {
    pub const ZERO: Self = Self(0);

    /// 从 `SystemTime` 换算。
    pub fn from_system_time(time: SystemTime) -> Self {
        // 1601-01-01 到 1970-01-01 共 11644473600 秒
        const EPOCH_DELTA_SECS: i64 = 11_644_473_600;
        const EPOCH_DELTA_TICKS: i64 = EPOCH_DELTA_SECS * 10_000_000;
        // 先换算成 100ns 计数再转 `i64`：以纳秒为单位会溢出 `i64`
        // （11644473600 秒 ≈ 1.16e19 ns > `i64::MAX`），负号一转就跑到纪元另一头。
        fn ticks(duration: Duration) -> i64 {
            (duration.as_nanos() / 100).min(i64::MAX as u128) as i64
        }
        match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(since_unix) => Self(ticks(since_unix) + EPOCH_DELTA_TICKS),
            // 1970 之前（备份还原、手工改时间、FAT 1980 边界附近）不能让差值退化成 0：
            // 那会把真实年份显示成 1970，排序与「最近 N 天」也跟着错。`Error` 自带的差值
            // 本身就是有符号的，从纪元里减掉即可。
            Err(error) => Self(EPOCH_DELTA_TICKS - ticks(error.duration())),
        }
    }

    pub fn to_system_time(self) -> Option<SystemTime> {
        const EPOCH_DELTA_TICKS: i64 = 11_644_473_600 * 10_000_000;
        let ticks = self.0 - EPOCH_DELTA_TICKS;
        if ticks >= 0 {
            SystemTime::UNIX_EPOCH.checked_add(Duration::from_nanos(ticks as u64 * 100))
        } else {
            // 负数一侧同样支持：FILETIME 的零点（1601-01-01）是合法时间。
            SystemTime::UNIX_EPOCH.checked_sub(Duration::from_nanos(ticks.unsigned_abs() * 100))
        }
    }
}

/// 图标的语义标识。业务代码只写 `IconRef::Folder` 这类枚举，不写码位——码位按主题 profile 分两份
/// （Segoe Fluent Icons 在 Win10 不存在，硬编码会渲染成方框）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconKind {
    Folder,
    Shortcut,
    File,
    Drive,
    Network,
    Special,
}

/// 普通文件按类型和扩展名共用位图，快捷方式按路径和修改时间区分链接目标。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct IconKey {
    pub kind: IconKind,
    /// 小写、无点。文件夹 / 无扩展名文件为 `None`。
    pub ext: Option<Arc<str>>,
    pub shortcut: Option<Arc<(EntryId, FileTime)>>,
    /// 同类网络设备共用 Shell 图标，不能与普通目录混用。
    pub network_category: Option<Arc<str>>,
    /// 系统图标角标（`SHGFI_OVERLAYINDEX` 的高字节，1..=15）。`None` = 没有角标。
    ///
    /// 角标是**每个项**的属性（OneDrive 联机状态、共享标记），不属于扩展名。
    /// 把它编进键，缓存才不会把「带云角标的 .txt」当成所有 `.txt` 的共用图。
    pub overlay: Option<u8>,
}

impl IconKey {
    pub fn folder() -> Self {
        Self {
            kind: IconKind::Folder,
            ext: None,
            shortcut: None,
            network_category: None,
            overlay: None,
        }
    }

    pub fn file(name: &str) -> Self {
        Self {
            kind: IconKind::File,
            ext: extension_of(name).map(Arc::from),
            shortcut: None,
            network_category: None,
            overlay: None,
        }
    }

    /// 普通目录里同名扩展的快捷方式可以有完全不同的系统图标与角标。
    fn for_item(id: &EntryId, name: &str) -> Self {
        let mut key = Self::file(name);
        if id.as_path().is_some() && matches!(key.ext.as_deref(), Some("lnk" | "url")) {
            key.kind = IconKind::Shortcut;
            key.shortcut = Some(Arc::new((id.clone(), FileTime::ZERO)));
        }
        key
    }

    /// 目录中快捷方式超过逐项图标预算时，至少显示带箭头的类型图标。
    pub fn shortcut_fallback(&self) -> Option<Self> {
        self.shortcut.as_ref().map(|_| Self {
            kind: IconKind::Shortcut,
            ext: self.ext.clone(),
            shortcut: None,
            network_category: None,
            // 退回类型图标时不带角标：这本来就是「拿不到具体项」的兜底。
            overlay: None,
        })
    }

    pub fn with_kind(kind: IconKind, name: &str) -> Self {
        Self {
            kind,
            ext: extension_of(name).map(Arc::from),
            shortcut: None,
            network_category: None,
            overlay: None,
        }
    }

    /// 带上系统角标身份。`None` 表示这一项没有角标。
    pub fn with_overlay(mut self, overlay: Option<u8>) -> Self {
        self.overlay = overlay;
        self
    }
}

/// 取小写扩展名（不含点）。`.gitignore` 这类点开头文件**没有**扩展名——与 Explorer 行为一致。
pub fn extension_of(name: &str) -> Option<String> {
    let dot = name.rfind('.')?;
    if dot == 0 || dot == name.len() - 1 {
        return None;
    }
    // 纯点组成（"..."）不算扩展名
    if name[..dot].is_empty() {
        return None;
    }
    Some(name[dot + 1..].to_ascii_lowercase())
}

/// 去掉扩展名后的显示名。
///
/// 注意：Explorer 里"隐藏已知扩展名"只隐藏**注册过的**类型，未注册的 `foo.xyz` 仍显示全名。
/// 这条规则在视图层（`explorer::grouping::display_name`）用 `shell-win` 的关联查询落实；
/// core 保持平台无关，只提供"去掉最后一段扩展名"的机械版本。
pub fn display_stem(name: &str) -> &str {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot < name.len() - 1 => &name[..dot],
        _ => name,
    }
}

/// 每项的异步加载状态位：图标 / 缩略图 / 详细属性是三批独立请求，任一未到都不该阻塞渲染。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EntryState(u8);

impl EntryState {
    pub const ICON: Self = Self(1 << 0);
    pub const THUMBNAIL: Self = Self(1 << 1);
    pub const DETAILS: Self = Self(1 << 2);

    pub fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }
}

/// Shell 返回的共享信息。未提供属性时保持空白，不能据此推断文件未共享。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SharingInfo {
    pub status: Option<&'static str>,
    pub shared_with: Option<Arc<str>>,
}

/// 系统确认的云占位符可用性。固定意图与实际下载进度可能不同步。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CloudState {
    OnlineOnly,
    NotReady,
    Partial,
    Local,
    PinPending,
    Pinned,
}

impl CloudState {
    /// 状态列、分组和辅助功能共用同一套名称。
    pub fn label(self) -> &'static str {
        match self {
            Self::OnlineOnly => "仅联机可用",
            Self::NotReady => "内容尚未就绪",
            Self::Partial => "部分内容在此设备上可用",
            Self::Local => "在此设备上可用",
            Self::PinPending => "已请求始终保留，等待就绪",
            Self::Pinned => "始终在此设备上可用",
        }
    }

    /// 未完全驻留时只读取已有元数据，避免滚动列表就触发内容下载。
    pub fn ready(self) -> bool {
        matches!(self, Self::Local | Self::Pinned)
    }

    /// 重复固定没有效果，已经仅联机的文件也无需再释放空间。
    pub fn can_request(self, action: CloudAction) -> bool {
        match action {
            CloudAction::Keep => !matches!(self, Self::Pinned | Self::PinPending),
            CloudAction::Free => self != Self::OnlineOnly,
        }
    }
}

/// 仅针对单个占位文件向同步提供程序请求更改驻留策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudAction {
    Keep,
    Free,
}

/// 选中项里能一起改驻留策略的条目。
///
/// 原生「始终保留在此设备上 / 释放空间」只对云占位文件出现，且多选时要求**全部都**是
/// 占位文件：混入普通文件、文件夹或虚拟项就整组不给，避免"一半被下载、一半没动"
/// 的错判。目录的部分填充只描述子项枚举情况，读不出目录本身的驻留状态，所以同样排除。
pub fn cloud_placeholders<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Vec<(&'a Entry, CloudState)> {
    let mut kept = Vec::new();
    for entry in entries {
        if entry.is_dir || entry.id.as_path().is_none() {
            return Vec::new();
        }
        let Some(state) = entry.cloud else {
            return Vec::new();
        };
        kept.push((entry, state));
    }
    kept
}

/// 网络发现返回的设备信息。只保留 Shell 明确提供的服务器名和设备网页。
#[derive(Debug)]
pub struct NetworkDevice {
    pub category: Arc<str>,
    pub server: Option<String>,
    pub webpage: Option<String>,
}

/// 一个目录项（文件、文件夹、驱动器、虚拟项）。
///
/// 刻意不实现 `Clone`：一项在视图里只应有一份，跨线程共享靠 `Arc<Entry>`。
/// 状态位用原子而非 `Cell`（设计文档原写 `Cell<EntryState>`）——`Arc<Entry>` 要被
/// 图标线程与 UI 线程同时持有，`Cell` 会让 `Entry` 失去 `Sync`。
pub struct Entry {
    pub id: EntryId,
    pub name: Box<str>,
    pub parent: Arc<EntryId>,
    pub attrs: FileAttrs,
    pub size: u64,
    pub mtime: FileTime,
    /// 创建时间。一次目录枚举就能拿到（`FindFirstFile` 的 `ftCreationTime`），
    /// 所以浏览路径没有额外系统调用；索引行里可能缺（见 `Index::attributes`）。
    pub ctime: FileTime,
    /// 最后访问时间。同样来自一次目录枚举（`FindFirstFile` 的 `ftLastAccessTime`），
    /// 没有额外系统调用；虚拟位置与索引行可能缺，留 [`FileTime::ZERO`]。
    ///
    /// 注意 NTFS 默认关闭「最后访问时间」更新，这一列在多数本机目录里更新得很慢，
    /// 甚至长期不动——原生资源管理器看到的也是同一份数据，不是读错。
    pub atime: FileTime,
    pub icon_key: IconKey,
    pub network: Option<Arc<NetworkDevice>>,
    /// 回收站由命名空间返回实际的项目类型，显示名可能已经隐藏了扩展名。
    pub shell_type: Option<Arc<str>>,
    pub is_dir: bool,
    /// 非文件系统项：没有路径、不能直接 `std::fs`、通常也没有 watcher。
    pub is_virtual: bool,
    /// 系统「标记」属性的展示文本（多条用 `; ` 连接）。
    ///
    /// 目录枚举不读属性——每个文件一次属性存储调用，大目录会被拖垮。UI 在列可见时
    /// 才通过 Shell 属性管线回填；`None` 表示"还没读"，与"读了但没有值"在展示上相同。
    pub tags: Option<Arc<str>>,
    /// 系统「作者」属性的展示文本，回填方式同 [`Self::tags`]。
    pub authors: Option<Arc<str>>,
    /// 系统「标题」属性的展示文本（`PKEY_Title`），回填方式同 [`Self::tags`]。
    ///
    /// 与「名称」不同：名称是文件系统的文件名，标题来自文件里的文档属性，
    /// 没有写过的文件一律为空。
    pub title: Option<Arc<str>>,
    /// 系统「拍摄日期」（`PKEY_Photo_DateTaken`）。目录枚举不读，列可见时才回填；
    /// [`FileTime::ZERO`] 表示没有该属性（不是 1601 年），视图显示空白。
    pub date_taken: FileTime,
    /// 系统「评级」折算成的星数（0 = 未评级，1..=5）。Shell 的原始值是 0..=99，
    /// 折算放在 `shell-win`：core 只认星数，排序与分组才能直接比较。
    pub rating: u8,
    /// 系统「版权」（`PKEY_Copyright`）的展示文本。
    pub copyright: Option<Arc<str>>,
    /// 系统「艺术家」（`PKEY_Music_Artist`）的展示文本（多条用 `; ` 连接）。
    pub artist: Option<Arc<str>>,
    /// 系统「专辑」（`PKEY_Music_AlbumTitle`）的展示文本。
    pub album: Option<Arc<str>>,
    /// 系统「时长」（`PKEY_Media_Duration`）的原始 `FILETIME` 刻度（100ns）。
    ///
    /// 0 表示没有该属性（不是"零长度"）：普通文档与文件夹在视图里留空。
    pub duration: u64,
    /// 系统「备注」（`PKEY_Comment`）的展示文本，回填方式同 [`Self::tags`]。
    pub comments: Option<Arc<str>>,
    /// 系统「主题」（`PKEY_Subject`）的展示文本。与设置里的「外观主题」无关。
    pub subject: Option<Arc<str>>,
    /// 回收站项的原始位置（`System.Recycle.DeletedFrom`）。
    ///
    /// 只有回收站命名空间里的项有值；普通目录枚举不读，列可见时由 Shell 回填。
    pub original_location: Option<Arc<str>>,
    /// 回收站项的删除时间（`System.Recycle.DateDeleted`）。[`FileTime::ZERO`] 表示没有该属性。
    pub date_deleted: FileTime,
    /// 追加属性列（VIEW-2）的展示文本与排序键，按列 id 排序。
    ///
    /// 用一张小表而不是逐列字段：这些列的读法、格式化与显示完全同构
    /// （见 `columns::EXTRA_COLUMNS`），逐列加字段会让 Entry / Row / 补丁 / 传输
    /// 四处各长一遍。缺项表示"没有该属性"，显示为空。
    pub extras: Vec<(ColumnId, ExtraValue)>,
    pub sharing: SharingInfo,
    pub cloud: Option<CloudState>,
    state: AtomicU8,
}

/// 一次属性回填的值。字段与属性列一一对应，`None` / 0 表示没有该属性。
///
/// 用一个结构体而不是十个位置参数：新加列时调用方只补字段，不会把参数顺序写反。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntryProperties {
    pub tags: Option<Arc<str>>,
    pub authors: Option<Arc<str>>,
    pub title: Option<Arc<str>>,
    pub date_taken: FileTime,
    pub rating: u8,
    pub copyright: Option<Arc<str>>,
    pub artist: Option<Arc<str>>,
    pub album: Option<Arc<str>>,
    pub duration: u64,
    pub comments: Option<Arc<str>>,
    pub subject: Option<Arc<str>>,
    pub original_location: Option<Arc<str>>,
    pub date_deleted: FileTime,
    /// 追加属性列的展示文本（见 [`Entry::extras`]）。
    pub extras: Vec<(ColumnId, ExtraValue)>,
    pub sharing: SharingInfo,
}

impl Entry {
    pub fn new(
        id: EntryId,
        name: impl Into<Box<str>>,
        parent: Arc<EntryId>,
        attrs: FileAttrs,
    ) -> Self {
        let name = name.into();
        let is_dir = attrs.contains(FileAttrs::DIRECTORY);
        let icon_key = if is_dir {
            IconKey::folder()
        } else {
            IconKey::for_item(&id, &name)
        };
        let is_virtual = id.is_known_virtual();
        Self {
            id,
            name,
            parent,
            attrs,
            size: 0,
            mtime: FileTime::ZERO,
            ctime: FileTime::ZERO,
            atime: FileTime::ZERO,
            icon_key,
            network: None,
            shell_type: None,
            is_dir,
            is_virtual,
            tags: None,
            authors: None,
            title: None,
            date_taken: FileTime::ZERO,
            rating: 0,
            copyright: None,
            artist: None,
            album: None,
            duration: 0,
            comments: None,
            subject: None,
            original_location: None,
            date_deleted: FileTime::ZERO,
            extras: Vec::new(),
            sharing: SharingInfo::default(),
            cloud: None,
            state: AtomicU8::new(0),
        }
    }

    /// 属性回填：复制当前条目并换上新的标记 / 作者 / 标题 / 拍摄日期 / 评级 / 版权 / 艺术家 / 专辑 / 时长，
    /// 以及回收站的原位置与删除日期、文档的备注与主题。
    ///
    /// `Entry` 刻意不实现 `Clone`（一个视图只应有一份），这里是唯一的复制入口：
    /// 属性是只读展示数据，替换 `Arc<Entry>` 不会丢选择或列表下标（按身份重找）。
    pub fn with_properties(&self, properties: EntryProperties) -> Self {
        Self {
            id: self.id.clone(),
            name: self.name.clone(),
            parent: Arc::clone(&self.parent),
            attrs: self.attrs,
            size: self.size,
            mtime: self.mtime,
            ctime: self.ctime,
            atime: self.atime,
            icon_key: self.icon_key.clone(),
            network: self.network.clone(),
            shell_type: self.shell_type.clone(),
            is_dir: self.is_dir,
            is_virtual: self.is_virtual,
            tags: properties.tags,
            authors: properties.authors,
            title: properties.title,
            date_taken: properties.date_taken,
            rating: properties.rating,
            copyright: properties.copyright,
            artist: properties.artist,
            album: properties.album,
            duration: properties.duration,
            comments: properties.comments,
            subject: properties.subject,
            original_location: properties.original_location,
            date_deleted: properties.date_deleted,
            extras: properties.extras,
            sharing: properties.sharing,
            cloud: self.cloud,
            state: AtomicU8::new(self.state.load(Ordering::Relaxed)),
        }
    }

    pub fn with_size(mut self, size: u64) -> Self {
        self.size = size;
        self
    }

    pub fn with_mtime(mut self, mtime: FileTime) -> Self {
        self.mtime = mtime;
        if let Some(key) = self.icon_key.shortcut.as_mut() {
            Arc::make_mut(key).1 = mtime;
        }
        self
    }

    /// 创建时间。缺元数据的位置（部分网络 / 虚拟位置）留 [`FileTime::ZERO`]，
    /// 视图层据此显示空白而不是 1601 年。
    pub fn with_ctime(mut self, ctime: FileTime) -> Self {
        self.ctime = ctime;
        self
    }

    /// 最后访问时间。「访问日期」列用它，缺元数据的位置同样留 [`FileTime::ZERO`]。
    pub fn with_atime(mut self, atime: FileTime) -> Self {
        self.atime = atime;
        self
    }

    pub fn state(&self) -> EntryState {
        EntryState(self.state.load(Ordering::Relaxed))
    }

    pub fn mark(&self, state: EntryState) {
        self.state.fetch_or(state.0, Ordering::Relaxed);
    }

    /// 保留 PIDL 供图标与右键菜单使用，导航到服务器时才进入 UNC 共享枚举通路。
    pub fn navigation_target(&self) -> EntryId {
        match self.network.as_ref().and_then(|device| device.server.as_deref()) {
            Some(server) => EntryId::from(std::path::PathBuf::from(format!(r"\\{server}"))),
            None => self.id.clone(),
        }
    }

    /// 带点的设备名也没有文件扩展名。
    pub fn with_network_device(mut self, device: NetworkDevice) -> Self {
        self.icon_key = IconKey {
            kind: IconKind::Network,
            network_category: Some(device.category.clone()),
            ..IconKey::folder()
        };
        self.network = Some(Arc::new(device));
        self
    }

    pub fn extension(&self) -> Option<&str> {
        self.icon_key.ext.as_deref()
    }

    /// 视图里要显示的名字。
    pub fn display_name(&self, show_extension: bool) -> &str {
        if show_extension || self.is_dir || self.network.is_some() {
            &self.name
        } else {
            display_stem(&self.name)
        }
    }

    /// 排序/搜索用的比较键。文件夹与文件都可能同名，不参与。
    pub fn name(&self) -> &str {
        &self.name
    }

    /// 追加属性列的展示文本；没有该属性（还没读或读不到）时是空串。
    pub fn extra_text(&self, column: ColumnId) -> &str {
        self.extra_value(column).map_or("", |value| value.text.as_ref())
    }

    /// 追加属性列的整项（展示文本 + 排序键）；没有该属性时是 `None`。
    pub fn extra_value(&self, column: ColumnId) -> Option<&ExtraValue> {
        self.extras
            .iter()
            .find(|(id, _)| *id == column)
            .map(|(_, value)| value)
    }
}

impl AsRef<Entry> for Entry {
    fn as_ref(&self) -> &Entry {
        self
    }
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("is_dir", &self.is_dir)
            .field("size", &self.size)
            .field("mtime", &self.mtime)
            .field("ctime", &self.ctime)
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_placeholders_require_the_whole_selection_to_be_placeholders() {
        let parent = Arc::new(EntryId::from(std::path::Path::new(r"C:\sync")));
        let cloud_file = |name: &str, state: CloudState| {
            let mut entry = Entry::new(
                EntryId::from(std::path::Path::new(r"C:\sync").join(name)),
                name,
                parent.clone(),
                FileAttrs::default(),
            );
            entry.cloud = Some(state);
            entry
        };
        let pinned = cloud_file("a.txt", CloudState::Pinned);
        let online = cloud_file("b.txt", CloudState::OnlineOnly);
        let plain = Entry::new(
            EntryId::from(std::path::Path::new(r"C:\sync\c.txt")),
            "c.txt",
            parent.clone(),
            FileAttrs::default(),
        );
        let mut folder = Entry::new(
            EntryId::from(std::path::Path::new(r"C:\sync\dir")),
            "dir",
            parent.clone(),
            FileAttrs::default(),
        );
        folder.is_dir = true;
        folder.cloud = Some(CloudState::OnlineOnly);

        let both = cloud_placeholders([&pinned, &online]);
        assert_eq!(both.len(), 2);
        // 混入普通文件 / 文件夹时整组不给。
        assert!(cloud_placeholders([&pinned, &plain]).is_empty());
        assert!(cloud_placeholders([&pinned, &folder]).is_empty());
        // 空选区没有可请求的项。
        assert!(cloud_placeholders(std::iter::empty::<&Entry>()).is_empty());
    }

    #[test]
    fn shortcut_icons_are_specific_to_link_and_version() {
        let file = |name: &str| {
            let parent = std::path::Path::new(r"C:\links");
            Entry::new(EntryId::from(parent.join(name)), name, Arc::new(EntryId::from(parent)), FileAttrs::default())
        };
        let a = file("a.LNK");
        let b = file("b.lnk");
        assert_ne!(a.icon_key, b.icon_key);
        assert_eq!(a.icon_key.shortcut_fallback(), b.icon_key.shortcut_fallback());
        assert_ne!(a.icon_key, file("a.LNK").with_mtime(FileTime(5)).icon_key);
        assert_eq!(a.extension(), Some("lnk"));
        assert_eq!(file("a.txt").icon_key, file("b.TXT").icon_key);
        assert!(file("a.txt").icon_key.shortcut_fallback().is_none());
    }

    /// 系统角标是每项的事实，必须进图标键：同一扩展名的「联机 .txt」与本地 `.txt`
    /// 不是同一张图，混用会让整类文件都长成带云角标的样子。
    #[test]
    fn overlay_identity_is_part_of_the_icon_key() {
        let plain = IconKey::file("a.txt");
        let badged = plain.clone().with_overlay(Some(3));
        assert_ne!(plain, badged);
        assert_ne!(badged, plain.clone().with_overlay(Some(4)));
        // 角标只换身份，不动类型与扩展名。
        assert_eq!(badged.ext.as_deref(), Some("txt"));
        assert_eq!(badged.kind, IconKind::File);
        // 没有角标的项与不用角标的键完全相同，缓存仍按扩展名共享。
        assert_eq!(plain.clone().with_overlay(None), plain);
    }

    #[test]
    fn dotted_hidden_files_have_no_extension() {
        assert_eq!(extension_of(".gitignore"), None);
        assert_eq!(extension_of("README"), None);
        assert_eq!(extension_of("a.tar.gz"), Some("gz".into()));
        assert_eq!(extension_of("Photo.JPG"), Some("jpg".into()));
        assert_eq!(extension_of("trailing."), None);
    }

    #[test]
    fn display_stem_keeps_dotted_names_intact() {
        assert_eq!(display_stem(".gitignore"), ".gitignore");
        assert_eq!(display_stem("report.docx"), "report");
        assert_eq!(display_stem("noext"), "noext");
    }

    #[test]
    fn filtime_roundtrips_system_time() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_123);
        let ft = FileTime::from_system_time(now);
        let back = ft.to_system_time().unwrap();
        // 100ns 精度截断
        assert_eq!(
            back.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis(),
            1_700_000_000_123
        );
    }

    /// 1970 之前的时间必须保留真实年份：旧实现把它折成 UNIX_EPOCH，日期列显示 1970，
    /// 排序与「最近 N 天」判断也跟着错。
    #[test]
    fn filetime_keeps_dates_before_the_unix_epoch() {
        let nineteen_sixty = SystemTime::UNIX_EPOCH - Duration::from_secs(315_532_800);
        let ft = FileTime::from_system_time(nineteen_sixty);
        assert_eq!(ft, FileTime(11_644_473_600 * 10_000_000 - 315_532_800 * 10_000_000));
        assert_eq!(ft.to_system_time(), Some(nineteen_sixty));

        // 1601-01-01 是 FILETIME 的零点，也是这里能表示的最早时刻。
        let filetime_epoch = SystemTime::UNIX_EPOCH - Duration::from_secs(11_644_473_600);
        assert_eq!(FileTime::from_system_time(filetime_epoch), FileTime::ZERO);
        assert_eq!(FileTime::ZERO.to_system_time(), Some(filetime_epoch));
    }

    #[test]
    fn hidden_and_system_filtering() {
        let both = FileAttrs::HIDDEN | FileAttrs::SYSTEM;
        assert!(!both.is_visible(false, true));
        assert!(!both.is_visible(true, false));
        assert!(both.is_visible(true, true));
    }

    /// 云端占位符必须是"别读"信号：读一次就是一次水合下载。
    #[test]
    fn cloud_placeholders_are_recognized() {
        assert!(FileAttrs::OFFLINE.is_cloud_placeholder());
        assert!(FileAttrs::RECALL_ON_DATA_ACCESS.is_cloud_placeholder());
        assert!(!FileAttrs::ARCHIVE.is_cloud_placeholder());
        assert!(!FileAttrs::REPARSE_POINT.is_cloud_placeholder());
        assert!(!FileAttrs::default().is_cloud_placeholder());
    }

    /// 「属性」列与属性对话框共用这份文案；顺序是原生「只读、隐藏、系统、存档、链接」。
    #[test]
    fn attributes_text_matches_the_properties_dialog_wording() {
        assert_eq!(attributes_text(FileAttrs::default()), "普通");
        assert_eq!(attributes_text(FileAttrs::HIDDEN), "隐藏");
        assert_eq!(
            attributes_text(FileAttrs::READONLY | FileAttrs::HIDDEN),
            "只读、隐藏"
        );
        assert_eq!(
            attributes_text(
                FileAttrs::SYSTEM | FileAttrs::ARCHIVE | FileAttrs::REPARSE_POINT
            ),
            "系统、存档、链接"
        );
    }

    /// 组合串只翻译属性词元；用户数据（标记 / 作者）里的「、」必须原样保留。
    #[test]
    fn attributes_display_text_translates_attribute_words_only() {
        assert_eq!(
            attributes_display_text_in(Lang::English, "只读、隐藏"),
            "Read-only, Hidden"
        );
        assert_eq!(attributes_display_text_in(Lang::English, "普通"), "Normal");
        assert_eq!(
            attributes_display_text_in(Lang::Chinese, "只读、隐藏"),
            "只读、隐藏"
        );
        // 标记 / 作者里的分隔符不是属性词元，整串不该被改写。
        assert_eq!(
            attributes_display_text_in(Lang::English, "重要、紧急"),
            "重要、紧急"
        );
        assert_eq!(attributes_display_text_in(Lang::English, ""), "");
    }

    /// 词元表与 `attributes_text` 必须同步：任一处改文案，这里先失败。
    #[test]
    fn attribute_words_match_the_canonical_text() {
        let words = [
            attributes_text(FileAttrs::READONLY),
            attributes_text(FileAttrs::HIDDEN),
            attributes_text(FileAttrs::SYSTEM),
            attributes_text(FileAttrs::ARCHIVE),
            attributes_text(FileAttrs::REPARSE_POINT),
            attributes_text(FileAttrs::default()),
        ];
        assert_eq!(words.iter().map(String::as_str).collect::<Vec<_>>(), ATTRIBUTE_WORDS.to_vec());
    }
}
