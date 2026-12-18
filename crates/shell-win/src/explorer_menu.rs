//! 资源管理器右键菜单（静态动词）的安装 / 卸载与状态查询。
//!
//! 只在 `HKCU\Software\Classes` 下写文件夹、文件夹空白处、驱动器与文件四组静态动词键，
//! 不需要管理员权限，也不改 `HKLM` 或系统文件关联。选择当前用户范围而不是机器范围：
//! 用户随时可以在设置里关掉，卸载时不留下需要提权才能清理的残留。
//!
//! Win11 的新版精简菜单只显示经打包的 `IExplorerCommand` 扩展，静态动词归在
//! 「显示更多选项」里（Win10 风格与经典菜单直接可见）。要让主菜单直接出现，
//! 还得单独做一个 COM 扩展 DLL 并随 MSIX 注册，这里刻意不引入那套部署面。
//!
//! 写入用完整的 `HKCU\Software\Classes\...` 路径而不是 `HKCR`：`HKCR` 是
//! `HKCU\Software\Classes` 与 `HKLM\Software\Classes` 的合并视图，写入时落到哪里
//! 取决于系统策略，显式落 HKCU 才能保证卸载只删自己写的那一份。

use cabin_core::i18n::tr;
use cabin_core::ports::{PortError, PortResult};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
};

/// 生产环境的根路径。测试用 `*_in` 的 `base` 参数挂到唯一临时键下，避免碰到真实菜单项。
const CLASSES_ROOT: &str = r"Software\Classes";

/// 每个静态动词写一个 `Directory\shell\<名>` 形状的键：默认值作菜单文案，
/// `Icon` 指向程序本身，`command` 子键的默认值是命令行模板。
struct MenuEntry {
    subkey: &'static str,
    label: &'static str,
    kind: CommandKind,
}

#[derive(Clone, Copy)]
enum CommandKind {
    /// 打开位置本身：`"%V"` 是右键所在的文件夹 / 驱动器根。
    Location,
    /// 打开文件所在目录并选中它：`/select,"%1"` 走与资源管理器相同的开关。
    Select,
}

const ENTRIES: &[MenuEntry] = &[
    MenuEntry {
        subkey: r"Directory\shell\Cabin",
        label: "用 Cabin 打开",
        kind: CommandKind::Location,
    },
    MenuEntry {
        subkey: r"Directory\Background\shell\Cabin",
        label: "在 Cabin 中打开",
        kind: CommandKind::Location,
    },
    MenuEntry {
        subkey: r"Drive\shell\Cabin",
        label: "用 Cabin 打开",
        kind: CommandKind::Location,
    },
    MenuEntry {
        subkey: r"*\shell\Cabin",
        label: "在 Cabin 中显示",
        kind: CommandKind::Select,
    },
];

/// 右键菜单注册状态。实际状态以注册表为准，设置文件只记用户意图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExplorerMenuState {
    /// 四个键都不存在。
    Missing,
    /// 四个键都在，且命令都指向当前程序与当前界面语言。
    Current,
    /// 残留旧程序路径、缺少某项或文案来自旧版本语言：重新安装即可修正。
    Stale,
}

/// 当前进程的右键菜单注册状态。
pub fn explorer_menu_state() -> ExplorerMenuState {
    let exe = match current_exe() {
        Some(exe) => exe,
        // 取不到自身路径时没法判断是否指向当前程序；只要键在就按旧注册处理。
        None => {
            return if ENTRIES
                .iter()
                .any(|entry| key_exists(&key_path(CLASSES_ROOT, entry.subkey)))
            {
                ExplorerMenuState::Stale
            } else {
                ExplorerMenuState::Missing
            };
        }
    };
    menu_state_in(CLASSES_ROOT, &exe)
}

/// 把 Cabin 写入当前用户的资源管理器右键菜单（已存在则更新路径与文案）。
///
/// 中途任何一项失败都回滚整组键：留着半套菜单（例如只有背景菜单没有文件夹菜单）
/// 比完全没有更难排查，用户重试一次即可。
pub fn install_explorer_menu() -> PortResult<()> {
    let exe = current_exe()
        .ok_or_else(|| PortError::Io("无法确定 Cabin 程序路径，右键菜单未写入".to_string()))?;
    install_in(CLASSES_ROOT, &exe)
}

