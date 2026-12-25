//! 详情窗格的文件属性。属性处理程序的打开、读取和写入均由 Shell STA 调用。

use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::OnceLock;

use cabin_core::columns::{
    ColumnSource, ColumnSpec, ColumnValue, EXTRA_COLUMNS, ExtraValue,
};
use cabin_core::entry::{FileAttrs, FileTime, SharingInfo};
use cabin_core::id::EntryId;
use cabin_core::ports::{CancelToken, PortError, PortResult};
use cabin_core::settings::ColumnId;
use windows::Win32::Foundation::{PROPERTYKEY, S_OK};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_Author, PKEY_Comment, PKEY_Copyright, PKEY_Image_HorizontalSize, PKEY_Image_VerticalSize,
    PKEY_Size, PKEY_DateModified, PKEY_ItemTypeText,
    PKEY_Keywords, PKEY_Media_Duration, PKEY_Music_AlbumTitle, PKEY_Music_Artist,
    PKEY_Photo_DateTaken, PKEY_Rating, PKEY_Subject, PKEY_Title,
    PKEY_SharingStatus, PKEY_SharedWith, PKEY_StorageProviderSharingStatus,
};
use windows::Win32::System::Com::{CoTaskMemFree, StructuredStorage::{
    InitPropVariantFromStringVector, PROPVARIANT, PropVariantClear, PropVariantGetElementCount,
    PropVariantGetStringElem, PropVariantToFileTime, PropVariantToStringAlloc, PropVariantToUInt32,
    PropVariantToUInt64,
}};
use windows::Win32::System::Variant::{PSTF_UTC, VT_EMPTY, VT_LPWSTR, VT_NULL, VT_UI4};
use windows::Win32::UI::Shell::{IShellItem2, SHStrDupW};
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_BESTEFFORT, GPS_FASTPROPERTIESONLY, GPS_READWRITE, IPropertyStore, IPropertyStoreCapabilities,
    PSGetPropertyKeyFromName,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

use crate::com;
use crate::ColumnRead;

/// 系统提供的附加属性及每项的编辑权限。
#[derive(Clone, Debug)]
pub struct DetailsMetadata {
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub authors: Vec<String>,
    pub date_taken: Option<FileTime>,
    /// 系统「备注」（`PKEY_Comment`）。可写时详情窗格提供编辑。
    pub comment: Option<String>,
    /// 系统「主题」（`PKEY_Subject`）。可写时详情窗格提供编辑。
    pub subject: Option<String>,
    /// 系统「分辨率」（`PKEY_Image_HorizontalSize` × `VerticalSize`）。
    ///
    /// 只有图片类属性处理程序会报这两项；非图片文件（或处理程序不支持）是 `None`。
    pub dimensions: Option<(u32, u32)>,
    /// 评级星数（0 = 未评级）。Windows 存的是 0–99，这里已折算。
    pub rating: u8,
    pub title_writable: bool,
    pub tags_writable: bool,
    pub authors_writable: bool,
    pub rating_writable: bool,
    pub comment_writable: bool,
    pub subject_writable: bool,
    version: FileVersion,
}

/// 每次只提交一个属性。修改标题时不会重新写入标记，反之亦然。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetailsMetadataChange {
    Title(String),
    Tags(Vec<String>),
    /// 作者列表，按每行一个作者保留顺序。
    Authors(Vec<String>),
    /// 评级星数：0 清除，1..=5 写入对应档位。
    Rating(u8),
    /// 系统「备注」（`PKEY_Comment`）。空串清除属性。
    Comment(String),
    /// 系统「主题」（`PKEY_Subject`）。空串清除属性。
    Subject(String),
}

