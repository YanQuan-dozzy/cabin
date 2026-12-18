//! 让 Windows 注册的压缩文件夹在 Cabin 的 Shell 命名空间中打开。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use cabin_core::archive::is_archive_path;
use cabin_core::id::{EntryId, Pidl};
use cabin_core::ports::PortResult;
use windows::Win32::UI::Shell::{ASSOCF_NOTRUNCATE, ASSOCSTR_PROGID, AssocQueryStringW};
use windows::core::{PCWSTR, PWSTR};

use crate::com;

pub(super) fn resolve_archive_folder(item: &EntryId) -> PortResult<Option<EntryId>> {
    let Some(path) = item.as_path().filter(|path| is_archive_path(path)) else {
        return Ok(None);
    };
    if !native_association(path) {
        // 用户改用第三方归档工具时，仍让默认程序处理扩展名。
        return Ok(None);
    }
    let pidl = com::pidl_bytes(item)?;
    com::folder_from_pidl(&pidl)?;
    Ok(Some(EntryId::from_pidl(Pidl::from_bytes(pidl))))
}

fn native_association(path: &Path) -> bool {
    association_progid(path).is_some_and(|name| {
        ["CompressedFolder", "ArchiveFolder", "CABFolder"]
            .iter().any(|class| name.eq_ignore_ascii_case(class))
    })
}

