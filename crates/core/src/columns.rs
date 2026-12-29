//! 详细信息列的可见性与顺序。
//!
//! 原生资源管理器的「名称」列固定显示且永远在最前（列菜单里它是置灰的），其余列
//! 既可以勾选显示 / 隐藏，也能在「选择详细信息」里上下移动改顺序。这里把这套语义
//! 收成一个不可变集合 + 几个显式操作，避免 UI 层直接拼 `Vec` 时把「名称不在第一位」
//! 这种非法状态造出来。
//!
//! 只存**除名称以外**的可见列：名称的真实性由结构本身保证，不需要每个入口自己检查。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::i18n::tr_fill;
use crate::settings::ColumnId;

/// 一列中勾选的值和生成桶时使用的显示选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnFilterCriteria {
    pub labels: HashSet<String>,
    /// 保留打开筛选菜单时的日期基准，让已勾选的日期桶保持同一含义。
    pub today_days: i64,
    pub show_extension: bool,
}

/// 标签在当前目录选中的筛选条件。每列最多有一组条件。
pub type ColumnFilters = HashMap<ColumnId, ColumnFilterCriteria>;

/// 只在文件类型一致时采用专用列，避免下载等混合目录被首个文件误判。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnTemplate {
    General,
    Pictures,
    Music,
    Videos,
    Documents,
}

impl ColumnTemplate {
    /// 调用方排除隐藏项，子文件夹不影响文件类型。
    ///
    /// 图片按「占多数」判定，与 [`crate::folder_kind::FolderKind`] 一致：截图目录常混着
    /// 一个 `README.md`，原生仍套「图片」模板（拍摄日期 / 标记 / 尺寸 / 评级）。其余类型
    /// 仍要求全部一致，免得下载目录被首个文件误判。
    pub fn classify<'a>(files: impl Iterator<Item = &'a str>) -> Self {
        use crate::preview::MediaKind;
        let names: Vec<&str> = files.collect();
        let pictures = names
            .iter()
            .filter(|name| crate::folder_kind::is_picture_name(name))
            .count();
        if !names.is_empty() && pictures * 2 > names.len() {
            return Self::Pictures;
        }
        let mut category = None;
        for name in names {
            let kind = if crate::folder_kind::is_picture_name(name) {
                Self::Pictures
            } else {
                match MediaKind::for_name(name) {
                    Some(MediaKind::Audio) => Self::Music,
                    Some(MediaKind::Video) => Self::Videos,
                    None if name.rsplit_once('.').is_some_and(|(_, ext)| matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" | "rtf" | "odt"
                    )) => Self::Documents,
                    None => return Self::General,
                }
            };
            if category.is_some_and(|previous| previous != kind) {
                return Self::General;
            }
            category = Some(kind);
        }
        category.unwrap_or(Self::General)
    }

    /// 复用按目录保存的列顺序，合成键不能与真实绝对路径冲突。
    pub fn key(self) -> &'static str {
        match self {
            Self::General => "template:general",
            Self::Pictures => "template:pictures",
            Self::Music => "template:music",
            Self::Videos => "template:videos",
            Self::Documents => "template:documents",
        }
    }

    /// 详细信息的默认列。「名称」始终可见，普通目录沿用升级前的全局配置。
    pub fn columns(self, general: &ColumnSet) -> ColumnSet {
        use ColumnId::*;
        match self {
            Self::General => general.clone(),
            Self::Pictures => ColumnSet::from_order([DateTaken, Tags, Size, Rating]),
            Self::Music => ColumnSet::from_order([Title, Artist, Album, Duration]),
            Self::Videos => ColumnSet::from_order([DateModified, Type, Size, Duration]),
            Self::Documents => ColumnSet::from_order([
                DateModified,
                Type,
                Size,
                Authors,
                Tags,
                Comments,
                Subject,
            ]),
        }
    }
}

/// 详细信息列集合。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnSet {
    /// 名称以外的可见列，按显示顺序。不含 `ColumnId::Name`，也不会有重复项。
    visible: Vec<ColumnId>,
}

impl Default for ColumnSet {
    fn default() -> Self {
        // 与原生「详细信息」的出厂列一致：名称 / 修改日期 / 类型 / 大小。
        // 创建日期与路径默认隐藏（原生同样需要「添加到列」才出现）。
        Self {
            visible: vec![
                ColumnId::DateModified,
                ColumnId::Type,
                ColumnId::Size,
            ],
        }
    }
}