/// `Commit` 已成功。随后独立重开存储读取实际值，用于反映处理程序的格式转换或截断。
#[derive(Debug)]
pub struct DetailsMetadataSaved {
    pub snapshot: PortResult<DetailsMetadata>,
    pub adjusted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileVersion {
    modified: u64,
    created: u64,
    bytes: u64,
    readonly: bool,
}

impl FileVersion {
    fn read(path: &Path) -> PortResult<Self> {
        let metadata = std::fs::symlink_metadata(path).map_err(file_error)?;
        let attrs = FileAttrs(metadata.file_attributes());
        if !metadata.is_file() || attrs.contains(FileAttrs::REPARSE_POINT) || attrs.contains(FileAttrs::OFFLINE) {
            return Err(PortError::Unsupported("详细信息属性仅用于在线的本地普通文件"));
        }
        Ok(Self {
            modified: metadata.last_write_time(),
            created: metadata.creation_time(),
            bytes: metadata.file_size(),
            readonly: attrs.is_readonly(),
        })
    }
}

fn file_error(error: std::io::Error) -> PortError {
    match error.kind() {
        std::io::ErrorKind::NotFound => PortError::NotFound,
        std::io::ErrorKind::PermissionDenied => PortError::AccessDenied,
        _ => PortError::Io(error.to_string()),
    }
}

fn shell_item(path: &Path) -> PortResult<IShellItem2> {
    if !crate::is_local_file_path(path) {
        return Err(PortError::Unsupported("详细信息属性仅用于本地磁盘上的文件"));
    }
    com::item(&EntryId::from(path))?.cast().map_err(com::map_error)
}

/// 详细信息列用的一组属性文本。读失败的字段留空 / 0。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ColumnProperties {
    pub tags: String,
    pub authors: String,
    pub title: String,
    pub date_taken: FileTime,
    pub rating: u8,
    pub copyright: String,
    pub artist: String,
    pub album: String,
    /// 时长（100ns 刻度）。0 = 没有该属性。
    pub duration: u64,
    /// 系统「备注」（`PKEY_Comment`）。只读展示。
    pub comment: String,
    /// 系统「主题」（`PKEY_Subject`）。只读展示。
    pub subject: String,
    /// 回收站项的原始位置（`System.Recycle.DeletedFrom`）。普通文件为空串。
    pub original_location: String,
    /// 回收站项的删除时间（`System.Recycle.DateDeleted`）。没有该属性时为零。
    pub date_deleted: FileTime,
    pub recycle: Option<cabin_core::app::RecycleDetails>,
    /// 追加属性列（VIEW-2）的展示文本与排序键。空值不进来，视图按缺项留白。
    pub extras: Vec<(ColumnId, ExtraValue)>,
    pub sharing: SharingInfo,
}

/// 按规范名解析属性键。系统未注册该名字时返回 `None`，调用方留空值。
///
/// `System.Recycle.*` 只在回收站项的属性存储里出现；普通文件读不到也不会报错。
fn property_key(name: PCWSTR) -> Option<PROPERTYKEY> {
    let mut key = PROPERTYKEY::default();
    // SAFETY: name 是静态 NUL 结尾字符串；key 只作为出参。
    unsafe { PSGetPropertyKeyFromName(name, &mut key) }.ok().map(|()| key)
}

/// 追加属性列用的键解析。名字是 `EXTRA_COLUMNS` 里的静态串，按进程缓存一次：
/// 属性扫描逐项调用，每次重新解析字符串没有必要。
fn extra_property_key(name: &'static str) -> Option<PROPERTYKEY> {
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static KEYS: RefCell<HashMap<&'static str, Option<PROPERTYKEY>>> =
            RefCell::new(HashMap::new());
    }
    KEYS.with(|cache| {
        if let Some(key) = cache.borrow().get(name) {
            return *key;
        }
        let key = {
            let wide = HSTRING::from(name);
            property_key(PCWSTR(wide.as_ptr()))
        };
        cache.borrow_mut().insert(name, key);
        key
    })
}

/// 读一条追加属性列。读不到（系统没注册 / 该文件没有该属性）时返回空值。
fn read_extra_column(store: &IPropertyStore, spec: &ColumnSpec) -> ExtraValue {
    let value = match spec.source {
        ColumnSource::Text(name) => extra_property_key(name)
            .and_then(|key| Variant::read(store, &key).ok())
            // 单值与数组统一走 `strings`：流派这类属性两种形态都可能出现。
            .map(|value| ColumnValue::Text(value.strings().unwrap_or_default().join("; ")))
            .unwrap_or(ColumnValue::Text(String::new())),
        ColumnSource::Number(name) => ColumnValue::Number(
            extra_property_key(name)
                .and_then(|key| Variant::read(store, &key).ok())
                .and_then(|value| value.uint64())
                .unwrap_or(0),
        ),
        ColumnSource::Pair(width, height) => {
            let number = |name| {
                extra_property_key(name)
                    .and_then(|key| Variant::read(store, &key).ok())
                    .and_then(|value| value.uint())
                    .unwrap_or(0)
            };
            ColumnValue::Dimensions(number(width), number(height))
        }
    };
    ExtraValue::from_value(spec.kind, value)
}

/// 回收站原位置 / 删除时间的属性键。按进程缓存一次：属性扫描会逐项调用，
/// 每次都走名字解析没有必要。
fn recycle_key(name: PCWSTR, cache: &'static OnceLock<Option<PROPERTYKEY>>) -> Option<&'static PROPERTYKEY> {
    cache.get_or_init(|| property_key(name)).as_ref()
}

fn deleted_from_key() -> Option<&'static PROPERTYKEY> {
    static KEY: OnceLock<Option<PROPERTYKEY>> = OnceLock::new();
    recycle_key(w!("System.Recycle.DeletedFrom"), &KEY)
}

