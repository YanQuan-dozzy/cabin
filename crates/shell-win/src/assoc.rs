//! 扩展名关联查询：这个扩展名是不是「已知类型」。
//!
//! Explorer 的「隐藏已知文件类型的扩展名」只隐藏**注册过**的类型：`报告.docx` 显示成
//! `报告`，而 `data.xyz`（没装任何关联）仍然显示全名。判断依据是注册表里
//! `HKEY_CLASSES_ROOT\.xyz` 存在，且**默认值（ProgID）非空**或 `OpenWithProgids` 里有值。
//!
//! 只认默认值不够：VS Code 这类现代应用注册 `.md` / `.json` / `.rs` 时只写
//! `OpenWithProgids`，默认值留空；只看默认值会把它们当成未知类型，开关拨了也不隐藏扩展名。
//!
//! 为什么不用 `AssocQueryString`：它要做一次完整的关联查询（含 `OpenWithProgids`、
//! 用户覆盖项、UWP 清单），每次几百微秒到几毫秒；而渲染每一行都要问一次。
//! 另外它还会命中「未知文件打开」这类兜底处理器，把没注册的扩展名也报成有类型。
//! 只查注册表的两个标记足够表达「已注册」，且能在渲染热路径上跑。
//!
//! 结果按扩展名缓存：同一个目录里通常只有十几种扩展名，一次会话内的重复查询为零。

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryInfoKeyW,
    RegQueryValueExW,
};
use windows::core::PCWSTR;

/// 扩展名（不含点、小写）→ 是否注册过。
fn cache() -> &'static Mutex<HashMap<String, bool>> {
    static CACHE: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 该扩展名是否注册过。传进来的扩展名可以带点，也可以大小写混杂。
///
/// 这是**渲染热路径**（`row_snapshot` 每行每帧一次），所以能借就借：
/// 目录项里的扩展名本来就是小写（`Entry::extension` 已规范化），这里绝不能为了查缓存
/// 每行分配一个 `String`——一万行就是一万次分配，全部进了分配器的抖动里。
pub fn is_known_extension(ext: &str) -> bool {
    let trimmed = ext.trim_start_matches('.');
    // 已经是小写（绝大多数情况）就直接借；大小写混杂时只在这一次调用里分配。
    let key: std::borrow::Cow<'_, str> = if trimmed.bytes().any(|byte| byte.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(trimmed.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(trimmed)
    };
    if key.is_empty() {
        return false;
    }
    if let Ok(cache) = cache().lock() {
        if let Some(known) = cache.get(key.as_ref()) {
            return *known;
        }
    }
    let known = lookup(&key);
    if let Ok(mut cache) = cache().lock() {
        cache.insert(key.into_owned(), known);
    }
    known
}

fn lookup(ext: &str) -> bool {
    let sub = wide(&format!(".{ext}"));
    let mut key = HKEY::default();
    // SAFETY: sub 在调用期间存活；key 是出参，成功后由本函数关闭。
    let opened =
        unsafe { RegOpenKeyExW(HKEY_CLASSES_ROOT, PCWSTR(sub.as_ptr()), None, KEY_READ, &mut key) };
    if opened.is_err() {
        return false;
    }

    let known = has_default_progid(key) || has_open_with_progids(key);

    // SAFETY: 与 RegOpenKeyExW 配对。
    unsafe {
        let _ = RegCloseKey(key);
    }
    known
}

/// 默认值（ProgID）：空串表示「键在但没有关联」，Explorer 也不把它当已知类型。
fn has_default_progid(key: HKEY) -> bool {
    let mut kind = windows::Win32::System::Registry::REG_VALUE_TYPE::default();
    let mut size = 0u32;
    // SAFETY: 不带值名 = 读默认值；data 传 None 只问长度。
    let sized = unsafe {
        RegQueryValueExW(
            key,
            PCWSTR::null(),
            None,
            Some(&mut kind),
            None,
            Some(&mut size),
        )
    };
    sized.is_ok() && kind == REG_SZ && size > 2 && {
        let mut buffer = vec![0u16; (size as usize).div_ceil(2) + 1];
        // SAFETY: buffer 容量按字节给足（多留一个终止位）；size 会被回写成实际长度。
        let read = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR::null(),
                None,
                Some(&mut kind),
                Some(buffer.as_mut_ptr() as *mut u8),
                Some(&mut size),
            )
        };
        if read.is_err() {
            false
        } else {
            let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
            !String::from_utf16_lossy(&buffer[..len]).trim().is_empty()
        }
    }
}