impl ColumnSet {
    /// 所有可显示的列，按出厂顺序。「选择详细信息」用它列出被隐藏的列。
    ///
    /// 顺序同时是 `folder_view` 列宽段的持久化协议：新列只能**追加**到尾部，
    /// 重排已有项会让旧设置里的宽度静默错位（见 `folder_view::WIDTH_COLUMNS_*`）。
    pub const ALL: [ColumnId; 39] = [
        ColumnId::Name,
        ColumnId::DateModified,
        ColumnId::DateCreated,
        ColumnId::DateTaken,
        ColumnId::Type,
        ColumnId::Size,
        ColumnId::Path,
        ColumnId::Tags,
        ColumnId::Authors,
        ColumnId::Title,
        ColumnId::Rating,
        ColumnId::Copyright,
        ColumnId::Artist,
        ColumnId::Album,
        ColumnId::Duration,
        ColumnId::OriginalLocation,
        ColumnId::DateDeleted,
        ColumnId::Shared,
        ColumnId::SharedWith,
        ColumnId::Status,
        ColumnId::DateAccessed,
        ColumnId::Attributes,
        ColumnId::Comments,
        ColumnId::Subject,
        // VIEW-2：追加的系统属性列。顺序即 `ColumnId` 判别值，只能继续往后加。
        ColumnId::Dimensions,
        ColumnId::CameraModel,
        ColumnId::CameraMaker,
        ColumnId::IsoSpeed,
        ColumnId::ExposureTime,
        ColumnId::FocalLength,
        ColumnId::PageCount,
        ColumnId::WordCount,
        ColumnId::FileVersion,
        ColumnId::ProductVersion,
        ColumnId::AlbumArtist,
        ColumnId::Genre,
        ColumnId::TrackNumber,
        ColumnId::Bitrate,
        ColumnId::SampleRate,
    ];

    /// 出厂列集合。
    pub fn standard() -> Self {
        Self::default()
    }

    /// Win10 回收站及旧版设置使用的五列布局。
    ///
    /// 与普通目录分开：`OriginalLocation` / `DateDeleted` 在别处永远是空的，
    /// 把这两列塞进全局默认会让所有目录多出两条空列。
    pub fn recycle_bin() -> Self {
        Self::from_order([
            ColumnId::OriginalLocation,
            ColumnId::DateDeleted,
            ColumnId::Type,
            ColumnId::Size,
        ])
    }

    /// Win11 回收站把大小放在项目类型之前，末列显示文件修改时间。
    pub fn recycle_bin_win11() -> Self {
        Self::from_order([
            ColumnId::OriginalLocation,
            ColumnId::DateDeleted,
            ColumnId::Size,
            ColumnId::Type,
            ColumnId::DateModified,
        ])
    }

    /// 按给定顺序构造。名称会被自动省略（它永远可见），重复项只留第一次。
    ///
    /// 保留调用方给的顺序，不按出厂顺序重排——`recycle_bin()` 依赖这一点把
    /// 原位置 / 删除日期排在类型 / 大小之前。
    pub fn from_order(order: impl IntoIterator<Item = ColumnId>) -> Self {
        let mut set = Self { visible: Vec::new() };
        for column in order {
            if column != ColumnId::Name && !set.visible.contains(&column) {
                set.visible.push(column);
            }
        }
        set
    }

    /// 名称永远可见，其余按存储顺序。
    pub fn visible(&self) -> Vec<ColumnId> {
        std::iter::once(ColumnId::Name)
            .chain(self.visible.iter().copied())
            .collect()
    }

    pub fn contains(&self, column: ColumnId) -> bool {
        column == ColumnId::Name || self.visible.contains(&column)
    }

    /// 设置可见性。名称列不可隐藏（返回 `false` 表示没有改动）。
    pub fn set_visible(&mut self, column: ColumnId, visible: bool) -> bool {
        if column == ColumnId::Name {
            return false;
        }
        let current = self.visible.contains(&column);
        if current == visible {
            return false;
        }
        if visible {
            // 新打开的列落在出厂顺序对应的位置：勾上「创建日期」应出现在修改日期之后，
            // 而不是永远追加到末尾。
            let slot = Self::ALL
                .iter()
                .position(|candidate| *candidate == column)
                .unwrap_or(Self::ALL.len());
            let at = self
                .visible
                .iter()
                .position(|existing| {
                    Self::ALL
                        .iter()
                        .position(|candidate| candidate == existing)
                        .is_some_and(|index| index > slot)
                })
                .unwrap_or(self.visible.len());
            self.visible.insert(at, column);
        } else {
            self.visible.retain(|existing| *existing != column);
        }
        true
    }

    /// 切换可见性，返回切换后的状态。
    pub fn toggle(&mut self, column: ColumnId) -> bool {
        let next = !self.contains(column);
        if self.set_visible(column, next) {
            next
        } else {
            self.contains(column)
        }
    }

    /// 上移一位。名称列不可移动；已经在最前时不做事。
    pub fn move_up(&mut self, column: ColumnId) -> bool {
        let Some(at) = self.visible.iter().position(|value| *value == column) else {
            return false;
        };
        if at == 0 {
            return false;
        }
        self.visible.swap(at, at - 1);
        true
    }

    /// 下移一位。
    pub fn move_down(&mut self, column: ColumnId) -> bool {
        let Some(at) = self.visible.iter().position(|value| *value == column) else {
            return false;
        };
        if at + 1 >= self.visible.len() {
            return false;
        }
        self.visible.swap(at, at + 1);
        true
    }

