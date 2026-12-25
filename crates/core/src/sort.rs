//! 排序与自然序比较。
//!
//! Explorer 用的是 `StrCmpLogicalW`：`file2 < file10`、忽略大小写、把连续数字当整数。
//! 用 `Ord for String` 会得到 `file10 < file2`，这是最容易被一眼看出来的"不像原生"。
//!
//! 平台实现由 `cabin-fs-win` 注入（`StrCmpLogicalW`），本模块自带一份等价的纯 Rust 实现，
//! 用作：① 单测基线；② 非 Windows 环境的兜底；③ Shell 排序不可用时的降级。

use std::cmp::Ordering;

use crate::columns::{column_from_key, column_key, column_label, extra_spec, ColumnValueKind};
use crate::entry::Entry;
use crate::folder_kind::FolderKind;
use crate::i18n::tr;
use crate::settings::ColumnId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortKey {
    Name,
    DateModified,
    Type,
    Size,
    DateCreated,
    /// 搜索结果的「路径」列。比较「父目录 → 名称」，同一个目录里等价于按名称排。
    Path,
    /// 系统「标记」属性（多条用 `; ` 连接）。
    Tags,
    /// 系统「作者」属性。
    Authors,
    /// 系统「标题」属性。与「名称」不是一回事：名称是文件名，标题是文档里写的属性。
    Title,
    /// 系统「拍摄日期」（`PKEY_Photo_DateTaken`）。只有图片等带该属性的文件有值。
    DateTaken,
    /// 系统「评级」折算出的星数（0 = 未评级）。
    Rating,
    /// 系统「版权」属性（`PKEY_Copyright`）。
    Copyright,
    /// 系统「艺术家」属性（`PKEY_Music_Artist`）。
    Artist,
    /// 系统「专辑」属性（`PKEY_Music_AlbumTitle`）。
    Album,
    /// 系统「时长」属性（`PKEY_Media_Duration`，100ns 刻度）。
    Duration,
    /// 回收站项的「原位置」（`System.Recycle.DeletedFrom`）。
    OriginalLocation,
    /// 回收站项的「删除日期」（`System.Recycle.DateDeleted`）。
    DateDeleted,
    /// 共享。
    Shared,
    /// 共享对象。
    SharedWith,
    /// 状态。
    Status,
    /// 「访问日期」（`PKEY_DateAccessed`）。取值是枚举顺带带回的最后访问时间，
    /// 虚拟位置没有值（`FileTime::ZERO`，降序时落到最后）。
    DateAccessed,
    /// 「属性」（`System.FileAttributes`）。与属性对话框共用一套文案，
    /// 但比较用的是位掩码本身——原生属性存储里它就是一个数，不是字符串。
    Attributes,
    /// 「备注」（`PKEY_Comment`）。文档/图片里写的说明，多数文件为空。
    Comments,
    /// 「主题」（`PKEY_Subject`）。与「外观主题」设置项无关。
    Subject,
    /// 追加属性列（VIEW-2）。比较落在 `Entry::extras` 上：文本列按展示文本，
    /// 数值列按写入时留存的原始值（见 `columns::ExtraValue`），不按格式化后的字符串。
    Extra(ColumnId),
}

impl SortKey {
    /// 网络发现只为每个设备提供名称和类型。平铺、详细信息与两种菜单共用这些键。
    pub const NETWORK_KEYS: &'static [Self] = &[Self::Name, Self::Type];

    /// 该列的默认方向：日期/大小从大到小才符合直觉，名称从 A 到 Z。
    pub fn default_direction(self) -> SortDirection {
        match self {
            Self::Name
            | Self::Type
            | Self::Path
            | Self::Tags
            | Self::Authors
            | Self::Title
            | Self::Copyright
            | Self::Artist
            | Self::Album
            | Self::Shared
            | Self::SharedWith
            | Self::Status
            | Self::OriginalLocation
            | Self::Attributes
            | Self::Comments
            | Self::Subject => {
                SortDirection::Ascending
            }
            Self::DateModified
            | Self::Size
            | Self::DateCreated
            | Self::DateTaken
            | Self::Rating
            | Self::Duration
            | Self::DateDeleted
            | Self::DateAccessed => {
                SortDirection::Descending
            }
            // 追加属性列：原生点这类属性列首次是升序（页数少→多、ISO 低→高）。
            Self::Extra(_) => SortDirection::Ascending,
        }
    }