/// 移除当前用户下的全部 Cabin 右键菜单项；键本来就不存在时算成功。
pub fn uninstall_explorer_menu() -> PortResult<()> {
    uninstall_in(CLASSES_ROOT)
}

fn current_exe() -> Option<String> {
    std::env::current_exe()
        .ok()
        .map(|path| path.to_string_lossy().into_owned())
}

fn key_path(base: &str, subkey: &str) -> String {
    format!("{base}\\{subkey}")
}

fn command_for(kind: CommandKind, exe: &str) -> String {
    match kind {
        CommandKind::Location => format!("\"{exe}\" \"%V\""),
        CommandKind::Select => format!("\"{exe}\" /select,\"%1\""),
    }
}

fn icon_for(exe: &str) -> String {
    format!("\"{exe}\",0")
}

fn menu_state_in(base: &str, exe: &str) -> ExplorerMenuState {
    let mut any_exists = false;
    let mut all_current = true;
    for entry in ENTRIES {
        let key = key_path(base, entry.subkey);
        if !key_exists(&key) {
            all_current = false;
            continue;
        }
        any_exists = true;
        let command = read_string(&format!("{key}\\command"));
        let label = read_string(&key);
        if command.as_deref() != Some(command_for(entry.kind, exe).as_str())
            || label.as_deref() != Some(tr(entry.label))
        {
            all_current = false;
        }
    }
    if !any_exists {
        ExplorerMenuState::Missing
    } else if all_current {
        ExplorerMenuState::Current
    } else {
        ExplorerMenuState::Stale
    }
}

fn install_in(base: &str, exe: &str) -> PortResult<()> {
    let result = write_entries(base, exe);
    if result.is_err() {
        // 失败清理不能覆盖原始错误：用户要看的是哪一步写失败。
        let _ = uninstall_in(base);
    }
    result
}

fn write_entries(base: &str, exe: &str) -> PortResult<()> {
    for entry in ENTRIES {
        let key = key_path(base, entry.subkey);
        let command_key = format!("{key}\\command");
        write_string(&key, None, tr(entry.label))
            .and_then(|_| write_string(&key, Some("Icon"), &icon_for(exe)))
            .and_then(|_| write_string(&command_key, None, &command_for(entry.kind, exe)))
            .map_err(|message| PortError::Io(format!("写入资源管理器右键菜单失败：{message}")))?;
    }
    Ok(())
}

fn uninstall_in(base: &str) -> PortResult<()> {
    let mut first_error: Option<String> = None;
    for entry in ENTRIES {
        let path = key_path(base, entry.subkey);
        let wide_path = wide(&path);
        // SAFETY: wide_path 以 NUL 结尾并在调用期间存活；只删本模块写出的固定键。
        let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wide_path.as_ptr())) };
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND && first_error.is_none() {
            first_error = Some(format!("0x{:08X}", status.0));
        }
    }
    match first_error {
        Some(code) => Err(PortError::Io(format!(
            "移除资源管理器右键菜单失败（错误码 {code}）"
        ))),
        None => Ok(()),
    }
}

fn write_string(path: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let sub = wide(path);
    let mut key = HKEY::default();
    // SAFETY: sub 以 NUL 结尾并在调用期间存活；key 成功后由本函数关闭。
    let created = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
    };
    if created != ERROR_SUCCESS {
        return Err(format!("错误码 0x{:08X}", created.0));
    }
    let name_wide = name.map(wide);
    let name_ptr = match name_wide.as_ref() {
        Some(units) => PCWSTR(units.as_ptr()),
        None => PCWSTR::null(),
    };
    // `wide` 带结尾 NUL，按字节传给 REG_SZ 才是完整的字符串。
    let data: Vec<u8> = wide(value).into_iter().flat_map(u16::to_le_bytes).collect();
    // SAFETY: key 有效；name_ptr 与 data 在调用期间存活。
    let status = unsafe { RegSetValueExW(key, name_ptr, None, REG_SZ, Some(&data)) };
    // SAFETY: 与 RegCreateKeyExW 配对。
    unsafe {
        let _ = RegCloseKey(key);
    }
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("错误码 0x{:08X}", status.0))
    }
}