fn deleted_date_key() -> Option<&'static PROPERTYKEY> {
    static KEY: OnceLock<Option<PROPERTYKEY>> = OnceLock::new();
    recycle_key(w!("System.Recycle.DateDeleted"), &KEY)
}

fn sharing_status(local: Option<u32>, provider: Option<u32>) -> Option<&'static str> {
    // 提供程序还能区分公开链接及所有者。缺失或未来的新枚举不能解释为未共享。
    match provider {
        Some(1 | 4 | 5) => Some("已共享"),
        Some(3 | 6 | 7) => Some("公开"),
        _ => match local {
            Some(1) => Some("已共享"),
            Some(2) => Some("私有"),
            _ if provider == Some(2) => Some("私有"),
            Some(0) => Some("未共享"),
            _ if provider == Some(0) => Some("未共享"),
            _ => None,
        },
    }
}

fn read_sharing(store: &IPropertyStore) -> SharingInfo {
    let number = |key| Variant::read(store, key).ok().and_then(|value| value.uint());
    let status = sharing_status(number(&PKEY_SharingStatus), number(&PKEY_StorageProviderSharingStatus));
    let names = Variant::read(store, &PKEY_SharedWith)
        .and_then(|value| value.strings())
        .unwrap_or_default();
    let names = names.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("; ");
    SharingInfo {
        status,
        shared_with: (!names.is_empty()).then(|| names.into()),
    }
}

/// 单选时仅请求这三个键，避免状态栏顺带启动媒体属性处理程序。
pub(crate) fn selected_sharing(id: &EntryId) -> PortResult<SharingInfo> {
    let item = crate::com::item(id)?.cast::<IShellItem2>().map_err(crate::com::map_error)?;
    let keys = [PKEY_SharingStatus, PKEY_SharedWith, PKEY_StorageProviderSharingStatus];
    // SAFETY: 在 Shell STA 内同步取得存储，键数组在调用期间有效。
    let store = unsafe { item.GetPropertyStoreForKeys::<IPropertyStore>(&keys, GPS_BESTEFFORT) }
        .map_err(crate::com::map_error)?;
    Ok(read_sharing(&store))
}

