/// 可调整宽度的列。
///
/// `Name` 在 Win10 族里是固定像素列、在 Win11 族里是 `STAR`；两种情况都允许拖动，
/// 拖过之后就落成固定像素（`STAR` 列一旦定宽就不是 `STAR` 了）。
/// 判别值同时是 `ColumnWidths` 的下标（[`ColumnId::index`]）**和**宽度段的持久化次序：
/// 新列只能追加在尾部，插在中间会让旧设置里的列宽静默错位。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ColumnId {
    Name = 0,
    DateModified = 1,
    /// 创建日期。原生默认不显示，要「添加到列」或「选择详细信息」才出现。
    DateCreated = 2,
    /// 拍摄日期。序号按 `ColumnSet::ALL` 的顺序对齐（本批追加列时校正过一次）。
    DateTaken = 3,
    Type = 4,
    Size = 5,
    /// 搜索结果的「路径」列。普通目录里只有手动打开时才有。
    Path = 6,
    /// 系统「标记」属性列。默认隐藏，需要「选择详细信息」打开。
    Tags = 7,
    /// 系统「作者」属性列。默认隐藏。
    Authors = 8,
    /// 系统「标题」属性列。默认隐藏；与「名称」列不是一回事（见 `SortKey::Title`）。
    Title = 9,
    /// 系统「评级」列。默认隐藏，显示为 1–5 星，没有评级时留空。
    Rating = 10,
    /// 系统「版权」列（`PKEY_Copyright`）。默认隐藏。
    Copyright = 11,
    /// 系统「艺术家」列（`PKEY_Music_Artist`）。默认隐藏。
    Artist = 12,
    /// 系统「专辑」列（`PKEY_Music_AlbumTitle`）。默认隐藏。
    Album = 13,
    /// 系统「时长」列（`PKEY_Media_Duration`）。默认隐藏，显示为时:分:秒。
    Duration = 14,
    /// 回收站的「原位置」列（`System.Recycle.DeletedFrom`）。只在回收站里有值；
    /// 普通目录默认隐藏。
    OriginalLocation = 15,
    /// 回收站的「删除日期」列（`System.Recycle.DateDeleted`）。普通目录默认隐藏。
    DateDeleted = 16,
    /// 共享。
    Shared = 17,
    /// 共享对象。
    SharedWith = 18,
    /// 状态。
    Status = 19,
    /// 访问日期列（`PKEY_DateAccessed`）。本机目录取枚举顺带返回的最后访问时间，
    /// 虚拟位置留空。默认隐藏，只在「选择详细信息」里打开；排序菜单不列它，
    /// 只从列头进入（原生排序菜单固定八项）。
    DateAccessed = 20,
    /// 「属性」列。直接用内存里的 `FileAttrs` 拼文本，不读 Shell 属性存储。
    /// 默认隐藏；规范值用 `entry::attributes_text`，显示用 `entry::attributes_display_text`。
    Attributes = 21,
    /// 系统「备注」列（`PKEY_Comment`）。默认隐藏，取值来自 Shell 属性存储的批量读取。
    Comments = 22,
    /// 系统「主题」列（`PKEY_Subject`）。默认隐藏；与「外观主题」设置项不是一回事。
    Subject = 23,
    // —— 追加的系统属性列（VIEW-2）。定义、PKEY 与格式化都在 `columns::EXTRA_COLUMNS`。 ——
    /// 「分辨率」（`System.Image.HorizontalSize` × `VerticalSize`），如 `1920 x 1080`。
    Dimensions = 24,
    /// 相机型号（`System.Photo.CameraModel`）。
    CameraModel = 25,
    /// 相机厂商（`System.Photo.CameraManufacturer`）。
    CameraMaker = 26,
    /// ISO 感光度（`System.Photo.ISOSpeed`）。
    IsoSpeed = 27,
    /// 曝光时间（`System.Photo.ExposureTime`，100ns 刻度），如 `1/125 秒`。
    ExposureTime = 28,
    /// 焦距（`System.Photo.FocalLength`，毫米）。
    FocalLength = 29,
    /// 页数（`System.Document.PageCount`）。
    PageCount = 30,
    /// 字数（`System.Document.WordCount`）。
    WordCount = 31,
    /// 文件版本（`System.FileVersion`）。
    FileVersion = 32,
    /// 产品版本（`System.ProductVersion`）。
    ProductVersion = 33,
    /// 专辑艺术家（`System.Music.AlbumArtist`）。
    AlbumArtist = 34,
    /// 流派（`System.Music.Genre`，可能是多值）。
    Genre = 35,
    /// 音轨号（`System.Music.TrackNumber`）。
    TrackNumber = 36,
    /// 比特率（`System.Audio.EncodingBitrate`，bit/s）。
    Bitrate = 37,
    /// 采样率（`System.Audio.SampleRate`，Hz）。
    SampleRate = 38,
}

impl ColumnId {
    /// 变体个数，同时是 [`ColumnWidths`] 的数组长度。
    pub const COUNT: usize = 39;

    /// 宽度数组下标。判别值即下标：`ColumnSet::ALL` 的顺序必须与它一致（有单测钉住）。
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// 列宽（DIP）。`0.0` 表示"用当前 profile 的 token 默认值"。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnWidths {
    /// 按 [`ColumnId::index`] 存放的宽度（DIP）。用数组而不是逐列字段：VIEW-2 之后
    /// 属性列会按批追加，逐列字段会让 `get` / `set` / 落盘 / 解析四处跟着重复。
    widths: [f64; ColumnId::COUNT],
}

impl Default for ColumnWidths {
    fn default() -> Self {
        Self {
            widths: [Self::AUTO; ColumnId::COUNT],
        }
    }
}

impl ColumnWidths {
    /// 用户拖动允许的最小宽度：再窄就看不到内容了。
    pub const MIN: f64 = 40.0;
    /// 上限：再宽会把名称列挤没。
    pub const MAX: f64 = 600.0;
    /// 名称列自己的上限：长文件名（含扩展名）能到 200+ 字，600 不够用。
    pub const NAME_MAX: f64 = 1200.0;
    /// 未手动设置过，按 token 走。
    pub const AUTO: f64 = 0.0;

    pub fn get(self, column: ColumnId) -> f64 {
        self.widths[column.index()]
    }

    /// 写入用户拖动结果。非有限值忽略；`0` 表示恢复自动。
    pub fn set(&mut self, column: ColumnId, width: f64) {
        if !width.is_finite() {
            return;
        }
        let max = if column == ColumnId::Name {
            Self::NAME_MAX
        } else {
            Self::MAX
        };
        self.widths[column.index()] = if width <= 0.0 {
            Self::AUTO
        } else {
            width.clamp(Self::MIN, max)
        };
    }

    /// 实际使用的宽度：手动值优先，否则用 token 默认值。
    pub fn effective(self, column: ColumnId, fallback: f64) -> f64 {
        let width = self.get(column);
        if width > 0.0 {
            width
        } else {
            fallback
        }
    }
}
