//! 安装类动作与个性化背景（对标 Files 的 Install* / SetAs* 动作）。
//!
//! 全部走标准库 + `windows` crate，不引第三方依赖：
//! - **字体**：复制到 `%LOCALAPPDATA%\Microsoft\Windows\Fonts`，在
//!   `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts` 写值，`AddFontResourceW`
//!   载入当前会话并广播 `WM_FONTCHANGE`。只做当前用户安装，不弹 UAC。
//! - **证书**：交给系统的 `add` 谓词（证书导入向导），选择存储位置由系统对话框决定。
//! - **驱动**：提权启动 `InfDefaultInstall.exe`，UAC 取消映射为 `Cancelled`。
//! - **锁屏背景**：WinRT `LockScreen.SetImageFileAsync`（与 Files 同一个接口）。
//! - **幻灯片背景**：`IDesktopWallpaper::SetSlideshow` + `SetPosition(DWPOS_FILL)`，
//!   与 Files 的 `WindowsWallpaperService.SetDesktopSlideshow` 同一条 COM 通路。

use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use cabin_core::ports::{PortError, PortResult};
use windows::core::{HRESULT, HSTRING, PCWSTR};
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows::Win32::Graphics::Gdi::AddFontResourceW;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    DWPOS_FILL, DesktopWallpaper, IDesktopWallpaper, ILCreateFromPathW,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHCreateShellItemArrayFromIDLists,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW, WM_FONTCHANGE,
};

/// 字体注册表键。
const FONTS_KEY: &str = "Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts";

/// 一次字体安装的结果：成功数与逐项失败原因（`文件名：原因`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontInstallReport {
    pub installed: usize,
    pub failures: Vec<String>,
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_path(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// 安装字体（当前用户）。逐个文件处理，失败不打断其余项。
pub fn install_fonts(paths: &[PathBuf]) -> FontInstallReport {
    let mut report = FontInstallReport::default();
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        report
            .failures
            .push(cabin_core::i18n::tr("找不到 LOCALAPPDATA 目录").to_string());
        return report;
    };
    let dir = PathBuf::from(local)
        .join("Microsoft")
        .join("Windows")
        .join("Fonts");
    if let Err(error) = std::fs::create_dir_all(&dir) {
        let message = cabin_core::i18n::tr_args(
            "无法创建字体目录：{error}",
            &[("error", &error.to_string())],
        );
        report.failures.push(message);
        return report;
    }
    for path in paths {
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        match install_one_font(path, &dir) {
            Ok(()) => report.installed += 1,
            Err(error) => report.failures.push(format!("{label}：{error}")),
        }
    }
    if report.installed > 0 {
        // 通知所有顶层窗口字体表变了，已打开的程序（包括本程序）才会刷新字体列表。
        // SAFETY: 广播只传 0 参数，带 1 秒超时避免被无响应的窗口拖住。
        let _ = unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_FONTCHANGE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
                SMTO_ABORTIFHUNG,
                1000,
                None,
            )
        };
    }
    report
}

fn install_one_font(source: &Path, dir: &Path) -> Result<(), String> {
    let name = source
        .file_name()
        .ok_or_else(|| "字体文件没有文件名".to_string())?;
    let destination = dir.join(name);
    std::fs::copy(source, &destination).map_err(|error| error.to_string())?;

    let stem = source
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string_lossy().into_owned());
    let key = wide(FONTS_KEY);
    let value_name = wide(&stem);
    let mut data: Vec<u8> = Vec::with_capacity((destination.as_os_str().len() + 1) * 2);
    for unit in wide_path(&destination) {
        data.extend_from_slice(&unit.to_le_bytes());
    }
    let mut handle = HKEY::default();
    // SAFETY: key / value_name 以 NUL 结尾并在调用期间存活；handle 成功后由本函数关闭。
    let created = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut handle,
            None,
        )
    };
    if let Err(error) = created.ok() {
        return Err(format!("写入字体注册表失败：{}", error.message()));
    }
    // SAFETY: handle 有效；值名与数据缓冲区在调用期间存活。
    let written =
        unsafe { RegSetValueExW(handle, PCWSTR(value_name.as_ptr()), None, REG_SZ, Some(&data)) };
    // SAFETY: 与 RegCreateKeyExW 配对。
    unsafe {
        let _ = RegCloseKey(handle);
    }
    written
        .ok()
        .map_err(|error| format!("写入字体注册表失败：{}", error.message()))?;

    let destination_wide = wide_path(&destination);
    // SAFETY: 路径以 NUL 结尾并在调用期间存活。
    let loaded = unsafe { AddFontResourceW(PCWSTR(destination_wide.as_ptr())) };
    if loaded == 0 {
        return Err("字体已复制，但当前会话载入失败".to_string());
    }
    Ok(())
}

