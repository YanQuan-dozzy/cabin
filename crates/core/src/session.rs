//! 会话恢复：上次关窗口时开着哪些标签。
//!
//! 与 `settings.txt` 分开存（`%LOCALAPPDATA%\Cabin\session.txt`）：会话每次导航都会变，
//! 混进设置文件会让"改一项设置"和"走一个目录"互相覆盖，也没法人工对比 diff。
//!
//! 只存路径与可由稳定身份重建的位置。MTP、压缩包等非文件系统位置用
//! `IPersistIDList` 持久化成 PIDL 字节（`SessionLocation::Virtual`），恢复时再交回
//! Shell 验证；验证失败按语义位置退回或跳过，不在这里枚举。
//!
//! 窗口位置也记在这里（每个窗口一份）：它和"这个窗口当时开着什么"是同一件事，
//! 分开存会出现"标签恢复了、位置却是另一个窗口的"这类不一致。

use std::path::{Path, PathBuf};

use crate::id::{EntryId, Pidl};
use crate::saved_search::{escape, unescape, SavedSearch};
use crate::settings::WindowPlacement;
use crate::sort::{SortDirection, SortKey};
use crate::view_mode::ViewMode;

/// 恢复上限。这里只当"文件坏了 / 被构造过"的护栏，不是产品限制：
/// 打开侧（`AppCore::open_tab`）不设限，截断发生在写盘之后就会变成"用得能开、存的时候丢"。
/// 所以取一个真实使用碰不到的值（Explorer 本身也不限制标签数）。
pub const MAX_TABS: usize = 64;

/// 会话写盘时按 `MAX_TABS` 截断，返回会被丢掉的标签数（没超出时为 0）。
///
/// 打开侧不设限，所以界面在新增标签后用它提示「超出的不会恢复」，
/// 不让截断只发生在写盘那一刻。
pub fn session_tabs_over_limit(total: usize) -> usize {
    total.saturating_sub(MAX_TABS)
}

/// 多窗口恢复上限。正常使用不会同时开这么多窗口，多了多半是异常或崩溃残留。
pub const MAX_WINDOWS: usize = 8;

/// 每个标签最多恢复多少条选中项。"整盘全选"这类选区重复存进会话没有实际意义，
/// 还会把会话文件撑到几百 KB（每次导航都要整份重写）。
pub const MAX_RESTORE_SELECTION: usize = 128;

/// 一条 `tabrestore=` 行的上限。选中项太多时截断尾部，不丢整条记录。
const MAX_RESTORE_LINE_BYTES: usize = 32 * 1024;

/// 锚点行内余量的上限（像素）。损坏文件里的夸张值在这里夹住，避免恢复时算出天文数字。
const MAX_RESTORE_REMAINDER: i32 = 100_000;

/// 会话里单条虚拟位置 PIDL 的字节上限。MTP / 压缩包根的 PIDL 远小于这个数；
/// 超限只说明文件坏了或被构造过，按"这条位置不认识"处理。
pub const MAX_SESSION_PIDL_BYTES: usize = 8 * 1024;

/// 会话文件名。
///
/// 单实例正常使用时所有窗口共用一个 `session.txt`（同一进程内的多窗口本来就按槽位合并）；
/// `--new-window` 起的第二个进程用 `session-<pid>.txt`，避免两个进程各自整份覆盖
/// 对方的窗口快照。主进程启动时会把残留的 `session-*.txt` 合并进来再删除，
/// 所以二次进程开过的窗口在下次启动仍然能恢复。
pub fn session_file_name(primary: bool, pid: u32) -> String {
    if primary {
        "session.txt".to_string()
    } else {
        format!("session-{pid}.txt")
    }
}

/// 从 `session-<pid>.txt` 里取进程号。`session.txt` 与其它文件名返回 `None`。
pub fn session_file_pid(name: &str) -> Option<u32> {
    name.strip_prefix("session-")?
        .strip_suffix(".txt")?
        .parse()
        .ok()
}

/// 一条标签的额外恢复状态：视口锚点与选中项都按 `EntryId` 记。
///
/// 行号只在枚举那一刻成立：目录里删掉一项，按像素偏移恢复出来的就是"另一个条目"。
/// 记锚点后，恢复时那一项还在就还原到它附近；不在了就退回列表顶部，
/// 不会把用户丢到一段陌生内容中间。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabRestore {
    /// 视口顶端（或最靠近顶端）的条目身份。
    pub anchor: Option<EntryId>,
    /// 锚点行内已经滚过的像素。恢复时加在锚点所在行的起点上。
    pub remainder: i32,
    /// 离开时选中的条目身份。
    pub selection: Vec<EntryId>,
}

impl TabRestore {
    pub fn new(anchor: Option<EntryId>, remainder: i32, selection: Vec<EntryId>) -> Self {
        Self {
            anchor,
            remainder: remainder.clamp(0, MAX_RESTORE_REMAINDER),
            selection: selection.into_iter().take(MAX_RESTORE_SELECTION).collect(),
        }
    }

    /// 锚点在新列表里的下标。条目被删 / 改名后返回 `None`，调用方退回默认位置。
    pub fn anchor_index(&self, entries: &[EntryId]) -> Option<usize> {
        let anchor = self.anchor.as_ref()?;
        entries.iter().position(|entry| same_entry(entry, anchor))
    }

    /// 仍然存在于新列表里的选中项下标。缺几项就少恢复几项，不影响其它项。
    pub fn selection_indices(&self, entries: &[EntryId]) -> Vec<usize> {
        let mut indices = Vec::new();
        for id in &self.selection {
            if let Some(index) = entries.iter().position(|entry| same_entry(entry, id)) {
                if !indices.contains(&index) {
                    indices.push(index);
                }
            }
        }
        indices
    }

    /// 落盘形式：`<锚点或 ->\t<余量>\t<选中项>...`。
    ///
    /// PIDL 锚点过大或编码失败时整条不写：恢复状态是锦上添花，不能因为它让会话写坏。
    fn encode(&self) -> Option<String> {
        let anchor = match &self.anchor {
            Some(anchor) => encode_entry(anchor)?,
            None => "-".to_string(),
        };
        let mut text = format!("{anchor}\t{}\t", self.remainder);
        for id in self.selection.iter().take(MAX_RESTORE_SELECTION) {
            let Some(item) = encode_entry(id) else { continue };
            if text.len() + item.len() + 1 > MAX_RESTORE_LINE_BYTES {
                break;
            }
            text.push_str(&item);
            text.push('\t');
        }
        Some(text)
    }

    /// 解析一条恢复记录。锚点或余量坏了整条丢弃——半条记录会让恢复位置不可预期。
    fn parse(text: &str) -> Option<Self> {
        let mut fields = text.split('\t');
        let anchor = match fields.next()?.trim() {
            "-" | "" => None,
            other => Some(decode_entry(other)?),
        };
        let remainder = fields.next()?.trim().parse::<i32>().ok()?;
        Some(Self {
            anchor,
            remainder: remainder.clamp(0, MAX_RESTORE_REMAINDER),
            selection: fields
                .filter_map(decode_entry)
                .take(MAX_RESTORE_SELECTION)
                .collect(),
        })
    }
}

/// 路径按 Windows 习惯忽略大小写，其它变体按原值比较。
///
/// 不能走 `to_string_lossy`：非 UTF-8 的文件名（ANSI 代码页遗留）里无法解码的字节会
/// 全部变成 U+FFFD，两条不同路径因此得到同一个字符串，锚点 / 选中项就会命中错项。
/// 解不出来时退回按字节比较：宁可"找不到"从而退回列表顶部（`session.rs` 的承诺），
/// 也不能把用户丢到另一个文件上。
fn same_entry(left: &EntryId, right: &EntryId) -> bool {
    match (left.as_path(), right.as_path()) {
        (Some(left), Some(right)) => match (left.to_str(), right.to_str()) {
            (Some(left), Some(right)) => crate::reconcile::name_eq(left, right),
            _ => left.as_os_str() == right.as_os_str(),
        },
        _ => left == right,
    }
}

