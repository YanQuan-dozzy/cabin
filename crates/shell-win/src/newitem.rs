//! Win11 命令栏与 Win10 Ribbon 共用的「新建」类型。标准模板取自 ShellNew 注册。

use std::path::PathBuf;

use cabin_core::ports::{IconBitmap, NewFileContents, PortError, PortResult};
use cabin_fs_win::{RegistryKey, enum_subkeys, open_subkey};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, REG_ROUTINE_FLAGS, RRF_RT_REG_BINARY, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::Shell::{
    ASSOCF_NONE, ASSOCSTR_FRIENDLYDOCNAME, AssocQueryStringW, SHLoadIndirectString,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetMenuItemCount, MF_SEPARATOR,
    MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

/// 一条「新建」类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewItemType {
    /// 菜单文字：`文件夹`、`文本文档` …
    pub label: String,
    /// 扩展名（不含点）。空表示文件夹。
    pub ext: String,
    /// `ShellNew\IconPath` 指定的原生图标资源。
    pub icon_path: Option<String>,
    /// 所选项目的创建方式。
    pub kind: NewItemKind,
}

/// Cabin 菜单可以执行的创建方式。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewItemKind {
    Folder,
    File(NewFileContents),
    Shortcut,
}

impl NewItemType {
    /// 新项的默认名字（未去重）。原生是「新建」+ 类型名 + 扩展名。
    pub fn base_name(&self) -> String {
        if self.ext.is_empty() {
            "新建文件夹".to_string()
        } else {
            format!("新建{}.{}", self.label, self.ext)
        }
    }
}

/// 枚举可新建的类型：`文件夹` 排第一（原生如此），其余按显示名排序。
pub fn new_item_types() -> Vec<NewItemType> {
    let mut types = vec![NewItemType {
        label: "文件夹".to_string(),
        ext: String::new(),
        kind: NewItemKind::Folder,
        icon_path: None,
    }];

    for key in key_names(HKEY_CLASSES_ROOT) {
        let Some(plain) = key.strip_prefix('.') else { continue };
        if plain.is_empty() || plain.len() > 16 || plain.contains(['.', '/', '\\', ':']) {
            continue;
        }
        if let Some(item) = registered_type(&key, plain) {
            types.push(item);
        }
    }

    if !types.iter().any(|item| item.ext == "bmp") {
        // Win11 打包版画图可通过应用清单注册新建入口。桌面注册表缺项时仍可创建空白位图。
        types.push(NewItemType {
            label: friendly_name("bmp").unwrap_or_else(|| "BMP 文件".to_string()),
            ext: "bmp".to_string(),
            icon_path: None,
            kind: NewItemKind::File(NewFileContents::Data(blank_bitmap())),
        });
    }

    types[1..].sort_by(|a, b| a.label.cmp(&b.label));
    types
}

fn registered_type(key: &str, ext: &str) -> Option<NewItemType> {
    let extension = open_key(HKEY_CLASSES_ROOT, key)?;
    let registration = |root, sub: &str| {
        let shell_new = open_key(root, sub)?;
        let kind = creation_kind(shell_new.0, ext)?;
        Some(NewItemType {
            label: ["ItemName", "MenuText"]
                .into_iter()
                .find_map(|name| string_value(shell_new.0, name).and_then(display_label))
                .or_else(|| friendly_name(ext))
                .unwrap_or_else(|| ext.to_ascii_uppercase()),
            ext: ext.to_ascii_lowercase(),
            icon_path: string_value(shell_new.0, "IconPath").filter(|path| !path.is_empty()),
            kind,
        })
    };

    let matching_class = || {
            let prog_id = string_value(extension.0, "").filter(|name| !name.is_empty())?;
            let sub = format!(r"{prog_id}\ShellNew");
            registration(extension.0, &sub).or_else(|| registration(HKEY_CLASSES_ROOT, &sub))
    };
    matching_class()
        .or_else(|| registration(extension.0, "ShellNew"))
        .or_else(|| {
            // ZIP 的 CompressedFolder 注册在扩展名的子键中，即使默认应用已更改也可能仍存在。
            key_names(extension.0)
                .into_iter()
                .find_map(|candidate| registration(extension.0, &format!(r"{candidate}\ShellNew")))
        })
}