    /// 把一列拖到 `visible()` 里的第 `target` 个位置（0 基，名称列占第 0 位）。
    ///
    /// 列头拖动排序用这个入口：名称列固定第一，目标越界时夹到末尾；
    /// 位置没变返回 `false`，调用方据此跳过落盘与重建。
    pub fn move_to(&mut self, column: ColumnId, target: usize) -> bool {
        if column == ColumnId::Name {
            return false;
        }
        let Some(from) = self.visible.iter().position(|value| *value == column) else {
            return false;
        };
        // 目标下标包含名称列，内部列表不含它，所以整体左移一位。
        let target = target.clamp(1, self.visible.len()) - 1;
        if target == from {
            return false;
        }
        let column = self.visible.remove(from);
        self.visible.insert(target.min(self.visible.len()), column);
        true
    }

    /// 对话框用的完整顺序：当前可见列在前（名称固定第一），隐藏列按出厂顺序附在后面。
    ///
    /// 这样「勾上 / 取消 / 上下移动」都作用在同一份列表上，不用在视图里做两套判断。
    pub fn dialog_order(&self) -> Vec<ColumnId> {
        let mut order = self.visible();
        for column in Self::ALL {
            if !self.contains(column) {
                order.push(column);
            }
        }
        order
    }

    /// 设置文件里的一行：`name,date_created,type,size`。
    ///
    /// 写入 `name` 只是为了让文件可读；解析时它不影响任何状态（名称永远可见）。
    pub fn encode(&self) -> String {
        self.visible()
            .iter()
            .map(|column| column_key(*column))
            .collect::<Vec<_>>()
            .join(",")
    }

    /// 解析 `encode` 的结果。未知键跳过；名称键忽略。
    ///
    /// 保留文本里的顺序——`set_visible` 会按出厂顺序插入，用它解析会把用户调过的
    /// 顺序悄悄改回去。
    pub fn parse(text: &str) -> Self {
        let mut set = Self {
            visible: Vec::new(),
        };
        for token in text.split(',') {
            let token = token.trim();
            let Some(column) = column_from_key(token) else {
                continue;
            };
            if column != ColumnId::Name && !set.visible.contains(&column) {
                set.visible.push(column);
            }
        }
        set
    }
}

/// 设置文件里的列键。与 `SortKey` 的键不共用：列比排序键多出「名称」。
pub fn column_key(column: ColumnId) -> &'static str {
    match column {
        ColumnId::Name => "name",
        ColumnId::DateModified => "date_modified",
        ColumnId::DateCreated => "date_created",
        ColumnId::DateTaken => "date_taken",
        ColumnId::Type => "type",
        ColumnId::Size => "size",
        ColumnId::Path => "path",
        ColumnId::Tags => "tags",
        ColumnId::Authors => "authors",
        ColumnId::Title => "title",
        ColumnId::Rating => "rating",
        ColumnId::Copyright => "copyright",
        ColumnId::Artist => "artist",
        ColumnId::Album => "album",
        ColumnId::Duration => "duration",
        ColumnId::OriginalLocation => "origin",
        ColumnId::DateDeleted => "date_deleted",
        ColumnId::Shared => "shared",
        ColumnId::SharedWith => "shared_with",
        ColumnId::Status => "status",
        ColumnId::DateAccessed => "date_accessed",
        ColumnId::Attributes => "attributes",
        ColumnId::Comments => "comments",
        ColumnId::Subject => "subject",
        ColumnId::Dimensions => "dimensions",
        ColumnId::CameraModel => "camera_model",
        ColumnId::CameraMaker => "camera_maker",
        ColumnId::IsoSpeed => "iso_speed",
        ColumnId::ExposureTime => "exposure_time",
        ColumnId::FocalLength => "focal_length",
        ColumnId::PageCount => "page_count",
        ColumnId::WordCount => "word_count",
        ColumnId::FileVersion => "file_version",
        ColumnId::ProductVersion => "product_version",
        ColumnId::AlbumArtist => "album_artist",
        ColumnId::Genre => "genre",
        ColumnId::TrackNumber => "track_number",
        ColumnId::Bitrate => "bitrate",
        ColumnId::SampleRate => "sample_rate",
    }
}

pub fn column_from_key(key: &str) -> Option<ColumnId> {
    ColumnSet::ALL
        .into_iter()
        .find(|column| column_key(*column) == key)
}