/// 详细信息列的标记 / 作者 / 标题 / 版权 / 艺术家 / 专辑 / 拍摄日期 / 评级 / 时长 / 备注 / 主题。
///
/// 只读属性存储，不探测版本与可写性；读失败按空值处理——列里显示空白比报错好。
pub(crate) fn read_column_properties(item: &IShellItem2, fast_only: bool, mode: ColumnRead) -> ColumnProperties {
    // 尚未就绪的云文件不可为了扫描整列而打开内容处理程序。
    let flags = if fast_only { GPS_FASTPROPERTIESONLY } else { GPS_BESTEFFORT };
    // SAFETY: 只在唯一的 Shell STA 上使用该存储，属性值由 Variant 负责释放。
    let store = if mode == ColumnRead::RecycleBin {
        let mut keys = vec![PKEY_Size, PKEY_DateModified, PKEY_ItemTypeText];
        keys.extend(deleted_from_key().copied());
        keys.extend(deleted_date_key().copied());
        // SAFETY: 键在同步调用期间有效，旧提供程序不支持按键打开时退回普通只读存储。
        unsafe {
            item.GetPropertyStoreForKeys::<IPropertyStore>(&keys, flags)
                .or_else(|_| item.GetPropertyStore::<IPropertyStore>(flags))
        }
    } else {
        // SAFETY: 存储只在当前 STA 内使用。
        unsafe { item.GetPropertyStore::<IPropertyStore>(flags) }
    };
    let Ok(store) = store else {
        return ColumnProperties::default();
    };
    let original_location = deleted_from_key()
        .and_then(|key| Variant::read(&store, key).ok())
        .and_then(|value| value.text().ok().flatten())
        .unwrap_or_default();
    let date_deleted = deleted_date_key()
        .and_then(|key| Variant::read(&store, key).ok())
        .and_then(|value| value.time())
        .unwrap_or(FileTime::ZERO);
    let recycle = (mode != ColumnRead::General).then(|| cabin_core::app::RecycleDetails {
        size: Variant::read(&store, &PKEY_Size).ok().and_then(|value| value.uint64()),
        modified: Variant::read(&store, &PKEY_DateModified).ok().and_then(|value| value.time()),
        item_type: Variant::read(&store, &PKEY_ItemTypeText).ok()
            .and_then(|value| value.text().ok().flatten()).map(Into::into),
    });
    if mode == ColumnRead::RecycleBin {
        return ColumnProperties { original_location, date_deleted, recycle, ..ColumnProperties::default() };
    }
    let tags = Variant::read(&store, &PKEY_Keywords)
        .and_then(|value| value.strings())
        .unwrap_or_default();
    let authors = Variant::read(&store, &PKEY_Author)
        .and_then(|value| value.strings())
        .unwrap_or_default();
    let title = Variant::read(&store, &PKEY_Title)
        .and_then(|value| value.text())
        .ok()
        .flatten()
        .unwrap_or_default();
    // 没有拍摄日期时留 `FileTime::ZERO`：视图据此显示空白并按"未知"分组。
    let date_taken = Variant::read(&store, &PKEY_Photo_DateTaken)
        .ok()
        .and_then(|value| value.time())
        .unwrap_or(FileTime::ZERO);
    // 评级缺失或读失败都按未评级处理。
    let rating = Variant::read(&store, &PKEY_Rating)
        .ok()
        .and_then(|value| value.uint())
        .map_or(0, rating_stars);
    let copyright = Variant::read(&store, &PKEY_Copyright)
        .ok()
        .and_then(|value| value.text().ok().flatten())
        .unwrap_or_default();
    // 艺术家 / 专辑在属性系统里既可能是单个字符串，也可能是字符串数组；
    // `strings()` 对单个 `VT_LPWSTR` 同样返回一项，统一走它。
    let artist = Variant::read(&store, &PKEY_Music_Artist)
        .ok()
        .map(|value| value.strings().unwrap_or_default().join("; "))
        .unwrap_or_default();
    let album = Variant::read(&store, &PKEY_Music_AlbumTitle)
        .ok()
        .and_then(|value| value.text().ok().flatten())
        .unwrap_or_default();
    let duration = Variant::read(&store, &PKEY_Media_Duration)
        .ok()
        .and_then(|value| value.uint64())
        .unwrap_or(0);
    // 「备注」「主题」是文档属性，多数文件读不到；空值原样留空。
    let comment = Variant::read(&store, &PKEY_Comment)
        .ok()
        .and_then(|value| value.text().ok().flatten())
        .unwrap_or_default();
    let subject = Variant::read(&store, &PKEY_Subject)
        .ok()
        .and_then(|value| value.text().ok().flatten())
        .unwrap_or_default();
    ColumnProperties {
        tags: tags.join("; "),
        authors: authors.join("; "),
        title,
        date_taken,
        rating,
        copyright,
        artist,
        album,
        duration,
        comment,
        subject,
        original_location,
        date_deleted,
        recycle,
        // 追加属性列逐条读；空值不放进表里，视图按缺项留白。
        extras: EXTRA_COLUMNS
            .iter()
            .map(|spec| (spec.id, read_extra_column(&store, spec)))
            .filter(|(_, value)| !value.text.is_empty())
            .collect(),
        sharing: read_sharing(&store),
    }
}

/// `System.Rating`（0..=99）折算成星数。
///
/// 0 是「未评级」；其余按 Windows 的档位：1–12 一星、13–37 二星、38–62 三星、
/// 63–87 四星、88 以上五星。超过 99 的坏值按五星处理。
pub(crate) fn rating_stars(value: u32) -> u8 {
    match value {
        0 => 0,
        1..=12 => 1,
        13..=37 => 2,
        38..=62 => 3,
        63..=87 => 4,
        _ => 5,
    }
}

/// 星数 → `System.Rating` 的原始值。取每档中间值，避免落到档位边界。
fn rating_value(stars: u8) -> u32 {
    match stars {
        0 => 0,
        1 => 1,
        2 => 25,
        3 => 50,
        4 => 75,
        _ => 99,
    }
}