/// 条目身份编码成不含制表符 / 换行的一小段文本。
fn encode_entry(id: &EntryId) -> Option<String> {
    Some(match id {
        EntryId::ThisPc => "pc".to_string(),
        EntryId::Home => "home".to_string(),
        EntryId::Gallery => "gallery".to_string(),
        EntryId::RecycleBin => "recycle".to_string(),
        EntryId::Network => "network".to_string(),
        EntryId::Path(path) => format!("p:{}", escape(&path.to_string_lossy())),
        EntryId::Pidl(pidl) => {
            if pidl.len_bytes() > MAX_SESSION_PIDL_BYTES {
                return None;
            }
            format!("i:{}", hex_encode(pidl.as_bytes()))
        }
        EntryId::FileId { volume, index } => format!("f:{volume}:{index}"),
    })
}

fn decode_entry(text: &str) -> Option<EntryId> {
    if text == "pc" {
        return Some(EntryId::ThisPc);
    }
    if text == "home" {
        return Some(EntryId::Home);
    }
    if text == "gallery" {
        return Some(EntryId::Gallery);
    }
    if text == "recycle" {
        return Some(EntryId::RecycleBin);
    }
    if text == "network" {
        return Some(EntryId::Network);
    }
    if let Some(path) = text.strip_prefix("p:") {
        return Some(EntryId::from_path(PathBuf::from(unescape(path))));
    }
    if let Some(pidl) = text.strip_prefix("i:") {
        let bytes = hex_decode(pidl)?;
        if !valid_pidl_bytes(&bytes) {
            return None;
        }
        return Some(EntryId::from_pidl(Pidl::from_bytes(bytes)));
    }
    if let Some(rest) = text.strip_prefix("f:") {
        let (volume, index) = rest.split_once(':')?;
        return Some(EntryId::FileId {
            volume: volume.parse().ok()?,
            index: index.parse().ok()?,
        });
    }
    None
}

fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(DIGITS[usize::from(byte >> 4)] as char);
        text.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    text
}

fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let mut bytes = Vec::with_capacity(text.len() / 2);
    let digits = text.as_bytes();
    for pair in digits.as_chunks::<2>().0 {
        let high = (pair[0] as char).to_digit(16)?;
        let low = (pair[1] as char).to_digit(16)?;
        bytes.push(((high << 4) | low) as u8);
    }
    Some(bytes)
}

/// 单个 `SHITEMID` 的长度上限，与 shell-win 的 `MAX_ITEM_BYTES` 同口径。
const MAX_PIDL_ITEM_BYTES: usize = 8 * 1024;

/// 一条 `ITEMIDLIST` 的 `cb` 链校验（与 shell-win 的 `pidl::bounded_len` 同口径）。
///
/// core 不能依赖 Shell，所以在这里独立做一遍：损坏的会话文件可能带任意字节，
/// 直接交给 Shell 之前必须先在纯逻辑层挡掉。
fn valid_pidl_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 2 || bytes.len() > MAX_SESSION_PIDL_BYTES {
        return false;
    }
    let mut offset = 0usize;
    loop {
        let Some(head) = bytes.get(offset..offset + 2) else {
            return false;
        };
        let size = usize::from(u16::from_le_bytes([head[0], head[1]]));
        match size {
            0 => return offset + 2 == bytes.len(),
            2..=MAX_PIDL_ITEM_BYTES => {
                offset += size;
                if offset + 2 > bytes.len() {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// `PIDL` 的字节数上限对应多少个十六进制字符。
fn max_pidl_hex() -> usize {
    MAX_SESSION_PIDL_BYTES * 2
}

/// 语义位置。用于 PIDL 恢复失败时静默退回「这类位置」的默认视图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionFallback {
    Home,
    ThisPc,
    Gallery,
    RecycleBin,
    Network,
}

impl SessionFallback {
    fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::ThisPc => "pc",
            Self::Gallery => "gallery",
            Self::RecycleBin => "recycle",
            Self::Network => "network",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "home" => Self::Home,
            "pc" => Self::ThisPc,
            "gallery" => Self::Gallery,
            "recycle" => Self::RecycleBin,
            "network" => Self::Network,
            _ => return None,
        })
    }

    /// 退回的位置。网络根仍走乐观恢复，不解析 PIDL。
    pub fn location(self) -> SessionLocation {
        match self {
            Self::Home => SessionLocation::Home,
            Self::ThisPc => SessionLocation::ThisPc,
            Self::Gallery => SessionLocation::Gallery,
            Self::RecycleBin => SessionLocation::RecycleBin,
            Self::Network => SessionLocation::Network,
        }
    }
}

/// 一个标签恢复时要还原的视图：模式 + 排序 + 分组。
///
/// 视口锚点与选区在 [`TabRestore`] 里单独存，并且按 `EntryId` 记而不是按行号，
/// 所以目录内容变了也不会指到别的项上。
///
/// 不含分组：分组是"每个文件夹"记的（`folder_view`），同一个标签换目录时本来就会变。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TabView {
    pub mode: ViewMode,
    pub sort: SortKey,
    pub direction: SortDirection,
}

impl TabView {
    /// 落盘形式：`details|name|asc`。
    pub fn key(self) -> String {
        format!(
            "{}|{}|{}",
            self.mode.key(),
            self.sort.key(),
            self.direction.key()
        )
    }

    /// 解析 `key()` 的结果。任何一段不认识都整条丢弃——半套视图比默认视图更让人困惑。
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('|');
        let mode = ViewMode::from_key(parts.next()?.trim())?;
        let sort = SortKey::from_key(parts.next()?.trim())?;
        let direction = SortDirection::from_key(parts.next()?.trim())?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            mode,
            sort,
            direction,
        })
    }
}