/// 列头的**中文规范标题**（同时也是 i18n 的键）。显示时经 `tr` 翻译。
pub fn column_label(column: ColumnId) -> &'static str {
    match column {
        ColumnId::Name => "名称",
        ColumnId::DateModified => "修改日期",
        ColumnId::DateCreated => "创建日期",
        ColumnId::DateTaken => "拍摄日期",
        ColumnId::Type => "类型",
        ColumnId::Size => "大小",
        ColumnId::Path => "路径",
        ColumnId::Tags => "标记",
        ColumnId::Authors => "作者",
        ColumnId::Title => "标题",
        ColumnId::Rating => "评级",
        ColumnId::Copyright => "版权",
        ColumnId::Artist => "艺术家",
        ColumnId::Album => "专辑",
        ColumnId::Duration => "时长",
        ColumnId::OriginalLocation => "原位置",
        ColumnId::DateDeleted => "删除日期",
        ColumnId::Shared => "共享",
        ColumnId::SharedWith => "共享对象",
        ColumnId::Status => "状态",
        ColumnId::DateAccessed => "访问日期",
        ColumnId::Attributes => "属性",
        ColumnId::Comments => "备注",
        ColumnId::Subject => "主题",
        ColumnId::Dimensions => "分辨率",
        ColumnId::CameraModel => "相机型号",
        ColumnId::CameraMaker => "相机厂商",
        ColumnId::IsoSpeed => "ISO 感光度",
        ColumnId::ExposureTime => "曝光时间",
        ColumnId::FocalLength => "焦距",
        ColumnId::PageCount => "页数",
        ColumnId::WordCount => "字数",
        ColumnId::FileVersion => "文件版本",
        ColumnId::ProductVersion => "产品版本",
        ColumnId::AlbumArtist => "专辑艺术家",
        ColumnId::Genre => "流派",
        ColumnId::TrackNumber => "音轨号",
        ColumnId::Bitrate => "比特率",
        ColumnId::SampleRate => "采样率",
    }
}

/// 追加属性列的取值形态：决定 Shell 侧读哪种变体、以及怎么格式化成单元格文本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnValueKind {
    /// 原样展示的文本（多值属性已用 `; ` 合并）。
    Text,
    /// 十进制整数。
    Number,
    /// 「宽 x 高」。
    Dimensions,
    /// 100ns 刻度 → 「1/125 秒」。
    ExposureTime,
    /// 毫米 → 「50 mm」。
    FocalLength,
    /// bit/s → 「320 kbps」/「1.4 Mbps」。
    Bitrate,
    /// Hz → 「44.1 kHz」。
    SampleRate,
}

/// Shell 属性来源。字符串是属性系统的规范名，`PSGetPropertyKeyFromName` 直接吃。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColumnSource {
    /// 单值文本（`VT_LPWSTR`，也接受字符串数组）。
    Text(&'static str),
    /// 无符号整数。
    Number(&'static str),
    /// 两个无符号整数合成一个尺寸。
    Pair(&'static str, &'static str),
}

/// 一条追加属性列的完整定义：稳定 id + 规范 PKEY + 取值形态。
///
/// 定义放在 core 而不是 shell-win：格式化是纯逻辑，能在 Linux 沙箱里单测；
/// Shell 侧只负责按 PKEY 读原始值，不参与「显示成什么」。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnSpec {
    pub id: ColumnId,
    pub source: ColumnSource,
    pub kind: ColumnValueKind,
}

/// 本轮追加的系统属性列。`ColumnSet::ALL` 的尾部必须与它同序（有单测钉住）。
pub const EXTRA_COLUMNS: &[ColumnSpec] = &[
    ColumnSpec {
        id: ColumnId::Dimensions,
        source: ColumnSource::Pair("System.Image.HorizontalSize", "System.Image.VerticalSize"),
        kind: ColumnValueKind::Dimensions,
    },
    ColumnSpec {
        id: ColumnId::CameraModel,
        source: ColumnSource::Text("System.Photo.CameraModel"),
        kind: ColumnValueKind::Text,
    },
    ColumnSpec {
        id: ColumnId::CameraMaker,
        source: ColumnSource::Text("System.Photo.CameraManufacturer"),
        kind: ColumnValueKind::Text,
    },
    ColumnSpec {
        id: ColumnId::IsoSpeed,
        source: ColumnSource::Number("System.Photo.ISOSpeed"),
        kind: ColumnValueKind::Number,
    },
    ColumnSpec {
        id: ColumnId::ExposureTime,
        source: ColumnSource::Number("System.Photo.ExposureTime"),
        kind: ColumnValueKind::ExposureTime,
    },
    ColumnSpec {
        id: ColumnId::FocalLength,
        source: ColumnSource::Number("System.Photo.FocalLength"),
        kind: ColumnValueKind::FocalLength,
    },
    ColumnSpec {
        id: ColumnId::PageCount,
        source: ColumnSource::Number("System.Document.PageCount"),
        kind: ColumnValueKind::Number,
    },
    ColumnSpec {
        id: ColumnId::WordCount,
        source: ColumnSource::Number("System.Document.WordCount"),
        kind: ColumnValueKind::Number,
    },
    ColumnSpec {
        id: ColumnId::FileVersion,
        source: ColumnSource::Text("System.FileVersion"),
        kind: ColumnValueKind::Text,
    },
    ColumnSpec {
        id: ColumnId::ProductVersion,
        source: ColumnSource::Text("System.ProductVersion"),
        kind: ColumnValueKind::Text,
    },
    ColumnSpec {
        id: ColumnId::AlbumArtist,
        source: ColumnSource::Text("System.Music.AlbumArtist"),
        kind: ColumnValueKind::Text,
    },
    ColumnSpec {
        id: ColumnId::Genre,
        source: ColumnSource::Text("System.Music.Genre"),
        kind: ColumnValueKind::Text,
    },
    ColumnSpec {
        id: ColumnId::TrackNumber,
        source: ColumnSource::Number("System.Music.TrackNumber"),
        kind: ColumnValueKind::Number,
    },
    ColumnSpec {
        id: ColumnId::Bitrate,
        source: ColumnSource::Number("System.Audio.EncodingBitrate"),
        kind: ColumnValueKind::Bitrate,
    },
    ColumnSpec {
        id: ColumnId::SampleRate,
        source: ColumnSource::Number("System.Audio.SampleRate"),
        kind: ColumnValueKind::SampleRate,
    },
];

