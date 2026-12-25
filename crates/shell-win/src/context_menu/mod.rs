//! 系统右键菜单：`SHCreateDefaultContextMenu` + `IContextMenu`。
//!
//! 系统右键菜单：`IContextMenu` / `IContextMenu2` / `IContextMenu3` 的宿主实现。
//!
//! ## 必须在 UI 线程上调用
//!
//! `TrackPopupMenuEx` 要求 owner 窗口属于调用线程，而且**必须是前台窗口**（否则点菜单
//! 外面关不掉）。主窗口属于 UI 线程、前台也在 UI 线程，所以菜单也在 UI 线程上显示——
//! 和资源管理器一致。
//!
//! 以前的做法是让菜单跑在 Shell STA 线程上、用一块 0×0 隐藏窗口当 owner，弹之前
//! `SetForegroundWindow` 把它顶成前台。那会把整个进程的前台从 UI 线程换到另一条线程，
//! TSF / 第三方输入法在这种跨线程激活里会和 UI 线程互等同步消息，整窗
//! 「未响应」，而且按 Esc 关菜单同样会触发。
//!
//! ## 为什么还要转发菜单消息
//!
//! Shell 扩展（WinRAR、7-Zip、OneDrive…）在 `QueryContextMenu` 里插入的是 owner-draw 项，
//! 图标和文本要靠宿主在 `WM_MEASUREITEM` / `WM_DRAWITEM` 里让扩展自己画；子菜单（「发送到」、
//! 「WinRAR 子菜单」）要等 `WM_INITMENUPOPUP` 才填充。这些消息发给菜单 owner（现在就是主
//! 窗口），所以显示期间给主窗口挂一个子类过程，把消息转给 `IContextMenu3::HandleMenuMsg2`
//! （退到 `IContextMenu2::HandleMenuMsg`）。同一线程调用，没有跨公寓问题。

use std::cell::RefCell;
use std::mem::{ManuallyDrop, size_of};

use cabin_core::archive::is_archive_path;
use cabin_core::id::EntryId;
use cabin_core::menu::ShellEntry;
use cabin_core::ports::{
    BackgroundMenuChoice, BackgroundMenuState, ContextMenuOutcome, IconBitmap, PortError,
    PortResult,
};
use cabin_core::sort::SortDirection;
use cabin_core::view_mode::ViewMode;
use windows::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_SUCCESS, GetLastError, HWND, LPARAM, LRESULT, POINT, REGDB_E_CLASSNOTREG,
    SetLastError, WPARAM, WIN32_ERROR,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, KEY_READ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey,
    RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::System::SystemServices::{SFGAO_FILESYSTEM, SFGAO_STREAM, SFGAO_VALIDATE};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    CMIC_MASK_PTINVOKE, CMF_CANRENAME, CMF_EXPLORE, CMF_EXTENDEDVERBS, CMF_NORMAL, CMINVOKECOMMANDINFO,
    CMINVOKECOMMANDINFOEX, DEFCONTEXTMENU, DefSubclassProc, GCS_VERBA, GCS_VERBW, IContextMenu, IContextMenu2,
    IContextMenu3, IShellExtInit, IShellFolder, IShellItemArray, RemoveWindowSubclass, SHBindToParent,
    SHCIDS_CANONICALONLY, SEE_MASK_FLAG_NO_UI, SHCreateDefaultContextMenu, SHCreateShellItemArray,
    SHGetDesktopFolder, SetWindowSubclass,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, GetMenuItemCount, GetMenuItemID,
    GetMenuItemInfoW, GetMenuState, GetMenuStringW, GetSubMenu, HMENU, InsertMenuW, MENUITEMINFOW,
    MF_BYPOSITION, MF_CHECKED, MF_DISABLED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    MIIM_BITMAP, MIIM_CHECKMARKS, SW_SHOWNORMAL, SetForegroundWindow, TPM_LEFTALIGN, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TPM_TOPALIGN, TrackPopupMenuEx, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM,
};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCSTR, PCWSTR, PSTR, w};

use crate::com;
use crate::pidl;

