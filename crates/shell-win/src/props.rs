//! 属性对话框的数据源：`IShellItem2` 的常用属性。
//!
//! 为什么不弹系统属性页：`SHObjectProperties` 会创建模态属性表并泵消息，而我们这条 STA
//! 线程从不泵消息，会直接冻住整条 Shell 队列。所以只读常用
//! 属性，界面由 UI 层自绘。
//!
//! 取不到的属性直接跳过：虚拟位置、盘根、某些文件系统对 `PKEY_Size` / `PKEY_DateCreated`
//! 本来就没有值，这不是错误。

use std::ffi::c_void;

use cabin_core::entry::{FileAttrs, FileTime, attributes_display_text, attributes_text};
use cabin_core::id::EntryId;
use cabin_core::ports::{PortResult, PropertyItem, PropertyKey, PropValue};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_DateCreated, PKEY_DateModified, PKEY_FileAttributes, PKEY_ItemFolderPathDisplay,
    PKEY_ItemNameDisplay, PKEY_ItemTypeText, PKEY_Size,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::{PropVariantClear, PropVariantToInt32};
use windows::Win32::UI::Shell::IShellItem2;
use windows::Win32::UI::Shell::PropertiesSystem::PSGetPropertyKeyFromName;
use windows::core::{Interface, w};

use crate::com;

/// 文件属性里的 `FILE_ATTRIBUTE_DIRECTORY`。core 的 `FileAttrs` 也有，但这里只判一位。
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;

/// 按列表所需的列选择读取范围，回收站默认六列不必启动文档和媒体属性处理程序。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnRead {
    #[default]
    General,
    RecycleBin,
    RecycleBinExtended,
}

/// 详细信息列用的属性文本：标记、作者、标题、版权、艺术家、专辑、拍摄日期、评级、时长、备注与主题。
///
/// 一次请求带整批条目，避免每个文件往返一次 Shell 线程；读不到的项留空串 / 零值。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryPropertyText {
    pub id: EntryId,
    pub tags: String,
    pub authors: String,
    pub title: String,
    pub date_taken: FileTime,
    /// 星数（0 = 未评级）。
    pub rating: u8,
    pub copyright: String,
    pub artist: String,
    pub album: String,
    /// 时长（100ns 刻度）。0 = 没有该属性。
    pub duration: u64,
    /// 系统「备注」（`PKEY_Comment`）。
    pub comment: String,
    /// 系统「主题」（`PKEY_Subject`）。
    pub subject: String,
    /// 回收站项的原始位置（`System.Recycle.DeletedFrom`）。
    pub original_location: String,
    /// 回收站项的删除时间（`System.Recycle.DateDeleted`）。
    pub date_deleted: FileTime,
    pub recycle: Option<cabin_core::app::RecycleDetails>,
    /// 追加属性列（VIEW-2）的展示文本与排序键。
    pub extras: Vec<(cabin_core::settings::ColumnId, cabin_core::columns::ExtraValue)>,
    pub sharing: cabin_core::entry::SharingInfo,
}

/// 批量读取属性列。失败的项返回空值，不会让整批失败。
pub(crate) fn entry_property_texts(ids: &[(EntryId, bool)], mode: ColumnRead) -> Vec<EntryPropertyText> {
    ids.iter()
        .map(|(id, fast_only)| {
            let properties = com::item(id)
                .and_then(|item| item.cast::<IShellItem2>().map_err(com::map_error))
                .map(|item| crate::details_metadata::read_column_properties(&item, *fast_only, mode))
                .unwrap_or_default();
            EntryPropertyText {
                id: id.clone(),
                tags: properties.tags,
                authors: properties.authors,
                title: properties.title,
                date_taken: properties.date_taken,
                rating: properties.rating,
                copyright: properties.copyright,
                artist: properties.artist,
                album: properties.album,
                duration: properties.duration,
                comment: properties.comment,
                subject: properties.subject,
                original_location: properties.original_location,
                date_deleted: properties.date_deleted,
                recycle: properties.recycle,
                extras: properties.extras,
                sharing: properties.sharing,
            }
        })
        .collect()
}

pub(crate) fn read(id: &EntryId) -> PortResult<Vec<PropertyItem>> {
    let item: IShellItem2 = com::item(id)?.cast().map_err(com::map_error)?;
    let mut items = Vec::new();

    if let Some(text) = string_prop(&item, &PKEY_ItemNameDisplay) {
        push(&mut items, PropertyKey::Name, PropValue::Text(text));
    }
    if let Some(text) = string_prop(&item, &PKEY_ItemTypeText) {
        push(&mut items, PropertyKey::Type, PropValue::Text(text));
    }
    if let Some(text) = string_prop(&item, &PKEY_ItemFolderPathDisplay) {
        push(&mut items, PropertyKey::Location, PropValue::Text(text));
    }

    // SAFETY: `item` 在 STA 线程上有效；只传属性键，不转移所有权。
    let attributes = unsafe { item.GetUInt32(&PKEY_FileAttributes) }.ok();
    if !attributes.is_some_and(|bits| bits & FILE_ATTRIBUTE_DIRECTORY != 0) {
        // 文件夹的 PKEY_Size 在多数实现里是 0 或直接失败，显示「0 字节」只会误导。
        // SAFETY: 同上。
        if let Ok(size) = unsafe { item.GetUInt64(&PKEY_Size) } {
            push(&mut items, PropertyKey::Size, PropValue::Size(size));
        }
    }

    if let Some(time) = time_prop(&item, &PKEY_DateModified) {
        push(&mut items, PropertyKey::DateModified, PropValue::Time(time));
    }
    if let Some(time) = time_prop(&item, &PKEY_DateCreated) {
        push(&mut items, PropertyKey::DateCreated, PropValue::Time(time));
    }
    if let Some(bits) = attributes {
        push(
            &mut items,
            PropertyKey::Attributes,
            // 组合串按词元翻译，与属性列 / 分组标题 / 详细信息窗格同一份规则。
            PropValue::Text(attributes_display_text(&attributes_text(FileAttrs(bits)))),
        );
    }

    Ok(items)
}