/// 一条属性的原始值：Shell 只按变体类型读，格式化统一走 [`format_column_value`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColumnValue {
    Text(String),
    Number(u64),
    Dimensions(u32, u32),
}

/// 追加属性列的一项：展示文本 + 排序键。
///
/// 排序键单独留一份而不是从展示文本反解析：文本经过 `tr_fill`，换语言后格式就变了
/// （`1/125 秒` → `1/125 s`），反解析会随语言失效；数值列也不能按字符串比大小
/// （`"9"` 排在 `"10"` 之后）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtraValue {
    /// 单元格展示文本（已格式化、已翻译）。空串表示没有该属性。
    pub text: Arc<str>,
    /// 排序键：先比第一项，相等再比第二项。
    ///
    /// 文本列固定 `(0, 0)`（比较改用 [`Self::text`]）；数值列为 `(值, 0)`；
    /// 分辨率是 `(宽, 高)`。
    pub order: (u64, u64),
}

impl ExtraValue {
    /// 由 Shell 读到的原始值生成展示文本与排序键。
    pub fn from_value(kind: ColumnValueKind, value: ColumnValue) -> Self {
        let order = match (kind, &value) {
            (ColumnValueKind::Text, _) => (0, 0),
            (ColumnValueKind::Dimensions, ColumnValue::Dimensions(width, height)) => {
                (u64::from(*width), u64::from(*height))
            }
            (_, ColumnValue::Number(number)) => (*number, 0),
            // 变体与列形态不符：按「没有该属性」处理，与展示口径一致（留白而不是编值）。
            _ => (0, 0),
        };
        Self {
            text: Arc::from(format_column_value(kind, value).as_str()),
            order,
        }
    }
}

/// 追加属性列的定义；不是追加列时返回 `None`。
pub fn extra_spec(column: ColumnId) -> Option<&'static ColumnSpec> {
    EXTRA_COLUMNS.iter().find(|spec| spec.id == column)
}

/// 文本测量端口：把一段文本按给定字号折算成 DIP 宽度。
///
/// Windows 上由 `ui_kit::measure_text_width`（DirectWrite 字形度量）实现；单测用
/// 「字符固定宽度」的假实现。把「取多宽」的决策留在 core，字形度量只做输入。
pub trait TextMeasure {
    fn width(&self, text: &str, font_size: f64) -> f64;
}

/// 列宽自适应：表头与单元格各按自己的字号测量，取最大值，分别加各自的内边距后夹到 `[min, max]`。
///
/// 表头与内容除文字外占的宽度不同（表头还有筛选箭头与拖动手柄，名称单元格还有图标），
/// 所以两种内边距分开传入；只加同一份会让较宽的那一侧被省略号截断。
///
/// `max` 就是超长文本的截断点：超过它的列不再变宽，单元格自己用省略号收尾
/// （XAML 的 `CharacterEllipsis`），所以一个 5000 像素的长文件名不会把列撑出屏幕。
/// 中英文混排的差异完全由 `measure` 表达，这里不假设任何字宽。
#[allow(clippy::too_many_arguments)]
pub fn autofit_column_width<'a>(
    header: &str,
    values: impl IntoIterator<Item = &'a str>,
    measure: &dyn TextMeasure,
    header_font_size: f64,
    content_font_size: f64,
    header_padding: f64,
    content_padding: f64,
    min: f64,
    max: f64,
) -> f64 {
    let header_width = measure.width(header, header_font_size) + header_padding;
    let content_width = values
        .into_iter()
        .map(|value| measure.width(value, content_font_size) + content_padding)
        .fold(0.0, f64::max);
    header_width.max(content_width).clamp(min, max)
}

/// 属性原始值 → 单元格文本。没有值时返回空串（列里留白，不写「未知」）。
pub fn format_column_value(kind: ColumnValueKind, value: ColumnValue) -> String {
    match (kind, value) {
        (ColumnValueKind::Text, ColumnValue::Text(text)) => text.trim().to_string(),
        (ColumnValueKind::Number, ColumnValue::Number(number)) => number.to_string(),
        (ColumnValueKind::Dimensions, ColumnValue::Dimensions(width, height)) => {
            if width == 0 || height == 0 {
                String::new()
            } else {
                dimensions_text(width, height)
            }
        }
        (ColumnValueKind::ExposureTime, ColumnValue::Number(ticks)) => exposure_text(ticks),
        (ColumnValueKind::FocalLength, ColumnValue::Number(millimeters)) => {
            if millimeters == 0 {
                String::new()
            } else {
                tr_fill("{} mm", &[&millimeters.to_string()])
            }
        }
        (ColumnValueKind::Bitrate, ColumnValue::Number(bits)) => bitrate_text(bits),
        (ColumnValueKind::SampleRate, ColumnValue::Number(hertz)) => sample_rate_text(hertz),
        // 类型对不上（属性系统给了别的变体）时留空：显示错值比留白更糟。
        _ => String::new(),
    }
}