pub(crate) fn read(path: &Path, cancel: &CancelToken) -> PortResult<DetailsMetadata> {
    cancel.check()?;
    let item = shell_item(path)?;
    let version = FileVersion::read(path)?;
    // SAFETY: 只在唯一的 Shell STA 上使用该存储。尽量读取已有值，即使个别子存储打不开。
    let store = unsafe { item.GetPropertyStore::<IPropertyStore>(GPS_BESTEFFORT) }.map_err(com::map_error)?;
    let title = Variant::read(&store, &PKEY_Title).and_then(|value| value.text()).ok().flatten();
    let tags = Variant::read(&store, &PKEY_Keywords).and_then(|value| value.strings()).unwrap_or_default();
    let authors = Variant::read(&store, &PKEY_Author).and_then(|value| value.strings()).unwrap_or_default();
    let date_taken = Variant::read(&store, &PKEY_Photo_DateTaken).ok().and_then(|value| value.time());
    let comment = Variant::read(&store, &PKEY_Comment)
        .and_then(|value| value.text())
        .ok()
        .flatten()
        .filter(|text| !text.is_empty());
    let subject = Variant::read(&store, &PKEY_Subject)
        .and_then(|value| value.text())
        .ok()
        .flatten()
        .filter(|text| !text.is_empty());
    let dimensions = image_dimensions(&store);
    let rating = Variant::read(&store, &PKEY_Rating)
        .ok()
        .and_then(|value| value.uint())
        .map_or(0, rating_stars);
    // 文件存储持有句柄。先释放读存储，再探测读写存储，探测期间不改变文件内容。
    drop(store);
    cancel.check()?;
    let writable = (!version.readonly).then(|| write_store(&item).ok()).flatten();
    let [
        title_writable,
        tags_writable,
        authors_writable,
        rating_writable,
        comment_writable,
        subject_writable,
    ] = [PKEY_Title, PKEY_Keywords, PKEY_Author, PKEY_Rating, PKEY_Comment, PKEY_Subject]
        .map(|key| writable.as_ref().is_some_and(|store| can_write(store, &key)));
    drop(writable);
    if version != FileVersion::read(path)? {
        return Err(changed_error());
    }
    Ok(DetailsMetadata { title, tags, authors, date_taken, comment, subject, dimensions, rating, title_writable, tags_writable, authors_writable, rating_writable, comment_writable, subject_writable, version })
}

/// 读取图片像素尺寸。两个属性必须同时存在且非零才算有效值。
///
/// 不能用 `System.Image.Dimensions` 的展示字符串：它会按系统语言和格式拼装
/// （例如带 " x " 或本地化单位），窗格里再拆数字反而不稳。
fn image_dimensions(store: &IPropertyStore) -> Option<(u32, u32)> {
    let width = Variant::read(store, &PKEY_Image_HorizontalSize)
        .ok()
        .and_then(|value| value.uint())?;
    let height = Variant::read(store, &PKEY_Image_VerticalSize)
        .ok()
        .and_then(|value| value.uint())?;
    (width > 0 && height > 0).then_some((width, height))
}

pub(crate) fn write(
    path: &Path,
    original: &DetailsMetadata,
    change: &DetailsMetadataChange,
) -> PortResult<DetailsMetadataSaved> {
    let item = shell_item(path)?;
    let version = FileVersion::read(path)?;
    if version != original.version {
        return Err(changed_error());
    }
    let key = change.key();
    let store = write_store(&item)?;
    if version.readonly || !can_write(&store, &key) {
        return Err(PortError::AccessDenied);
    }
    let current = Variant::read(&store, &key)?;
    let expected_value_matches = match change {
        DetailsMetadataChange::Title(_) => current.text()? == original.title,
        DetailsMetadataChange::Tags(_) => current.strings()? == original.tags,
        DetailsMetadataChange::Authors(_) => current.strings()? == original.authors,
        DetailsMetadataChange::Comment(_) => current.text()? == original.comment,
        DetailsMetadataChange::Subject(_) => current.text()? == original.subject,
        // 读回的是 0–99，先折算再比：原始值与星数不是一一对应。
        DetailsMetadataChange::Rating(_) => {
            rating_stars(current.uint().unwrap_or(0)) == original.rating
        }
    };
    if !expected_value_matches || version != FileVersion::read(path)? {
        return Err(changed_error());
    }
    let value = change.variant()?;
    // SAFETY: 属性键与值在调用期间有效。Commit 成功后存储不可再用于读取。
    unsafe {
        store.SetValue(&key, &value.0).map_err(com::map_error)?;
        store.Commit().map_err(com::map_error)?;
    }
    drop(store);
    drop(item);
    let snapshot = read(path, &CancelToken::new());
    let adjusted = snapshot.as_ref().is_ok_and(|snapshot| !change.matches(snapshot));
    Ok(DetailsMetadataSaved { snapshot, adjusted })
}

fn write_store(item: &IShellItem2) -> PortResult<IPropertyStore> {
    // SAFETY: GPS_READWRITE 打开文件处理程序自己的存储，调用仍在 Shell STA。
    unsafe { item.GetPropertyStore(GPS_READWRITE) }.map_err(com::map_error)
}