    /// 菜单 / 列头里的中文名。与 `key()` 分开：排序菜单和列头必须用同一种写法。
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => tr("名称"),
            Self::DateModified => tr("修改日期"),
            Self::Type => tr("类型"),
            Self::Size => tr("大小"),
            Self::DateCreated => tr("创建日期"),
            Self::Path => tr("路径"),
            Self::Tags => tr("标记"),
            Self::Authors => tr("作者"),
            Self::Title => tr("标题"),
            Self::DateTaken => tr("拍摄日期"),
            Self::Rating => tr("评级"),
            Self::Copyright => tr("版权"),
            Self::Artist => tr("艺术家"),
            Self::Album => tr("专辑"),
            Self::Duration => tr("时长"),
            Self::OriginalLocation => tr("原位置"),
            Self::DateDeleted => tr("删除日期"),
            Self::Shared => tr("共享"),
            Self::SharedWith => tr("共享对象"),
            Self::Status => tr("状态"),
            Self::DateAccessed => tr("访问日期"),
            Self::Attributes => tr("属性"),
            Self::Comments => tr("备注"),
            Self::Subject => tr("主题"),
            // 列头与排序菜单用同一条文案来源：`ColumnId` 的规范标题。
            Self::Extra(column) => tr(column_label(column)),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::DateModified => "date_modified",
            Self::Type => "type",
            Self::Size => "size",
            Self::DateCreated => "date_created",
            Self::Path => "path",
            Self::Tags => "tags",
            Self::Authors => "authors",
            Self::Title => "title",
            Self::DateTaken => "date_taken",
            Self::Rating => "rating",
            Self::Copyright => "copyright",
            Self::Artist => "artist",
            Self::Album => "album",
            Self::Duration => "duration",
            Self::OriginalLocation => "origin",
            Self::DateDeleted => "date_deleted",
            Self::Shared => "shared",
            Self::SharedWith => "shared_with",
            Self::Status => "status",
            Self::DateAccessed => "date_accessed",
            Self::Attributes => "attributes",
            Self::Comments => "comments",
            Self::Subject => "subject",
            // 与列键同名：设置里的排序行与列宽段都用这一份键。
            Self::Extra(column) => column_key(column),
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [
            Self::Name,
            Self::DateModified,
            Self::Type,
            Self::Size,
            Self::DateCreated,
            Self::Path,
            Self::Tags,
            Self::Authors,
            Self::Title,
            Self::DateTaken,
            Self::Rating,
            Self::Copyright,
            Self::Artist,
            Self::Album,
            Self::Duration,
            Self::OriginalLocation,
            Self::DateDeleted,
            Self::Shared,
            Self::SharedWith,
            Self::Status,
            Self::DateAccessed,
            Self::Attributes,
            Self::Comments,
            Self::Subject,
        ]
        .into_iter()
        .find(|sort| sort.key() == key)
        .or_else(|| {
            // 追加属性列（VIEW-2）的键与上面 24 个键不重叠，可以单独查列表；
            // 列键里还包含「名称」等已在上面的项，用 `extra_spec` 挡掉。
            column_from_key(key)
                .filter(|column| extra_spec(*column).is_some())
                .map(Self::Extra)
        })
    }

    /// 分组与排序共享属性，但普通目录的分组首层只列前四项。
    pub fn group_keys(kind: FolderKind) -> &'static [Self] {
        let keys = Self::menu_keys(kind);
        if kind == FolderKind::RecycleBin { keys } else { &keys[..4] }
    }

    /// 这个键是否依赖 Shell 属性回填（决定要不要跑属性扫描）。
    ///
    /// 目录枚举本身就能拿到名称 / 时间 / 大小 / 类型 / 属性位掩码 / 云状态；
    /// 其余（含追加属性列）都要读属性存储。`ui` 的 `scan_needed` 用它判断
    /// 「列没显示但按属性排 / 分组」的情况，否则排序看起来没生效。
    pub fn needs_properties(self) -> bool {
        !matches!(
            self,
            Self::Name
                | Self::Type
                | Self::Size
                | Self::Path
                | Self::DateModified
                | Self::DateCreated
                | Self::DateAccessed
                | Self::Attributes
                | Self::Status
        )
    }

    /// 只提供已有数据源的属性。回收站的原生五项均已在首层。
    ///
    /// 追加属性列（VIEW-2）排在最后：属性值由同一趟属性扫描读回，排序与分组都能用。
    /// 回收站不给这些列：那里的条目没有照片 / 音频 / 文档属性，列出来只会是一串空组。
    pub fn more_keys(kind: FolderKind, grouping: bool) -> &'static [Self] {
        const MORE: &[SortKey] = &[
            SortKey::DateCreated, SortKey::Authors, SortKey::Tags, SortKey::Title,
            SortKey::Path, SortKey::DateTaken, SortKey::Rating, SortKey::Copyright,
            SortKey::Artist, SortKey::Album, SortKey::Duration,
            SortKey::Shared, SortKey::SharedWith, SortKey::Status,
            SortKey::Extra(ColumnId::Dimensions),
            SortKey::Extra(ColumnId::CameraModel),
            SortKey::Extra(ColumnId::CameraMaker),
            SortKey::Extra(ColumnId::IsoSpeed),
            SortKey::Extra(ColumnId::ExposureTime),
            SortKey::Extra(ColumnId::FocalLength),
            SortKey::Extra(ColumnId::PageCount),
            SortKey::Extra(ColumnId::WordCount),
            SortKey::Extra(ColumnId::FileVersion),
            SortKey::Extra(ColumnId::ProductVersion),
            SortKey::Extra(ColumnId::AlbumArtist),
            SortKey::Extra(ColumnId::Genre),
            SortKey::Extra(ColumnId::TrackNumber),
            SortKey::Extra(ColumnId::Bitrate),
            SortKey::Extra(ColumnId::SampleRate),
        ];
        if kind == FolderKind::RecycleBin { &[] } else if grouping { MORE } else { &MORE[4..] }
    }

    /// 当前位置「排序方式」菜单该列哪些键，按原生顺序。
    ///
    /// 回收站没有「修改日期 / 创建日期」这类键：原生只给名称、原位置、删除日期、类型、大小。
    pub fn menu_keys(kind: FolderKind) -> &'static [SortKey] {
        /// 普通目录：与 Win10 实测一致。
        const STANDARD: [SortKey; 8] = [
            SortKey::Name,
            SortKey::DateModified,
            SortKey::Type,
            SortKey::Size,
            SortKey::DateCreated,
            SortKey::Authors,
            SortKey::Tags,
            SortKey::Title,
        ];
        /// 回收站：按原位置 / 删除日期排序，修改日期不在原生菜单里。
        const RECYCLE_BIN: [SortKey; 5] = [
            SortKey::Name,
            SortKey::OriginalLocation,
            SortKey::DateDeleted,
            SortKey::Type,
            SortKey::Size,
        ];
        if kind == FolderKind::RecycleBin {
            &RECYCLE_BIN
        } else {
            &STANDARD
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SortDirection {
    Ascending,
    Descending,
}

impl SortDirection {
    pub fn flip(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Ascending => "asc",
            Self::Descending => "desc",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "asc" => Some(Self::Ascending),
            "desc" => Some(Self::Descending),
            _ => None,
        }
    }
}

