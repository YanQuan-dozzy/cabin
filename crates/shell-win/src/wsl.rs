//! WSL（导航窗格「Linux」节点）的只读枚举。
//!
//! 为什么走 Shell 而不是注册表：发行版的显示名与顺序由 Shell 命名空间决定，
//! `HKCU\…\Lxss` 里的 `DistributionName` 是内部名（`Ubuntu-24.04` 在资源管理器里显示成
//! `Ubuntu`），照抄注册表会和原生对不上——与「此电脑」照抄 `FOLDERID_*` 是同一个坑。
//!
//! 实测（Win11 26200 + WSL2 Ubuntu）：`\\wsl.localhost` 只有 Shell 认得，
//! `Get-ChildItem '\\wsl.localhost'` 直接报「找不到路径」，而 `IShellFolder::EnumObjects`
//! 能列出 `Ubuntu`。子项本身反而是 Win32 能读的普通目录（`\\wsl.localhost\Ubuntu` 列得
//! 出 22 项），所以发行版可以直接当本地路径导航，不用为它开一条虚拟位置通路。
//!
//! 老 Windows 10（1903–2004）只有 `\\wsl$`，两个名字按顺序试，取第一个能枚举的。
//!
//! 枚举本身可能把休眠的 WSL 服务叫起来，所以先用注册表做廉价门控：
//! `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss` 下所有 `DistributionName`
//! 组成签名，集合没变就直接返回上次结果，连 Shell 都不问。

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Mutex;

use cabin_core::id::EntryId;
use cabin_core::ports::{WslDistro, WslPlaces};
use cabin_fs_win::{RegistryKey, enum_subkeys, open_subkey};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HWND};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IEnumIDList, SHCreateItemWithParent, SHCONTF_FOLDERS, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVE,
};
use windows::core::{PCWSTR, w};

use crate::{com, quick};

/// WSL 命名空间的候选根，新的在前。
///
/// `\\wsl$` 在 1903 起提供，2004 之后 `\\wsl.localhost` 才是资源管理器显示的名字；
/// 两者在本机指同一个命名空间，所以命中第一个就不再试。
const ROOTS: [&str; 2] = [r"\\wsl.localhost", r"\\wsl$"];

/// 上一次成功枚举时的「发行版签名 + 结果」。
///
/// `read` 只由 Shell STA 线程调用，但测试会并行起多个 host；用 Mutex 保证静态变量
/// 可以安全共享。签名读不到（注册表异常）时不写缓存，退回每次枚举。
static LAST_ENUMERATION: Mutex<Option<(Vec<String>, WslPlaces)>> = Mutex::new(None);

pub(crate) fn read() -> cabin_core::ports::PortResult<WslPlaces> {
    let signature = registry_signature();
    if let Some(signature) = signature.as_ref() {
        if let Ok(cache) = LAST_ENUMERATION.lock() {
            if let Some((previous, places)) = cache.as_ref() {
                if previous == signature {
                    return Ok(places.clone());
                }
            }
        }
    }
    let places = read_places()?;
    if let Some(signature) = signature {
        if worth_caching(&signature, &places) {
            if let Ok(mut cache) = LAST_ENUMERATION.lock() {
                *cache = Some((signature, places.clone()));
            }
        }
    }
    Ok(places)
}

/// 这次枚举值不值得写进缓存。
///
/// 空枚举不写：`\\wsl.localhost` 与 `\\wsl$` 都解析失败时结果是空的，但注册表签名
/// 可能一直不变（发行版刚装好、命名空间还没起来）。缓存下来会让"之后装好的 WSL"
/// 在签名变化之前永远看不到。签名本身为空（确实没装发行版）才缓存这个空结果，
/// 省掉每次启动都去问 Shell。
fn worth_caching(signature: &[String], places: &WslPlaces) -> bool {
    signature.is_empty() || !places.distros.is_empty()
}

/// 真正问 Shell 的部分。只有注册表签名变化（或读不到签名）时才走到这里。
fn read_places() -> cabin_core::ports::PortResult<WslPlaces> {
    // 根解析失败只说明这台机器没有这个命名空间；枚举失败才是真的出了问题，
    // 两者要分开：前者不画节点，后者记一条警告。都失败时按"没有 WSL"处理，
    // 因为用户能看到的差别只是少一个节点，不该弹错。
    let mut enum_error = None;
    for root in ROOTS {
        let Ok(root_id) = com::resolve(root) else {
            continue;
        };
        match enumerate(root, &root_id) {
            Ok(distros) if !distros.is_empty() => {
                return Ok(WslPlaces {
                    root: Some(PathBuf::from(root)),
                    distros,
                });
            }
            Ok(_) => {}
            Err(error) => enum_error = Some(error),
        }
    }
    match enum_error {
        Some(error) => Err(error),
        None => Ok(WslPlaces::default()),
    }
}