/// 能在下次启动时重新打开的位置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionLocation {
    /// 文件系统目录。
    Path(PathBuf),
    /// Cabin 自己的主页聚合位置。
    Home,
    /// 此电脑。
    ThisPc,
    /// 图库。
    Gallery,
    /// 回收站。
    RecycleBin,
    /// 网络（`FOLDERID_NetworkFolder`）。
    ///
    /// 只记「网络」这个语义位置，不记 UNC 地址：服务器名属于内网拓扑，而且启动时
    /// 无法同步验证（断线共享会卡到 SMB 超时）。取舍见批次 F 决策卡 R6 / R8。
    Network,
    /// 非文件系统命名空间位置（MTP 设备、压缩包内、库、控制面板……）。
    ///
    /// 存的是 Shell 持久化过的 `ITEMIDLIST` 字节（`IPersistIDList::GetIDList` 的结果）。
    /// 这类 PIDL 不保证跨进程 / 跨重启仍然有效（设备拔掉、压缩包删掉），所以恢复时
    /// 必须再交回 Shell 验证；失败就按 `fallback` 退回语义位置。
    Virtual {
        pidl: Vec<u8>,
        fallback: Option<SessionFallback>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Session {
    /// 按标签顺序保留的文件系统路径。
    pub paths: Vec<PathBuf>,
    /// 按原始下标保存特殊位置，不占用文件系统路径槽位。
    special: Vec<(usize, SessionLocation)>,
    /// 每个标签的视图。旧版文件里缺省为 `None`（按默认视图打开）。
    pub views: Vec<Option<TabView>>,
    /// 下标按完整标签顺序计算，包括主页和特殊位置。
    searches: Vec<Option<SavedSearch>>,
    /// 每个标签的视口锚点与选中项。旧版文件里缺省为 `None`。
    restores: Vec<Option<TabRestore>>,
    /// 活动标签在完整顺序里的下标。空会话时无意义。
    pub active: usize,
    /// 这个窗口关闭时的位置 / 大小。`None` 表示没记录过（老格式、或窗口没动过）。
    pub placement: Option<WindowPlacement>,
}

impl Session {
    /// 构造时就把上限与下标夹好：调用方（UI 层）不需要再重复做边界检查。
    pub fn new(paths: Vec<PathBuf>, active: usize) -> Self {
        Self::from_locations(paths.into_iter().map(SessionLocation::Path), active)
    }

    /// 按标签顺序保留目录和主页，并统一限制标签数和活动下标。
    pub fn from_locations(
        locations: impl IntoIterator<Item = SessionLocation>,
        active: usize,
    ) -> Self {
        let mut paths = Vec::new();
        let mut special = Vec::new();
        for (index, location) in locations.into_iter().take(MAX_TABS).enumerate() {
            match location {
                SessionLocation::Path(path) => paths.push(path),
                other => special.push((index, other)),
            }
        }
        let count = paths.len() + special.len();
        Self {
            views: vec![None; count],
            searches: vec![None; count],
            restores: vec![None; count],
            paths,
            special,
            active: active.min(count.saturating_sub(1)),
            placement: None,
        }
    }

    /// 按会话中的顺序返回可恢复的标签，包括主页。
    pub fn locations(&self) -> impl Iterator<Item = SessionLocation> + '_ {
        let mut paths = self.paths.iter();
        let mut special = self.special.iter().peekable();
        (0..self.tab_count()).filter_map(move |index| {
            if special.peek().is_some_and(|(slot, _)| *slot == index) {
                special.next().map(|(_, location)| location.clone())
            } else {
                paths.next().cloned().map(SessionLocation::Path)
            }
        })
    }

    /// 标签顺序和位置相同。用于只更新已落盘标签的视图。
    pub fn same_locations(&self, other: &Self) -> bool {
        self.paths == other.paths && self.special == other.special
    }

    fn tab_count(&self) -> usize {
        self.paths.len() + self.special.len()
    }

    fn path_at(&self, index: usize) -> Option<&Path> {
        let special_before = self.special.binary_search_by_key(&index, |(slot, _)| *slot).err()?;
        self.paths.get(index - special_before).map(PathBuf::as_path)
    }

    /// 挂上每个标签的视图。长度不匹配时按"能对上的就对上"处理，多余的丢掉。
    pub fn with_views(mut self, views: Vec<Option<TabView>>) -> Self {
        self.views = views;
        self.views.resize(self.tab_count(), None);
        self
    }

    pub fn view(&self, index: usize) -> Option<TabView> {
        self.views.get(index).copied().flatten()
    }

    /// 与标签一一对应的查询，旧版记录全部按普通浏览恢复。
    pub fn with_searches(mut self, mut searches: Vec<Option<SavedSearch>>) -> Self {
        searches.resize(self.tab_count(), None);
        self.searches = searches;
        self
    }

    /// 读取指定标签的查询。
    pub fn search(&self, index: usize) -> Option<&SavedSearch> {
        self.searches.get(index)?.as_ref()
    }

    /// 挂上每个标签的视口锚点与选中项。长度不匹配时按"能对上的就对上"处理。
    pub fn with_restores(mut self, mut restores: Vec<Option<TabRestore>>) -> Self {
        restores.resize(self.tab_count(), None);
        self.restores = restores;
        self
    }

    /// 读取指定标签的恢复状态。
    pub fn restore(&self, index: usize) -> Option<&TabRestore> {
        self.restores.get(index)?.as_ref()
    }

    /// 挂上窗口位置。无效矩形直接丢弃——它会被原样交给 `initial_placement`。
    pub fn with_placement(mut self, placement: Option<WindowPlacement>) -> Self {
        self.placement = placement.filter(|placement| placement.is_valid());
        self
    }

    pub fn is_empty(&self) -> bool {
        self.tab_count() == 0
    }

    pub fn active_path(&self) -> Option<&Path> {
        self.path_at(self.active)
    }

    /// 行式格式：`active=<下标>`、可选的窗口位置，以及 `tab=<路径>` 或 `tabhome=1`。
    ///
    /// 路径里可能含 `=`（少见但合法），所以只按**第一个** `=` 切分。
    /// 非 UTF-8 路径用有损转换——启动时它会因为"路径不存在"被跳过，
    /// 不会变成指向错误目录的标签。
    pub fn serialize(&self) -> String {
        let mut text = String::new();
        text.push_str(&format!("active={}\n", self.active));
        push_placement(&mut text, self.placement);
        self.push_tabs(&mut text);
        text
    }

    fn push_tabs(&self, text: &mut String) {
        for (index, location) in self.locations().enumerate() {
            // 网络根写单行自包含格式：位置、视图、查询都在这一行。
            // 旧读者不认识 `tabnetwork`，整行跳过；如果把视图 / 查询另起
            // `tabview` / `tabsearch` 行，旧读者会把它们挂到前一个目录标签上（决策卡 R5）。
            if location == SessionLocation::Network {
                let line = network_tab_line(self.view(index), self.search(index));
                text.push_str(&format!("tabnetwork={line}\n"));
                push_restore(&mut *text, self.restore(index));
                continue;
            }
            // 分开视图键，防止旧版忽略特殊位置后把视图误记给前一个目录。
            let key = match location {
                SessionLocation::Path(path) => {
                    text.push_str(&format!("tab={}\n", path.to_string_lossy()));
                    "tabview"
                }
                SessionLocation::Home => {
                    text.push_str("tabhome=1\n");
                    "tabhomeview"
                }
                SessionLocation::ThisPc => push_special(text, "pc"),
                SessionLocation::Gallery => push_special(text, "gallery"),
                SessionLocation::RecycleBin => push_special(text, "recycle"),
                SessionLocation::Network => unreachable!("网络根在循环开头单独写"),
                SessionLocation::Virtual { pidl, fallback } => {
                    // 单行自带 PIDL 与退回位置的语义标签。旧读者不认识 `tabvirtual`，
                    // 整行跳过；它后面的 `tabvirtualview` / `tabrestore` 也不会被挂到
                    // 前一个目录上（旧读者只对 `tabview` / `tabsearch` 做挂接）。
                    let fallback = fallback.map_or("-", SessionFallback::key);
                    if pidl.len() > MAX_SESSION_PIDL_BYTES {
                        continue;
                    }
                    text.push_str(&format!("tabvirtual={fallback}\t{}\n", hex_encode(&pidl)));
                    "tabvirtualview"
                }
            };
            // 跟在位置行后，旧读者忽略此行仍能按原顺序恢复目录和视图。
            if let Some(search) = self.search(index) {
                text.push_str(&format!("tabsearch={}\n", search.encode()));
            }
            if let Some(view) = self.view(index) {
                text.push_str(&format!("{key}={}\n", view.key()));
            }
            push_restore(&mut *text, self.restore(index));
        }
    }

    /// 解析单个会话（v1 文件格式）。多窗口格式由 [`SessionBook::parse`] 负责。
    pub fn parse(text: &str) -> Self {
        let mut tabs = TabLines::default();
        let mut active = 0usize;
        let mut placement = None;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            if parse_placement(key.trim(), value, &mut placement) {
                continue;
            }
            match key.trim() {
                "active" => {
                    if let Ok(index) = value.parse::<usize>() {
                        active = index;
                    }
                }
                key => tabs.parse(key, value),
            }
        }
        tabs.finish(active)
            .with_placement(placement)
    }
}