fn creation_kind(key: HKEY, ext: &str) -> Option<NewItemKind> {
    if ext.eq_ignore_ascii_case("lnk") {
        return Some(NewItemKind::Shortcut);
    }
    if ext.eq_ignore_ascii_case("library-ms") {
        return Some(NewItemKind::File(NewFileContents::Library));
    }
    // 对注册了自定义向导的项目，由系统经典背景菜单处理其专用交互。
    if string_value(key, "Command").is_some() || string_value(key, "Handler").is_some() {
        return None;
    }
    if string_value(key, "Directory").is_some() {
        return Some(NewItemKind::Folder);
    }
    if string_value(key, "NullFile").is_some() {
        return Some(NewItemKind::File(NewFileContents::Empty));
    }
    if let Some(name) = string_value(key, "FileName").filter(|name| !name.is_empty()) {
        return Some(NewItemKind::File(NewFileContents::Template(PathBuf::from(name))));
    }
    let mut size = 0;
    registry_value(key, "Data", RRF_RT_REG_BINARY, None, &mut size)?;
    // 注册表模板应当很小。文件模板使用 FileName 独立存储。
    if size == 0 || size > 1024 * 1024 {
        return None;
    }
    let mut data = vec![0u8; size as usize];
    registry_value(key, "Data", RRF_RT_REG_BINARY, Some(data.as_mut_ptr().cast()), &mut size)?;
    data.truncate(size as usize);
    Some(NewItemKind::File(NewFileContents::Data(data)))
}

fn blank_bitmap() -> Vec<u8> {
    // BMP 头（14 字节）、BITMAPINFOHEADER（40 字节）、一个白色 BGR 像素和一个填充字节。
    let mut bmp = vec![0u8; 58];
    bmp[..2].copy_from_slice(b"BM");
    bmp[2] = 58;
    bmp[10] = 54;
    bmp[14] = 40;
    bmp[18] = 1;
    bmp[22] = 1;
    bmp[26] = 1;
    bmp[28] = 24;
    bmp[34] = 4;
    bmp[54..57].fill(255);
    bmp
}

/// 一项「新建」类型在经典菜单里的图标：优先 `ShellNew\IconPath`，否则按扩展名问 Shell；
/// 文件夹用系统文件夹图标。失败返回 `None`（该行留空）。
fn new_item_icon(item: &NewItemType, edge: u32) -> Option<IconBitmap> {
    if matches!(&item.kind, NewItemKind::Folder) {
        return crate::icon::load_folder(edge).ok();
    }
    if let Some(path) = item.icon_path.as_deref().filter(|path| !path.is_empty()) {
        if let Ok(icon) = crate::icon::load_registered(path, edge) {
            return Some(icon);
        }
    }
    if item.ext.is_empty() {
        return None;
    }
    crate::icon::load_file_type(&item.ext, edge).ok()
}

/// 弹出「新建」菜单，返回选中项的下标；取消返回 `None`。
///
/// 模态：必须在 UI 线程上调用并传入宿主窗口。
pub fn new_item_menu(owner: isize, types: &[NewItemType]) -> PortResult<Option<usize>> {
    // 位图必须在菜单之后释放：`bitmaps` 先声明，DestroyMenu 在函数末尾（或错误分支）先执行。
    let mut bitmaps = crate::menu_icon::MenuBitmaps::default();
    let edge = crate::menu_icon::menu_icon_edge(owner_window(owner));
    // SAFETY: 创建后在下面对应 `DestroyMenu`；菜单句柄不跨线程。
    let menu = unsafe { CreatePopupMenu() }
        .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))?;

    for (index, item) in types.iter().enumerate() {
        // 0 是 `TrackPopupMenuEx` 的取消返回值，命令号从 1 开始。
        let command = index + 1;
        // 原生的第一项「文件夹」与其余项之间没有分隔线，但「新建项目」菜单本身会先列
        // 常用类型；这里用一条分隔线把「文件夹」和文件类型分开，扫起来更快。
        if index == 1 {
            // SAFETY: menu 有效。
            unsafe {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
        }
        // 图标按位置挂：追加前先记下当前项数，分隔线也占一个位置。
        // SAFETY: menu 有效，只读项数。
        let position = unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32;
        let label = wide(&item.label);
        // SAFETY: label 在调用期间存活；menu 有效。
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, command, PCWSTR(label.as_ptr()));
        }
        // 原生的「新建」每项都带文件类型图标（文件夹是系统文件夹图标）；取不到就留空，
        // 不因为一个图标失败让整张菜单弹不出来。
        if let Some(icon) = new_item_icon(item, edge) {
            bitmaps.attach(menu, position, &icon, edge);
        }
    }

    let mut point = windows::Win32::Foundation::POINT::default();
    // SAFETY: point 是本函数的局部变量。
    let positioned = unsafe { GetCursorPos(&mut point) }.is_ok();
    if !positioned {
        // SAFETY: 与 CreatePopupMenu 配对。
        unsafe {
            let _ = DestroyMenu(menu);
        }
        return Err(PortError::Io("GetCursorPos 失败".to_string()));
    }

    // SAFETY: menu 已填充且有效；`TPM_RETURNCMD` 让返回值直接是命令号。
    let command = unsafe {
        TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD.0 | TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0,
            point.x,
            point.y,
            owner_window(owner),
            None,
        )
    }
    .0 as usize;

    // SAFETY: 与 CreatePopupMenu 配对；取消也要销毁。
    unsafe {
        let _ = DestroyMenu(menu);
    }

    Ok(command.checked_sub(1).filter(|index| *index < types.len()))
}

