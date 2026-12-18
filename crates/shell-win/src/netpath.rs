//! 地址栏 UNC 补全：`\\` 下的服务器、`\\server\` 下的共享。
//!
//! 为什么不能用 `std::fs`：Win32 文件 API 枚举不了 UNC 的服务器 / 共享层级
//! （`read_dir(r"\\server")` 直接报“UNC 路径的形式应为 \\server\share”）。
//! 这里走 WNet 的容器枚举，和资源管理器的「网络」视图是同一套数据。
//!
//! `WNet*` 会同步访问网络（断线服务器可能等上几秒），调用方必须放在后台线程；
//! 取消只在每批枚举之间检查，单次系统调用本身不可中断。

use std::collections::HashSet;
use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;

use cabin_core::ports::CancelToken;
use windows::Win32::Foundation::{ERROR_MORE_DATA, HANDLE, NO_ERROR};
use windows::Win32::NetworkManagement::WNet::{
    NETRESOURCEW, RESOURCE_GLOBALNET, RESOURCEUSAGE_CONTAINER, RESOURCEUSAGE_NONE,
    RESOURCETYPE_ANY, RESOURCETYPE_DISK, RESOURCETYPE_PRINT, WNET_OPEN_ENUM_USAGE,
    WNetCloseEnum, WNetEnumResourceW, WNetOpenEnumW,
};
use windows::core::PWSTR;

/// `RESOURCEDISPLAYTYPE_SERVER`。windows crate 没导出这个常量（只在 C 头里），
/// 数值属于稳定 ABI，按 `RESOURCEDISPLAYTYPE_*` 的公开定义补在这里。
const RESOURCEDISPLAYTYPE_SERVER: u32 = 2;

/// 网络容器最多往下走几层：网络 → 域 / 工作组 → 服务器。
///
/// 供应商可以嵌套更多容器，但再深就不是「服务器」了；限制层数也防住了
/// 异常供应商造成的环。
const MAX_DEPTH: u8 = 4;

/// 一次 `WNetEnumResourceW` 的缓冲区（64 KiB）。大网络按批多跑几轮即可。
const ITEMS_CAPACITY: usize = 8 * 1024;

/// 地址栏 UNC 补全的层级。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UncLevel {
    /// `\\` 下的服务器名。
    Servers { prefix: String },
    /// `\\server\` 下的共享名。
    Shares { server: String, prefix: String },
}

/// 判断补全父路径属于 UNC 的第一 / 第二级；共享内部仍按本地路径补。
pub fn unc_level(parent: &str, prefix: &str) -> Option<UncLevel> {
    let rest = strip_unc_prefix(parent)?;
    let rest = rest.trim_end_matches(['\\', '/']);
    if rest.is_empty() {
        return Some(UncLevel::Servers {
            prefix: prefix.to_string(),
        });
    }
    if rest.contains(['\\', '/']) || !is_server_name(rest) {
        return None;
    }
    Some(UncLevel::Shares {
        server: rest.to_string(),
        prefix: prefix.to_string(),
    })
}

/// 输入是否只写到服务器层（`\\server` / `\\server\`），返回服务器名。
///
/// 资源管理器在地址栏回车 `\\server` 会进入服务器视图；Cabin 没有这个命名空间，
/// 所以调用方把草稿补成 `\\server\` 并列出共享，而不是导航到一个必然失败的位置。
pub fn unc_server_root(text: &str) -> Option<String> {
    let rest = strip_unc_prefix(text.trim())?;
    let rest = rest.trim_end_matches(['\\', '/']);
    if rest.is_empty() || rest.contains(['\\', '/']) || !is_server_name(rest) {
        return None;
    }
    Some(rest.to_string())
}