/// 多窗口会话：每个窗口一组标签 + 自己的窗口位置。
///
/// 文件格式（v2）按窗口分块：
/// ```text
/// # Cabin session v2
/// window=1
/// window_x=100
/// window_y=50
/// window_w=1280
/// window_h=800
/// window_max=0
/// tab=C:\Windows
/// tab=C:\Users
/// window=0
/// tab=D:\资料
/// ```
/// `window=<活动下标>` 开启一个新窗口块，后面的标签和 `window_*=` 都属于它。
/// 读旧版（只有 `active=` / `tab=`）时整份文件当作一个窗口。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionBook {
    pub windows: Vec<Session>,
}

impl SessionBook {
    /// 构造时丢掉空会话并夹住窗口数，调用方不用再检查。
    pub fn new(windows: Vec<Session>) -> Self {
        let windows: Vec<Session> = windows
            .into_iter()
            .filter(|window| !window.is_empty())
            .take(MAX_WINDOWS)
            .collect();
        Self { windows }
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// 合并多份会话（主文件 + 残留的 `session-*.txt`）。
    ///
    /// 二次进程各自写一份文件避免互相覆盖；主进程下次启动时按文件名顺序把它们并进来，
    /// 这样 `--new-window` 开过的窗口仍然能恢复。`new` 负责丢掉空块并夹住窗口数。
    pub fn merge(books: impl IntoIterator<Item = SessionBook>) -> Self {
        let windows = books.into_iter().flat_map(|book| book.windows).collect();
        Self::new(windows)
    }

    pub fn serialize(&self) -> String {
        let mut text = String::from("# Cabin session v2\n");
        for window in &self.windows {
            text.push_str(&format!("window={}\n", window.active));
            push_placement(&mut text, window.placement);
            window.push_tabs(&mut text);
        }
        text
    }

    /// 解析会话文件：自动识别 v1（单窗口）与 v2（多窗口）。坏行一律跳过。
    pub fn parse(text: &str) -> Self {
        let is_v2 = text
            .lines()
            .any(|line| line.trim_start().starts_with("window="));
        if !is_v2 {
            let window = Session::parse(text);
            return Self::new(if window.is_empty() {
                Vec::new()
            } else {
                vec![window]
            });
        }

        let mut windows = Vec::new();
        let mut tabs = TabLines::default();
        let mut active = 0usize;
        let mut placement = None;
        let mut open = false;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            if parse_placement(key, value, &mut placement) {
                continue;
            }
            match key {
                "window" => {
                    if open {
                        windows.push(
                            std::mem::take(&mut tabs).finish(active)
                                .with_placement(placement.take()),
                        );
                    }
                    open = true;
                    active = value.parse::<usize>().unwrap_or(0);
                    placement = None;
                }
                key if open => tabs.parse(key, value),
                _ => {}
            }
        }
        if open {
            windows.push(
                tabs.finish(active)
                    .with_placement(placement),
            );
        }
        Self::new(windows)
    }
}

#[derive(Default)]
struct TabLines {
    locations: Vec<SessionLocation>,
    views: Vec<Option<TabView>>,
    searches: Vec<Option<SavedSearch>>,
    restores: Vec<Option<TabRestore>>,
    accepts_search: bool,
}

impl TabLines {
    fn parse(&mut self, key: &str, value: &str) {
        // 未识别的位置和重复的搜索行不能把查询挂到前一个标签。
        if std::mem::take(&mut self.accepts_search) && key == "tabsearch" {
            if let Some(slot) = self.searches.last_mut() {
                *slot = SavedSearch::parse(value).filter(|search| match search.scope {
                    crate::saved_search::SearchScope::AllDrives => search.root.is_none(),
                    _ => search.root.as_ref().is_some_and(|root| root.is_absolute()),
                });
            }
            return;
        }
        // 网络根：位置 + 视图 + 查询 都在这一行，所以三个数组各补一格，下标自然对齐。
        // 这里**不**打开 `accepts_search`：行内已经带了查询，再接受一个后续 `tabsearch`
        // 会覆盖它（而 `tabview` 一行本来也不认），两处口径必须一致。
        if key == "tabnetwork" {
            let (view, search) = parse_network_tab(value);
            self.locations.push(SessionLocation::Network);
            self.views.push(view);
            self.searches.push(search);
            self.restores.push(None);
            return;
        }
        // 恢复记录挂在最近一条位置上（与 `tabview` 同一套归属），没有位置时整行丢弃。
        if key == "tabrestore" {
            if let Some(slot) = self.restores.last_mut() {
                *slot = TabRestore::parse(value);
            }
            return;
        }
        let before = self.locations.len();
        parse_tab_line(key, value, &mut self.locations, &mut self.views);
        if self.locations.len() > before {
            self.searches.push(None);
            self.restores.push(None);
            self.accepts_search = true;
        }
    }

    fn finish(self, active: usize) -> Session {
        Session::from_locations(self.locations, active)
            .with_views(self.views)
            .with_searches(self.searches)
            .with_restores(self.restores)
    }
}

/// 写一行 `tabspecial=<值>`，返回它对应的视图键。
fn push_special(text: &mut String, value: &str) -> &'static str {
    text.push_str(&format!("tabspecial={value}\n"));
    "tabspecialview"
}

/// 写一条标签恢复记录。编码失败（例如锚点 PIDL 超限）时整条不写。
fn push_restore(text: &mut String, restore: Option<&TabRestore>) {
    if let Some(restore) = restore.and_then(TabRestore::encode) {
        text.push_str(&format!("tabrestore={restore}\n"));
    }
}

/// 网络根单行值的长度上限。会话按导航节拍整份重写，出现超长行只可能是损坏或被构造过。
const MAX_NETWORK_TAB_LINE: usize = 4096;

/// 网络根的单行值：`-` 表示默认视图，后面可选接一个制表符和自己的搜索记录。
///
/// 查询长度没有上限，超限就只留视图：宁可少恢复一项，也别把会话文件撑大（决策卡 R7）。
fn network_tab_line(view: Option<TabView>, search: Option<&SavedSearch>) -> String {
    let view = view.map_or_else(|| "-".to_string(), TabView::key);
    let Some(search) = search else {
        return view;
    };
    let line = format!("{view}\t{}", search.encode());
    if line.len() > MAX_NETWORK_TAB_LINE {
        return view;
    }
    line
}

/// 解析 [`network_tab_line`] 的结果。
///
/// 视图坏了只丢视图，位置照常恢复——这是「半套视图比默认视图更让人困惑」的同一取舍。
/// 搜索记录的字段之间也用制表符分隔，所以只在**第一个**制表符处切开。
///
/// 超长行只丢查询、保留视图：写端（[`network_tab_line`]）超长时保留的也是视图，
/// 两端对同一个取舍必须给出同一个结果，否则「写进去的视图读回来就没了」。
fn parse_network_tab(value: &str) -> (Option<TabView>, Option<SavedSearch>) {
    let (view, search) = match value.split_once('\t') {
        Some((view, search)) => (view, Some(search)),
        None => (value, None),
    };
    let search = search
        .filter(|_| value.len() <= MAX_NETWORK_TAB_LINE)
        .and_then(SavedSearch::parse);
    let view = match view.trim() {
        "-" | "" => None,
        other => TabView::parse(other),
    };
    (view, search)
}