/// 像素尺寸。「2560 x 1600」：小写 x、两侧各一个空格，与原生窗格一致。
pub fn dimensions_text(width: u32, height: u32) -> String {
    format!("{width} x {height}")
}

/// 曝光时间。摄影惯例：短于 1 秒写倒数（`1/125 秒`），否则写秒数。
fn exposure_text(ticks: u64) -> String {
    const TICKS_PER_SECOND: f64 = 10_000_000.0;
    if ticks == 0 {
        return String::new();
    }
    if ticks < 10_000_000 {
        let denominator = (TICKS_PER_SECOND / ticks as f64).round().max(1.0);
        return tr_fill("1/{} 秒", &[&format!("{denominator:.0}")]);
    }
    let seconds = ticks as f64 / TICKS_PER_SECOND;
    // 整秒不写小数点（`2 秒`），其余保留一位（`2.5 秒`）。
    let text = if (seconds - seconds.round()).abs() < 0.05 {
        format!("{seconds:.0}")
    } else {
        format!("{seconds:.1}")
    };
    tr_fill("{} 秒", &[&text])
}

fn bitrate_text(bits_per_second: u64) -> String {
    if bits_per_second == 0 {
        return String::new();
    }
    if bits_per_second < 1000 {
        return format!("{} bps", bits_per_second);
    }
    if bits_per_second >= 1_000_000 {
        format!("{:.1} Mbps", bits_per_second as f64 / 1_000_000.0)
    } else {
        format!("{} kbps", bits_per_second / 1000)
    }
}