fn can_write(store: &IPropertyStore, key: &PROPERTYKEY) -> bool {
    let Ok(capabilities) = store.cast::<IPropertyStoreCapabilities>() else { return false };
    // SAFETY: key 只读且存储属于本线程。S_FALSE 也是成功 HRESULT，但表示属性不可写。
    unsafe { capabilities.IsPropertyWritable(key) == S_OK }
}

fn changed_error() -> PortError {
    PortError::Io("文件已改变，请重新选择该文件后编辑详细信息".into())
}

impl DetailsMetadataChange {
    fn key(&self) -> PROPERTYKEY {
        match self {
            Self::Title(_) => PKEY_Title,
            Self::Tags(_) => PKEY_Keywords,
            Self::Authors(_) => PKEY_Author,
            Self::Rating(_) => PKEY_Rating,
            Self::Comment(_) => PKEY_Comment,
            Self::Subject(_) => PKEY_Subject,
        }
    }

    fn matches(&self, snapshot: &DetailsMetadata) -> bool {
        match self {
            Self::Title(title) => snapshot.title.as_deref().unwrap_or_default() == title,
            Self::Tags(tags) => &snapshot.tags == tags,
            Self::Authors(authors) => &snapshot.authors == authors,
            Self::Rating(stars) => snapshot.rating == *stars,
            Self::Comment(comment) => snapshot.comment.as_deref().unwrap_or_default() == comment,
            Self::Subject(subject) => snapshot.subject.as_deref().unwrap_or_default() == subject,
        }
    }

    fn variant(&self) -> PortResult<Variant> {
        let raw = match self {
            // IPropertyStore 用 VT_EMPTY 移除已有值。
            Self::Title(title) if title.is_empty() => PROPVARIANT::default(),
            Self::Comment(comment) if comment.is_empty() => PROPVARIANT::default(),
            Self::Subject(subject) if subject.is_empty() => PROPVARIANT::default(),
            Self::Tags(tags) | Self::Authors(tags) if tags.is_empty() => PROPVARIANT::default(),
            Self::Title(title) | Self::Comment(title) | Self::Subject(title) => {
                let title = property_string(title)?;
                // SAFETY: SHStrDupW 按 COM 分配约定复制 UTF-16，Variant 在 Drop 中释放。
                let text = unsafe { SHStrDupW(&title) }.map_err(com::map_error)?;
                let mut value = PROPVARIANT::default();
                // SAFETY: 先设 union 的类型再写相应指针，所有权由 Variant 接管。
                unsafe {
                    let data = &mut *value.Anonymous.Anonymous;
                    data.vt = VT_LPWSTR;
                    data.Anonymous.pwszVal = text;
                }
                value
            }
            Self::Tags(tags) | Self::Authors(tags) => {
                let values: Vec<_> = tags.iter().map(|tag| property_string(tag)).collect::<PortResult<_>>()?;
                let pointers: Vec<_> = values.iter().map(|value| PCWSTR(value.as_ptr())).collect();
                // SAFETY: 指针及 UTF-16 字符串在调用内有效，API 复制到独立的字符串向量。
                unsafe { InitPropVariantFromStringVector(Some(&pointers)) }.map_err(com::map_error)?
            }
            Self::Rating(stars) => {
                let mut value = PROPVARIANT::default();
                // SAFETY: 先设类型再写整数负载；`VT_UI4` 不持有任何分配，无需释放。
                unsafe {
                    let data = &mut *value.Anonymous.Anonymous;
                    data.vt = VT_UI4;
                    data.Anonymous.ulVal = rating_value(*stars);
                }
                value
            }
        };
        Ok(Variant(raw))
    }
}

/// 仅给内存中的 Shell 链接写显示名，复用标题的 PROPVARIANT 释放约定。
pub(crate) fn set_link_title(store: &IPropertyStore, title: String) -> PortResult<()> {
    let value = DetailsMetadataChange::Title(title).variant()?;
    // SAFETY: 标题由 value 持有到提交结束，存储对应刚创建的内存链接。
    unsafe {
        store.SetValue(&PKEY_Title, &value.0).map_err(com::map_error)?;
        store.Commit().map_err(com::map_error)
    }
}

fn property_string(value: &str) -> PortResult<HSTRING> {
    if value.contains('\0') {
        return Err(PortError::Io("属性不能包含空字符".into()));
    }
    Ok(HSTRING::from(value))
}

struct Variant(PROPVARIANT);

impl Variant {
    fn read(store: &IPropertyStore, key: &PROPERTYKEY) -> PortResult<Self> {
        // SAFETY: 存储与属性键有效，返回的 PROPVARIANT 转交 RAII 管理。
        unsafe { store.GetValue(key) }.map(Self).map_err(com::map_error)
    }