fn parse_tab_line(
    key: &str,
    value: &str,
    locations: &mut Vec<SessionLocation>,
    views: &mut Vec<Option<TabView>>,
) {
    match key {
        "tab" if !value.is_empty() => {
            locations.push(SessionLocation::Path(PathBuf::from(value)));
            views.push(None);
        }
        "tabhome" if value == "1" => {
            locations.push(SessionLocation::Home);
            views.push(None);
        }
        "tabspecial" => {
            let location = match value {
                "pc" => SessionLocation::ThisPc,
                "gallery" => SessionLocation::Gallery,
                "recycle" => SessionLocation::RecycleBin,
                _ => return,
            };
            locations.push(location);
            views.push(None);
        }
        "tabspecialview" if matches!(locations.last(), Some(
            SessionLocation::ThisPc | SessionLocation::Gallery | SessionLocation::RecycleBin
        )) => {
            if let Some(slot) = views.last_mut() {
                *slot = TabView::parse(value);
            }
        }
        "tabvirtual" => {
            let Some((pidl, fallback)) = parse_virtual_line(value) else {
                return;
            };
            locations.push(SessionLocation::Virtual { pidl, fallback });
            views.push(None);
        }
        "tabvirtualview" if matches!(locations.last(), Some(SessionLocation::Virtual { .. })) => {
            if let Some(slot) = views.last_mut() {
                *slot = TabView::parse(value);
            }
        }
        "tabview" if matches!(locations.last(), Some(SessionLocation::Path(_))) => {
            if let Some(slot) = views.last_mut() {
                *slot = TabView::parse(value);
            }
        }
        "tabhomeview" if matches!(locations.last(), Some(SessionLocation::Home)) => {
            if let Some(slot) = views.last_mut() {
                *slot = TabView::parse(value);
            }
        }
        _ => {}
    }
}

/// 解析一行虚拟位置：`<退回位置或 ->\t<PIDL 十六进制>`。
///
/// 十六进制坏了或 `cb` 链不自洽时整行丢弃：这条位置不认识，不能凭空造一个标签出来。
fn parse_virtual_line(value: &str) -> Option<(Vec<u8>, Option<SessionFallback>)> {
    let (fallback, pidl) = value.split_once('\t')?;
    let fallback = match fallback.trim() {
        "-" | "" => None,
        other => Some(SessionFallback::parse(other)?),
    };
    if pidl.len() > max_pidl_hex() {
        return None;
    }
    let pidl = hex_decode(pidl)?;
    valid_pidl_bytes(&pidl).then_some((pidl, fallback))
}

/// 写窗口位置的五行。`None` / 无效矩形不写，读回来就是 `None`。
fn push_placement(text: &mut String, placement: Option<WindowPlacement>) {
    let Some(placement) = placement.filter(|placement| placement.is_valid()) else {
        return;
    };
    text.push_str(&format!("window_x={}\n", placement.x));
    text.push_str(&format!("window_y={}\n", placement.y));
    text.push_str(&format!("window_w={}\n", placement.width));
    text.push_str(&format!("window_h={}\n", placement.height));
    text.push_str(&format!("window_max={}\n", u8::from(placement.maximized)));
}

