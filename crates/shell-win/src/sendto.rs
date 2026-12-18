//! 「发送到」菜单的数据与调用。
//!
//! 原生资源管理器的「发送到」不是注册表里的一组固定谓词：菜单项来自两个 SendTo 文件夹
//! （`%APPDATA%\Microsoft\Windows\SendTo` 与 `%ProgramData%\Microsoft\Windows\SendTo`），
//! 里面多是快捷方式。桌面、文档、邮件和压缩文件夹的系统目标需要 Shell 数据对象，
//! 以一次拖放接收完整选区。普通快捷方式沿用关联程序的参数调用。
//!
//! Cabin 的 Win11 自绘弹层要自己画这一段，所以枚举与调用都在这里补齐；Win10 观感用的
//! 是 Shell 原生菜单，本来就有「发送到」，不走这条路径。

use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, POINTL};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, IDropTarget};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{
    BHID_DataObject, FOLDERID_SendTo, IShellFolder, SEE_MASK_FLAG_NO_UI, SHBindToParent,
    SHCreateShellItemArrayFromIDLists, SHELLEXECUTEINFOW, SHGetLocalizedName, SHLoadIndirectString,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HRESULT, HSTRING, PCWSTR};

use crate::{com, pidl, startup};

/// 这些系统占位文件注册了拖放处理程序，必须提交完整选区才能执行。
const SHELL_DROP_EXTENSIONS: [&str; 4] = ["desklink", "mydocs", "mapimail", "zfsendtotarget"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendToEntry {
    /// 菜单上显示的本地化名字，或去掉系统隐藏后缀的文件名。
    pub label: String,
    pub path: PathBuf,
}

/// 合并用户与公共 SendTo 文件夹，按名字排序。
///
/// 两边都读不到时返回空表：菜单里不出现「发送到」比出现一个点不动的空子菜单好。
pub fn send_to_entries() -> Vec<SendToEntry> {
    let mut merged: Vec<SendToEntry> = Vec::new();
    for dir in send_to_dirs() {
        for entry in entries_in(&dir) {
            // 同名项以用户目录为准（先读到的保留）。
            if merged
                .iter()
                .any(|existing| existing.label.eq_ignore_ascii_case(&entry.label))
            {
                continue;
            }
            merged.push(entry);
        }
    }
    merged.sort_by_key(|entry| entry.label.to_lowercase());
    merged
}

/// 两个 SendTo 目录：先用户、后公共。环境变量缺失就跳过那一份。
fn send_to_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::with_capacity(2);
    if let Ok(appdata) = std::env::var("APPDATA") {
        dirs.push(PathBuf::from(appdata).join("Microsoft/Windows/SendTo"));
    }
    if let Ok(program_data) = std::env::var("ProgramData") {
        dirs.push(PathBuf::from(program_data).join("Microsoft/Windows/SendTo"));
    }
    dirs
}

/// 枚举一个目录下的可发送项。
///
/// 只收文件：SendTo 里理论上不会出现目录，但坏掉的安装可能留下目录，
/// 点开一个目录不是「发送到」的语义。`desktop.ini` 是文件夹的显示配置，不画。
fn entries_in(dir: &Path) -> Vec<SendToEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut entries: Vec<SendToEntry> = read
        .filter_map(Result::ok)
        .filter_map(|item| {
            let path = item.path();
            let name = path.file_name()?.to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("desktop.ini") {
                return None;
            }
            let metadata = item.metadata().ok()?;
            if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_HIDDEN.0 != 0 {
                return None;
            }
            Some(SendToEntry {
                label: localized_label(&path).unwrap_or_else(|| label_for(&path)),
                path,
            })
        })
        .collect();
    entries.sort_by_key(|entry| entry.label.to_lowercase());
    entries
}