/// 文件夹与文件在列表里的相对位置（Files 的 `SortFilesFirst` / `SortFilesAndFoldersTogether`）。
///
/// 三档都**不受主键方向影响**：降序时文件夹仍整组排在顶部或底部，不会散开。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FolderOrder {
    /// Explorer 默认：文件夹整组排在文件前面。
    #[default]
    FoldersFirst,
    /// 文件整组排在文件夹前面（Files 的「文件优先」）。
    FilesFirst,
    /// 文件与文件夹混在一起按主键排序（原生「文件夹优先」关掉时）。
    Mixed,
}

impl FolderOrder {
    pub const ALL: [Self; 3] = [Self::FoldersFirst, Self::FilesFirst, Self::Mixed];

    pub fn label(self) -> &'static str {
        match self {
            Self::FoldersFirst => tr("文件夹优先"),
            Self::FilesFirst => tr("文件优先"),
            Self::Mixed => tr("混合排列"),
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::FoldersFirst => "folders",
            Self::FilesFirst => "files",
            Self::Mixed => "mixed",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "folders" | "folders_first" => Some(Self::FoldersFirst),
            "files" | "files_first" => Some(Self::FilesFirst),
            "mixed" | "together" => Some(Self::Mixed),
            _ => None,
        }
    }
}

/// 一次排序的完整描述。标签页各自持有一份。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SortSpec {
    pub key: SortKey,
    pub direction: SortDirection,
    /// 文件夹与文件的相对位置，**不受方向影响**（降序时文件夹仍在顶部或底部）。
    pub folder_order: FolderOrder,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            key: SortKey::Name,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::default(),
        }
    }
}

impl SortSpec {
    /// 点同一列：翻转方向；点别的列：切过去并用该列的默认方向。
    pub fn toggle(&mut self, key: SortKey) {
        if self.key == key {
            self.direction = self.direction.flip();
        } else {
            self.key = key;
            self.direction = key.default_direction();
        }
    }
}

/// 名称比较器。平台注入 `StrCmpLogicalW`，测试注入纯 Rust 版本。
pub trait NameOrder: Send + Sync {
    fn compare(&self, a: &str, b: &str) -> Ordering;
}

/// 主机名中的数字是标识的一部分，按字面顺序排列（23 在 2F 之前）。
#[derive(Clone, Copy, Debug, Default)]
pub struct NetworkNameOrder;

impl NameOrder for NetworkNameOrder {
    fn compare(&self, a: &str, b: &str) -> Ordering {
        a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
    }
}

/// 纯 Rust 的自然序比较，语义对齐 `StrCmpLogicalW`。
#[derive(Clone, Copy, Debug, Default)]
pub struct NaturalOrder;

impl NameOrder for NaturalOrder {
    fn compare(&self, a: &str, b: &str) -> Ordering {
        compare_natural(a, b)
    }
}

/// 自然序：逐字符比较，连续 ASCII 数字段按整数比，其余比较不区分大小写。
///
/// 不完全等于 `StrCmpLogicalW` 的两处细节（已记录、不影响观感）：
/// ① 中文按 `char`（码点）比较，`StrCmpLogicalW` 按 UTF-16 码元；基本多文种平面上的常用汉字一致，
///    扩展区（代理对）可能不同；
/// ② 全角数字按普通字符比较，`StrCmpLogicalW` 会折叠成全角/半角同等对待。
pub fn compare_natural(a: &str, b: &str) -> Ordering {
    // 原地按字节下标走 UTF-8，不为每次比较分配两份 `Vec<char>`：目录名排序是
    // `n log n` 次比较，之前的 `chars().collect()` 让 10k 项的名称排序多出约
    // 一半耗时。
    let (mut i, mut j) = (0, 0);
    let left_bytes = a.as_bytes();
    let right_bytes = b.as_bytes();

    while i < a.len() && j < b.len() {
        // 两个下标都落在字符边界上（只在比较完整个字符后前进）。
        let lc = a[i..].chars().next().expect("下标在字符边界");
        let rc = b[j..].chars().next().expect("下标在字符边界");

        if lc.is_ascii_digit() && rc.is_ascii_digit() {
            // 取整段数字。ASCII 数字是单字节，字节下标与字符下标同步。
            let l_start = i;
            let mut l_end = i;
            while l_end < left_bytes.len() && left_bytes[l_end].is_ascii_digit() {
                l_end += 1;
            }
            let r_start = j;
            let mut r_end = j;
            while r_end < right_bytes.len() && right_bytes[r_end].is_ascii_digit() {
                r_end += 1;
            }
            let l_digits = &a[l_start..l_end];
            let r_digits = &b[r_start..r_end];

            // 去掉前导 0 再按"位数 → 字典序"比较，等价于按数值比但不做溢出风险的解析。
            let l_trim = trim_zeros(l_digits);
            let r_trim = trim_zeros(r_digits);
            let ord = l_trim
                .len()
                .cmp(&r_trim.len())
                .then_with(|| l_trim.cmp(r_trim));
            if ord != Ordering::Equal {
                return ord;
            }
            // 数值相同（"2" vs "02"）：位数多的排后，与 Explorer 一致
            let ord = l_digits.len().cmp(&r_digits.len());
            if ord != Ordering::Equal {
                return ord;
            }
            i = l_end;
            j = r_end;
            continue;
        }

        let ord = fold(lc).cmp(&fold(rc));
        if ord != Ordering::Equal {
            return ord;
        }
        i += lc.len_utf8();
        j += rc.len_utf8();
    }

    // 前缀短者在前（按字符数，与逐字符迭代的旧实现一致）。
    a[i..].chars().count().cmp(&b[j..].chars().count())
}