fn key_names(root: HKEY) -> Vec<String> {
    // `ERROR_MORE_DATA` 的扩容与重试由 `cabin_fs_win::enum_subkeys` 统一处理：
    // 旧写法在这里先把下标加了 1 再 `continue`，超长名字会连带跳过下一个键。
    enum_subkeys(root)
        .iter()
        .map(|name| String::from_utf16_lossy(name))
        .collect()
}

/// 打开 `parent` 下的 `sub`（宽字符字符串），句柄交给 `cabin_fs_win::RegistryKey` 关闭。
///
/// 注册表句柄的关闭与子键枚举只有一份实现（`cabin_fs_win`），这里不再各写一遍。
fn open_key(parent: HKEY, sub: &str) -> Option<RegistryKey> {
    open_subkey(parent, &sub.encode_utf16().collect::<Vec<_>>())
}

fn registry_value(
    key: HKEY,
    name: &str,
    flags: REG_ROUTINE_FLAGS,
    data: Option<*mut core::ffi::c_void>,
    size: &mut u32,
) -> Option<()> {
    let name = wide(name);
    // SAFETY: data 为 None 时只查询字节数；否则调用方提供与 size 对应的缓冲区。
    unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            PCWSTR(name.as_ptr()),
            flags,
            None,
            data,
            Some(size),
        )
    }
    .ok()
    .ok()
}

/// 环境变量由 RegGetValueW 展开，空串也算已注册（`NullFile` 就是空串）。
fn string_value(key: HKEY, name: &str) -> Option<String> {
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut size = 0;
    registry_value(key, name, flags, None, &mut size)?;
    if size > 64 * 1024 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
    size = (buffer.len() * size_of::<u16>()) as u32;
    registry_value(key, name, flags, Some(buffer.as_mut_ptr().cast()), &mut size)?;
    Some(String::from_utf16_lossy(before_nul(&buffer)))
}

fn display_label(text: String) -> Option<String> {
    let label = if text.starts_with('@') {
        let text = wide(&text);
        let mut buffer = [0u16; 512];
        // SAFETY: 输入以 NUL 结尾，输出缓冲区在调用期间有效。
        unsafe { SHLoadIndirectString(PCWSTR(text.as_ptr()), &mut buffer, None) }.ok()?;
        String::from_utf16_lossy(before_nul(&buffer))
    } else {
        text
    };
    let label = label.split('\t').next()?.replace('&', "");
    (!label.trim().is_empty()).then_some(label)
}

fn before_nul(text: &[u16]) -> &[u16] {
    &text[..text.iter().position(|&unit| unit == 0).unwrap_or(text.len())]
}

/// `AssocQueryString` 的友好类型名（`文本文档` / `PNG 文件` …）；查不到就用扩展名大写。
fn friendly_name(ext: &str) -> Option<String> {
    let assoc = wide(&format!(".{ext}"));
    let mut len = 0;
    // SAFETY: 不传输出缓冲区，仅查询包括终止位在内的字符数。
    let sized = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_FRIENDLYDOCNAME,
            PCWSTR(assoc.as_ptr()),
            None,
            None,
            &mut len,
        )
    };
    if sized.is_err() || len <= 1 {
        return None;
    }

    let mut buffer = vec![0u16; len as usize];
    // SAFETY: buffer 与 len 一致，失败时不使用输出。
    let read = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_FRIENDLYDOCNAME,
            PCWSTR(assoc.as_ptr()),
            None,
            Some(windows::core::PWSTR(buffer.as_mut_ptr())),
            &mut len,
        )
    };
    if read.is_err() || len as usize > buffer.len() {
        return None;
    }
    let value = before_nul(&buffer);
    (!value.is_empty()).then(|| String::from_utf16_lossy(value))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 菜单 owner：调用方没有窗口时退回 `NULL`。
fn owner_window(owner: isize) -> HWND {
    if owner != 0 {
        HWND(owner as *mut core::ffi::c_void)
    } else {
        HWND::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_name_matches_explorer_shape() {
        let folder = NewItemType {
            label: "文件夹".to_string(),
            ext: String::new(),
            icon_path: None,
            kind: NewItemKind::Folder,
        };
        assert_eq!(folder.base_name(), "新建文件夹");

        let text = NewItemType {
            label: "文本文档".to_string(),
            ext: "txt".to_string(),
            icon_path: None,
            kind: NewItemKind::File(NewFileContents::Empty),
        };
        assert_eq!(text.base_name(), "新建文本文档.txt");
    }

    /// 真机注册表里至少有「文件夹」和 txt：没有 txt 关联的窗口镜像极少，
    /// 但没有也不要判失败——这一条只保证「不 panic、文件夹排第一」。
    #[test]
    fn menu_always_offers_a_folder_first() {
        let types = new_item_types();
        assert_eq!(types[0].ext, "", "原生把「文件夹」放在第一项");
        assert!(types.iter().all(|item| !item.label.is_empty()));
    }
}