fn localized_label(path: &Path) -> Option<String> {
    let path = HSTRING::from(path.as_os_str());
    let mut module = [0; 260];
    let mut id = 0i32;
    // SAFETY: 这里读取文件夹的显示名称资源，无需创建 COM 对象。缓冲区在调用期间有效。
    unsafe { SHGetLocalizedName(&path, &mut module, &mut id) }.ok()?;
    let end = module.iter().position(|&unit| unit == 0)?;
    if end == 0 || id == 0 {
        return None;
    }
    let module = String::from_utf16_lossy(&module[..end]);
    let module = Path::new(&module);
    // 系统内置的 SendTo 项常以裸 DLL 名引用资源，应相对于系统目录解析。
    let module = if module.file_name() == Some(module.as_os_str()) {
        let mut dir = [0; 260];
        // SAFETY: 该缓冲区可写，API 返回实际使用的长度或所需容量。
        let len = unsafe { GetSystemDirectoryW(Some(&mut dir)) } as usize;
        if len == 0 || len >= dir.len() {
            return None;
        }
        PathBuf::from(String::from_utf16_lossy(&dir[..len])).join(module)
    } else {
        module.to_path_buf()
    };
    let resource = HSTRING::from(format!("@{},-{}", module.display(), id.unsigned_abs()));
    let mut label = [0; 512];
    // SAFETY: resource 是 NUL 结尾的资源引用，label 是调用期间有效的可写缓冲区。
    unsafe { SHLoadIndirectString(&resource, &mut label, None) }.ok()?;
    let end = label.iter().position(|&unit| unit == 0)?;
    (end != 0).then(|| String::from_utf16_lossy(&label[..end]))
}

/// 缺少本地化名称时，去掉系统隐藏后缀并保留其余文件名。
fn label_for(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let hidden = uses_shell_drop(path) || has_extension(path, "lnk");
    if !hidden {
        return name;
    }
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(name)
}

/// 执行一个「发送到」项：把 `items` 当作参数交给 Shell。
///
/// `ShellExecuteExW` 对快捷方式会先解析目标再传参；Office / 邮件客户端这类用 DDE 的
/// 目标可能阻塞几秒，调用方应在后台线程上跑（与打开文件同一条纪律）。
pub fn invoke_send_to(target: &Path, items: &[PathBuf]) -> PortResult<()> {
    if items.is_empty() {
        return Ok(());
    }
    let file = HSTRING::from(target.to_string_lossy().as_ref());
    let params = HSTRING::from(quote_command_line(items));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // 不弹系统的"找不到应用"错误框：失败原因交给状态栏，与打开文件一致。
        fMask: SEE_MASK_FLAG_NO_UI,
        lpVerb: windows::core::w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: 两个 HSTRING 在调用期间存活；`info` 的 cbSize 已按当前结构体版本填写。
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| PortError::Io(error.message()))?;
    Ok(())
}

/// 判断系统目标是否需要收到 Shell 数据对象。
pub fn uses_shell_drop(target: &Path) -> bool {
    SHELL_DROP_EXTENSIONS.iter().any(|extension| has_extension(target, extension))
}

fn has_extension(target: &Path, extension: &str) -> bool {
    target.extension().is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
}

fn is_mail_target(target: &Path) -> bool {
    has_extension(target, "mapimail")
}

pub(crate) fn mail_recipient() -> Option<PathBuf> {
    let dir = startup::known_folder_path(&FOLDERID_SendTo)?;
    let default = dir.join("Mail Recipient.MAPIMail");
    if default.is_file() {
        return Some(default);
    }
    // 系统允许本地化 SendTo 项的实际文件名，用类型识别邮件收件人。
    entries_in(&dir).into_iter().map(|entry| entry.path).find(|path| is_mail_target(path))
}

pub(crate) fn mail_available() -> bool {
    mail_recipient().is_some_and(|path| drop_target(&path).is_ok())
}