/// 安装证书：调用系统的 `add` 谓词，由证书导入向导决定存储位置。
pub fn install_certificate(path: &Path, owner: isize) -> PortResult<()> {
    shell_verb(path, "add", owner)
}

/// 安装 INF 驱动：提权启动系统自带的 `InfDefaultInstall.exe`。
pub fn install_inf_driver(path: &Path, owner: isize) -> PortResult<()> {
    let file = HSTRING::from("InfDefaultInstall.exe");
    let verb = HSTRING::from("runas");
    let params = HSTRING::from(format!("\"{}\"", path.display()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND(owner as *mut core::ffi::c_void),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: 三个 HSTRING 在调用期间存活；owner 由发起窗口提供。
    unsafe { ShellExecuteExW(&mut info) }.map_err(shell_error)
}

fn shell_verb(path: &Path, verb: &str, owner: isize) -> PortResult<()> {
    let file = HSTRING::from(path.to_string_lossy().as_ref());
    let verb = HSTRING::from(verb);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: HWND(owner as *mut core::ffi::c_void),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: 两个 HSTRING 在调用期间存活；owner 由发起窗口提供。
    unsafe { ShellExecuteExW(&mut info) }.map_err(shell_error)
}

fn shell_error(error: windows::core::Error) -> PortError {
    if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
        PortError::Cancelled
    } else {
        PortError::Io(error.message())
    }
}

/// 初始化 WinRT / COM。后台线程没有公寓时 WinRT 调用会失败；已初始化过会返回错误码，忽略即可。
fn init_com() {
    // SAFETY: 只初始化当前线程的 COM 公寓；失败（已初始化 / 模式冲突）不影响后续调用。
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
}

/// 设为锁屏背景（WinRT `LockScreen.SetImageFileAsync`）。
pub fn set_lockscreen_wallpaper(path: &Path) -> PortResult<()> {
    init_com();
    let text = HSTRING::from(path.to_string_lossy().as_ref());
    let file = windows::Storage::StorageFile::GetFileFromPathAsync(&text)
        .and_then(|operation| operation.join())
        .map_err(|error| PortError::Io(error.message()))?;
    windows::System::UserProfile::LockScreen::SetImageFileAsync(&file)
        .and_then(|operation| operation.join())
        .map_err(|error| PortError::Io(error.message()))
}

/// 把选中的图片设为桌面幻灯片背景（填充模式）。
pub fn set_slideshow_wallpaper(paths: &[PathBuf]) -> PortResult<()> {
    if paths.is_empty() {
        return Err(PortError::Unsupported("没有可设为幻灯片的图片"));
    }
    init_com();
    // SAFETY: `DesktopWallpaper` 是系统注册的本地服务器类；接口在调用期间有效。
    let wallpaper: IDesktopWallpaper =
        unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_LOCAL_SERVER) }
            .map_err(crate::com::map_error)?;

    let mut pidls: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
    for path in paths {
        let text = HSTRING::from(path.to_string_lossy().as_ref());
        // SAFETY: 字符串在调用期间存活；返回的 PIDL 由 CoTaskMemFree 释放。
        let pidl = unsafe { ILCreateFromPathW(PCWSTR(text.as_ptr())) };
        if pidl.is_null() {
            for created in &pidls {
                // SAFETY: 只释放前面成功创建的 PIDL。
                unsafe { CoTaskMemFree(Some(*created as *const core::ffi::c_void)) };
            }
            return Err(PortError::Io(format!(
                "无法解析图片路径：{}",
                path.display()
            )));
        }
        pidls.push(pidl as *const ITEMIDLIST);
    }
    // SAFETY: `pidls` 里的指针都由 ILCreateFromPathW 分配且在调用期间存活。
    let array = unsafe { SHCreateShellItemArrayFromIDLists(&pidls) };
    for pidl in &pidls {
        // SAFETY: 与 ILCreateFromPathW 配对，无论数组创建成功与否都要释放。
        unsafe { CoTaskMemFree(Some(*pidl as *const core::ffi::c_void)) };
    }
    let array = array.map_err(crate::com::map_error)?;
    // SAFETY: `array` 与 `wallpaper` 在调用期间有效。
    unsafe { wallpaper.SetSlideshow(&array) }.map_err(crate::com::map_error)?;
    // SAFETY: 同上。
    unsafe { wallpaper.SetPosition(DWPOS_FILL) }.map_err(crate::com::map_error)
}