    fn empty(&self) -> bool {
        // SAFETY: vt 是 PROPVARIANT 的共同类型字段，只读它不接触负载。
        matches!(unsafe { self.0.Anonymous.Anonymous.vt }, VT_EMPTY | VT_NULL)
    }

    fn text(&self) -> PortResult<Option<String>> {
        if self.empty() {
            return Ok(None);
        }
        // SAFETY: 变体处于存活期，复制返回的字符串后用 COM 任务分配器释放。
        let raw = unsafe { PropVariantToStringAlloc(&self.0) }.map_err(com::map_error)?;
        owned_string(raw).map(|text| (!text.is_empty()).then_some(text))
    }

    fn strings(&self) -> PortResult<Vec<String>> {
        if self.empty() {
            return Ok(Vec::new());
        }
        // SAFETY: 变体处于存活期，元素各自拥有 COM 分配的字符串。
        let count = unsafe { PropVariantGetElementCount(&self.0) };
        (0..count).map(|index| {
            // SAFETY: 索引位于有效变体的字符串元素范围内，输出由 owned_string 释放。
            let raw = unsafe { PropVariantGetStringElem(&self.0, index) }.map_err(com::map_error)?;
            owned_string(raw)
        }).collect()
    }

    fn time(&self) -> Option<FileTime> {
        if self.empty() {
            return None;
        }
        // SAFETY: 在存活的变体上读取 FILETIME。时区转换交由视图统一格式化。
        let raw = unsafe { PropVariantToFileTime(&self.0, PSTF_UTC) }.ok()?;
        let ticks = (i64::from(raw.dwHighDateTime) << 32) | i64::from(raw.dwLowDateTime);
        (ticks > 0).then_some(FileTime(ticks))
    }

    /// 无符号整数（评级这类 `System.*` 属性按 `VT_UI4` 返回）。
    fn uint(&self) -> Option<u32> {
        if self.empty() {
            return None;
        }
        // SAFETY: 在存活的变体上读取 `VT_UI4`；类型不符时属性系统会转换。
        unsafe { PropVariantToUInt32(&self.0) }.ok()
    }

    /// 64 位无符号整数（`System.Media.Duration` 是 `VT_UI8` 的 100ns 刻度）。
    fn uint64(&self) -> Option<u64> {
        if self.empty() {
            return None;
        }
        // SAFETY: 在存活的变体上读取 `VT_UI8`；类型不符时属性系统会转换。
        unsafe { PropVariantToUInt64(&self.0) }.ok()
    }
}

impl Drop for Variant {
    fn drop(&mut self) {
        // SAFETY: 该变体唯一所有本次 COM 分配的负载。
        unsafe { let _ = PropVariantClear(&mut self.0); }
    }
}