fn drop_target(target: &Path) -> PortResult<IDropTarget> {
    let buffer = pidl::OwnedPidl::new(&com::pidl_bytes(&EntryId::from(target))?)?;
    let mut child = std::ptr::null_mut();
    // SAFETY: 调用位于 Shell STA，child 由 SHBindToParent 指向仍存活的 PIDL 缓冲区。
    let folder: IShellFolder = unsafe { SHBindToParent(buffer.as_ptr(), Some(&mut child)) }
        .map_err(com::map_error)?;
    if child.is_null() {
        return Err(PortError::NotFound);
    }
    // SAFETY: 相对 PIDL 属于其父 Shell 文件夹，取得的接口由调用方持有。
    unsafe { folder.GetUIObjectOf(HWND::default(), &[child.cast_const()], None) }.map_err(com::map_error)
}

fn selected_data(items: &[EntryId]) -> PortResult<IDataObject> {
    let buffers = items.iter().map(|id| {
        com::pidl_bytes(id).and_then(|bytes| pidl::OwnedPidl::new(&bytes))
    }).collect::<PortResult<Vec<_>>>()?;
    let pointers: Vec<_> = buffers.iter().map(pidl::OwnedPidl::as_ptr).collect();
    // SAFETY: 每个绝对 PIDL 由 buffers 持有，Shell 复制成选区，再为整个选区生成 IDataObject。
    let selection = unsafe { SHCreateShellItemArrayFromIDLists(&pointers) }.map_err(com::map_error)?;
    // SAFETY: data handler 由当前 STA 创建，selection 在调用期间有效。
    unsafe { selection.BindToHandler(None, &BHID_DataObject) }.map_err(com::map_error)
}

pub(crate) fn drop_selection(target: &Path, items: &[EntryId]) -> PortResult<()> {
    if items.is_empty() || !uses_shell_drop(target) || items.iter().any(|id| id.as_path().is_none()) {
        return Err(PortError::Unsupported("此发送目标需要文件系统中的选区"));
    }
    if !target.is_file() {
        return Err(PortError::NotFound);
    }
    let target = drop_target(target)?;
    let data = selected_data(items)?;
    let point = POINTL::default();
    let allowed = DROPEFFECT_COPY | DROPEFFECT_LINK;
    let mut effect = allowed;
    // SAFETY: 目标和数据都是本 Shell STA 的对象。只允许复制或引用，保留源文件。
    unsafe { target.DragEnter(&data, MK_LBUTTON, point, &mut effect) }.map_err(com::map_error)?;
    if effect.0 & allowed.0 == 0 {
        // SAFETY: DragEnter 已成功，结束被目标拒绝的拖放。
        let _ = unsafe { target.DragLeave() };
        return Err(PortError::Io("系统发送目标拒绝了所选文件".to_string()));
    }
    effect = if effect.0 & DROPEFFECT_COPY.0 != 0 { DROPEFFECT_COPY } else { DROPEFFECT_LINK };
    // SAFETY: 当前拖放已被目标接受，data 与 effect 都在调用期间有效。
    match unsafe { target.Drop(&data, MODIFIERKEYS_FLAGS(0), point, &mut effect) } {
        Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(()),
        result => result.map_err(com::map_error),
    }
}

#[cfg(test)]
pub(crate) fn query_attachments(items: &[EntryId]) -> PortResult<()> {
    use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
    use windows::Win32::System::Ole::CF_HDROP;

    let data = selected_data(items)?;
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    };
    // SAFETY: data 在当前 Shell STA 上有效。这里只询问格式，不传数据给邮件或压缩程序。
    com::check(unsafe { data.QueryGetData(&format) }, "查询 SendTo 文件附件格式")
}