/// 只在 Shell STA 上读取网络根的直接子项。不能从显示名猜主机名，打印机和媒体设备也有名字。
///
/// # Safety
/// relative 必须是 folder 当前枚举中仍有效的子 PIDL。
pub(crate) unsafe fn network_device(
    folder: &windows::Win32::UI::Shell::IShellFolder,
    relative: *const windows::Win32::UI::Shell::Common::ITEMIDLIST,
    name: &str,
) -> cabin_core::entry::NetworkDevice {
    use windows::Win32::Storage::EnhancedStorage::{
        PKEY_Devices_Category, PKEY_Devices_PresentationUrl, PKEY_ItemTypeText,
    };
    use windows::Win32::UI::Shell::{
        IShellItem, IShellItem2, SHCreateItemWithParent, SHDESCRIPTIONID, SHDID_NET_SERVER,
        SHGDFIL_DESCRIPTIONID, SHGetDataFromIDListW, SIGDN_DESKTOPABSOLUTEPARSING,
    };
    use windows::core::Interface;

    // SAFETY: 父文件夹与相对 PIDL 成对使用，子项接口不会离开 STA。
    let child: Option<IShellItem> = unsafe { SHCreateItemWithParent(None, Some(folder), relative) }.ok();
    let mut server = child.as_ref()
        .and_then(|item| crate::com::display_name(item, SIGDN_DESKTOPABSOLUTEPARSING))
        .and_then(|path| unc_server_root(&path));
    if server.is_none() {
        let mut description = SHDESCRIPTIONID::default();
        // SAFETY: 输出缓冲区与 SHGDFIL_DESCRIPTIONID 要求的类型、长度一致。
        let described = unsafe {
            SHGetDataFromIDListW(folder, relative, SHGDFIL_DESCRIPTIONID,
                std::ptr::from_mut(&mut description).cast(), size_of::<SHDESCRIPTIONID>() as i32)
        };
        if described.is_ok() && description.dwDescriptionId == SHDID_NET_SERVER.0 as u32
            && is_server_name(name)
        {
            server = Some(name.to_owned());
        }
    }
    // 对 UNC 计算机不再逐个请求属性存储，避免离线服务器拖慢整个网络页。
    let details = if server.is_none() {
        child.and_then(|item| item.cast::<IShellItem2>().ok())
    } else {
        None
    };
    let property = |key| crate::props::string_prop(details.as_ref()?, key);
    let category = if server.is_some() {
        "计算机".into()
    } else {
        property(&PKEY_Devices_Category).or_else(|| property(&PKEY_ItemTypeText))
            .filter(|text| !matches!(text.as_str(), "文件夹" | "File folder" | "Folder"))
            .unwrap_or_else(|| "其他设备".into())
    };
    cabin_core::entry::NetworkDevice {
        category: category.into(),
        server,
        webpage: property(&PKEY_Devices_PresentationUrl).filter(|url| device_webpage(url)),
    }
}

// 设备广播的链接不可信，防止把路径或自定义协议交给 Shell。
pub(crate) fn device_webpage(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, rest)| {
        (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
            && !rest.starts_with(['/', '?', '#']) && !rest.is_empty()
            && !rest.contains(['\\', '"']) && !url.contains(char::is_whitespace)
            && !url.contains(char::is_control)
    })
}

/// 网络邻居里的服务器名（不带 `\\`），按名称忽略大小写排序去重。
pub fn network_servers(cancel: &CancelToken) -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    collect_servers(None, 0, cancel, &mut names, &mut seen);
    sort_server_names(&mut names);
    names
}

/// 某个服务器上的磁盘共享名。
///
/// 过滤 `$` 结尾的管理共享（`C$`、`IPC$` 等）：资源管理器的服务器视图也不列它们，
/// 列出来只会让补全变长。用户仍可手动输入。
pub fn server_shares(server: &str, cancel: &CancelToken) -> Vec<String> {
    if !is_server_name(server) {
        return Vec::new();
    }
    let remote = format!("\\\\{server}");
    let remote: Vec<u16> = wide(&remote);
    let resource = NETRESOURCEW {
        dwScope: RESOURCE_GLOBALNET,
        dwType: RESOURCETYPE_DISK,
        // 只枚举容器；`dwUsage` 是普通 u32（不是 `WNET_OPEN_ENUM_USAGE`）。
        dwUsage: RESOURCEUSAGE_CONTAINER.0,
        lpRemoteName: PWSTR(remote.as_ptr() as *mut u16),
        ..Default::default()
    };
    let mut names: Vec<String> = enumerate_resources(Some(&resource), RESOURCEUSAGE_NONE, cancel)
        .into_iter()
        .filter(|item| item.kind != RESOURCETYPE_PRINT.0)
        .filter_map(|item| {
            let name = unc_tail(&item.remote)?;
            (!name.ends_with('$') && is_server_name(name)).then(|| name.to_string())
        })
        .collect();
    sort_server_names(&mut names);
    names
}