/// `HKCU\...\Lxss` 下全部 `DistributionName` 的排序集合。
///
/// `Some` 表示签名可信：键不存在是空集合（这台机器没装发行版），个别子键读不到值
/// 也只是少一项。只有打开 Lxss 键本身失败（权限 / 注册表异常）才返回 `None`，
/// 让调用方退回每次枚举，而不是把"读不到"误判成"没有发行版"。
fn registry_signature() -> Option<Vec<String>> {
    let mut root = HKEY::default();
    // SAFETY: 常量带 NUL；成功后由本函数关闭句柄。
    let status = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Lxss"),
            None,
            KEY_READ,
            &mut root,
        )
    };
    if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        return Some(Vec::new());
    }
    if status != ERROR_SUCCESS {
        return None;
    }
    let root = RegistryKey(root);

    let mut names = Vec::new();
    // 枚举与 `ERROR_MORE_DATA` 的处理都在 `cabin_fs_win::enum_subkeys` 里：
    // 这段逻辑与 OneDrive 同步根的枚举是同一件事，各写一份迟早走样。
    for key_name in enum_subkeys(root.0) {
        let Some(distro) = open_subkey(root.0, &key_name) else {
            continue;
        };
        if let Some(name) = distribution_name(distro.0).filter(|name| !name.trim().is_empty()) {
            names.push(name);
        }
    }
    Some(normalize_signature(names))
}