fn owned_string(raw: PWSTR) -> PortResult<String> {
    if raw.is_null() {
        return Ok(String::new());
    }
    // SAFETY: API 返回 NUL 结尾并以 CoTaskMemAlloc 分配的独立字符串。
    unsafe {
        let text = raw.to_string().map_err(|error| PortError::Io(error.to_string()));
        CoTaskMemFree(Some(raw.0.cast()));
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_values_fold_into_five_stars() {
        assert_eq!(rating_stars(0), 0, "0 是未评级，不是一星");
        for (value, stars) in [(1, 1), (12, 1), (13, 2), (37, 2), (38, 3), (62, 3), (63, 4), (87, 4), (88, 5), (99, 5)] {
            assert_eq!(rating_stars(value), stars, "{value} 应折算成 {stars} 星");
        }
        assert_eq!(rating_stars(120), 5, "超出 99 的坏值按五星");
        // 写入用的是各档中间值，折算回来必须仍是同一档。
        for stars in 0..=5u8 {
            assert_eq!(rating_stars(rating_value(stars)), stars, "{stars} 星往返");
        }
    }

    #[test]
    fn authors_use_the_native_vector_and_clear_with_empty_value() {
        let change = DetailsMetadataChange::Authors(vec!["李明".into(), "Alex; K".into()]);
        assert_eq!(change.key(), PKEY_Author);
        assert_eq!(change.variant().unwrap().strings().unwrap(), ["李明", "Alex; K"]);
        assert!(DetailsMetadataChange::Authors(vec![]).variant().unwrap().strings().unwrap().is_empty());
    }

    #[test]
    fn metadata_titles_and_tags_use_their_native_variant_types() {
        let title = DetailsMetadataChange::Title("示例 🎨".into()).variant().unwrap();
        assert_eq!(title.text().unwrap().as_deref(), Some("示例 🎨"));
        let tags = DetailsMetadataChange::Tags(vec!["风景;雪".into(), "旅程".into()]).variant().unwrap();
        assert_eq!(tags.strings().unwrap(), ["风景;雪", "旅程"]);
        assert!(DetailsMetadataChange::Title(String::new()).variant().unwrap().empty());
        assert!(DetailsMetadataChange::Tags(Vec::new()).variant().unwrap().empty());
        assert!(DetailsMetadataChange::Title("a\0b".into()).variant().is_err());
    }

    /// PREV-2：备注 / 主题走与标题相同的 `VT_LPWSTR`，空串清除属性。
    #[test]
    fn comment_and_subject_write_through_their_own_property_keys() {
        assert_eq!(DetailsMetadataChange::Comment("备忘".into()).key(), PKEY_Comment);
        assert_eq!(DetailsMetadataChange::Subject("季度".into()).key(), PKEY_Subject);
        let comment = DetailsMetadataChange::Comment("备忘".into()).variant().unwrap();
        assert_eq!(comment.text().unwrap().as_deref(), Some("备忘"));
        let subject = DetailsMetadataChange::Subject("季度".into()).variant().unwrap();
        assert_eq!(subject.text().unwrap().as_deref(), Some("季度"));
        assert!(DetailsMetadataChange::Comment(String::new()).variant().unwrap().empty());
        assert!(DetailsMetadataChange::Subject(String::new()).variant().unwrap().empty());
        assert!(DetailsMetadataChange::Comment("a\0b".into()).variant().is_err());
    }

    #[test]
    fn windows_jpeg_property_handler_commits_and_reads_back_metadata() {
        struct TemporaryPhoto(std::path::PathBuf);
        impl Drop for TemporaryPhoto {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/FT-Fixture/04-缩略图/照片-01.jpg");
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .unwrap().as_nanos();
        let photo = TemporaryPhoto(std::env::temp_dir().join(format!("cabin-metadata-{}-{stamp}.jpg", std::process::id())));
        std::fs::copy(fixture, &photo.0).unwrap();
        let host = crate::ShellHost::spawn().unwrap();
        let initial = host.read_details_metadata(photo.0.clone(), CancelToken::new()).unwrap();
        assert!(initial.title_writable && initial.tags_writable);
        // 图片属性处理程序应报出像素尺寸；素材本身是 1024×768。
        assert_eq!(initial.dimensions, Some((1024, 768)), "应读到 System.Image 的像素尺寸");
        // 打印出来便于核对本机处理程序是否支持评级写入（不支持时下面的分支会跳过）。
        println!("rating_writable={}", initial.rating_writable);

        let title = "Cabin 属性写入";
        let snapshot = host.write_details_metadata(photo.0.clone(), initial,
            DetailsMetadataChange::Title(title.into())).unwrap().snapshot.unwrap();
        assert_eq!(snapshot.title.as_deref(), Some(title));
        let tags = vec![String::from("风景"), String::from("旅程")];
        let snapshot = host.write_details_metadata(photo.0.clone(), snapshot,
            DetailsMetadataChange::Tags(tags.clone())).unwrap().snapshot.unwrap();
        assert_eq!(snapshot.title.as_deref(), Some(title));
        assert_eq!(snapshot.tags, tags);

        // 评级写回是可选能力：属性处理程序不报告可写时 UI 不显示星级按钮。
        if snapshot.rating_writable {
            let snapshot = host.write_details_metadata(photo.0.clone(), snapshot,
                DetailsMetadataChange::Rating(4)).unwrap().snapshot.unwrap();
            assert_eq!(snapshot.rating, 4, "四星应原样读回");
            let snapshot = host.write_details_metadata(photo.0.clone(), snapshot,
                DetailsMetadataChange::Rating(0)).unwrap().snapshot.unwrap();
            assert_eq!(snapshot.rating, 0, "0 星应清除评级");
        }
    }
}

#[cfg(test)]
mod sharing_tests {
    use super::sharing_status;

    #[test]
    fn absent_sharing_properties_do_not_mean_unshared() {
        assert_eq!(sharing_status(None, None), None);
        assert_eq!(sharing_status(Some(99), Some(99)), None);
        assert_eq!(sharing_status(Some(0), None), Some("未共享"));
        assert_eq!(sharing_status(Some(1), None), Some("已共享"));
        assert_eq!(sharing_status(Some(2), None), Some("私有"));
        assert_eq!(sharing_status(Some(0), Some(4)), Some("已共享"));
        assert_eq!(sharing_status(None, Some(7)), Some("公开"));
    }
}