/// 补全父路径的服务器 / 共享名（不带 `\\`），忽略大小写排序去重。
fn sort_server_names(names: &mut Vec<String>) {
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
}

fn strip_unc_prefix(text: &str) -> Option<&str> {
    text.strip_prefix("\\\\")
        .or_else(|| text.strip_prefix("//"))
}

/// 资源管理器认为合法的服务器 / 共享名：不含路径分隔符与文件系统的保留字符。
fn is_server_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != "?"
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|'])
        && !name.ends_with(' ')
}

/// `\\server\share` 的最后一段；只有服务器层时返回服务器名。
fn unc_tail(remote: &str) -> Option<&str> {
    let rest = strip_unc_prefix(remote)?;
    let rest = rest.trim_end_matches(['\\', '/']);
    (!rest.is_empty()).then(|| rest.rsplit(['\\', '/']).next().unwrap_or(rest))
}

struct ResourceItem {
    /// `NETRESOURCEW.lpRemoteName`，例如 `\\SERVER` 或 `\\SERVER\共享`。
    remote: String,
    display_type: u32,
    /// `NETRESOURCEW.dwType`：磁盘共享与打印机共享要用它区分。
    kind: u32,
    /// 还能继续往下枚举（域 / 工作组 / 网络）。
    container: bool,
}

fn collect_servers(
    container: Option<*const NETRESOURCEW>,
    depth: u8,
    cancel: &CancelToken,
    names: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    if depth > MAX_DEPTH || cancel.is_cancelled() {
        return;
    }
    // 根层枚举的是「网络」容器；域 / 工作组里同时有服务器（可连接）与子容器，
    // 那一层传 0（全部）才都能拿到——只传 CONTAINER 会把服务器整层过滤掉。
    let usage = if container.is_none() {
        RESOURCEUSAGE_CONTAINER
    } else {
        RESOURCEUSAGE_NONE
    };
    for item in enumerate_resources(container, usage, cancel) {
        if cancel.is_cancelled() {
            return;
        }
        if item.display_type == RESOURCEDISPLAYTYPE_SERVER {
            if let Some(server) = unc_tail(&item.remote).filter(|name| is_server_name(name)) {
                if seen.insert(server.to_lowercase()) {
                    names.push(server.to_string());
                }
            }
        }
        if item.container {
            // 下一层枚举只借用这块独立缓冲，`item.remote` 指向的枚举缓冲已经可以释放。
            let remote: Vec<u16> = wide(&item.remote);
            let nested = NETRESOURCEW {
                dwScope: RESOURCE_GLOBALNET,
                dwType: RESOURCETYPE_ANY,
                dwUsage: RESOURCEUSAGE_CONTAINER.0,
                lpRemoteName: PWSTR(remote.as_ptr() as *mut u16),
                ..Default::default()
            };
            collect_servers(Some(&nested), depth + 1, cancel, names, seen);
        }
    }
}