/// `OpenWithProgids` 下至少登记了一个 ProgID。
///
/// 现代应用（VS Code 等）只写这个子键，扩展名键的默认值保持为空；
/// 不把这类扩展名算作已知类型，`.md` / `.json` 就会一直显示扩展名。
fn has_open_with_progids(key: HKEY) -> bool {
    let sub = wide("OpenWithProgids");
    let mut subkey = HKEY::default();
    // SAFETY: sub 在调用期间存活；subkey 是出参，成功后由本函数关闭。
    let opened =
        unsafe { RegOpenKeyExW(key, PCWSTR(sub.as_ptr()), None, KEY_READ, &mut subkey) };
    if opened.is_err() {
        return false;
    }
    let mut values = 0u32;
    // SAFETY: 只问值数量，其余出参传 None 是文档允许的用法。
    let status = unsafe {
        RegQueryInfoKeyW(
            subkey,
            None,
            None,
            None,
            None,
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        )
    };
    // SAFETY: 与 RegOpenKeyExW 配对。
    unsafe {
        let _ = RegCloseKey(subkey);
    }
    status.is_ok() && values > 0
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `txt` 在正常 Windows 上一定有 ProgID（`txtfile`）；自造扩展名没有。
    /// 只断言方向性，避免依赖具体机器的注册表内容。
    #[test]
    fn common_extensions_are_known_and_invented_ones_are_not() {
        assert!(is_known_extension("txt"), ".txt 应当是已知类型");
        assert!(is_known_extension(".TXT"), "大小写与点都不该影响判定");
        assert!(
            !is_known_extension("cabinnotatype"),
            "自造扩展名不该是已知类型"
        );
        assert!(!is_known_extension(""), "空扩展名不是类型");
    }

    #[test]
    fn results_are_cached_per_extension() {
        // 只验证缓存不改变结果：第二次调用必须与第一次一致。
        let first = is_known_extension("exe");
        let second = is_known_extension("exe");
        assert_eq!(first, second);
    }

    /// 只有 `OpenWithProgids`、没有默认 ProgID 的扩展名也要算已知类型。
    ///
    /// VS Code / Trae 等应用就是这样注册 `.md` 的；早先只看默认值，
    /// 导致这些扩展名拨了「文件扩展名」开关也不隐藏。
    #[test]
    fn open_with_progids_counts_as_known() {
        use windows::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, RegCreateKeyExW, RegDeleteTreeW,
            RegSetValueExW,
        };

        const SUB: &str = "Software\\Classes\\.cabinopenwithtest\\OpenWithProgids";
        let sub = wide(SUB);
        let mut handle = HKEY::default();
        // SAFETY: sub / name 在调用期间存活；handle 成功后由本测试关闭。
        let created = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(sub.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut handle,
                None,
            )
        };
        assert!(created.is_ok(), "创建测试键失败");

        let name = wide("CabinTest.Progid");
        // 值数据是空 REG_SZ（两个 NUL 字节），与真实注册项一致。
        let data = [0u8, 0u8];
        // SAFETY: handle 有效；name / data 在调用期间存活。
        let written =
            unsafe { RegSetValueExW(handle, PCWSTR(name.as_ptr()), None, REG_SZ, Some(&data)) };
        // SAFETY: 与 RegCreateKeyExW 配对。
        unsafe {
            let _ = RegCloseKey(handle);
        }
        let known = is_known_extension("cabinopenwithtest");

        let cleanup = wide("Software\\Classes\\.cabinopenwithtest");
        // SAFETY: 递归删掉本测试创建的键；失败也不影响断言。
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(cleanup.as_ptr()));
        }
        assert!(written.is_ok(), "写入测试值失败");
        assert!(known, "只有 OpenWithProgids 的扩展名应当算已知类型");
    }
}