mod mixed;
mod namespace_commands;
mod network;
mod network_background;
pub use namespace_commands::{NamespaceCommand, invoke_namespace_command};
pub use network::{NetworkAction, NetworkNavAction, invoke_network_entry, network_context_menu, network_navigation_menu};
pub use network_background::{invoke_network_background_entry, network_background_menu};
pub(crate) use network::network_menu_entries;


mod api;
mod choices;
mod commands;
mod filter;
mod hooks;
mod own_menu;
mod run;

pub use api::*;
pub(crate) use choices::*;
pub(crate) use commands::*;
pub(crate) use filter::*;
pub(crate) use hooks::*;
pub(crate) use own_menu::*;
pub(crate) use run::*;

thread_local! {
    /// 背景菜单里属于我们自己的子菜单句柄（查看 / 排序方式 / 分组依据）。
    ///
    /// 这些子菜单的 `WM_INITMENUPOPUP` 不能转给 Shell 的 `IContextMenu`：它只认自己
    /// 建的那些，拿到别人的句柄要么无视要么报错。窗口过程靠这张表区分。
    static OWN_MENUS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

/// 菜单类测试会同时加载第三方 Shell 扩展。在不同 STA 之间隔离菜单构造和相关名称查询。
#[cfg(test)]
pub(crate) static MENU_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::WindowsAndMessaging::GetSubMenu;

    /// 只有「返回 0 + 非 0 错误码」才是菜单弹出失败；有命令号时残留的 last error 不算。
    #[test]
    fn a_zero_command_only_counts_as_failure_with_a_nonzero_last_error() {
        assert!(
            menu_failed(CMD_FIRST, ERROR_SUCCESS).is_none(),
            "返回命令号就是成功"
        );
        assert!(
            menu_failed(CMD_FIRST, ERROR_ACCESS_DENIED).is_none(),
            "成功路径上残留的错误码不能当成失败"
        );
        assert!(
            menu_failed(0, ERROR_SUCCESS).is_none(),
            "按 Esc 取消时错误码保持 ERROR_SUCCESS"
        );
        assert!(
            menu_failed(0, ERROR_ACCESS_DENIED).is_some(),
            "返回 0 且错误码非 0 说明菜单没能进入模态"
        );
    }

    /// 菜单标签是否像中文或英文的目标命令；Shell 菜单文本跟随系统 UI 语言，
    /// 英文系统还会插助记符 `&`（如 `P&roperties`），比较前先去掉。
    fn label_names(label: &str, chinese: &str, english: &str) -> bool {
        label.contains(chinese)
            || label
                .replace('&', "")
                .to_ascii_lowercase()
                .contains(english)
    }

    /// 条目菜单（行 / 图标格子上的右键）必须出现「重命名」，并且谓词要能映射回宿主命令。
    ///
    /// 背景菜单那条测试只覆盖文件夹本身；条目菜单走的是
    /// `SHCreateDefaultContextMenu(cidl > 0)`。实测不带 `CMF_CANRENAME` 时
    /// Shell 不会补这一项，用户看到的就是「右键文件没有重命名」。
    #[test]
    fn item_menu_lists_rename() {
        let _guard = MENU_TEST_LOCK.lock().unwrap();

        let dir = std::env::temp_dir().join("cabin-item-menu-test");
        std::fs::create_dir_all(&dir).expect("建临时目录");
        let file = dir.join("cabin-rename-target.txt");
        std::fs::write(&file, b"x").expect("建临时文件");

        let (labels, rename_verb) = std::thread::spawn(move || {
            // SAFETY: 本线程第一次初始化 COM，函数结束前配对 `CoUninitialize`。
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            let result = dump_item_menu(&file);
            // SAFETY: 与上面的 `CoInitializeEx` 配对。
            unsafe {
                CoUninitialize();
            }
            result
        })
        .join()
        .expect("菜单线程不应 panic");

        for label in &labels {
            println!("{label}");
        }
        assert!(
            labels
                .iter()
                .any(|label| label_names(label, "重命名", "rename")),
            "条目菜单缺少「重命名 / Rename」：{labels:?}"
        );
        assert_eq!(rename_verb.as_deref(), Some("rename"));
    }

    /// 多选时原生不提供整批改名，菜单里不能出现「重命名」。
    #[test]
    fn rename_flag_only_for_single_selection() {
        assert_eq!(query_flags(0, false) & CMF_CANRENAME, 0);
        assert_ne!(query_flags(1, false) & CMF_CANRENAME, 0);
        assert_eq!(query_flags(2, false) & CMF_CANRENAME, 0);
    }

    #[test]
    fn extended_menu_adds_only_extended_verbs() {
        for item_count in [1, 2] {
            let standard = query_flags(item_count, false);
            assert_eq!(standard & CMF_EXTENDEDVERBS, 0);
            assert_eq!(query_flags(item_count, true), standard | CMF_EXTENDEDVERBS);
        }
    }

    #[test]
    fn windows_photo_print_command_accepts_a_group_without_printing() {
        use std::path::Path;
        use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
        use windows::core::w;

        const DROP_TARGET: &str = "{60fd46de-f830-4894-a628-6fa81bc0190d}";
        let mut value = [0u16; DROP_TARGET.len() + 1];
        let mut size = std::mem::size_of_val(&value) as u32;
        // SAFETY: 子键和名称都是 NUL 结尾的常量，缓冲区的容量按字节传递。
        let status = unsafe {
            RegGetValueW(
                HKEY_CLASSES_ROOT,
                w!(r"SystemFileAssociations\image\shell\print\DropTarget"),
                w!("Clsid"),
                RRF_RT_REG_SZ,
                None,
                Some(value.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status != ERROR_SUCCESS
            || !String::from_utf16_lossy(&value[..DROP_TARGET.len()]).eq_ignore_ascii_case(DROP_TARGET)
        {
            // 精简 Windows 和不同关联的测试设备可以没有内置多图打印处理程序。
            return;
        }
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors().nth(2).expect("仓库根目录")
            .join("fixtures/FT-Fixture/04-缩略图");
        let items = ["照片-01.jpg", "照片-02.jpg"].map(|name| EntryId::from_path(fixtures.join(name)));
        let _guard = MENU_TEST_LOCK.lock().unwrap();
        let enabled = std::thread::spawn(move || {
            // SAFETY: 这是独立测试 STA，只查询打印命令，结束前销毁菜单与 COM 对象。
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().expect("初始化 COM");
            let result = print_selection(&items, false);
            // SAFETY: 与本线程上的 CoInitializeEx 配对。
            unsafe { CoUninitialize() };
            result
        }).join().expect("菜单测试线程不能 panic");
        assert_eq!(enabled, Ok(true));
    }

    #[test]
    fn zip_handler_offers_extract_command_without_opening_the_wizard() {
        let dir = std::env::temp_dir().join(format!("cabin-extract-menu-{}", std::process::id()));
        let input = dir.join("inside.txt");
        let archive = dir.join("示例 ZIP.zip");
        std::fs::create_dir_all(&dir).expect("建临时目录");
        std::fs::write(&input, b"test").expect("建临时文件");
        crate::archive::compress_zip(&archive, &dir, &["inside.txt".into()]).expect("建测试 ZIP");

        let item = EntryId::from(archive.as_path());
        let guard = MENU_TEST_LOCK.lock().unwrap();
        let result = std::thread::spawn(move || {
            // SAFETY: 只查询菜单命令。测试线程自己初始化和释放 COM，接口先于 CoUninitialize 释放。
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().expect("初始化 COM");
            let result = archive_extract_command(HWND::default(), &item).map(|extraction| extraction.command);
            // SAFETY: 与本线程上的 CoInitializeEx 配对。
            unsafe { CoUninitialize() };
            result
        })
        .join();
        drop(guard);

        std::fs::remove_file(archive).expect("删除测试 ZIP");
        std::fs::remove_file(input).expect("删除测试文件");
        std::fs::remove_dir(dir).expect("删除临时目录");
        let result = result.expect("菜单线程不应 panic");
        assert!(result.is_ok(), "系统 ZIP 的专用菜单应该提供提取命令：{result:?}");
    }

    #[test]
    fn item_menu_uses_the_items_actual_parent_and_rejects_mixed_parents() {
        let root = std::env::temp_dir().join(format!("cabin-menu-parent-{}", std::process::id()));
        let nested = root.join("nested");
        std::fs::create_dir_all(&nested).expect("建临时目录");
        let files = [nested.join("name.txt"), nested.join("other.txt"), root.join("name.txt")];
        for file in &files {
            std::fs::write(file, b"test").expect("建临时文件");
        }

        let ids = files.each_ref().map(|file| EntryId::from_path(Arc::from(file.as_path())));
        std::thread::spawn(move || {
            // SAFETY: 测试专用线程在下面配对 CoUninitialize，COM 接口由内部作用域先释放。
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().expect("初始化 COM");
            {
                let target = item_menu_target(&ids[..2]).expect("同一真实父目录可建菜单");
                // SAFETY: target 持有父目录和各条目 PIDL 的完整缓冲区。
                let parent = unsafe { pidl::to_bytes(target.folder_pidl.as_ptr()) };
                assert_eq!(target.relatives.len(), 2);
                let mut canonical_ids = Vec::new();
                for (id, relative) in ids[..2].iter().zip(&target.relatives) {
                    // SAFETY: relative 指向 target 持有的子 PIDL。
                    let child = unsafe { pidl::to_bytes(*relative) };
                    let absolute = pidl::combine(&parent, &child);
                    let canonical = EntryId::from_pidl(cabin_core::id::Pidl::from_bytes(absolute));
                    assert_eq!(
                        com::parsing_name(&canonical).expect("组合后的 Shell 路径"),
                        com::parsing_name(id).expect("原始 Shell 路径"),
                    );
                    canonical_ids.push(canonical);
                }

                // 由同一父目录缓冲区构造的 PIDL 应当逐字节还原。
                let canonical_target = item_menu_target(&canonical_ids).expect("同源父 PIDL 可建菜单");
                // SAFETY: canonical_target 持有父目录和各条目 PIDL 的完整缓冲区。
                let parent = unsafe { pidl::to_bytes(canonical_target.folder_pidl.as_ptr()) };
                assert_eq!(canonical_target.relatives.len(), 2);
                for (id, relative) in canonical_ids.iter().zip(&canonical_target.relatives) {
                    // SAFETY: relative 指向 canonical_target 持有的子 PIDL。
                    let child = unsafe { pidl::to_bytes(*relative) };
                    assert_eq!(pidl::combine(&parent, &child), com::pidl_bytes(id).expect("条目 PIDL"));
                }
                assert!(matches!(
                    item_menu_target(&[ids[0].clone(), ids[2].clone()]),
                    Err(PortError::Unsupported(_))
                ));
            }
            // SAFETY: 与本线程的 CoInitializeEx 配对。
            unsafe { CoUninitialize() };
        })
        .join()
        .expect("检查菜单目标的线程不应 panic");

        for file in &files {
            std::fs::remove_file(file).expect("删除临时文件");
        }
        std::fs::remove_dir(nested).expect("删除临时子目录");
        std::fs::remove_dir(root).expect("删除临时目录");
    }

    /// 建一份单条目菜单，返回菜单文本与「重命名」项的规范谓词。
    fn dump_item_menu(file: &std::path::Path) -> (Vec<String>, Option<String>) {
        let folder = EntryId::from_path(Arc::from(file.parent().expect("父目录")));
        let item = EntryId::from_path(Arc::from(file));

        let folder_bytes = com::pidl_bytes(&folder).expect("目录 PIDL");
        let folder_buffer = pidl::OwnedPidl::new(&folder_bytes).expect("PIDL 缓冲区");
        let shell_folder: IShellFolder = com::folder_from_pidl(&folder_bytes).expect("IShellFolder");

        let item_bytes = com::pidl_bytes(&item).expect("条目 PIDL");
        let item_buffer = pidl::OwnedPidl::new(&item_bytes).expect("PIDL 缓冲区");
        let mut relative: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: item_buffer 在本函数作用域内存活，`relative` 指向它内部。
        unsafe {
            SHBindToParent::<IShellFolder>(item_buffer.as_ptr(), Some(&mut relative))
                .expect("SHBindToParent");
        }
        let mut relatives = [relative];

        let request = DEFCONTEXTMENU {
            hwnd: HWND::default(),
            pcmcb: ManuallyDrop::new(None),
            pidlFolder: folder_buffer.as_ptr() as *mut ITEMIDLIST,
            psf: ManuallyDrop::new(Some(shell_folder)),
            cidl: relatives.len() as u32,
            apidl: relatives.as_mut_ptr(),
            punkAssociationInfo: ManuallyDrop::new(None),
            cKeys: 0,
            aKeys: std::ptr::null(),
        };
        // SAFETY: request 里的指针都指向本函数存活的对象。
        let menu: IContextMenu =
            unsafe { SHCreateDefaultContextMenu(&request) }.expect("默认条目菜单");
        // SAFETY: 与下面的 DestroyMenu 配对。
        let hmenu = unsafe { CreatePopupMenu() }.expect("CreatePopupMenu");
        // SAFETY: 标准 QueryContextMenu 调用。
        let hr = unsafe {
            menu.QueryContextMenu(hmenu, 0, CMD_FIRST, CMD_LAST, query_flags(relatives.len(), false))
        };
        com::check(hr, "QueryContextMenu").expect("QueryContextMenu");

        let mut labels = Vec::new();
        dump(hmenu, "", &mut labels);

        let mut rename_verb = None;
        // SAFETY: hmenu 是刚建好的有效菜单。
        let count = unsafe { GetMenuItemCount(Some(hmenu)) };
        for index in 0..count {
            // SAFETY: 同一个有效菜单句柄；子菜单项返回 -1，下面按区间过滤掉。
            let command = unsafe { GetMenuItemID(hmenu, index) };
            if (CMD_FIRST..=CMD_LAST).contains(&command) {
                let verb = command_verb(&menu, command as usize);
                println!("命令 {command} 谓词 {verb:?}");
                if verb.as_deref() == Some("rename") {
                    rename_verb = verb;
                }
            }
        }

        // SAFETY: 与 CreatePopupMenu 配对；子菜单随父菜单销毁。
        unsafe {
            let _ = DestroyMenu(hmenu);
        }
        (labels, rename_verb)
    }

    /// 文件夹背景菜单到底给了哪些项。
    ///
    /// `DEFCONTEXTMENU` 的 `cidl = 0` 表示"文件夹本身"：原生 Explorer 的空白处右键菜单
    /// 就来自这条路径。这里把 Shell 返回的一级 / 二级菜单项逐个读出来，用来核对
    /// "查看 / 排序方式 / 分组依据 / 刷新 / 新建 / 属性" 是不是都在。
    #[test]
    fn background_menu_lists_standard_items() {
        let _guard = MENU_TEST_LOCK.lock().unwrap();

        let dir = std::env::temp_dir().join("cabin-bg-menu-test");
        std::fs::create_dir_all(&dir).expect("建临时目录");

        // 菜单要在 STA 线程上建：单开一条线程，避免和其它测试共享 Shell 线程的初始化状态。
        let labels = std::thread::spawn(move || {
            // SAFETY: 本线程第一次初始化 COM，函数结束前配对 `CoUninitialize`。
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            let labels = dump_background_menu(&dir);
            // SAFETY: 与上面的 `CoInitializeEx` 配对。
            unsafe {
                CoUninitialize();
            }
            labels
        })
        .join()
        .expect("菜单线程不应 panic");

        for label in &labels {
            println!("{label}");
        }
        // 至少要有「属性 / Properties」：一项都没有说明背景菜单根本没建起来。
        // 两个来源（CreateViewObject 与 SHCreateDefaultContextMenu）取并集：较新的 Windows
        // 上 cidl=0 的默认上下文菜单可能为空，标准项只在视图提供的那一半里。
        assert!(
            labels
                .iter()
                .any(|label| label_names(label, "属性", "properties")),
            "背景菜单缺少「属性 / Properties」：{labels:?}"
        );
    }

    /// 宿主自己那半截：查看 / 排序方式 / 分组依据 / 刷新 / 粘贴 / 粘贴快捷方式 / 撤销。
    ///
    /// 这几项原生是视图提供的，Shell 的背景菜单里没有；少了它们，空白处右键就只剩
    /// 「新建 / 属性 / 第三方扩展」。
    #[test]
    fn own_background_part_lists_view_sort_and_group() {
        use cabin_core::sort::{FolderOrder, SortDirection, SortKey, SortSpec};
        use cabin_core::view_mode::ThemeFamily;

        let state = BackgroundMenuState {
            view: ViewMode::Details,
            family: ThemeFamily::Win10,
            sort: SortSpec {
                key: SortKey::Name,
                direction: SortDirection::Ascending,
                folder_order: FolderOrder::FoldersFirst,
            },
            group_by: None,
            can_paste: false,
            can_paste_shortcut: false,
            undo: None,
            in_recycle_bin: false,
        };
        // SAFETY: 建一张空菜单，读完立刻销毁。
        let hmenu = unsafe { CreatePopupMenu() }.expect("CreatePopupMenu");
        build_own_part(hmenu, &state);
        let mut labels = Vec::new();
        dump(hmenu, "", &mut labels);
        // SAFETY: 与 CreatePopupMenu 配对；子菜单随父菜单销毁。
        unsafe {
            let _ = DestroyMenu(hmenu);
        }
        OWN_MENUS.with(|slot| slot.borrow_mut().clear());

        for expected in ["查看", "排序方式", "分组依据", "刷新", "粘贴", "撤销"] {
            assert!(
                labels.iter().any(|label| label.contains(expected)),
                "背景菜单缺少「{expected}」：{labels:?}"
            );
        }
        // 子菜单里要有当前视图 / 排序的打勾项（`dump` 会把二级项也列出来）。
        assert!(labels.iter().any(|label| label.contains("详细信息")));
        assert!(labels.iter().any(|label| label.contains("递减")));
    }

    /// 排序子菜单的编号必须连续且不与「递增 / 递减」撞号。
    ///
    /// 背景菜单的编号是手工分配的区间；补排序键时只加项不改常量，后面的键就会
    /// 落进方向项的命令号里——点了没换排序、只翻了方向。
    #[test]
    fn group_and_more_commands_use_the_displayed_property() {
        use cabin_core::sort::SortKey;
        use cabin_core::view_mode::ThemeFamily;
        for recycle in [false, true] {
            let kind = background_kind(recycle);
            for (base, keys) in [
                (OWN_GROUP_FIRST, SortKey::group_keys(kind)),
                (OWN_GROUP_MORE, SortKey::more_keys(kind, true)),
            ] {
                for (index, &key) in keys.iter().enumerate() {
                    assert_eq!(own_choice(base + index as u32, ThemeFamily::Win10, recycle),
                        BackgroundMenuChoice::Group(Some(key)));
                }
            }
            for (index, &key) in SortKey::more_keys(kind, false).iter().enumerate() {
                assert_eq!(own_choice(OWN_SORT_MORE + index as u32, ThemeFamily::Win11, recycle),
                    BackgroundMenuChoice::Sort(key));
            }
        }
    }

    #[test]
    fn own_sort_commands_map_back_to_their_keys() {
        use cabin_core::sort::SortKey;
        use cabin_core::view_mode::ThemeFamily;

        let keys = [
            SortKey::Name,
            SortKey::DateModified,
            SortKey::Type,
            SortKey::Size,
            SortKey::DateCreated,
            SortKey::Authors,
            SortKey::Tags,
            SortKey::Title,
        ];
        let last = OWN_SORT_FIRST + keys.len() as u32 - 1;
        assert!(
            last < OWN_SORT_ASC,
            "排序键区间 {OWN_SORT_FIRST}..={last} 与方向项 {OWN_SORT_ASC}/{OWN_SORT_DESC} 重叠"
        );
        for (offset, key) in keys.iter().enumerate() {
            let command = OWN_SORT_FIRST + offset as u32;
            assert_eq!(
                own_choice(command, ThemeFamily::Win10, false),
                BackgroundMenuChoice::Sort(*key),
                "命令号 {command} 应映射到 {key:?}"
            );
        }
    }

    /// 回收站的排序子菜单换成原生五项；编号仍从 `OWN_SORT_FIRST` 起，方向项不挪。
    #[test]
    fn own_sort_commands_follow_the_recycle_bin_keys() {
        use cabin_core::sort::SortKey;
        use cabin_core::view_mode::ThemeFamily;

        let keys = SortKey::menu_keys(cabin_core::FolderKind::RecycleBin);
        assert_eq!(keys.len(), 5);
        let last = OWN_SORT_FIRST + keys.len() as u32 - 1;
        assert!(last < OWN_SORT_ASC);
        for (offset, key) in keys.iter().enumerate() {
            let command = OWN_SORT_FIRST + offset as u32;
            assert_eq!(
                own_choice(command, ThemeFamily::Win10, true),
                BackgroundMenuChoice::Sort(*key),
                "回收站命令号 {command} 应映射到 {key:?}"
            );
        }
    }

    fn dump_background_menu(dir: &std::path::Path) -> Vec<String> {
        let id = EntryId::from_path(Arc::from(dir));
        let folder_bytes = com::pidl_bytes(&id).expect("目录 PIDL");
        let folder_buffer = pidl::OwnedPidl::new(&folder_bytes).expect("PIDL 缓冲区");
        let shell_folder: IShellFolder = com::folder_from_pidl(&folder_bytes).expect("IShellFolder");

        // 路线 A：`IShellFolder::CreateViewObject` 直接要文件夹自己的背景菜单
        // （资源管理器的空白处右键就是它，含第三方 `Directory\Background\shell` 项）。
        // SAFETY: 标准 COM 调用，IID 是 `IContextMenu`。
        let mut from_view: Vec<String> = Vec::new();
        // SAFETY: 标准 COM 调用（只要接口，不建窗口）。
        let view_object = unsafe { shell_folder.CreateViewObject::<IContextMenu>(HWND::default()) };
        if let Ok(view_menu) = view_object {
            // SAFETY: 与下面 DestroyMenu 配对。
            if let Ok(hmenu) = unsafe { CreatePopupMenu() } {
                // SAFETY: 标准 QueryContextMenu 调用。
                let hr = unsafe {
                    view_menu.QueryContextMenu(hmenu, 0, CMD_FIRST, CMD_LAST, CMF_NORMAL | CMF_EXPLORE)
                };
                if com::check(hr, "QueryContextMenu(view)").is_ok() {
                    dump(hmenu, "A ", &mut from_view);
                }
                // SAFETY: 与 CreatePopupMenu 配对。
                unsafe {
                    let _ = DestroyMenu(hmenu);
                }
            }
        }

        let request = DEFCONTEXTMENU {
            // 没有窗口：菜单只建不弹，不需要 owner。
            hwnd: HWND::default(),
            pcmcb: ManuallyDrop::new(None),
            pidlFolder: folder_buffer.as_ptr() as *mut ITEMIDLIST,
            psf: ManuallyDrop::new(Some(shell_folder)),
            cidl: 0,
            apidl: std::ptr::null_mut(),
            punkAssociationInfo: ManuallyDrop::new(None),
            cKeys: 0,
            aKeys: std::ptr::null(),
        };
        // SAFETY: request 里的指针都指向本函数存活的对象。
        let menu: IContextMenu =
            unsafe { SHCreateDefaultContextMenu(&request) }.expect("默认背景菜单");
        // SAFETY: 与下面的 DestroyMenu 配对。
        let hmenu = unsafe { CreatePopupMenu() }.expect("CreatePopupMenu");
        // SAFETY: 标准 QueryContextMenu 调用。
        let hr = unsafe { menu.QueryContextMenu(hmenu, 0, CMD_FIRST, CMD_LAST, CMF_NORMAL | CMF_EXPLORE) };
        com::check(hr, "QueryContextMenu").expect("QueryContextMenu");

        let mut labels = vec![format!("--- A（CreateViewObject）共 {} 项 ---", from_view.len())];
        labels.extend(from_view);
        labels.push("--- B（SHCreateDefaultContextMenu, cidl=0） ---".to_string());
        dump(hmenu, "B ", &mut labels);

        // SAFETY: 与 CreatePopupMenu 配对。
        unsafe {
            let _ = DestroyMenu(hmenu);
        }
        labels
    }

    fn dump(menu: HMENU, prefix: &str, out: &mut Vec<String>) {
        // SAFETY: menu 由调用方保证有效（顶层菜单或 GetSubMenu 的返回值）。
        let count = unsafe { GetMenuItemCount(Some(menu)) };
        for index in 0..count {
            let mut buffer = [0u16; 256];
            // SAFETY: buffer 是本函数的局部数组，长度通过切片传进去。
            let len = unsafe { GetMenuStringW(menu, index as u32, Some(&mut buffer), MF_BYPOSITION) };
            let label = if len > 0 {
                String::from_utf16_lossy(&buffer[..len as usize])
            } else {
                "----".to_string()
            };
            out.push(format!("{prefix}{label}"));
            // SAFETY: 同一个有效菜单句柄。
            let submenu = unsafe { GetSubMenu(menu, index) };
            if !submenu.is_invalid() {
                dump(submenu, &format!("{prefix}    {label} > "), out);
            }
        }
    }

    /// 扩展名大小写不能改变「全部提取」的分支。
    ///
    /// 注册表键名大小写不敏感，规范化成小写只是让拼出的子键与系统登记的写法一致，
    /// 并不修好某个已证实的问题；本用例守的是「规范化没被随手删掉」这条不变量，
    /// 不依赖本机是否装了新格式的处理器。
    #[test]
    fn archive_extract_class_lowercases_the_extension_before_looking_up_the_handler() {
        for name in ["样例.zip", "样例.ZIP", "样例.Zip"] {
            assert_eq!(
                archive_extract_class(std::path::Path::new(name)),
                Some(&ZIP_FOLDER_MENU),
                "{name} 必须走 .zip 的内建处理器"
            );
        }
        let lower = archive_extract_class(std::path::Path::new("样例.cpio"));
        for name in ["样例.Cpio", "样例.CPIO", "样例.cPio"] {
            assert_eq!(
                archive_extract_class(std::path::Path::new(name)),
                lower,
                "{name} 必须与全小写落在同一分支"
            );
        }
        assert!(archive_extract_class(std::path::Path::new("样例")).is_none(), "没有扩展名就没有处理器");
    }

    /// 快照必须把菜单项自己挂的 HBITMAP 拷出来（透明像素还原成直通 alpha），
    /// 且只读句柄、不释放菜单的位图。
    #[test]
    fn menu_snapshot_extracts_item_bitmaps() {
        use windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject,
            HGDIOBJ,
        };
        use windows::Win32::UI::WindowsAndMessaging::SetMenuItemBitmaps;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 1,
                biHeight: -1,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: info 是合法的 32bpp BI_RGB 表头；bits 由系统写入可写指针。
        let bitmap = unsafe {
            CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)
        }
        .expect("CreateDIBSection");
        let pixel = [64u8, 64, 128, 128]; // 预乘 BGRA：R=128→直通 255
        // SAFETY: 1x1 DIB 的像素区是一个 32bpp 像素。
        unsafe { std::ptr::copy_nonoverlapping(pixel.as_ptr(), bits as *mut u8, 4) };

        // SAFETY: 菜单与位图都是本测试创建的对象，查询后成对销毁。
        let menu = unsafe { CreatePopupMenu() }.expect("CreatePopupMenu");
        let label = wide("图标项");
        // SAFETY: label 在本作用域存活，menu 有效。
        unsafe {
            let _ = AppendMenuW(menu, MF_STRING, 7, PCWSTR(label.as_ptr()));
            let _ = SetMenuItemBitmaps(menu, 0, MF_BYPOSITION, Some(bitmap), Some(bitmap));
        }
        // SAFETY: menu 仍存活，index 0 是刚追加的图标项。
        let icon = unsafe { menu_item_bitmap(menu, 0) }.expect("应能读出菜单位图");
        assert_eq!((icon.width, icon.height), (1, 1));
        assert_eq!(icon.pixels, vec![128, 128, 255, 128], "预乘色应还原成直通 alpha");
        // SAFETY: 与创建配对；位图所有权在本测试。
        unsafe {
            let _ = DestroyMenu(menu);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
    }
}