/// 卷的 BitLocker 状态。Shell 未提供属性或返回未识别的枚举值时留空。
pub(crate) fn bitlocker_status(id: &EntryId) -> PortResult<Option<&'static str>> {
    let mut key = PROPERTYKEY::default();
    // SAFETY: 属性名是以 NUL 结尾的静态 UTF-16 字符串，key 只作为出参。
    if unsafe { PSGetPropertyKeyFromName(w!("System.Volume.BitLockerProtection"), &mut key) }
        .is_err()
    {
        return Ok(None);
    }
    let item: IShellItem2 = com::item(id)?.cast().map_err(com::map_error)?;
    // SAFETY: item 在当前 STA 上使用。属性值可能以不同的整型返回，由属性系统转换和释放。
    let status = unsafe {
        item.GetProperty(&key).ok().and_then(|mut value| {
            let status = PropVariantToInt32(&value).ok();
            let _ = PropVariantClear(&mut value);
            status
        })
    };
    // 此处是 Shell 属性枚举，与 WMI 的 ProtectionStatus 编码不同。
    // 状态含义见 Chromium 的 platform_utils_win.cc / BitLockerStatus。
    Ok(match status {
        Some(1) => Some("开启"),
        Some(2) => Some("关闭"),
        Some(3) => Some("正在加密"),
        Some(4) => Some("正在解密"),
        Some(5) => Some("已暂停"),
        Some(6) => Some("已锁定"),
        _ => None,
    })
}

fn push(items: &mut Vec<PropertyItem>, key: PropertyKey, value: PropValue) {
    items.push(PropertyItem { key, value });
}

pub(crate) fn string_prop(item: &IShellItem2, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: `item` 有效；返回的 PWSTR 由 COM 任务分配器持有，下面成对释放。
    let raw = unsafe { item.GetString(key) }.ok()?;
    // SAFETY: GetString 保证指针可读到结尾 0；释放前先拷成 Rust 字符串。
    let text = unsafe { raw.to_string() }.ok();
    // SAFETY: 与 GetString 的分配约定配对，且只释放一次。
    unsafe { CoTaskMemFree(Some(raw.0 as *const c_void)) };
    text.filter(|value| !value.is_empty())
}

fn time_prop(item: &IShellItem2, key: &PROPERTYKEY) -> Option<FileTime> {
    // SAFETY: `item` 在 STA 线程上有效；GetFileTime 只读，不转移所有权。
    let time = unsafe { item.GetFileTime(key) }.ok()?;
    Some(FileTime(
        ((time.dwHighDateTime as i64) << 32) | time.dwLowDateTime as i64,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::ports::ShellPort;
    use std::path::PathBuf;

    fn temp_file(tag: &str, contents: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-props-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        let path = dir.join("sample.txt");
        std::fs::write(&path, contents).expect("写临时文件");
        path
    }

    #[test]
    fn reads_common_properties_for_a_real_file() {
        let path = temp_file("common", b"hello");
        let id = EntryId::from_path(std::path::Path::new(&path));
        // 必须走 Shell 单例线程：属性读取依赖 COM，本测试线程没有 CoInitialize。
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let items = host
            .properties(&id)
            .unwrap_or_else(|error| panic!("读属性应成功：{error:?}"));

        let value = |key: PropertyKey| {
            items
                .iter()
                .find(|item| item.key == key)
                .map(|item| item.value.clone())
        };
        assert_eq!(
            value(PropertyKey::Name),
            Some(PropValue::Text("sample.txt".to_string()))
        );
        assert_eq!(value(PropertyKey::Size), Some(PropValue::Size(5)));
        assert!(matches!(
            value(PropertyKey::DateModified),
            Some(PropValue::Time(_))
        ));
        assert!(matches!(
            value(PropertyKey::Attributes),
            Some(PropValue::Text(_))
        ));

        if let Some(PropValue::Text(location)) = value(PropertyKey::Location) {
            assert!(
                location.contains("cabin-props-"),
                "位置应当包含临时目录：{location}"
            );
        }

        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn selected_sharing_reads_typed_keys_on_the_shell_thread() {
        let path = temp_file("sharing", b"hello");
        let id = EntryId::from_path(std::path::Path::new(&path));
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let info = host.selected_sharing(id.clone()).expect("应能读取本地共享属性存储");
        let rows = host.entry_property_texts(&[id]).expect("应能读取属性列");
        assert_eq!(rows[0].sharing, info);
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn batch_property_texts_return_one_row_per_item() {
        let path = temp_file("batch", b"hello");
        let id = EntryId::from_path(std::path::Path::new(&path));
        // 属性存储需要 COM，必须走 Shell 单例线程。
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let rows = host
            .entry_property_texts(std::slice::from_ref(&id))
            .unwrap_or_else(|error| panic!("批量读属性应成功：{error:?}"));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        // 普通文本文件通常没有标记 / 作者 / 标题；这里只确认字段可读，不假设具体格式支持。
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn attribute_text_marks_common_flags() {
        assert_eq!(attributes_text(FileAttrs::HIDDEN), "隐藏");
        assert_eq!(
            attributes_text(FileAttrs::READONLY | FileAttrs::HIDDEN),
            "只读、隐藏"
        );
        assert_eq!(attributes_text(FileAttrs::default()), "普通");
    }
}