/// `Lxss` 下单个发行版子键的 `DistributionName`（内部名，如 `Ubuntu-24.04`）。
fn distribution_name(key: HKEY) -> Option<String> {
    let mut bytes = 0u32;
    // SAFETY: 只问长度，data 传 None 是文档允许的用法。
    let status = unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            w!("DistributionName"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS || bytes < 2 {
        return None;
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2) + 1];
    // SAFETY: buffer 按字节容量给足（多留一个终止位）；bytes 会被回写成实际长度。
    let status = unsafe {
        RegGetValueW(
            key,
            PCWSTR::null(),
            w!("DistributionName"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

/// 集合比较只看成员，不看枚举顺序。
fn normalize_signature(mut names: Vec<String>) -> Vec<String> {
    names.sort_unstable();
    names.dedup();
    names
}

/// 列出一个 WSL 根下面的文件夹（每个发行版一项）。
fn enumerate(
    root: &str,
    root_id: &EntryId,
) -> cabin_core::ports::PortResult<Vec<WslDistro>> {
    let folder = quick::bind_namespace(root_id)?;

    let mut enumer: Option<IEnumIDList> = None;
    // 只取文件夹：WSL 根下面不会出现别的项，写 NONFOLDERS 只会让剪贴板之类的东西漏进来。
    let flags = SHCONTF_FOLDERS.0 as u32;
    // SAFETY: 标准 EnumObjects 调用；`enumer` 出参由我们持有。
    let hr = unsafe { folder.EnumObjects(HWND::default(), flags, &mut enumer) };
    com::check(hr, "EnumObjects")?;
    let Some(enumer) = enumer else {
        return Ok(Vec::new());
    };

    let mut distros: Vec<WslDistro> = Vec::new();
    loop {
        let mut raw: *mut ITEMIDLIST = std::ptr::null_mut();
        // SAFETY: 一次取一项；raw 由 COM 分配，下面释放。
        let hr = unsafe { enumer.Next(std::slice::from_mut(&mut raw), None) };
        // S_OK = 0；S_FALSE / 失败都表示没有更多项。
        if hr.0 != 0 || raw.is_null() {
            break;
        }
        // SAFETY: raw 是 `folder` 下的相对 PIDL；创建 IShellItem 时不转移 raw 的所有权。
        let child = unsafe { SHCreateItemWithParent(None, Some(&folder), raw) };
        // SAFETY: raw 由 IEnumIDList 分配，必须用 CoTaskMemFree 释放。
        unsafe { CoTaskMemFree(Some(raw as *const c_void)) };

        let Ok(child) = child else {
            continue;
        };
        // 导航树只需要 Linux 节点下的相对名称。部分提供程序的普通显示名会附带服务器。
        let name = com::display_name(&child, SIGDN_PARENTRELATIVE)
            .filter(|name| !name.trim().is_empty())
            .or_else(|| com::display_name(&child, SIGDN_NORMALDISPLAY));
        let path = com::display_name(&child, SIGDN_FILESYSPATH)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        let Some(distro) = distro_from_shell(root, name.as_deref(), path) else {
            continue;
        };
        // 两个根可能指向同一个命名空间，同一个发行版只留第一次出现的。
        let key = distro.path.to_string_lossy();
        if distros
            .iter()
            .any(|distro| distro.path.to_string_lossy().eq_ignore_ascii_case(&key))
        {
            continue;
        }
        distros.push(distro);
    }
    Ok(distros)
}

fn distro_from_shell(root: &str, name: Option<&str>, path: Option<PathBuf>) -> Option<WslDistro> {
    // 缺少文件系统路径时也要先去掉服务器后缀，否则拼出的共享路径无法访问。
    let name = name.map(cabin_core::breadcrumb::wsl_distro_label).filter(|s| !s.trim().is_empty());
    let path = match path {
        Some(path) => path,
        None => PathBuf::from(root).join(name?),
    };
    let name = match name {
        Some(name) => name.to_owned(),
        // UNC 共享根没有 file_name()，发行版名在共享名这一段。
        None => {
            let text = path.to_string_lossy();
            let (_, share) = text.trim_end_matches(['\\', '/']).rsplit_once(['\\', '/'])?;
            share.to_owned()
        }
    };
    Some(WslDistro { name, path })
}

#[cfg(test)]
mod tests {
    use super::{WslDistro, WslPlaces, distro_from_shell, normalize_signature, worth_caching};
    use cabin_core::ports::ShellPort;
    use std::path::PathBuf;

    #[test]
    fn wsl_display_suffix_never_becomes_part_of_a_distro_path() {
        let root = r"\\wsl.localhost";
        let label = Some(r"Ubuntu (\\wsl.localhost)");
        let path = PathBuf::from(r"\\wsl.localhost\Ubuntu-24.04");
        let distro = distro_from_shell(root, label, Some(path.clone())).unwrap();
        assert_eq!(distro.name, "Ubuntu");
        assert_eq!(distro.path, path);
        let fallback = distro_from_shell(root, label, None).unwrap();
        assert_eq!(fallback.name, "Ubuntu");
        assert_eq!(fallback.path, PathBuf::from(r"\\wsl.localhost\Ubuntu"));
        assert_eq!(distro_from_shell(root, None, Some(path)).unwrap().name, "Ubuntu-24.04");
    }

    /// 空枚举不能被缓存：签名不变（发行版刚装好、命名空间还没起来）时，
    /// 缓存会让 WSL 入口在下次签名变化前一直消失。
    #[test]
    fn an_empty_enumeration_is_not_cached_while_the_signature_stays() {
        let signature = vec!["Ubuntu".to_string()];
        let empty = WslPlaces::default();
        assert!(!worth_caching(&signature, &empty), "签名非空但枚举为空：不缓存");

        let found = WslPlaces {
            root: Some(std::path::PathBuf::from(r"\\wsl.localhost")),
            distros: vec![WslDistro {
                name: "Ubuntu".to_string(),
                path: std::path::PathBuf::from(r"\\wsl.localhost\Ubuntu"),
            }],
        };
        assert!(worth_caching(&signature, &found));

        // 签名本身为空 = 这台机器确实没装发行版，缓存这个空结果是安全的。
        assert!(worth_caching(&[], &empty));
    }

    /// 门控只看集合：枚举顺序与重复项都不该触发重新枚举。
    #[test]
    fn signature_normalization_ignores_order_and_duplicates() {
        let a = normalize_signature(vec!["Ubuntu".into(), "docker-desktop".into()]);
        let b = normalize_signature(vec![
            "docker-desktop".into(),
            "Ubuntu".into(),
            "Ubuntu".into(),
        ]);
        assert_eq!(a, b);
    }

    /// 真实通路的集成式单测：本机装了 WSL 就一定要读出发行版，并且路径挂在根下面。
    #[test]
    fn reads_installed_distros_through_the_shell() {
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let places = host
            .wsl_places()
            .unwrap_or_else(|error| panic!("WSL 枚举不该失败：{error:?}"));
        if places.is_empty() {
            println!("跳过：本机没有安装 WSL 发行版");
            return;
        }
        let root = places
            .root
            .as_deref()
            .expect("有发行版就必须给出根位置");
        // `Path::starts_with` 按分量比：`\\wsl.localhost\Ubuntu` 的 UNC 前缀是「服务器 + 共享」，
        // 根 `\\wsl.localhost` 只有服务器，比不出包含关系。这里按文本比前一段。
        let root_text = root.to_string_lossy().trim_end_matches('\\').to_string();
        for distro in &places.distros {
            assert!(!distro.name.trim().is_empty(), "发行版名不该为空");
            assert!(!distro.name.contains('\\'), "发行版名带有服务器路径：{:?}", distro.name);
            let path = distro.path.to_string_lossy();
            assert!(
                path.starts_with(&root_text)
                    && path[root_text.len()..].starts_with('\\'),
                "发行版要挂在根下面：{path} 不在 {root_text} 里面"
            );
            assert!(distro.path.is_absolute(), "发行版路径要能直接当目录用");
        }
    }

    /// 发行的路径能当普通目录读：`\\wsl.localhost` 自己不能（只有 Shell 认）。
    #[test]
    fn distro_paths_are_real_directories() {
        let host = crate::ShellHost::spawn().expect("Shell 线程应能启动");
        let Ok(places) = host.wsl_places() else {
            return;
        };
        let Some(distro) = places.distros.first() else {
            println!("跳过：本机没有安装 WSL 发行版");
            return;
        };
        let read = std::fs::read_dir(&distro.path)
            .unwrap_or_else(|error| panic!("发行版目录应能读盘：{error:?}"));
        assert!(read.count() > 0, "Linux 根目录不会是空目录");
    }
}