/// 枚举一层容器。失败（断网、无权限、浏览被关闭）返回空表，与原生一样静默降级。
fn enumerate_resources(
    container: Option<*const NETRESOURCEW>,
    usage: WNET_OPEN_ENUM_USAGE,
    cancel: &CancelToken,
) -> Vec<ResourceItem> {
    let mut items = Vec::new();
    let mut handle = HANDLE::default();
    // SAFETY: `container` 由调用方保证在本次调用期间有效；handle 由本函数关闭。
    let status = unsafe {
        WNetOpenEnumW(
            RESOURCE_GLOBALNET,
            RESOURCETYPE_ANY,
            usage,
            container,
            &mut handle,
        )
    };
    if status != NO_ERROR {
        return items;
    }

    let mut buffer = vec![0u64; ITEMS_CAPACITY];
    loop {
        if cancel.is_cancelled() {
            break;
        }
        // `0xFFFF_FFFF` 表示“把这一批能装下的都给我”。
        let mut count = u32::MAX;
        let mut size = (buffer.len() * std::mem::size_of::<u64>()) as u32;
        // SAFETY: buffer 按 8 字节对齐、长度与 `size` 一致；count 由系统填写。
        let status = unsafe {
            WNetEnumResourceW(
                handle,
                &mut count,
                buffer.as_mut_ptr().cast(),
                &mut size,
            )
        };
        let ok = status == NO_ERROR;
        if !ok && status != ERROR_MORE_DATA {
            break;
        }
        let filled = if count == u32::MAX { 0 } else { count as usize };
        if filled > 0 {
            // SAFETY: 系统按 `count` 个 `NETRESOURCEW` 写入 buffer；结构里的字符串指针
            // 指向同一块缓冲，转换在本轮结束前完成。
            let resources =
                unsafe { std::slice::from_raw_parts(buffer.as_ptr() as *const NETRESOURCEW, filled) };
            for resource in resources {
                // SAFETY: lpRemoteName 是系统写入的 NUL 结尾字符串（可能为空）。
                let remote = unsafe { pwstr_text(resource.lpRemoteName) }.unwrap_or_default();
                items.push(ResourceItem {
                    remote,
                    display_type: resource.dwDisplayType,
                    kind: resource.dwType.0,
                    container: resource.dwUsage & RESOURCEUSAGE_CONTAINER.0 != 0,
                });
            }
        }
        if ok {
            break;
        }
        if filled == 0 {
            // 缓冲区一个都没装下（异常供应商）：再循环会原地打转。
            break;
        }
    }

    // SAFETY: handle 由上面的 `WNetOpenEnumW` 成功创建。
    unsafe {
        let _ = WNetCloseEnum(handle);
    }
    items
}

/// 读一个系统分配的宽字符串。空指针 / 空串都返回 `None`。
unsafe fn pwstr_text(text: PWSTR) -> Option<String> {
    if text.0.is_null() {
        return None;
    }
    let mut length = 0usize;
    // SAFETY: 调用方保证指针指向可读的 NUL 结尾字符串。
    while unsafe { *text.0.add(length) } != 0 {
        length += 1;
    }
    if length == 0 {
        return None;
    }
    // SAFETY: 已确认 length 个 u16 可读。
    let units = unsafe { std::slice::from_raw_parts(text.0, length) };
    Some(String::from_utf16_lossy(units))
}