fn key_exists(path: &str) -> bool {
    let sub = wide(path);
    let mut key = HKEY::default();
    // SAFETY: sub 以 NUL 结尾并在调用期间存活；key 成功后由本函数关闭。
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
    };
    if opened != ERROR_SUCCESS {
        return false;
    }
    // SAFETY: 与 RegOpenKeyExW 配对。
    unsafe {
        let _ = RegCloseKey(key);
    }
    true
}

/// 读取某个键的默认值（REG_SZ）。不存在或不是字符串时返回 `None`。
fn read_string(path: &str) -> Option<String> {
    let sub = wide(path);
    let mut size: u32 = 0;
    // SAFETY: sub 以 NUL 结尾；第一次只查所需字节数，数据指针为空。
    let query = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if query != ERROR_SUCCESS || size == 0 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    // SAFETY: buffer 的字节容量不小于刚查到的 size；长度通过 size 回传。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(sub.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (size as usize / 2).min(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..units]);
    Some(text.trim_end_matches('\0').to_string())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_base(tag: &str) -> String {
        format!(
            r"Software\Classes\CabinMenuTest-{}-{tag}",
            std::process::id()
        )
    }

    fn cleanup(base: &str) {
        let path = wide(base);
        // SAFETY: path 以 NUL 结尾；只删本测试创建的临时根键。
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(path.as_ptr()));
        }
    }

    #[test]
    fn command_templates_quote_the_program_and_use_the_right_shell_variable() {
        let exe = r"C:\Program Files\Cabin\cabin.exe";
        assert_eq!(
            command_for(CommandKind::Location, exe),
            format!("\"{exe}\" \"%V\"")
        );
        assert_eq!(
            command_for(CommandKind::Select, exe),
            format!("\"{exe}\" /select,\"%1\"")
        );
        assert_eq!(icon_for(exe), format!("\"{exe}\",0"));
    }

    #[test]
    fn menu_entries_round_trip_under_a_scratch_key() {
        let base = test_base("roundtrip");
        cleanup(&base);
        let exe = r"C:\Program Files\Cabin\cabin.exe";

        assert_eq!(menu_state_in(&base, exe), ExplorerMenuState::Missing);
        install_in(&base, exe).expect("安装应写入四个键");
        assert_eq!(menu_state_in(&base, exe), ExplorerMenuState::Current);

        let command = read_string(&format!(r"{base}\Directory\shell\Cabin\command"))
            .expect("文件夹菜单应有 command 默认值");
        assert_eq!(command, format!("\"{exe}\" \"%V\""));
        let icon =
            read_string(&format!(r"{base}\Directory\shell\Cabin")).expect("文件夹菜单应有文案");
        assert!(!icon.is_empty(), "默认值应当是菜单文案");
        let icon_value = {
            // Icon 是命名值，单独读一次确认安装包含程序图标。
            let sub = wide(&format!(r"{base}\*\shell\Cabin"));
            let mut size = 0u32;
            let name = wide("Icon");
            // SAFETY: sub / name 以 NUL 结尾，只查询大小。
            let q = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    PCWSTR(sub.as_ptr()),
                    PCWSTR(name.as_ptr()),
                    RRF_RT_REG_SZ,
                    None,
                    None,
                    Some(&mut size),
                )
            };
            q == ERROR_SUCCESS && size > 0
        };
        assert!(icon_value, "菜单项应带 Icon 值");

        assert_eq!(
            menu_state_in(&base, r"D:\old\cabin.exe"),
            ExplorerMenuState::Stale,
            "路径变化后应识别为旧注册"
        );

        uninstall_in(&base).expect("卸载应成功");
        assert_eq!(menu_state_in(&base, exe), ExplorerMenuState::Missing);
        // 再卸一次也不该报错：设置页可能重复点确定。
        uninstall_in(&base).expect("键不存在时卸载仍应成功");
        cleanup(&base);
    }

    #[test]
    fn a_partial_install_is_reported_as_stale_instead_of_missing() {
        let base = test_base("partial");
        cleanup(&base);
        let exe = r"C:\Cabin\cabin.exe";
        let key = format!(r"{base}\Directory\shell\Cabin");
        write_string(&key, None, "用 Cabin 打开").expect("写测试默认值");
        assert_eq!(
            menu_state_in(&base, exe),
            ExplorerMenuState::Stale,
            "缺少 command 的残留键不能当成未安装（否则设置页会显示关闭）"
        );
        cleanup(&base);
    }
}