/// 系统给这个扩展名登记的 ProgID。`None` 表示没有关联，或查询失败。
///
/// 单独拆出来是为了让关联探测能打印 ProgID：26H2 的新格式是否沿用
/// `ArchiveFolder` 只能靠实机记录（批次 G 决策卡 §1 第 3 门）。
fn association_progid(path: &Path) -> Option<String> {
    let ext = path.extension()?;
    let extension: Vec<u16> = std::iter::once(u16::from(b'.'))
        .chain(ext.encode_wide())
        .chain([0])
        .collect();
    let mut name = [0u16; 128];
    let mut len = name.len() as u32;
    // SAFETY: 扩展名以 NUL 结尾。缓冲区大小按 UTF-16 单元传给 Shell。
    let status = unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE,
            ASSOCSTR_PROGID,
            PCWSTR(extension.as_ptr()),
            PCWSTR::null(),
            Some(PWSTR(name.as_mut_ptr())),
            &mut len,
        )
    };
    if status.is_err() {
        return None;
    }
    let end = name.iter().position(|unit| *unit == 0).unwrap_or(name.len());
    let name = String::from_utf16_lossy(&name[..end]);
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::ports::{CancelToken, ShellPort};
    use std::ffi::OsString;

    #[test]
    fn registered_zip_is_browsable_as_a_shell_folder_without_launching_an_app() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .expect("系统时间").as_nanos();
        let dir = std::env::temp_dir().join(format!("cabin-archive-folder-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(dir.join("子目录")).expect("创建测试目录");
        std::fs::write(dir.join("子目录").join("inside.txt"), b"test").expect("写入测试文件");
        let path = dir.join("档案.zip");
        crate::compress_zip(&path, &dir, &[OsString::from("子目录")]).expect("创建 ZIP");
        let host = crate::ShellHost::spawn().expect("Shell STA");
        let folder = host.resolve_archive_folder(&EntryId::from(path.as_path())).expect("识别压缩文件夹");
        if native_association(&path) {
            let folder = folder.expect("系统 ZIP 关联应能绑定");
            let entries = host.enum_folder(&folder, &CancelToken::new()).expect("枚举 ZIP");
            let subfolder = entries.iter().find(|entry| entry.is_dir && entry.name() == "子目录")
                .expect("归档里的子目录");
            let files = host.enum_folder(&subfolder.id, &CancelToken::new()).expect("枚举子目录");
            assert!(files.iter().any(|entry| entry.name() == "inside.txt"));
        } else {
            assert!(folder.is_none(), "自选默认程序的 ZIP 不进入 Cabin 命名空间");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 七个归档扩展名的关联探测：ProgID、`SystemFileAssociations\.<ext>\CLSID`，
    /// 以及「有系统关联才进 Cabin 命名空间」这条既有契约。
    ///
    /// 只有本机能可靠生成的格式（ZIP、TAR.GZ）走完整断言；其余格式（7z / cpio / xar /
    /// uu / nupkg）没有可靠生成器，只记录探测结果——给空文件伪造「能枚举」是假绿。
    #[test]
    fn archive_association_probe_covers_every_supported_extension() {
        use cabin_core::archive::{ArchiveFormat, ArchiveOptions};

        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .expect("系统时间").as_nanos();
        let dir = std::env::temp_dir().join(format!("cabin-archive-probe-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(dir.join("子目录")).expect("创建测试目录");
        std::fs::write(dir.join("子目录").join("inside.txt"), b"test").expect("写入测试文件");
        let host = crate::ShellHost::spawn().expect("Shell STA");

        // `.gz` 对应 TAR.GZ：系统按最后一个扩展名登记关联。
        for ext in ["zip", "7z", "gz", "cpio", "xar", "uu", "nupkg"] {
            let path = dir.join(format!("样例.{ext}"));
            let built = match ext {
                "zip" => match crate::compress_zip(&path, &dir, &[OsString::from("子目录")]) {
                    Ok(()) => true,
                    Err(error) => {
                        eprintln!("{ext}: 生成样本失败：{error:?}");
                        false
                    }
                },
                "gz" => match crate::compress_archive_cancellable(
                    &path,
                    &dir,
                    &[OsString::from("子目录")],
                    ArchiveOptions::new(ArchiveFormat::TarGzip),
                    &CancelToken::new(),
                ) {
                    Ok(()) => true,
                    Err(error) => {
                        eprintln!("{ext}: 生成样本失败：{error:?}");
                        false
                    }
                },
                // 没有生成器：空文件只用来探测关联，不参与绑定断言。
                // 这里必须返回 false，否则会拿空样本走「有生成器」分支去断言顶层内容。
                _ => {
                    if let Err(error) = std::fs::write(&path, b"") {
                        eprintln!("{ext}: 写探测文件失败：{error:?}");
                    }
                    false
                }
            };
            let progid = association_progid(&path);
            let clsid = archive_association_clsid(ext);
            let native = native_association(&path);
            let probe = host.resolve_archive_folder(&EntryId::from(path.as_path()));
            eprintln!(
                "{ext}: 已生成={built} ProgID={progid:?} CLSID={clsid:?} 系统关联={native} 绑定={:?}",
                probe.as_ref().map(|folder| folder.is_some()),
            );
            match (native, built) {
                (false, _) => {
                    let folder = probe.expect("没有系统关联时不应报错");
                    assert!(folder.is_none(), "{ext} 没有系统关联时必须交回默认程序");
                }
                (true, true) => {
                    let folder = probe.expect("有系统关联时应能解析")
                        .expect("有系统关联时不应退回默认程序");
                    let entries = host.enum_folder(&folder, &CancelToken::new()).expect("枚举归档");
                    assert!(
                        entries.iter().any(|entry| entry.is_dir && entry.name() == "子目录"),
                        "{ext} 的顶层应能看到子目录"
                    );
                }
                (true, false) => {
                    eprintln!("{ext}: 系统有归档关联，但本机没有可生成的样本，绑定与枚举待实机补测");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `SystemFileAssociations\.<ext>\CLSID` 的默认值，只供人工抄进实测记录。
    fn archive_association_clsid(ext: &str) -> Option<String> {
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
        use windows::core::HSTRING;

        let key = HSTRING::from(format!(r"SystemFileAssociations\.{ext}\CLSID"));
        let mut buffer = [0u16; 256];
        let mut length = std::mem::size_of_val(&buffer) as u32;
        // SAFETY: key 以 NUL 结尾；输出缓冲区是本地数组，长度按字节传入。
        let status = unsafe {
            RegGetValueW(
                HKEY_CLASSES_ROOT,
                PCWSTR(key.as_ptr()),
                PCWSTR::null(),
                RRF_RT_REG_SZ,
                None,
                Some(buffer.as_mut_ptr().cast()),
                Some(&mut length),
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let end = buffer.iter().position(|unit| *unit == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }

    #[test]
    fn shell_zip_clipboard_preserves_namespace_identity_and_copies_to_disk() {
        use cabin_core::clipboard::{ClipMode, ClipboardContent};
        use cabin_core::ports::FileOp;

        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
            .expect("系统时间").as_nanos();
        let dir = std::env::temp_dir().join(format!("cabin-archive-clipboard-{}-{stamp}", std::process::id()));
        let output = dir.join("out");
        std::fs::create_dir_all(&output).expect("创建测试目录");
        std::fs::write(dir.join("内容.txt"), b"clipboard payload").expect("写入测试文件");
        let archive = dir.join("归档.zip");
        crate::compress_zip(&archive, &dir, &[OsString::from("内容.txt")]).expect("创建 ZIP");
        if native_association(&archive) {
            let host = crate::ShellHost::spawn().expect("Shell STA");
            let folder = host.resolve_archive_folder(&EntryId::from(archive.as_path()))
                .expect("解析 ZIP").expect("原生 ZIP 关联支持浏览");
            let files = host.enum_folder(&folder, &CancelToken::new()).expect("枚举 ZIP");
            let file = files.iter().find(|entry| entry.name() == "内容.txt").expect("ZIP 内的源文件");
            let content = ClipboardContent::new(ClipMode::Copy, vec![file.id.clone()]).unwrap();
            let items = host.call(|reply| crate::Job::TestClipboardNamespace { content, reply })
                .expect("Shell 选区应能导出并读回 CIDA");
            assert_eq!(items.len(), 1);
            assert!(items[0].as_path().is_none(), "ZIP 内项目须保留虚拟身份");
            let links = host.create_shortcuts(&items, &EntryId::from(output.as_path()))
                .expect("压缩包内项目可以创建 Shell 快捷方式");
            assert_eq!(links, [output.join("内容 - 快捷方式.lnk")]);
            assert!(links[0].is_file());
            host.operate_with_owner(0, FileOp::Copy {
                items,
                dest: EntryId::from(output.as_path()),
                rename_on_collision: false,
            }).expect("从 Shell 身份复制归档内容");
            assert_eq!(std::fs::read(output.join("内容.txt")).unwrap(), b"clipboard payload");
            eprintln!("已验证系统 ZIP 的 CIDA、快捷方式和导出");

            if host.clipboard_target(&folder).expect("读取 ZIP 的拖放能力") {
                host.call(|reply| crate::Job::TestVirtualPasteView { dest: folder, reply })
                    .expect("系统 ZIP 提供可调用的真实 Shell 视图背景菜单");
                eprintln!("已验证本机系统 ZIP 的真实视图菜单");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