fn wide(text: &str) -> Vec<u16> {
    OsString::from(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_root_enumerates_devices_with_shell_icons_and_distinct_servers() {
        use cabin_core::{EntryId, IconKind, ShellPort};

        let host = crate::ShellHost::spawn().expect("启动 Shell STA");
        let root = host.resolve("shell:NetworkPlacesFolder").expect("解析网络根");
        let start = std::time::Instant::now();
        assert_eq!(root, EntryId::Network);
        let mut entries = Vec::new();
        let mut icons = HashSet::new();
        host.network_devices(&CancelToken::new(), 48, |batch| {
            if entries.is_empty() {
                eprintln!("首批 {} 项，耗时 {:?}", batch.len(), start.elapsed());
            }
            for (entry, bitmap) in batch {
                if let Some(icon) = bitmap {
                    assert!(icon.width > 0 && icon.height > 0);
                    assert!(icons.insert(entry.icon_key.clone()));
                }
                entries.push(entry);
            }
            true
        }).expect("分批枚举网络根");
        let mut servers = HashSet::new();
        for entry in &entries {
            let device = entry.network.as_ref().expect("网络根的直接子项应有设备类型");
            assert!(!device.category.is_empty());
            assert_eq!(entry.icon_key.kind, IconKind::Network);
            assert!(matches!(entry.id, EntryId::Pidl(_)));
            if let Some(server) = &device.server {
                assert!(entry.is_dir);
                assert_eq!(&*device.category, "计算机");
                assert!(servers.insert(server.to_lowercase()));
            }
        }
        // 枚举与取图分开报告，便于排查慢网络。日志不输出主机名。
        eprintln!("网络枚举 {:?}，共 {} 项，其中计算机 {} 台", start.elapsed(), entries.len(), servers.len());
        // 未启用网络发现时允许空列表，不能依赖某一台主机在线。
        if let Some(computer) = entries.iter().find(|entry| entry.network.as_ref().is_some_and(|d| d.server.is_some())) {
            assert!(icons.contains(&computer.icon_key));
            let start = std::time::Instant::now();
            let icon = host.icon(computer, 48).expect("从计算机 PIDL 读取系统图标");
            assert!(icon.width > 0 && icon.height > 0);
            eprintln!("计算机图标 {:?}", start.elapsed());
        }
    }

    #[test]
    fn network_namespace_aliases_resolve_to_the_same_root() {
        use cabin_core::EntryId;
        for alias in ["shell:NetworkPlacesFolder", "::{f02c1a0d-be21-4350-88b0-7367fc96ef3c}"] {
            assert_eq!(crate::com::resolve(alias).unwrap(), EntryId::Network);
        }
    }

    #[test]
    fn unc_levels_only_match_the_server_and_share_layers() {
        assert_eq!(
            unc_level(r"\\", ""),
            Some(UncLevel::Servers {
                prefix: String::new()
            })
        );
        assert_eq!(
            unc_level(r"\\", "ser"),
            Some(UncLevel::Servers {
                prefix: "ser".to_string()
            })
        );
        assert_eq!(
            unc_level(r"//", "ser"),
            Some(UncLevel::Servers {
                prefix: "ser".to_string()
            })
        );
        assert_eq!(
            unc_level(r"\\server\", ""),
            Some(UncLevel::Shares {
                server: "server".to_string(),
                prefix: String::new()
            })
        );
        assert_eq!(
            unc_level("//server/", "sh"),
            Some(UncLevel::Shares {
                server: "server".to_string(),
                prefix: "sh".to_string()
            })
        );
        // 共享内部、盘符路径、设备路径都不算。
        assert_eq!(unc_level(r"\\server\share\", "x"), None);
        assert_eq!(unc_level(r"C:\Windows\", "x"), None);
        assert_eq!(unc_level(r"\\?\", "x"), None);
        assert_eq!(unc_level(r"\\.\", "x"), None);
    }

    #[test]
    fn server_root_requires_a_plain_server_name() {
        assert_eq!(unc_server_root(r"\\server"), Some("server".to_string()));
        assert_eq!(unc_server_root(r"\\server\"), Some("server".to_string()));
        assert_eq!(unc_server_root("//server/"), Some("server".to_string()));
        assert_eq!(unc_server_root(r"\\server\share"), None);
        assert_eq!(unc_server_root(r"\\"), None);
        assert_eq!(unc_server_root(r"\\?\"), None);
        assert_eq!(unc_server_root(r"C:\Windows"), None);
    }

    #[test]
    fn names_with_path_characters_are_rejected() {
        for name in ["", ".", "?", "a\\b", "a/b", "a:b", "a*b", "a?", "a\"b", "a<b", "a>b", "a|b"] {
            assert!(!is_server_name(name), "{name:?} 不该被当成服务器名");
        }
        assert!(is_server_name("server-01"));
        assert!(is_server_name("文件服务器"));
    }

    #[test]
    fn share_names_drop_the_administrative_dollar_suffix() {
        // `$` 共享在 `server_shares` 里被过滤；这里只确认名字解析本身。
        assert_eq!(unc_tail(r"\\server\share"), Some("share"));
        assert_eq!(unc_tail(r"\\server\C$"), Some("C$"));
        assert_eq!(unc_tail(r"\\server"), Some("server"));
        assert_eq!(unc_tail(r"\\"), None);
    }

    #[test]
    fn localhost_share_enumeration_returns_plain_names() {
        // 本机可能一个共享都没有，所以只查形状：有结果时必须是合法共享名，
        // 且管理共享（`$`）不会出现在补全里。这条同时走一遍 WNet 的缓冲解析。
        for name in server_shares("localhost", &CancelToken::new()) {
            assert!(is_server_name(&name), "{name:?} 不是合法共享名");
            assert!(!name.ends_with('$'), "{name:?} 不该作为管理共享出现");
        }
    }

    #[test]
    fn unc_server_root_is_browsable_through_shell() {
        use cabin_core::ShellPort;
        let host = crate::ShellHost::spawn().expect("启动 Shell STA");
        // 文件 API 枚举不了服务器根（见模块注释）：Shell 把它解析成 PIDL，
        // 再枚举出共享。本机可能一个共享都没有，所以只查形状。
        let id = host.resolve(r"\\localhost").expect("localhost 应能解析");
        let entries = host
            .enum_folder(&id, &CancelToken::new())
            .expect("应能枚举服务器根");
        assert!(entries
            .iter()
            .all(|entry| entry.is_dir && !entry.name().is_empty()));
    }
}