/// 解析一行窗口位置。返回 `false` 表示这一行不是位置字段。
///
/// 坏值不报错也不清零：缺的字段保持默认，最后由 `WindowPlacement::is_valid`
/// 整体判定（宽 / 高为 0 会被丢掉）。
fn parse_placement(key: &str, value: &str, placement: &mut Option<WindowPlacement>) -> bool {
    if !matches!(
        key,
        "window_x" | "window_y" | "window_w" | "window_h" | "window_max"
    ) {
        return false;
    }
    let slot = placement.get_or_insert_with(WindowPlacement::default);
    match key {
        "window_x" => {
            if let Ok(number) = value.parse::<i32>() {
                slot.x = number;
            }
        }
        "window_y" => {
            if let Ok(number) = value.parse::<i32>() {
                slot.y = number;
            }
        }
        "window_w" => {
            if let Ok(number) = value.parse::<i32>() {
                slot.width = number;
            }
        }
        "window_h" => {
            if let Ok(number) = value.parse::<i32>() {
                slot.height = number;
            }
        }
        _ => slot.maximized = matches!(value, "1" | "true"),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(items: &[&str]) -> Vec<PathBuf> {
        items.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn round_trip_keeps_order_and_active_tab() {
        let session = Session::new(paths(&["C:/a", "C:/b c", "D:/д"]), 1);
        let parsed = Session::parse(&session.serialize());
        assert_eq!(parsed, session);
        assert_eq!(parsed.active_path(), Some(Path::new("C:/b c")));
    }

    #[test]
    fn home_keeps_its_tab_index_without_becoming_a_path() {
        let locations = [
            SessionLocation::Path(PathBuf::from("C:/a")),
            SessionLocation::Home,
            SessionLocation::Path(PathBuf::from("D:/b")),
        ];
        let session = Session::from_locations(locations.clone(), 1)
            .with_views(vec![None, Some(sample_view()), None]);
        assert_eq!(session.paths, paths(&["C:/a", "D:/b"]));
        assert_eq!(session.locations().collect::<Vec<_>>(), locations);
        assert_eq!(session.active_path(), None);
        assert!(session.serialize().contains("tabhome=1\ntabhomeview=list|size|desc\n"));
        assert_eq!(Session::parse(&session.serialize()), session);

        let home_only = Session::from_locations([SessionLocation::Home], 0);
        let book = SessionBook::new(vec![session, home_only]);
        assert_eq!(SessionBook::parse(&book.serialize()), book);
    }

    #[test]
    fn active_index_is_clamped_to_the_range() {
        let session = Session::new(paths(&["C:/a", "C:/b"]), 9);
        assert_eq!(session.active, 1);

        // 文件被手改坏时同样夹住，不让 UI 拿到越界下标。
        let parsed = Session::parse("active=7\ntab=C:/a\n");
        assert_eq!(parsed.active, 0);
    }

    #[test]
    fn over_limit_counts_the_tabs_that_will_not_be_saved() {
        assert_eq!(session_tabs_over_limit(0), 0);
        assert_eq!(session_tabs_over_limit(MAX_TABS), 0);
        assert_eq!(session_tabs_over_limit(MAX_TABS + 3), 3);
    }

    #[test]
    fn tabs_are_capped() {
        let many: Vec<PathBuf> = (0..MAX_TABS + 5)
            .map(|index| PathBuf::from(format!("C:/{index}")))
            .collect();
        let session = Session::new(many, 2);
        assert_eq!(session.paths.len(), MAX_TABS);
        assert_eq!(session.active, 2);
    }

    /// 上限只是"文件坏了"的护栏。打开侧不设限，所以常见规模（这里 20 个标签）
    /// 必须在写盘 → 读回之间一个不少，否则就是"用得能开、存的时候丢"。
    #[test]
    fn twenty_tabs_survive_a_round_trip() {
        let paths: Vec<PathBuf> = (0..20)
            .map(|index| PathBuf::from(format!("C:/dir{index}")))
            .collect();
        let session = Session::new(paths, 19);
        assert_eq!(session.paths.len(), 20);
        assert_eq!(Session::parse(&session.serialize()), session);
    }

    /// 非 UTF-8 文件名在 `to_string_lossy` 之后都会变成 U+FFFD，两条不同路径
    /// 因此得到同一个字符串。恢复锚点 / 选中项时必须"找不到"，不能命中另一项。
    #[cfg(unix)]
    #[test]
    fn same_entry_does_not_collapse_undecodable_names() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let left = EntryId::from_path(PathBuf::from(OsStr::from_bytes(b"C:/a/\xff.txt")));
        let right = EntryId::from_path(PathBuf::from(OsStr::from_bytes(b"C:/a/\xfe.txt")));
        assert!(!same_entry(&left, &right));
        assert!(same_entry(&left, &left.clone()));
    }

    /// 能正常解码的路径仍按 Windows 语义忽略大小写。
    #[test]
    fn same_entry_ignores_case_for_decodable_paths() {
        let left = EntryId::from_path(PathBuf::from(r"C:\Photos\A.TXT"));
        let right = EntryId::from_path(PathBuf::from(r"c:\photos\a.txt"));
        assert!(same_entry(&left, &right));
    }

    fn sample_view() -> TabView {
        TabView {
            mode: ViewMode::List,
            sort: SortKey::Size,
            direction: SortDirection::Descending,
        }
    }

    #[test]
    fn tab_views_round_trip() {
        let mut session = Session::new(paths(&["C:/a", "C:/b"]), 1);
        session.views = vec![Some(sample_view()), None];
        let parsed = Session::parse(&session.serialize());
        assert_eq!(parsed, session);
        assert_eq!(parsed.view(0), Some(sample_view()));
        // 没写视图的那条仍是 `None`，恢复时按默认视图打开。
        assert_eq!(parsed.view(1), None);
        assert_eq!(parsed.view(9), None, "越界下标不 panic");
    }

    #[test]
    fn views_of_old_files_are_absent() {
        // 旧文件只有 `tab=`：视图全是 `None`，不能因为缺字段就丢掉标签。
        let parsed = Session::parse("active=0\ntab=C:/a\ntab=C:/b\n");
        assert_eq!(parsed.paths, paths(&["C:/a", "C:/b"]));
        assert!(parsed.views.iter().all(Option::is_none));
    }

    #[test]
    fn broken_view_lines_are_ignored() {
        // 视图行缺一段 / 有不认识的模式：整条丢弃，标签本身保留。
        let parsed = Session::parse("tab=C:/a\ntabview=details|name\ntab=C:/b\ntabview=weird|name|asc\n");
        assert_eq!(parsed.paths, paths(&["C:/a", "C:/b"]));
        assert!(parsed.views.iter().all(Option::is_none));

        // 没有 `tab` 打头的视图行同样无效。
        let parsed = Session::parse("tabview=details|name|asc\ntab=C:/a\n");
        assert_eq!(parsed.view(0), None);
    }

    #[test]
    fn tab_view_keys_are_stable() {
        assert_eq!(sample_view().key(), "list|size|desc");
        assert_eq!(
            TabView::parse("details|name|asc").map(TabView::key),
            Some("details|name|asc".to_string())
        );
        assert_eq!(TabView::parse("details|name"), None, "少一段");
        assert_eq!(TabView::parse("details|name|asc|none"), None, "多一段");
    }

    #[test]
    fn views_survive_the_window_block_format() {
        let mut window = Session::new(paths(&["C:/a", "C:/b"]), 0);
        window.views = vec![Some(sample_view()), None];
        let text = SessionBook::new(vec![window]).serialize();
        let parsed = SessionBook::parse(&text);
        assert_eq!(parsed.windows.len(), 1);
        assert_eq!(parsed.windows[0].view(0), Some(sample_view()));
    }

    #[test]
    fn malformed_lines_are_ignored() {
        let text = "# comment\nnonsense\nactive=abc\ntab=\ntab=C:/ok\n";
        let session = Session::parse(text);
        assert_eq!(session.paths, paths(&["C:/ok"]));
        assert_eq!(session.active, 0);
    }

    #[test]
    fn empty_session_is_empty_and_has_no_active_path() {
        let session = Session::default();
        assert!(session.is_empty());
        assert_eq!(session.active_path(), None);
        assert!(Session::parse("").is_empty());
    }

    #[test]
    fn paths_with_equals_are_kept_whole() {
        let session = Session::parse("active=0\ntab=C:/a=b\n");
        assert_eq!(session.paths, paths(&["C:/a=b"]));
    }

    #[test]
    fn book_round_trip_keeps_window_order_and_active_tabs() {
        let book = SessionBook::new(vec![
            Session::new(paths(&["C:/a", "C:/b"]), 1),
            Session::new(paths(&["D:/c"]), 0),
        ]);
        let parsed = SessionBook::parse(&book.serialize());
        assert_eq!(parsed, book);
        assert_eq!(parsed.windows[0].active_path(), Some(Path::new("C:/b")));
    }

    #[test]
    fn v1_session_file_is_read_as_a_single_window() {
        let book = SessionBook::parse("# Cabin session v1\nactive=1\ntab=C:/a\ntab=C:/b\n");
        assert_eq!(book.windows.len(), 1);
        assert_eq!(book.windows[0].active, 1);
        assert_eq!(book.windows[0].paths, paths(&["C:/a", "C:/b"]));
    }

    #[test]
    fn empty_windows_are_dropped_and_count_is_capped() {
        let book = SessionBook::new(vec![
            Session::default(),
            Session::new(paths(&["C:/a"]), 0),
            Session::default(),
        ]);
        assert_eq!(book.windows.len(), 1);

        let many: Vec<Session> = (0..MAX_WINDOWS + 3)
            .map(|index| Session::new(paths(&[&format!("C:/{index}")]), 0))
            .collect();
        assert_eq!(SessionBook::new(many).windows.len(), MAX_WINDOWS);
    }

    #[test]
    fn empty_book_round_trips_as_empty() {
        let book = SessionBook::default();
        assert!(book.is_empty());
        assert!(SessionBook::parse(&book.serialize()).is_empty());
    }

    fn placement(x: i32, y: i32, maximized: bool) -> WindowPlacement {
        WindowPlacement {
            x,
            y,
            width: 1280,
            height: 800,
            maximized,
        }
    }

    /// 每个窗口带着自己的位置，读回来不能串到别的窗口上。
    #[test]
    fn book_round_trip_keeps_each_window_placement() {
        let book = SessionBook::new(vec![
            Session::new(paths(&["C:/a"]), 0).with_placement(Some(placement(100, 50, false))),
            Session::new(paths(&["D:/b"]), 0).with_placement(Some(placement(-1200, 40, true))),
            // 没记录过位置的窗口要原样读回 `None`，不能凭空补一个默认矩形。
            Session::new(paths(&["E:/c"]), 0),
        ]);
        let parsed = SessionBook::parse(&book.serialize());
        assert_eq!(parsed, book);
        assert_eq!(parsed.windows[0].placement, Some(placement(100, 50, false)));
        assert_eq!(parsed.windows[1].placement, Some(placement(-1200, 40, true)));
        assert_eq!(parsed.windows[2].placement, None);
    }

    /// v1 文件（`active=` 开头）现在也可能带 `window_*` 行：仍按单个窗口读。
    #[test]
    fn v1_file_with_placement_is_still_a_single_window() {
        let text = "active=0\nwindow_x=10\nwindow_y=20\nwindow_w=1000\nwindow_h=700\nwindow_max=1\ntab=C:/a\n";
        let book = SessionBook::parse(text);
        assert_eq!(book.windows.len(), 1);
        assert_eq!(book.windows[0].paths, paths(&["C:/a"]));
        assert_eq!(
            book.windows[0].placement,
            Some(WindowPlacement {
                x: 10,
                y: 20,
                width: 1000,
                height: 700,
                maximized: true,
            })
        );
    }

    /// 缺字段 / 零尺寸的矩形整体丢弃，不能把半个矩形交给窗口。
    #[test]
    fn incomplete_placement_is_dropped() {
        let partial = SessionBook::parse("window=0\nwindow_x=10\nwindow_y=20\ntab=C:/a\n");
        assert_eq!(partial.windows[0].placement, None);

        let zero = SessionBook::parse(
            "window=0\nwindow_x=0\nwindow_y=0\nwindow_w=0\nwindow_h=800\ntab=C:/a\n",
        );
        assert_eq!(zero.windows[0].placement, None);

        // 手动构造时同样过滤。
        let session = Session::new(paths(&["C:/a"]), 0).with_placement(Some(WindowPlacement {
            width: 0,
            ..placement(0, 0, false)
        }));
        assert_eq!(session.placement, None);
    }

    fn restore_state() -> TabRestore {
        TabRestore::new(
            Some(EntryId::from_path(Path::new("C:/docs/报告.pdf"))),
            12,
            vec![
                EntryId::from_path(Path::new("C:/docs/报告.pdf")),
                EntryId::from_path(Path::new("C:/docs/notes.txt")),
            ],
        )
    }

    /// 锚点与选中项随会话往返，恢复顺序不变。
    #[test]
    fn tab_restore_round_trips_with_the_session() {
        let mut session = Session::new(paths(&["C:/a", "C:/b"]), 1);
        session.restores = vec![Some(restore_state()), None];
        let parsed = Session::parse(&session.serialize());
        assert_eq!(parsed, session);
        assert_eq!(parsed.restore(0), Some(&restore_state()));
        assert_eq!(parsed.restore(1), None);
    }

    /// 锚点失效（条目被删 / 改名）时退化为"找不到"，由调用方回到列表顶部。
    #[test]
    fn a_missing_anchor_degrades_without_pointing_at_another_entry() {
        let restore = restore_state();
        let remaining = [EntryId::from_path(Path::new("C:/docs/notes.txt"))];
        assert_eq!(restore.anchor_index(&remaining), None, "锚点没了就不能落到别人身上");
        // 选区按身份过滤：还在的项照常恢复，消失的项少恢复一个。
        assert_eq!(restore.selection_indices(&remaining), vec![0]);

        let entries = [
            EntryId::from_path(Path::new("C:/docs/notes.txt")),
            EntryId::from_path(Path::new("C:/docs/报告.pdf")),
        ];
        assert_eq!(restore.anchor_index(&entries), Some(1));
        assert_eq!(restore.selection_indices(&entries), vec![1, 0]);
    }

    /// 路径大小写不同仍算同一项（Windows 语义）；其它变体逐字节比较。
    #[test]
    fn anchor_matching_ignores_path_case_but_not_variant() {
        let restore = TabRestore::new(
            Some(EntryId::from_path(Path::new("C:/Docs/Report.PDF"))),
            0,
            Vec::new(),
        );
        let entries = [EntryId::from_path(Path::new("c:/docs/report.pdf"))];
        assert_eq!(restore.anchor_index(&entries), Some(0));
        assert_eq!(restore.anchor_index(&[EntryId::ThisPc]), None);
    }

    /// 损坏 / 不认识的恢复行整条忽略，标签本身照常恢复。
    #[test]
    fn broken_restore_lines_are_ignored() {
        let session = Session::parse(concat!(
            "tab=C:/a\ntabrestore=garbage\ntabview=details|name|asc\n",
            "tab=C:/b\ntabrestore=-\t12\tp:C:/b\n",
        ));
        assert_eq!(session.paths, paths(&["C:/a", "C:/b"]));
        assert_eq!(session.view(0), TabView::parse("details|name|asc"));
        let restore = session.restore(1).expect("第二条恢复记录形状正确");
        assert_eq!(restore.anchor, None);
        assert_eq!(restore.selection, vec![EntryId::from_path(Path::new("C:/b"))]);
        // 第一条的坏记录没有挂到第二条上，也没有凭空补出第三条标签。
        assert_eq!(session.tab_count(), 2);
        assert_eq!(session.restore(0), None);
    }

    /// 选区与锚点都有条数 / 长度上限，避免坏文件把会话撑爆。
    #[test]
    fn restore_records_are_capped() {
        let selection = (0..MAX_RESTORE_SELECTION + 20)
            .map(|index| EntryId::from_path(PathBuf::from(format!("C:/{index}"))))
            .collect();
        let restore = TabRestore::new(None, i32::MAX, selection);
        assert_eq!(restore.selection.len(), MAX_RESTORE_SELECTION);
        assert_eq!(restore.remainder, MAX_RESTORE_REMAINDER);
    }

    /// 主进程继续用 `session.txt`，二次进程按 PID 分文件。
    #[test]
    fn session_file_names_are_scoped_per_process() {
        assert_eq!(session_file_name(true, 1234), "session.txt");
        assert_eq!(session_file_name(false, 1234), "session-1234.txt");
        assert_ne!(
            session_file_name(false, 1),
            session_file_name(false, 2),
            "两个二次进程不能写同一份文件"
        );
        assert_eq!(session_file_pid("session-1234.txt"), Some(1234));
        assert_eq!(session_file_pid("session.txt"), None);
        assert_eq!(session_file_pid("session-abc.txt"), None);
        assert_eq!(session_file_pid("settings.txt"), None);
    }

    /// 主进程把二次进程留下的会话并进来：顺序保留、空块丢掉、超过上限截尾。
    #[test]
    fn merging_process_books_keeps_order_and_drops_empty_windows() {
        let first = SessionBook::new(vec![Session::new(paths(&["C:/a"]), 0)]);
        let second = SessionBook::new(vec![
            Session::default(),
            Session::new(paths(&["D:/b"]), 0),
        ]);
        let merged = SessionBook::merge([first, second]);
        assert_eq!(merged.windows.len(), 2);
        assert_eq!(merged.windows[0].paths, paths(&["C:/a"]));
        assert_eq!(merged.windows[1].paths, paths(&["D:/b"]));

        let many: Vec<SessionBook> = (0..MAX_WINDOWS + 2)
            .map(|index| SessionBook::new(vec![Session::new(paths(&[&format!("C:/{index}")]), 0)]))
            .collect();
        assert_eq!(SessionBook::merge(many).windows.len(), MAX_WINDOWS);
    }

    /// PIDL 十六进制编码往返；`cb` 链不自洽的字节会被挡在核心层。
    #[test]
    fn virtual_locations_round_trip_and_reject_corrupt_pidls() {
        let pidl = vec![4u8, 0, 0xAA, 0xBB, 0, 0];
        let session = Session::from_locations(
            [SessionLocation::Virtual {
                pidl: pidl.clone(),
                fallback: Some(SessionFallback::ThisPc),
            }],
            0,
        );
        let parsed = Session::parse(&session.serialize());
        assert_eq!(parsed, session);
        assert_eq!(
            parsed.locations().next(),
            Some(SessionLocation::Virtual {
                pidl,
                fallback: Some(SessionFallback::ThisPc),
            })
        );

        // 坏十六进制 / 断掉的 cb 链 / 不认识的退回位置：整行忽略，不造标签。
        for line in [
            "tabvirtual=-\tzz",
            "tabvirtual=-\t0400aabb",
            "tabvirtual=nowhere\t0400aabb0000",
            "tabvirtual=-",
        ] {
            let text = format!("active=0\ntab=C:/keep\n{line}\n");
            let parsed = Session::parse(&text);
            assert_eq!(parsed.paths, paths(&["C:/keep"]), "{line} 不能变成标签");
            assert_eq!(parsed.tab_count(), 1);
        }
    }

    /// 虚拟位置的视图与恢复记录挂在它自己身上，不会跑给前一个目录。
    #[test]
    fn virtual_tab_view_and_restore_stay_with_the_virtual_tab() {
        let mut session = Session::from_locations(
            [
                SessionLocation::Path(PathBuf::from("C:/a")),
                SessionLocation::Virtual {
                    pidl: vec![4u8, 0, 1, 2, 0, 0],
                    fallback: None,
                },
            ],
            1,
        );
        session.views[1] = Some(sample_view());
        session.restores = vec![None, Some(TabRestore::new(None, 3, Vec::new()))];
        let parsed = Session::parse(&session.serialize());
        assert_eq!(parsed, session);
        assert_eq!(parsed.view(1), Some(sample_view()));
        assert_eq!(parsed.view(0), None);
        assert_eq!(parsed.restore(1).map(|restore| restore.remainder), Some(3));
        assert_eq!(parsed.restore(0), None);
    }

    /// 旧文件不认识这些新行，读回来仍是原来的标签；新读端也不认识旧文件里的它们。
    #[test]
    fn old_files_without_restore_lines_still_load() {
        let session = Session::parse("active=0\ntab=C:/a\ntabview=details|name|asc\n");
        assert_eq!(session.paths, paths(&["C:/a"]));
        assert!(session.restores.iter().all(Option::is_none));
    }
}

#[test]
fn special_tabs_preserve_window_order_views_and_active_path() {
    use SessionLocation::*;
    let mut session = Session::from_locations([
        ThisPc, Path("C:/a".into()), Gallery, Home, RecycleBin, Path("C:/b".into())
    ], 4);
    session.views[4] = TabView::parse("details|size|asc");
    assert!(session.views[4].is_some());
    assert_eq!(session.active_path(), None);
    assert_eq!(Session::parse(&session.serialize()), session);
    session.active = 5;
    assert_eq!(session.active_path(), Some(std::path::Path::new("C:/b")));
    let book = SessionBook::new(vec![session.clone(), session]);
    assert_eq!(SessionBook::parse(&book.serialize()), book);
}

/// 网络根必须单行自包含：视图与查询同行，后面不能再跟 `tabview` / `tabsearch`。
///
/// 旧读者的 `tabsearch` 会挂到「上一条被认出的位置」上，网络根它不认识，
/// 所以只要那两行另起，就会落到前一个目录标签上（批次 F 决策卡 R5）。
#[test]
fn network_tab_is_written_as_one_self_contained_line() {
    use crate::saved_search::SearchScope;
    use SessionLocation::*;

    let search = SavedSearch {
        query: "报告".into(),
        scope: SearchScope::CurrentFolderOnly,
        root: Some("C:/a".into()),
        show_folders: true,
    };
    let session = Session::from_locations([Path("C:/a".into()), Network, Home], 1)
        .with_views(vec![
            Some(TabView::parse("details|size|asc").expect("视图")),
            Some(TabView::parse("medium|name|desc").expect("视图")),
            None,
        ])
        .with_searches(vec![None, Some(search.clone()), None]);
    let text = session.serialize();

    let network = text
        .lines()
        .find(|line| line.starts_with("tabnetwork="))
        .expect("网络根写成单行");
    assert_eq!(
        network,
        format!("tabnetwork=medium|name|desc\t{}", search.encode())
    );
    // 视图与查询没有另起一行：`tabview` 只剩目录那一条，`tabsearch` 一条都没有。
    assert_eq!(text.matches("tabview=").count(), 1);
    assert!(!text.contains("tabsearch="));
    // 网络根后面紧接下一个标签，没有属于它自己的后续行。
    let index = text
        .lines()
        .position(|line| line == network)
        .expect("行号");
    assert_eq!(text.lines().nth(index + 1), Some("tabhome=1"));
    assert_eq!(Session::parse(&text), session);
}

#[test]
fn network_tab_survives_an_unreadable_view_and_ignores_a_trailing_tabview() {
    let session = Session::parse("active=0\ntabnetwork=garbage\ntabview=details|size|asc\n");
    assert_eq!(
        session.locations().collect::<Vec<_>>(),
        vec![SessionLocation::Network]
    );
    assert_eq!(session.view(0), None);
}

#[test]
fn oversized_network_tab_query_is_dropped_but_the_tab_survives() {
    use crate::saved_search::SearchScope;

    let search = SavedSearch {
        query: "x".repeat(MAX_NETWORK_TAB_LINE),
        scope: SearchScope::AllDrives,
        root: None,
        show_folders: false,
    };
    let session =
        Session::from_locations([SessionLocation::Network], 0).with_searches(vec![Some(search)]);
    let text = session.serialize();
    assert_eq!(text.trim_end(), "active=0\ntabnetwork=-");

    let parsed = Session::parse(&text);
    assert_eq!(
        parsed.locations().collect::<Vec<_>>(),
        vec![SessionLocation::Network]
    );
    assert!(parsed.search(0).is_none());
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use crate::saved_search::SearchScope;

    /// 超长只丢查询、保留视图：写端与读端必须给出同一个结果。
    #[test]
    fn an_oversized_network_query_keeps_the_view() {
        let view = TabView::parse("details|size|asc").expect("视图");
        let search = SavedSearch {
            query: "x".repeat(MAX_NETWORK_TAB_LINE),
            scope: SearchScope::AllDrives,
            root: None,
            show_folders: false,
        };

        // 写端：超长时只写视图。
        assert_eq!(network_tab_line(Some(view), Some(&search)), view.key());

        // 读端：拿到一整行超长的 `视图\t查询` 时也要把视图救回来。
        let long = format!("{}\t{}", view.key(), search.encode());
        assert!(long.len() > MAX_NETWORK_TAB_LINE);
        let (parsed_view, parsed_search) = parse_network_tab(&long);
        assert_eq!(parsed_view, Some(view), "视图不能因为查询太长而丢掉");
        assert!(parsed_search.is_none(), "超长查询按约定丢掉");
    }

    /// 网络根不接受后续的 `tabsearch`：它的查询只认行内字段。
    #[test]
    fn a_trailing_tabsearch_does_not_attach_to_the_network_tab() {
        let search = SavedSearch {
            query: "md".to_string(),
            scope: SearchScope::AllDrives,
            root: None,
            show_folders: false,
        };
        let text = format!(
            "active=0\ntabnetwork=details|size|asc\ntabsearch={}\n",
            search.encode()
        );

        let session = Session::parse(&text);
        assert_eq!(
            session.locations().collect::<Vec<_>>(),
            vec![SessionLocation::Network]
        );
        assert_eq!(session.view(0), TabView::parse("details|size|asc"));
        assert!(session.search(0).is_none(), "行内没写查询就不该凭空多出一条");
    }

    #[test]
    fn queries_follow_tabs_across_windows_and_escape_session_syntax() {
        let search = SavedSearch {
            query: "项目%09\t\r\nwindow=1\ntab=extra".into(),
            scope: SearchScope::AllDrives,
            root: None,
            show_folders: true,
        };
        let first = Session::from_locations([SessionLocation::Home, SessionLocation::ThisPc], 1)
            .with_searches(vec![None, Some(search)]);
        assert_eq!(Session::parse(&first.serialize()), first);
        let second = Session::new(vec!["C:/docs".into()], 0);
        let book = SessionBook::new(vec![first, second]);
        assert_eq!(SessionBook::parse(&book.serialize()), book);
    }

    #[test]
    fn malformed_search_records_do_not_change_other_tabs_or_expand_the_scope() {
        let session = Session::parse(concat!(
            "tabhome=1\ntabspecial=unknown\ntabsearch=drives\t1\t\tx\n",
            "tab=C:/a\ntabsearch=folder\t1\t\tx\n",
            "tab=C:/b\ntabsearch=tree\t0\trelative\tx\n",
            "tabhome=1\ntabsearch=unknown\t0\t\tx\n",
            "tabhome=1\ntabsearch=drives\t0\t\t\n",
        ));
        assert_eq!(session.tab_count(), 5);
        assert!(session.searches.iter().all(Option::is_none));
    }
}