fn sample_rate_text(hertz: u64) -> String {
    if hertz == 0 {
        return String::new();
    }
    if hertz.is_multiple_of(1000) {
        format!("{} kHz", hertz / 1000)
    } else {
        format!("{:.1} kHz", hertz as f64 / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// VIEW-2：`ALL` 的顺序就是 `ColumnId` 的判别值，也是列宽段的持久化顺序。
    #[test]
    fn all_matches_the_column_index_and_keys_round_trip() {
        for (index, column) in ColumnSet::ALL.iter().enumerate() {
            assert_eq!(column.index(), index, "{column:?} 的位置与判别值不一致");
        }
        assert_eq!(ColumnSet::ALL.len(), ColumnId::COUNT);
        let mut keys = HashSet::new();
        for column in ColumnSet::ALL {
            assert!(
                keys.insert(column_key(column)),
                "列键重复：{}",
                column_key(column)
            );
            assert_eq!(column_from_key(column_key(column)), Some(column));
            assert!(!column_label(column).is_empty(), "{column:?} 缺列头标题");
        }
    }

    /// 追加属性列定义与 `ALL` 尾部同序；`ColumnSet` 的插入位置与持久化都靠这个。
    #[test]
    fn extra_column_specs_are_the_tail_of_all() {
        let tail = &ColumnSet::ALL[ColumnSet::ALL.len() - EXTRA_COLUMNS.len()..];
        assert_eq!(
            tail.to_vec(),
            EXTRA_COLUMNS.iter().map(|spec| spec.id).collect::<Vec<_>>()
        );
    }

    /// 列宽自适应：表头 / 内容各按字号测量，超长内容被 max 截断。
    #[test]
    fn autofit_width_measures_text_and_caps_long_names() {
        /// 固定字宽：ASCII 10、全角 20（与字号无关，方便断言）。
        struct Fixed;
        impl TextMeasure for Fixed {
            fn width(&self, text: &str, _font_size: f64) -> f64 {
                text.chars()
                    .map(|ch| if ch.is_ascii() { 10.0 } else { 20.0 })
                    .sum()
            }
        }
        let measure = Fixed;
        // 内容比表头宽：按内容算，再加内容自己的内边距（表头内边距不参与）。
        assert_eq!(
            autofit_column_width("ab", ["中文"], &measure, 12.0, 14.0, 36.0, 20.0, 40.0, 600.0),
            60.0
        );
        // 表头比内容宽：按表头算，并带上表头自己的内边距（筛选箭头 / 拖动手柄）。
        assert_eq!(
            autofit_column_width("中文", ["ab"], &measure, 12.0, 14.0, 36.0, 20.0, 40.0, 600.0),
            76.0
        );
        // 超长名称被 max 截断：列不会跟着无限变宽。
        let long = "x".repeat(500);
        assert_eq!(
            autofit_column_width("名称", [long.as_str()], &measure, 12.0, 14.0, 36.0, 20.0, 40.0, 300.0),
            300.0
        );
        // 空列走表头；小于 min 时抬到 min。
        assert_eq!(
            autofit_column_width("", [], &measure, 12.0, 14.0, 0.0, 0.0, 40.0, 600.0),
            40.0
        );
    }

    /// 属性值格式化：相机 / 照片 / 音频 / 文档 / 版本的显示口径。
    #[test]
    fn extra_property_values_format_like_the_native_columns() {
        use ColumnValue::*;
        assert_eq!(
            format_column_value(ColumnValueKind::Dimensions, Dimensions(1920, 1080)),
            "1920 x 1080"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::Dimensions, Dimensions(0, 1080)),
            "",
            "缺一边的尺寸不能显示成 0 x 1080"
        );
        assert_eq!(format_column_value(ColumnValueKind::Number, Number(42)), "42");
        assert_eq!(
            format_column_value(ColumnValueKind::ExposureTime, Number(80_000)),
            "1/125 秒"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::ExposureTime, Number(10_000_000)),
            "1 秒"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::ExposureTime, Number(25_000_000)),
            "2.5 秒"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::ExposureTime, Number(0)),
            ""
        );
        assert_eq!(
            format_column_value(ColumnValueKind::FocalLength, Number(50)),
            "50 mm"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::Bitrate, Number(320_000)),
            "320 kbps"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::Bitrate, Number(1_411_000)),
            "1.4 Mbps"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::SampleRate, Number(44_100)),
            "44.1 kHz"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::SampleRate, Number(48_000)),
            "48 kHz"
        );
        assert_eq!(
            format_column_value(ColumnValueKind::Text, Text("  尼康 ".into())),
            "尼康"
        );
        // 变体类型与列形态不符时留空，不能编出一个值。
        assert_eq!(
            format_column_value(ColumnValueKind::Number, Text("x".into())),
            ""
        );
    }

    /// 追加列的排序键与展示文本分开存：数值列按原始值比，文本列只比文本。
    #[test]
    fn extra_values_keep_the_raw_number_apart_from_the_display_text() {
        use ColumnValue::*;
        let iso = ExtraValue::from_value(ColumnValueKind::Number, Number(400));
        assert_eq!(&*iso.text, "400");
        assert_eq!(iso.order, (400, 0), "页数 / ISO 这类列按原始数字比大小");

        let dimensions = ExtraValue::from_value(ColumnValueKind::Dimensions, Dimensions(3840, 2160));
        assert_eq!(&*dimensions.text, "3840 x 2160");
        assert_eq!(dimensions.order, (3840, 2160), "分辨率先比宽再比高");

        // 文本列没有数值键，比较改走 `text`。
        let camera = ExtraValue::from_value(ColumnValueKind::Text, Text(" X-T5 ".into()));
        assert_eq!(&*camera.text, "X-T5", "展示文本仍是去掉首尾空白的那个");
        assert_eq!(camera.order, (0, 0));

        // 变体与列形态不符：展示留白，排序键也当没有该属性。
        let mismatched = ExtraValue::from_value(ColumnValueKind::Number, Text("x".into()));
        assert_eq!(&*mismatched.text, "");
        assert_eq!(mismatched.order, (0, 0));

        for spec in EXTRA_COLUMNS {
            assert_eq!(extra_spec(spec.id).map(|found| found.id), Some(spec.id));
        }
        assert_eq!(extra_spec(ColumnId::Name), None);
    }

    #[test]
    fn name_is_always_first_and_cannot_be_hidden() {
        let mut set = ColumnSet::standard();
        assert_eq!(set.visible()[0], ColumnId::Name);
        assert!(!set.set_visible(ColumnId::Name, false));
        assert!(set.contains(ColumnId::Name));

        // 把创建日期插到最前，名称仍在它前面。
        set.set_visible(ColumnId::DateCreated, true);
        set.move_up(ColumnId::DateCreated);
        set.move_up(ColumnId::DateCreated);
        assert_eq!(
            set.visible(),
            vec![
                ColumnId::Name,
                ColumnId::DateCreated,
                ColumnId::DateModified,
                ColumnId::Type,
                ColumnId::Size
            ]
        );
    }

    #[test]
    fn new_column_lands_in_standard_position_not_at_the_end() {
        let mut set = ColumnSet::standard();
        set.set_visible(ColumnId::DateCreated, true);
        assert_eq!(
            set.visible(),
            vec![
                ColumnId::Name,
                ColumnId::DateModified,
                ColumnId::DateCreated,
                ColumnId::Type,
                ColumnId::Size
            ]
        );
    }

    #[test]
    fn toggling_hides_and_restores_without_reordering_neighbours() {
        let mut set = ColumnSet::standard();
        set.set_visible(ColumnId::DateCreated, true);
        assert!(!set.toggle(ColumnId::DateModified));
        assert_eq!(
            set.visible(),
            vec![
                ColumnId::Name,
                ColumnId::DateCreated,
                ColumnId::Type,
                ColumnId::Size
            ]
        );
        assert!(set.toggle(ColumnId::DateModified));
        // 重新显示时按出厂顺序插回创建日期之前。
        assert_eq!(
            set.visible(),
            vec![
                ColumnId::Name,
                ColumnId::DateModified,
                ColumnId::DateCreated,
                ColumnId::Type,
                ColumnId::Size
            ]
        );
    }

    #[test]
    fn dialog_order_keeps_hidden_columns_at_the_end() {
        let mut set = ColumnSet::standard();
        set.set_visible(ColumnId::Path, true);
        let order = set.dialog_order();
        assert_eq!(order.len(), ColumnSet::ALL.len());
        assert_eq!(
            &order[..5],
            &[
                ColumnId::Name,
                ColumnId::DateModified,
                ColumnId::Type,
                ColumnId::Size,
                ColumnId::Path
            ]
        );
        // 创建日期是唯一隐藏的列。
        assert_eq!(order[5], ColumnId::DateCreated);
    }

    /// 回收站默认列与普通目录分开：原位置 / 删除日期只在这里默认可见。
    #[test]
    fn recycle_bin_columns_are_name_origin_deleted_type_size() {
        let set = ColumnSet::recycle_bin();
        assert_eq!(
            set.visible(),
            vec![
                ColumnId::Name,
                ColumnId::OriginalLocation,
                ColumnId::DateDeleted,
                ColumnId::Type,
                ColumnId::Size,
            ]
        );
        assert!(!ColumnSet::standard().contains(ColumnId::OriginalLocation));
        assert!(!ColumnSet::standard().contains(ColumnId::DateDeleted));
        // 设置文件里的键能往返，且与排序键的键不冲突。
        assert_eq!(
            column_from_key(column_key(ColumnId::OriginalLocation)),
            Some(ColumnId::OriginalLocation)
        );
        assert_eq!(
            column_from_key(column_key(ColumnId::DateDeleted)),
            Some(ColumnId::DateDeleted)
        );
    }

    /// 备注 / 主题的列键要能往返：持久化只认 `ALL` 里的键，写错就静默丢列。
    #[test]
    fn comment_and_subject_column_keys_round_trip() {
        for column in [ColumnId::Comments, ColumnId::Subject] {
            assert_eq!(column_from_key(column_key(column)), Some(column));
        }
    }

    #[test]
    fn round_trips_through_settings_text() {
        let mut set = ColumnSet::standard();
        set.set_visible(ColumnId::DateCreated, true);
        set.move_down(ColumnId::Type);
        let text = set.encode();
        assert_eq!(text, "name,date_modified,date_created,size,type");
        assert_eq!(ColumnSet::parse(&text), set);
        // 坏键 / 空段不影响其它列。
        assert_eq!(
            ColumnSet::parse(",name,bogus,size,").visible(),
            vec![ColumnId::Name, ColumnId::Size]
        );
    }

    #[test]
    fn move_is_a_no_op_at_the_edges() {
        let mut set = ColumnSet::standard();
        assert!(!set.move_up(ColumnId::DateModified));
        assert!(!set.move_down(ColumnId::Size));
        assert!(!set.move_up(ColumnId::Path), "隐藏列不在顺序里");
        assert_eq!(set, ColumnSet::standard());
    }

    #[test]
    fn dragging_a_column_moves_it_to_the_dropped_position() {
        let mut set = ColumnSet::standard();
        // 名称固定第一：拖到最前也只能落在它的右边。
        assert!(set.move_to(ColumnId::Size, 1));
        assert_eq!(
            set.visible(),
            vec![ColumnId::Name, ColumnId::Size, ColumnId::DateModified, ColumnId::Type]
        );
        // 拖到末尾之外夹到最后一列。
        assert!(set.move_to(ColumnId::DateModified, 99));
        assert_eq!(
            set.visible(),
            vec![ColumnId::Name, ColumnId::Size, ColumnId::Type, ColumnId::DateModified]
        );
        // 名称列不可移动，隐藏列与原地落下都不改动。
        assert!(!set.move_to(ColumnId::Name, 2));
        assert!(!set.move_to(ColumnId::Path, 2));
        assert!(!set.move_to(ColumnId::Type, 2));
        assert_eq!(
            set.visible(),
            vec![ColumnId::Name, ColumnId::Size, ColumnId::Type, ColumnId::DateModified]
        );
    }
}