/// 把路径拼成命令行参数：每个都加引号，空格 / 逗号 / 方括号不需要再转义。
fn quote_command_line(items: &[PathBuf]) -> String {
    items
        .iter()
        .map(|path| format!("\"{}\"", path.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cabin-sendto-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建立临时目录");
        dir
    }

    #[test]
    fn labels_strip_only_system_hidden_extensions() {
        assert_eq!(label_for(Path::new("C:/x/Desktop (create shortcut).lnk")), "Desktop (create shortcut)");
        assert_eq!(label_for(Path::new("C:/x/Mail Recipient.MAPIMail")), "Mail Recipient");
        assert_eq!(
            label_for(Path::new("C:/x/Compressed (zipped) Folder.ZFSendToTarget")),
            "Compressed (zipped) Folder"
        );
        // 普通后缀保留：与资源管理器一致（`.bat` 会显示出来）。
        assert_eq!(label_for(Path::new("C:/x/backup.bat")), "backup.bat");
        // 没有后缀的名字原样保留。
        assert_eq!(label_for(Path::new("C:/x/Bluetooth")), "Bluetooth");
    }

    #[test]
    fn entries_in_skips_desktop_ini_and_directories() {
        let dir = scratch("list");
        std::fs::write(dir.join("Desktop (create shortcut).lnk"), b"").unwrap();
        std::fs::write(dir.join("Mail Recipient.MAPIMail"), b"").unwrap();
        std::fs::write(dir.join("desktop.ini"), b"").unwrap();
        std::fs::create_dir(dir.join("stray-folder")).unwrap();

        let labels: Vec<String> = entries_in(&dir)
            .into_iter()
            .map(|entry| entry.label)
            .collect();
        assert_eq!(labels, vec!["Desktop (create shortcut)", "Mail Recipient"]);
        assert_eq!(entries_in(&dir.join("missing")).len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn entries_in_sorts_case_insensitively() {
        let dir = scratch("sort");
        for name in ["beta.lnk", "Alpha.lnk", "gamma.lnk"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let labels: Vec<String> = entries_in(&dir)
            .into_iter()
            .map(|entry| entry.label)
            .collect();
        assert_eq!(labels, vec!["Alpha", "beta", "gamma"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_line_quotes_every_path() {
        let items = vec![
            PathBuf::from(r"C:\a b\one.txt"),
            PathBuf::from(r"D:\two.txt"),
        ];
        assert_eq!(
            quote_command_line(&items),
            r#""C:\a b\one.txt" "D:\two.txt""#
        );
        assert_eq!(quote_command_line(&[]), "");
    }

    #[test]
    fn invoking_without_items_is_a_no_op() {
        // 没有文件可发送时不该真的执行 SendTo 项（否则会打开邮件客户端空窗口）。
        assert!(invoke_send_to(Path::new("C:/missing/Mail Recipient.MAPIMail"), &[]).is_ok());
    }

    #[test]
    fn desktop_and_documents_are_shell_targets_with_hidden_extensions() {
        let desktop = Path::new("Desktop (create shortcut).DeskLink");
        let documents = Path::new("Documents.MyDocs");
        assert!(uses_shell_drop(desktop));
        assert!(uses_shell_drop(documents));
        assert_eq!(label_for(desktop), "Desktop (create shortcut)");
        assert_eq!(label_for(documents), "Documents");
    }

    #[test]
    fn native_send_to_attachment_format_accepts_files_from_different_folders() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap()
            .join("fixtures/FT-Fixture");
        let items = ["03-图标矩阵/sample.jpg", "04-缩略图/照片-01.jpg"]
            .map(|path| EntryId::from_path(root.join(path)));
        let host = crate::ShellHost::spawn().expect("启动 Shell STA");
        host.call(|reply| crate::Job::QuerySendToAttachments { items: items.to_vec(), reply })
            .expect("Shell 为整个选区提供 CF_HDROP");
    }

    #[test]
    fn only_special_send_to_types_use_the_native_data_object() {
        assert!(uses_shell_drop(Path::new("邮件收件人.MAPIMail")));
        assert!(uses_shell_drop(Path::new("压缩文件夹.ZFSendToTarget")));
        assert!(!uses_shell_drop(Path::new("Fax Recipient.lnk")));
    }
}