/// 去掉 ASCII 数字串的前导 0，至少保留一位（`"000"` 保留最后一个 `0`）。
fn trim_zeros(digits: &str) -> &str {
    let bytes = digits.as_bytes();
    let mut start = 0;
    while start + 1 < bytes.len() && bytes[start] == b'0' {
        start += 1;
    }
    &digits[start..]
}

/// 大小写折叠。只处理 ASCII + 常见拉丁，够用且不分配。
fn fold(c: char) -> char {
    if c.is_ascii_uppercase() {
        c.to_ascii_lowercase()
    } else {
        c
    }
}

/// 比较两个条目的父目录。
///
/// 逐段用自然序比较：路径分隔符不参与比较，数字目录名仍然按数值排（`v2 < v10`）。
/// 非本地项（虚拟位置 / 无路径）当作空路径，排在本地项之前，再由名称兜底决定顺序。
fn compare_parent_paths(a: &Entry, b: &Entry, names: &dyn NameOrder) -> Ordering {
    let (Some(left), Some(right)) = (a.parent.as_path(), b.parent.as_path()) else {
        return match (a.parent.as_path().is_some(), b.parent.as_path().is_some()) {
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            _ => Ordering::Equal,
        };
    };
    let mut left = left.components();
    let mut right = right.components();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(l), Some(r)) => {
                // `to_string_lossy` 对合法 UTF-8 不分配；Windows 路径基本都是。
                let ord = names.compare(
                    &l.as_os_str().to_string_lossy(),
                    &r.as_os_str().to_string_lossy(),
                );
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// 比较一条追加属性列。
///
/// 文本列（相机型号 / 版本 / 流派…）按展示文本走自然序——与其它文本列同一口径；
/// 数值列（页数 / ISO / 比特率…）按 `ExtraValue::order` 比原始值，不拿格式化后的
/// 字符串比大小（否则 `"9"` 会排在 `"10"` 后面，`1/125 秒` 也会排到 `1/60 秒` 之后）。
/// 缺项与其它属性列一致：当空值处理，升序最前。
fn compare_extra(a: &Entry, b: &Entry, column: ColumnId, names: &dyn NameOrder) -> Ordering {
    let left = a.extra_value(column);
    let right = b.extra_value(column);
    if extra_spec(column).map(|spec| spec.kind) == Some(ColumnValueKind::Text) {
        return names.compare(
            left.map_or("", |value| value.text.as_ref()),
            right.map_or("", |value| value.text.as_ref()),
        );
    }
    left.map_or((0, 0), |value| value.order)
        .cmp(&right.map_or((0, 0), |value| value.order))
}

/// 就地排序。
///
/// 三档比较，顺序不能颠倒：
/// ① 文件夹与文件的相对位置（[`FolderOrder`]，不受方向影响）；② 主键；③ 名称兜底保证结果稳定（否则同尺寸文件每次刷新顺序都变）。
///
/// 单独暴露成函数是为了让搜索结果做增量归并时复用同一份比较逻辑。
pub fn compare_entries(a: &Entry, b: &Entry, spec: &SortSpec, names: &dyn NameOrder) -> Ordering {
    let direction = spec.direction;
    {
        match spec.folder_order {
            FolderOrder::FoldersFirst => match (a.is_dir, b.is_dir) {
                (true, false) => return Ordering::Less,
                (false, true) => return Ordering::Greater,
                _ => {}
            },
            FolderOrder::FilesFirst => match (a.is_dir, b.is_dir) {
                (true, false) => return Ordering::Greater,
                (false, true) => return Ordering::Less,
                _ => {}
            },
            FolderOrder::Mixed => {}
        }

        let primary = match spec.key {
            SortKey::Name => names.compare(a.name(), b.name()),
            SortKey::DateModified => a.mtime.cmp(&b.mtime),
            SortKey::DateCreated => a.ctime.cmp(&b.ctime),
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Type => names
                .compare(
                    a.shell_type.as_deref().or(a.icon_key.network_category.as_deref()).or(a.extension()).unwrap_or(""),
                    b.shell_type.as_deref().or(b.icon_key.network_category.as_deref()).or(b.extension()).unwrap_or(""),
                ),
            // 路径列：先比父目录，再比名称——两个键都要参与方向翻转，否则同一目录里
            // 降序只翻了「父目录」这个恒等键，名称仍是升序（用户看到的是"点了没反应"）。
            SortKey::Path => compare_parent_paths(a, b, names)
                .then_with(|| names.compare(a.name(), b.name())),
            // 属性列还没读到时按空串参与比较：排在最前（升序），读到后由回填触发重排。
            SortKey::Tags => names.compare(
                a.tags.as_deref().unwrap_or(""),
                b.tags.as_deref().unwrap_or(""),
            ),
            SortKey::Authors => names.compare(
                a.authors.as_deref().unwrap_or(""),
                b.authors.as_deref().unwrap_or(""),
            ),
            SortKey::Title => names.compare(
                a.title.as_deref().unwrap_or(""),
                b.title.as_deref().unwrap_or(""),
            ),
            // 没有拍摄日期（目录枚举或普通文档）按 `FileTime::ZERO` 参与比较，落到最早。
            SortKey::DateTaken => a.date_taken.cmp(&b.date_taken),
            // 未评级是 0：降序时落到最后（原生也是高星在前）。
            SortKey::Rating => a.rating.cmp(&b.rating),
            SortKey::Copyright => names.compare(
                a.copyright.as_deref().unwrap_or(""),
                b.copyright.as_deref().unwrap_or(""),
            ),
            SortKey::Artist => names.compare(
                a.artist.as_deref().unwrap_or(""),
                b.artist.as_deref().unwrap_or(""),
            ),
            SortKey::Album => names.compare(
                a.album.as_deref().unwrap_or(""),
                b.album.as_deref().unwrap_or(""),
            ),
            // 没有时长按 0 参与比较，降序时落到最后。
            SortKey::Duration => a.duration.cmp(&b.duration),
            // 回收站属性与其它文本列一样按展示文本比较；没读到时按空串。
            SortKey::OriginalLocation => names.compare(
                a.original_location.as_deref().unwrap_or(""),
                b.original_location.as_deref().unwrap_or(""),
            ),
            SortKey::DateDeleted => a.date_deleted.cmp(&b.date_deleted),
            // 没有访问时间（虚拟位置、索引缺列）按 `ZERO` 参与比较，落到最早。
            SortKey::DateAccessed => a.atime.cmp(&b.atime),
            // 属性在系统属性存储里就是 `FILE_ATTRIBUTE_*` 位掩码，原生按这个数排；
            // 这里也位对位比较，不拼文案（拼文案会给每次比较分配两个字符串）。
            SortKey::Attributes => a.attrs.0.cmp(&b.attrs.0),
            SortKey::Comments => names.compare(
                a.comments.as_deref().unwrap_or(""),
                b.comments.as_deref().unwrap_or(""),
            ),
            SortKey::Subject => names.compare(
                a.subject.as_deref().unwrap_or(""),
                b.subject.as_deref().unwrap_or(""),
            ),
            SortKey::Shared => names.compare(
                a.sharing.status.unwrap_or(""),
                b.sharing.status.unwrap_or(""),
            ),
            SortKey::SharedWith => names.compare(
                a.sharing.shared_with.as_deref().unwrap_or(""),
                b.sharing.shared_with.as_deref().unwrap_or(""),
            ),
            SortKey::Status => a.cloud.cmp(&b.cloud),
            // 追加属性列：文本列按展示文本，数值列按原始值，还没读到按空值（升序最前）。
            SortKey::Extra(column) => compare_extra(a, b, column, names),
        };

        let primary = match direction {
            SortDirection::Ascending => primary,
            SortDirection::Descending => primary.reverse(),
        };

        if primary != Ordering::Equal {
            return primary;
        }
        // 同主键时名称升序兜底，**不跟随方向翻转**——保证刷新前后顺序稳定。
        names.compare(a.name(), b.name())
    }
}

/// 按当前排序设置排序一段条目（稳定兜底见 [`compare_entries`]）。
pub fn sort_entries<E: AsRef<Entry>>(entries: &mut [E], spec: &SortSpec, names: &dyn NameOrder) {
    entries.sort_by(|a, b| compare_entries(a.as_ref(), b.as_ref(), spec, names));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{Entry, FileAttrs, FileTime};
    use crate::id::EntryId;
    use std::path::Path;
    use std::sync::Arc;

    fn entry(name: &str, is_dir: bool, size: u64, mtime: i64) -> Entry {
        let attrs = if is_dir {
            FileAttrs(FileAttrs::DIRECTORY.0)
        } else {
            FileAttrs::default()
        };
        let mut e = Entry::new(
            EntryId::from_path(Path::new(name)),
            name,
            Arc::new(EntryId::from_path(Path::new("C:/"))),
            attrs,
        );
        e.size = size;
        e.mtime = FileTime(mtime);
        e
    }

    fn names(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|e| e.name()).collect()
    }

    #[test]
    fn numbers_compare_as_integers() {
        assert_eq!(compare_natural("file2", "file10"), Ordering::Less);
        assert_eq!(compare_natural("file10", "file9"), Ordering::Greater);
        assert_eq!(compare_natural("2", "10"), Ordering::Less);
        assert_eq!(compare_natural("a1b2", "a1b10"), Ordering::Less);
    }

    #[test]
    fn case_is_folded() {
        assert_eq!(compare_natural("abc", "ABC"), Ordering::Equal);
        assert_eq!(compare_natural("Apple", "banana"), Ordering::Less);
    }

    #[test]
    fn leading_zeros_tie_break_by_length() {
        // 与 Explorer 一致：数值相等时位数少的在前
        assert_eq!(compare_natural("a2", "a02"), Ordering::Less);
    }

    #[test]
    fn prefix_sorts_first() {
        assert_eq!(compare_natural("file", "file1"), Ordering::Less);
    }

    #[test]
    fn folders_stay_on_top_in_descending_sort() {
        let mut entries = vec![
            entry("z.txt", false, 10, 1),
            entry("a_folder", true, 0, 2),
            entry("m.bin", false, 30, 3),
        ];
        let spec = SortSpec {
            key: SortKey::Size,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::FoldersFirst,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["a_folder", "m.bin", "z.txt"]);
    }

    #[test]
    fn files_can_come_before_folders_without_following_direction() {
        let mut entries = vec![
            entry("z.txt", false, 10, 1),
            entry("a_folder", true, 0, 2),
            entry("m.bin", false, 30, 3),
        ];
        let spec = SortSpec {
            key: SortKey::Name,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::FilesFirst,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        // 名称降序：z / m / a；文件整组在前，文件夹落到最后（方向不把文件夹翻回顶部）。
        assert_eq!(names(&entries), vec!["z.txt", "m.bin", "a_folder"]);
    }

    #[test]
    fn mixed_order_lets_files_and_folders_interleave_by_primary_key() {
        let mut entries = vec![
            entry("c_folder", true, 0, 0),
            entry("a.txt", false, 10, 0),
            entry("b_folder", true, 0, 0),
            entry("d.txt", false, 20, 0),
        ];
        let spec = SortSpec {
            key: SortKey::Name,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["a.txt", "b_folder", "c_folder", "d.txt"]);
    }

    #[test]
    fn folder_order_keys_round_trip() {
        for order in FolderOrder::ALL {
            assert_eq!(FolderOrder::from_key(order.key()), Some(order));
        }
        assert_eq!(FolderOrder::default(), FolderOrder::FoldersFirst);
        assert_eq!(FolderOrder::from_key("nope"), None);
    }

    #[test]
    fn name_sort_is_natural() {
        let mut entries = vec![
            entry("file10", false, 0, 0),
            entry("file2", false, 0, 0),
            entry("file1", false, 0, 0),
        ];
        sort_entries(&mut entries, &SortSpec::default(), &NaturalOrder);
        assert_eq!(names(&entries), vec!["file1", "file2", "file10"]);
    }

    #[test]
    fn equal_keys_fall_back_to_stable_name_order() {
        let mut entries = vec![
            entry("b", false, 5, 0),
            entry("a", false, 5, 0),
        ];
        let spec = SortSpec {
            key: SortKey::Size,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::FoldersFirst,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["a", "b"]);
    }

    #[test]
    fn toggling_same_key_flips_direction() {
        let mut spec = SortSpec::default();
        assert_eq!(spec.direction, SortDirection::Ascending);
        spec.toggle(SortKey::Name);
        assert_eq!(spec.direction, SortDirection::Descending);
        spec.toggle(SortKey::Size);
        assert_eq!(spec.key, SortKey::Size);
        assert_eq!(spec.direction, SortDirection::Descending);
    }

    fn entry_in(parent: &str, name: &str, size: u64) -> Entry {
        Entry::new(
            EntryId::from_path(Path::new(parent).join(name).as_path()),
            name,
            Arc::new(EntryId::from_path(Path::new(parent))),
            FileAttrs::default(),
        )
        .with_size(size)
    }

    /// 搜索结果跨目录：路径列按「父目录 → 名称」排，父目录自身也走自然序。
    #[test]
    fn path_sort_groups_by_parent_then_name() {
        let mut entries = vec![
            entry_in("C:/work/v10", "b.txt", 0),
            entry_in("C:/work/v2", "z.txt", 0),
            entry_in("C:/work/v2", "a.txt", 0),
            entry_in("C:/work/v10", "a.txt", 0),
        ];
        let spec = SortSpec {
            key: SortKey::Path,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::FoldersFirst,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        let pairs: Vec<(&str, &str)> = entries
            .iter()
            .map(|entry| {
                (
                    entry.parent.as_path().unwrap().to_str().unwrap(),
                    entry.name(),
                )
            })
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("C:/work/v2", "a.txt"),
                ("C:/work/v2", "z.txt"),
                ("C:/work/v10", "a.txt"),
                ("C:/work/v10", "b.txt"),
            ]
        );
    }

    /// 同一目录里所有条目的父路径相同，降序必须连名称一起翻——否则点两次方向箭头看不出变化。
    #[test]
    fn path_sort_descending_reverses_names_inside_one_directory() {
        let mut entries = vec![
            entry_in("C:/work", "a.txt", 0),
            entry_in("C:/work", "c.txt", 0),
            entry_in("C:/work", "b.txt", 0),
        ];
        let spec = SortSpec {
            key: SortKey::Path,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::FoldersFirst,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["c.txt", "b.txt", "a.txt"]);
    }

    /// 「排序方式」菜单按位置取键：普通目录八项，回收站五项且不含修改日期。
    #[test]
    fn sort_menu_keys_follow_the_location() {
        use crate::folder_kind::FolderKind;

        assert_eq!(
            SortKey::menu_keys(FolderKind::Files),
            &[
                SortKey::Name,
                SortKey::DateModified,
                SortKey::Type,
                SortKey::Size,
                SortKey::DateCreated,
                SortKey::Authors,
                SortKey::Tags,
                SortKey::Title,
            ]
        );
        assert_eq!(
            SortKey::menu_keys(FolderKind::RecycleBin),
            &[
                SortKey::Name,
                SortKey::OriginalLocation,
                SortKey::DateDeleted,
                SortKey::Type,
                SortKey::Size,
            ]
        );
        // 菜单文案与列头共用同一种写法。
        assert_eq!(SortKey::OriginalLocation.label(), "原位置");
        assert_eq!(SortKey::DateDeleted.label(), "删除日期");
    }

    #[test]
    fn path_sort_key_round_trips() {
        assert_eq!(SortKey::from_key("path"), Some(SortKey::Path));
        assert_eq!(SortKey::Path.default_direction(), SortDirection::Ascending);
    }

    /// 标记 / 作者列按展示文本的自然序排；未读到的空值排在最前（升序）。
    #[test]
    fn property_sort_uses_display_text_and_puts_empty_first() {
        let mut entries = vec![
            entry("b.txt", false, 0, 0),
            entry("a.txt", false, 0, 0),
            entry("c.txt", false, 0, 0),
        ];
        entries[0].tags = Some(Arc::from("演示"));
        entries[1].tags = Some(Arc::from("报告"));
        let spec = SortSpec {
            key: SortKey::Tags,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["c.txt", "a.txt", "b.txt"]);

        entries[1].authors = Some(Arc::from("张三"));
        entries[2].authors = Some(Arc::from("李四"));
        let spec = SortSpec {
            key: SortKey::Authors,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        // 降序把有作者的排到前面，空作者落到最后；作者相同再按名称兜底。
        assert_eq!(names(&entries), vec!["b.txt", "a.txt", "c.txt"]);

        // 标题写在 b / c 两项上，顺序与名称相反，才能证明比较用的是标题而不是名称。
        entries[0].title = Some(Arc::from("甲"));
        entries[2].title = Some(Arc::from("乙"));
        let spec = SortSpec {
            key: SortKey::Title,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        // 空标题在最前，其余按标题文本排。
        assert_eq!(names(&entries), vec!["a.txt", "c.txt", "b.txt"]);
        assert_eq!(SortKey::from_key("tags"), Some(SortKey::Tags));
        assert_eq!(SortKey::from_key("authors"), Some(SortKey::Authors));
        assert_eq!(SortKey::from_key("title"), Some(SortKey::Title));
    }

    /// 拍摄日期按原始 FILETIME 比较；没有该属性的文件是 `ZERO`，升序排在最前。
    #[test]
    fn date_taken_sorts_by_raw_file_time_and_puts_missing_first() {
        let mut entries = vec![
            entry("b.txt", false, 0, 0),
            entry("a.txt", false, 0, 0),
            entry("c.txt", false, 0, 0),
        ];
        entries[0].date_taken = FileTime(200);
        entries[2].date_taken = FileTime(100);
        let spec = SortSpec {
            key: SortKey::DateTaken,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["a.txt", "c.txt", "b.txt"]);
        assert_eq!(SortKey::from_key("date_taken"), Some(SortKey::DateTaken));
        assert_eq!(
            SortKey::DateTaken.default_direction(),
            SortDirection::Descending
        );
    }

    /// 版权 / 艺术家 / 专辑按各自文本排，时长按 100ns 刻度排。
    #[test]
    fn cloud_and_sharing_sorts_use_independent_values() {
        use crate::entry::CloudState;
        let mut entries = vec![
            entry("a", false, 0, 0),
            entry("b", false, 0, 0),
            entry("c", false, 0, 0),
        ];
        entries[0].cloud = Some(CloudState::Pinned);
        entries[1].cloud = Some(CloudState::OnlineOnly);
        entries[0].sharing.status = Some("已共享");
        entries[1].sharing.shared_with = Some(Arc::from("team10"));
        entries[2].sharing.shared_with = Some(Arc::from("team2"));
        for (key, expected) in [
            (SortKey::Shared, ["b", "c", "a"]),
            (SortKey::SharedWith, ["a", "c", "b"]),
            (SortKey::Status, ["c", "b", "a"]),
        ] {
            let spec = SortSpec { key, direction: SortDirection::Ascending, folder_order: FolderOrder::Mixed };
            sort_entries(&mut entries, &spec, &NaturalOrder);
            assert_eq!(names(&entries), expected);
        }
    }

    #[test]
    fn text_and_duration_property_columns_use_their_own_values() {
        let mut entries = vec![
            entry("b.mp3", false, 0, 0),
            entry("a.mp3", false, 0, 0),
            entry("docs.txt", false, 0, 0),
        ];
        entries[0].artist = Some(Arc::from("周杰伦"));
        entries[1].artist = Some(Arc::from("Adele"));
        entries[0].album = Some(Arc::from("叶惠美"));
        entries[0].copyright = Some(Arc::from("(C) 2024"));
        entries[0].duration = 200_000_000; // 20 秒
        entries[1].duration = 100_000_000; // 10 秒

        let spec = |key| SortSpec {
            key,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec(SortKey::Artist), &NaturalOrder);
        assert_eq!(names(&entries), vec!["docs.txt", "a.mp3", "b.mp3"]);
        sort_entries(&mut entries, &spec(SortKey::Album), &NaturalOrder);
        // 只有 b 有专辑：升序时空值在前，b 落到最后。
        assert_eq!(names(&entries).last(), Some(&"b.mp3"));
        sort_entries(&mut entries, &spec(SortKey::Copyright), &NaturalOrder);
        assert_eq!(names(&entries).last(), Some(&"b.mp3"));

        // 时长降序：20 秒在前、10 秒其次、没有时长的最后。
        let mut spec = spec(SortKey::Duration);
        spec.direction = SortDirection::Descending;
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["b.mp3", "a.mp3", "docs.txt"]);

        for key in ["copyright", "artist", "album", "duration"] {
            assert!(SortKey::from_key(key).is_some(), "{key} 应当能读回");
        }
    }

    /// 评级按星数比较；未评级是 0，降序时落到最后。
    #[test]
    fn rating_sorts_by_stars_and_puts_unrated_last() {
        let mut entries = vec![
            entry("a.txt", false, 0, 0),
            entry("b.txt", false, 0, 0),
            entry("c.txt", false, 0, 0),
        ];
        entries[0].rating = 2;
        entries[2].rating = 5;
        let spec = SortSpec {
            key: SortKey::Rating,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["c.txt", "a.txt", "b.txt"]);
        assert_eq!(SortKey::from_key("rating"), Some(SortKey::Rating));
        assert_eq!(
            SortKey::Rating.default_direction(),
            SortDirection::Descending
        );
    }

    /// 回收站列：原位置按展示文本的自然序，删除日期按 FILETIME；
    /// 没有删除日期的项落到最早（降序时最后）。
    #[test]
    fn recycle_columns_sort_by_origin_text_and_deleted_time() {
        let mut entries = vec![
            entry("b.txt", false, 0, 0),
            entry("a.txt", false, 0, 0),
            entry("c.txt", false, 0, 0),
        ];
        entries[0].original_location = Some(Arc::from(r"D:\旧资料\b.txt"));
        entries[1].original_location = Some(Arc::from(r"C:\工作\a.txt"));
        let spec = |key| SortSpec {
            key,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec(SortKey::OriginalLocation), &NaturalOrder);
        assert_eq!(names(&entries), vec!["c.txt", "a.txt", "b.txt"]);

        // 上一轮排序后顺序是 c / a / b：给 c 与 b 填删除时间，a 保持零值。
        entries[0].date_deleted = FileTime(300);
        entries[2].date_deleted = FileTime(200);
        let mut spec = spec(SortKey::DateDeleted);
        spec.direction = SortDirection::Descending;
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["c.txt", "b.txt", "a.txt"]);
        assert_eq!(SortKey::from_key("origin"), Some(SortKey::OriginalLocation));
        assert_eq!(
            SortKey::from_key("date_deleted"),
            Some(SortKey::DateDeleted)
        );
        assert_eq!(
            SortKey::DateDeleted.default_direction(),
            SortDirection::Descending
        );
        assert_eq!(
            SortKey::OriginalLocation.default_direction(),
            SortDirection::Ascending
        );
    }

    /// 访问日期按 `atime` 比较，不是修改时间；两列可以指向完全不同的时刻。
    #[test]
    fn access_date_sorts_by_atime_not_mtime() {
        let mut entries = vec![
            entry("recent.txt", false, 0, 900).with_atime(FileTime(900)),
            entry("old.txt", false, 0, 900).with_atime(FileTime(100)),
        ];
        let spec = SortSpec {
            key: SortKey::DateAccessed,
            direction: SortDirection::Descending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["recent.txt", "old.txt"]);
        assert_eq!(
            SortKey::from_key("date_accessed"),
            Some(SortKey::DateAccessed)
        );
        assert_eq!(
            SortKey::DateAccessed.default_direction(),
            SortDirection::Descending
        );
    }

    /// 创建日期排序必须用创建时间，而不是修改时间：老文件被复制到新目录后
    /// 修改时间会变成"刚刚"，创建时间才是硬链接 / 复制之后仍不动的那个。
    #[test]
    fn created_date_sorts_by_ctime_not_mtime() {
        let mut entries = vec![
            entry("copied.txt", false, 1, 900).with_ctime(FileTime(999)),
            entry("original.txt", false, 1, 100).with_ctime(FileTime(100)),
        ];
        let spec = SortSpec {
            key: SortKey::DateCreated,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(&mut entries, &spec, &NaturalOrder);
        assert_eq!(names(&entries), vec!["original.txt", "copied.txt"]);
    }

    /// VIEW-2 残余：追加属性列有排序键、能持久化，且数值列按原始值比较。
    ///
    /// 文本比较会把页数 9 排到 10 之后、把曝光 1/125 秒排到 1/60 秒之后——
    /// 这两条正是「按展示文本排序」会出错的地方。
    #[test]
    fn extra_columns_sort_by_raw_values_and_round_trip_their_keys() {
        use crate::columns::{ColumnValue, ExtraValue, EXTRA_COLUMNS};
        use crate::settings::ColumnId;

        let mut entries = vec![
            entry("a.jpg", false, 0, 0),
            entry("b.jpg", false, 0, 0),
            entry("c.jpg", false, 0, 0),
        ];
        entries[0].extras = vec![(
            ColumnId::PageCount,
            ExtraValue::from_value(ColumnValueKind::Number, ColumnValue::Number(9)),
        )];
        entries[1].extras = vec![(
            ColumnId::PageCount,
            ExtraValue::from_value(ColumnValueKind::Number, ColumnValue::Number(10)),
        )];
        let spec = |key| SortSpec {
            key,
            direction: SortDirection::Ascending,
            folder_order: FolderOrder::Mixed,
        };
        sort_entries(
            &mut entries,
            &spec(SortKey::Extra(ColumnId::PageCount)),
            &NaturalOrder,
        );
        // 没有页数的 c 是空值，排最前；9 在 10 之前。
        assert_eq!(names(&entries), vec!["c.jpg", "a.jpg", "b.jpg"]);

        // 曝光：80000 刻度 = 1/125 秒，166667 = 1/60 秒。按文本比会反过来。
        // 此时顺序是 c / a / b：c 与 a 拿到曝光，b 还没有。
        entries[0].extras = vec![(
            ColumnId::ExposureTime,
            ExtraValue::from_value(ColumnValueKind::ExposureTime, ColumnValue::Number(80_000)),
        )];
        entries[1].extras = vec![(
            ColumnId::ExposureTime,
            ExtraValue::from_value(ColumnValueKind::ExposureTime, ColumnValue::Number(166_667)),
        )];
        sort_entries(
            &mut entries,
            &spec(SortKey::Extra(ColumnId::ExposureTime)),
            &NaturalOrder,
        );
        // 空值 b 最前，然后 1/125 秒（c）在 1/60 秒（a）之前。
        assert_eq!(names(&entries), vec!["b.jpg", "c.jpg", "a.jpg"]);

        // 文本列按展示文本：相机型号。顺序是 b / c / a，给 b、c 填型号，a 留空。
        entries[0].extras = vec![(
            ColumnId::CameraModel,
            ExtraValue::from_value(ColumnValueKind::Text, ColumnValue::Text("X-T5".into())),
        )];
        entries[1].extras = vec![(
            ColumnId::CameraModel,
            ExtraValue::from_value(ColumnValueKind::Text, ColumnValue::Text("A7".into())),
        )];
        sort_entries(
            &mut entries,
            &spec(SortKey::Extra(ColumnId::CameraModel)),
            &NaturalOrder,
        );
        // 空值 a 最前，其余按自然序：A7（c）在 X-T5（b）之前。
        assert_eq!(names(&entries), vec!["a.jpg", "c.jpg", "b.jpg"]);

        // 持久化：每条追加列都能读回，排序菜单的「更多」里也列得到。
        for column in EXTRA_COLUMNS.iter().map(|spec| spec.id) {
            assert_eq!(
                SortKey::from_key(SortKey::Extra(column).key()),
                Some(SortKey::Extra(column))
            );
        }
        let more = SortKey::more_keys(FolderKind::Files, false);
        assert!(more.contains(&SortKey::Extra(ColumnId::SampleRate)));
        assert!(!SortKey::menu_keys(FolderKind::Files).contains(&SortKey::Extra(ColumnId::PageCount)));
        assert!(
            SortKey::more_keys(FolderKind::RecycleBin, false).is_empty(),
            "回收站不列追加属性列"
        );
        assert_eq!(
            SortKey::Extra(ColumnId::PageCount).default_direction(),
            SortDirection::Ascending
        );
    }
}