#[test]
fn templates_require_consistent_types_and_keep_the_column_order() {
    use ColumnTemplate::*;
    use ColumnId::*;
    for (names, expected, column) in [
        (["a.JPG", "b.png"], Pictures, DateTaken),
        (["a.mp3", "b.flac"], Music, Artist),
        (["a.mp4", "b.mp4"], Videos, Duration),
        (["a.docx", "b.pdf"], Documents, Authors),
        (["a.mp3", "b.pdf"], General, Size),
    ] {
        let template = ColumnTemplate::classify(names.into_iter());
        assert_eq!(template, expected);
        let columns = template.columns(&ColumnSet::standard());
        assert_eq!(columns.visible()[0], Name);
        assert!(columns.contains(column));
    }
    // 文档目录模板补「备注」「主题」：与作者 / 标记一样，只在文档类目录里默认显示。
    let documents = Documents.columns(&ColumnSet::standard());
    assert!(documents.contains(Comments));
    assert!(documents.contains(Subject));
    assert_eq!(ColumnTemplate::classify(std::iter::empty()), General);
    // 图片占多数时即使夹着说明文件也套「图片」模板。
    assert_eq!(
        ColumnTemplate::classify(["a.png", "b.png", "c.png", "README.md"].into_iter()),
        Pictures
    );
}
