//! 用系统默认程序打开一个项。
//!
//! **刻意不经过 Shell STA 队列**：`ShellExecuteW` 对 Office 这类用 DDE 的程序可能阻塞到
//! 对端响应（实测有扩展会等几秒）。放进 STA 队列会把枚举、图标、缩略图全部堵住。
//! 调用方在后台线程上调它，失败只影响这一条命令。
//!
//! 虚拟位置（MTP / 压缩包）没有 `ShellExecuteW` 能吃的路径，要走 `IContextMenu` 的
//! `open` 谓词；那是后续批次，当前返回 `Unsupported`。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{E_ABORT, ERROR_CANCELLED, ERROR_SUCCESS, HWND};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Shell::{
    OAIF_ALLOW_REGISTRATION, OPENASINFO, SEE_MASK_FLAG_NO_UI, SEE_MASK_IDLIST,
    SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHFMT_CANCEL, SHFMT_ERROR,
    SHFMT_ID_DEFAULT, SHFMT_NOFORMAT, SHFMT_OPT, SHFMT_RET, SHFormatDrive, SHOpenWithDialog,
    ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SW_SHOWNORMAL, SW_SHOW,
    GetWindowThreadProcessId, SystemParametersInfoW,
};
use windows::core::{HRESULT, HSTRING, PCWSTR};

/// ShellExecute 的返回值约定：大于 32 才是成功，其余是 `SE_ERR_*`。
const SHELL_EXECUTE_MIN_SUCCESS: isize = 32;

pub(crate) fn launch(id: &EntryId) -> PortResult<()> {
    launch_with(id, "open")
}

/// 按谓词打开：`edit` 用编辑器、`print` 走打印等。谓词由注册表关联决定。
pub(crate) fn launch_with(id: &EntryId, verb: &str) -> PortResult<()> {
    let Some(path) = id.as_path() else {
        return Err(PortError::Unsupported("虚拟位置的打开（M2 后续）"));
    };
    let file = HSTRING::from(path.to_string_lossy().as_ref());
    let verb = HSTRING::from(verb);

    // SAFETY: `file` / `verb` 在整个调用期间存活；`ShellExecuteW` 不要求先 CoInitialize。
    let result = unsafe {
        ShellExecuteW(
            None,
            &verb,
            &file,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= SHELL_EXECUTE_MIN_SUCCESS {
        return Err(PortError::Io(format!("ShellExecuteW 返回 {code}")));
    }
    Ok(())
}

/// 打开虚拟位置（MTP / 压缩包内 / 命名空间）里的项：交给 Shell 用绝对 PIDL 执行默认谓词。
///
/// 这类项没有 `ShellExecuteW` 能吃的路径，必须先取绝对 PIDL，再带 `SEE_MASK_IDLIST |
/// SEE_MASK_INVOKEIDLIST` 调 `ShellExecuteExW`——由 Shell 决定默认程序并完成提取 / 复制，
/// 与资源管理器双击虚拟项走同一条路。
///
/// **必须在 Shell STA 线程上调用**：PIDL 解析要 COM，`ShellExecuteEx` 也可能回调 Shell 处理器。
/// 调用方（`ShellHost::open`）按有没有本地路径分流，本地文件仍走不排队的 `ShellExecuteW`。
pub(crate) fn launch_virtual(id: &EntryId) -> PortResult<()> {
    let bytes = crate::com::pidl_bytes(id)?;
    let buffer = crate::pidl::OwnedPidl::new(&bytes)?;
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // `INVOKEIDLIST` 才会把 `lpIDList` 交给 Shell 的默认谓词处理器；
        // 没有 UI 标志时失败会弹系统对话框，状态栏就看不到具体原因。
        fMask: SEE_MASK_IDLIST | SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI,
        lpIDList: buffer.as_ptr() as *mut core::ffi::c_void,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: `buffer` 在整个调用期间存活；`info` 是本函数的局部变量。
    unsafe { ShellExecuteExW(&mut info) }.map_err(crate::com::map_error)?;
    Ok(())
}

/// 「打开方式」：系统的应用选择框。
///
/// 必须在**有 owner 的 STA 线程**上调：对话框自己泵消息（嵌套模态），所以走 UI 线程、
/// owner 就是主窗口——与右键菜单同一条理由：跨线程把别人的
/// 窗口当 owner 会把激活状态搅乱，进而把两条线程卷进同步消息。
///
/// 只接受本地路径：`SHOpenWithDialog` 吃的是文件名，虚拟位置（MTP / 压缩包）没有路径，
/// 那种情况由调用方退回「暂不支持」。
pub fn open_with_dialog(owner: isize, id: &EntryId) -> PortResult<()> {
    let Some(path) = id.as_path() else {
        return Err(PortError::Unsupported("虚拟位置的「打开方式」"));
    };
    if owner == 0 {
        return Err(PortError::Unsupported("窗口尚未就绪"));
    }
    let file = HSTRING::from(path.to_string_lossy().as_ref());
    let info = OPENASINFO {
        // SAFETY 之外的契约：`file` 活到 `SHOpenWithDialog` 返回，指针只借用。
        pcszFile: PCWSTR(file.as_ptr()),
        pcszClass: PCWSTR::null(),
        // 允许勾「始终使用此应用」；**不带** `OAIF_EXEC`：哪怕系统只有一个候选也照样弹框，
        // 用户点的是「打开方式」，静默替他打开文件就违背了意图。
        oaifInFlags: OAIF_ALLOW_REGISTRATION,
    };
    let window = HWND(owner as *mut core::ffi::c_void);
    // SAFETY: 见上，两个指针都指向本函数内的活数据；模板要求 STA，调用方是 UI 线程。
    match unsafe { SHOpenWithDialog(Some(window), &info) } {
        Ok(()) => Ok(()),
        // 用户点取消：这不是失败，不该在状态栏报红。
        Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) => Ok(()),
        Err(error) => Err(PortError::Io(format!("打开「打开方式」失败：{error}"))),
    }
}

/// 在指定目录打开 PowerShell（Win10「文件」菜单的第一项）。
///
/// 用 `-LiteralPath` 而不是直接拼 `cd`：路径里的空格、方括号、通配符不需要再转义；
/// 只把单引号按 PowerShell 规则翻倍。
pub fn open_terminal(dir: Option<&Path>) -> PortResult<()> {
    let params = match dir {
        Some(dir) => powershell_params(dir),
        None => "-NoExit".to_string(),
    };
    launch_program("powershell.exe", Some(&params))
}

fn powershell_params(dir: &Path) -> String {
    let path = dir.to_string_lossy().replace('\'', "''");
    format!("-NoExit -Command Set-Location -LiteralPath '{path}'")
}

/// 打开系统「文件夹选项」（Win10「文件」菜单里叫「更改文件夹和搜索选项」）。
///
/// 落在「查看」页：原生的「查看 → 选项」和 Win11 命令栏「… → 选项」打开的也是这一页，
/// 而 `control.exe folders` 只能落到默认的「常规」页。`Options_RunDLL` 的页号是
/// Shell 的内部约定（0 常规 / 7 查看 / 2 搜索），19045 与 26300 一致。
///
/// 这个对话框里的开关只作用于资源管理器自己（打开位置、索引、单击打开、受保护的系统文件
/// 等）；Cabin 的列表状态另存一份，见 `cabin_core::Settings`。
pub fn open_folder_options() -> PortResult<()> {
    launch_program("rundll32.exe", Some("shell32.dll,Options_RunDLL 7"))
}

/// 打开「系统属性」（`sysdm.cpl`）。「计算机」页签的系统组用它。
pub fn open_system_properties() -> PortResult<()> {
    launch_program("sysdm.cpl", None)
}

/// 打开「程序和功能」（控制面板的卸载或更改程序）。
pub fn open_programs_and_features() -> PortResult<()> {
    launch_program("control.exe", Some("appwiz.cpl"))
}

/// 打开「计算机管理」控制台。
pub fn open_computer_management() -> PortResult<()> {
    launch_program("compmgmt.msc", None)
}

/// 打开系统的添加设备向导，让 Windows 负责设备发现与配对。
pub fn add_network_device() -> PortResult<()> {
    launch_program("DevicePairingWizard.exe", None)
}

/// 打开控制面板的网络和共享中心。
pub fn network_sharing_center() -> PortResult<()> {
    launch_program("control.exe", Some("/name Microsoft.NetworkAndSharingCenter"))
}

// 主机名来自网络发现。传给系统程序前只允许单个主机名，拒绝参数、路径与控制字符。
fn computer_name(server: Option<&str>) -> PortResult<&str> {
    server.filter(|name| name.chars().any(char::is_alphanumeric)
        && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .ok_or(PortError::Unsupported("请选择有效的网络计算机"))
}

/// 由用户点击后才打开远程桌面客户端，身份验证由 Windows 处理。
pub fn remote_desktop(server: Option<&str>) -> PortResult<()> {
    let server = computer_name(server)?;
    launch_program("mstsc.exe", Some(&format!("/v:{server}")))
}

/// 交给资源管理器打开所选计算机的打印机命名空间。
pub fn network_printers(server: Option<&str>) -> PortResult<()> {
    let server = computer_name(server)?;
    let printers = windows::Win32::UI::Shell::CLSID_Printers;
    launch_program("explorer.exe", Some(&format!(r"\\{server}\::{{{printers:?}}}")))
}

/// 使用默认浏览器打开网络设备公布的网页。
pub fn open_device_webpage(webpage: Option<&str>) -> PortResult<()> {
    let url = webpage.filter(|url| crate::netpath::device_webpage(url))
        .ok_or(PortError::Unsupported("设备没有公布可用的网页"))?;
    launch_program(url, None)
}

/// 打开「添加网络位置」向导。
///
/// 用系统自带的 `shwebsvc.dll` 入口（与 zsdesk 相同的命令，MIT）；自己画向导要处理
/// 凭据与 WebDAV 语义，没必要重复。
pub fn open_network_place_wizard() -> PortResult<()> {
    launch_program("rundll32.exe", Some("shwebsvc.dll,AddNetPlaceRunDll"))
}

/// 打开「轻松使用设置中心」。
///
/// Ribbon「轻松访问」组在原生里就是拉起这个系统页（`utilman.exe`），没有额外的宿主逻辑。
pub fn open_ease_of_access() -> PortResult<()> {
    launch_program("utilman.exe", None)
}

/// 打开 Windows 设置主页（「计算机」页签）。
pub fn open_windows_settings() -> PortResult<()> {
    launch_program("ms-settings:", None)
}

/// 打开系统的「关于 Windows」（`winver`），与原生菜单项一致。
pub fn open_windows_version() -> PortResult<()> {
    launch_program("winver.exe", None)
}

/// 打开「设置 → 系统 → 显示」。
///
/// 用 `ms-settings:` URI 而不是 `control.exe`：显示设置没有稳定的 `.cpl` 入口，
/// 原生「此电脑」右键的「显示设置」也是这个 URI。
pub fn open_display_settings() -> PortResult<()> {
    launch_program("ms-settings:display", None)
}

/// 打开「设置 → 个性化」。
pub fn open_personalization() -> PortResult<()> {
    launch_program("ms-settings:personalization", None)
}

/// 打开「设置 → 系统 → 存储 → 存储感知」（Files 主页与侧栏的 Storage Sense 入口）。
pub fn open_storage_sense() -> PortResult<()> {
    launch_program("ms-settings:storagesense", None)
}

/// 「打开」下拉末尾的「搜索 Microsoft Store」：按扩展名打开商店的关联应用搜索页。
///
/// URI 形状来自微软文档：`ms-windows-store://assoc/?FileExt=<扩展名>`（不带前导点），
/// 与系统「打开方式」对话框里的商店入口同义。不占 Shell STA：和 `open_windows_settings`
/// 一样只是 `ShellExecuteW`，由调用方放后台线程避免拖住界面。
pub fn open_with_store_search(extension: &str) -> PortResult<()> {
    let Some(uri) = store_search_uri(extension) else {
        return Err(PortError::Io("缺少文件扩展名，无法搜索 Microsoft Store".to_string()));
    };
    launch_program(&uri, None)
}

/// 把扩展名拼成商店关联搜索 URI。空扩展名返回 `None`（没有可搜的类型）。
fn store_search_uri(extension: &str) -> Option<String> {
    let extension = extension.trim().trim_start_matches('.');
    if extension.is_empty() {
        return None;
    }
    // 扩展名里偶尔会有非 ASCII 或保留字符：按 URI 组件转义，别让链接被截断。
    let mut encoded = String::with_capacity(extension.len());
    for byte in extension.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(format!("ms-windows-store://assoc/?FileExt={encoded}"))
}

/// 打开 Windows 帮助。原生在 Win10 上同样跳到联机帮助页，没有本地帮助程序。
pub fn open_windows_help() -> PortResult<()> {
    launch_program("https://support.microsoft.com/windows", None)
}

/// 让资源管理器把一项从「快速访问」移除。
///
/// `unpinfromhome` 不是注册表里的文件关联谓词，`ShellExecuteW` 找不到它（返回
/// `SE_ERR_NOASSOC = 31`）。必须用 `ShellExecuteExW` + `SEE_MASK_INVOKEIDLIST`，
/// 让 Shell 通过 `IContextMenu` 调用这个谓词——Explorer 自己的「取消固定」就是这条路径。
pub fn unpin_from_quick_access(path: &Path) -> PortResult<()> {
    launch_path_verb(path, "unpinfromhome")
}

fn launch_path_verb(path: &Path, verb: &str) -> PortResult<()> {
    launch_path_verb_owned(path, verb, 0)
}

fn launch_path_verb_owned(path: &Path, verb: &str, owner: isize) -> PortResult<()> {
    execute_path_verb(path, verb, HWND(owner as *mut _))
        .map_err(|error| PortError::Io(error.message()))
}

fn execute_path_verb(path: &Path, verb: &str, owner: HWND) -> windows::core::Result<()> {
    let file = HSTRING::from(path.to_string_lossy().as_ref());
    let verb = HSTRING::from(verb);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI,
        hwnd: owner,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        nShow: SW_SHOW.0,
        ..Default::default()
    };

    // SAFETY: 两个 HSTRING 在调用期间存活；`info` 的 cbSize 已按当前结构体版本填写。
    unsafe { ShellExecuteExW(&mut info) }
}

/// 从发起窗口的 UI 线程调用盘根的系统「属性」命令。
///
/// 属性扩展可能在命令返回后仍需要窗口消息。关闭时的激活和焦点切换也应留在
/// 主窗口线程，不能把无主属性页交给短期线程池任务。
pub fn open_drive_properties(drive: &Path, owner: isize) -> PortResult<()> {
    let window = HWND(owner as *mut _);
    // SAFETY: 只查询窗口所属线程。已销毁的窗口返回 0，同样不能作为 owner。
    if owner == 0 || unsafe { GetWindowThreadProcessId(window, None) != GetCurrentThreadId() } {
        return Err(PortError::Unsupported("窗口尚未就绪"));
    }
    drive_properties_result(execute_path_verb(drive, "properties", window))
}

fn drive_properties_result(result: windows::core::Result<()>) -> PortResult<()> {
    match result {
        Err(error) if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0)
            || error.code() == E_ABORT => Ok(()),
        other => other.map_err(crate::com::map_error),
    }
}

/// 把文件夹 / 程序 / 快捷方式固定到「开始」菜单（Files 的 `PinToStartAction`）。
///
/// 走资源管理器自己的 `PinToStartScreen` 规范谓词：`SEE_MASK_INVOKEIDLIST` 让 Shell
/// 通过 `IContextMenu` 调系统处理器。Windows 11 24H2 起系统收紧了这个谓词，失败时把
/// 系统错误原样交给调用方显示，不假装成功。
pub fn pin_to_start(path: &Path, owner: isize) -> PortResult<()> {
    launch_path_verb_owned(path, "PinToStartScreen", owner)
}

/// 把一项从「开始」菜单取消固定（Files 的 `UnpinFromStartAction`）。
pub fn unpin_from_start(path: &Path, owner: isize) -> PortResult<()> {
    launch_path_verb_owned(path, "UnpinFromStartScreen", owner)
}

/// 把一张图片设为桌面背景（图片工具页签的「设为背景」）。
///
/// `SPI_SETDESKWALLPAPER` 只接受文件系统路径：虚拟位置（MTP、压缩包）里的图片
/// 要先落到本地缓存，这条路径当前不支持。
pub fn set_wallpaper(path: &Path) -> PortResult<()> {
    let text = HSTRING::from(path.to_string_lossy().as_ref());
    // SAFETY: `text` 在调用期间存活；系统只读这块缓冲区。
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(text.as_ptr() as *mut core::ffi::c_void),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|error| PortError::Io(error.message()))
}

/// 用系统协议处理程序打开一个 URI（带发起窗口，系统应用归属该窗口）。
pub fn open_uri(uri: &str, owner: isize) -> PortResult<()> {
    let uri = HSTRING::from(uri);
    // SAFETY: uri 在调用期间存活；owner 由发起窗口提供或为 0。
    let result = unsafe {
        ShellExecuteW(
            Some(HWND(owner as *mut core::ffi::c_void)),
            windows::core::w!("open"),
            &uri,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= SHELL_EXECUTE_MIN_SUCCESS {
        return Err(PortError::Io(format!("ShellExecuteW 返回 {code}")));
    }
    Ok(())
}

/// 兼容性疑难解答（Win10「应用程序工具」）。
///
/// 与原生 `acppage.dll` 的右键命令走同一条路：`msdt.exe /id PCWDiagnostic /skip force
/// /param "IT_LaunchMethod=ContextMenu IT_BrowseForFile=\"…\""`，让疑难解答直接认准
/// 选中的程序。系统已移除 msdt 时退回 `acppage.dll` 新版使用的「获取帮助」协议。
pub fn troubleshoot_compatibility(items: &[EntryId], owner: isize) -> PortResult<()> {
    let Some(first) = items.first() else {
        return Err(PortError::Unsupported("没有可诊断的程序"));
    };
    let Some(path) = first.as_path() else {
        return Err(PortError::Unsupported("虚拟位置的项目不能运行兼容性疑难解答"));
    };
    if let Some(msdt) = msdt_path() {
        let params = compat_msdt_params(path);
        if launch_program_with_owner(&msdt.to_string_lossy(), Some(&params), owner).is_ok() {
            return Ok(());
        }
    }
    open_uri(&compat_support_uri(path), owner)
}

/// 系统自带的 MSDT 路径；已移除（Win11 后期版本）时返回 `None`。
fn msdt_path() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot")?;
    let path = PathBuf::from(root).join("System32").join("msdt.exe");
    path.is_file().then_some(path)
}

/// `msdt /param` 的参数串。路径放在内层引号里：带空格的目录名不能被拆成两段。
fn compat_msdt_params(path: &Path) -> String {
    format!(
        "/id PCWDiagnostic /skip force /param \"IT_LaunchMethod=ContextMenu IT_BrowseForFile=\\\"{}\\\"\"",
        path.display()
    )
}

/// `acppage.dll` 调起的「兼容性疑难解答」协议地址。
fn compat_support_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut encoded = String::with_capacity(raw.len() * 2);
    for byte in raw.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(*byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    format!(
        "ms-contact-support://compattroubleshooter/InvocationContextMenu/?Product=Windows&dialog_ExePath={encoded}"
    )
}

fn launch_program_with_owner(file: &str, params: Option<&str>, owner: isize) -> PortResult<()> {
    let file = HSTRING::from(file);
    let params = params.map(HSTRING::from);
    // SAFETY: 两个字符串在调用期间存活；owner 由发起窗口提供或为 0。
    let result = unsafe {
        ShellExecuteW(
            Some(HWND(owner as *mut core::ffi::c_void)),
            windows::core::w!("open"),
            &file,
            params
                .as_ref()
                .map_or(PCWSTR::null(), |params| PCWSTR(params.as_ptr())),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= SHELL_EXECUTE_MIN_SUCCESS {
        return Err(PortError::Io(format!("ShellExecuteW 返回 {code}")));
    }
    Ok(())
}

fn launch_program(file: &str, params: Option<&str>) -> PortResult<()> {    let file = HSTRING::from(file);
    let params = params.map(HSTRING::from);

    // SAFETY: 两个字符串在调用期间存活；`ShellExecuteW` 不要求先 CoInitialize。
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &file,
            params
                .as_ref()
                .map_or(PCWSTR::null(), |params| PCWSTR(params.as_ptr())),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= SHELL_EXECUTE_MIN_SUCCESS {
        return Err(PortError::Io(format!("ShellExecuteW 返回 {code}")));
    }
    Ok(())
}

/// 以管理员身份运行（原生 `Ctrl+Shift+Enter`）。
///
/// `runas` 谓词会弹 UAC；用户拒绝时 `ShellExecuteExW` 返回 `ERROR_CANCELLED`（1223），
/// 这里映射成 `PortError::Cancelled`，由状态栏报「已取消」而不是一条红色失败。
/// 只接受本地路径：虚拟位置没有 ShellExecuteEx 能吃的文件名。
pub fn run_as_admin(path: &Path, owner: isize) -> PortResult<()> {
    run_elevated(path, owner, "runas")
}

/// 以其他用户身份运行（Files 的 `RunAsAnotherUser`）：`runasuser` 谓词会弹出系统的
/// 凭据输入框；用户取消时同样返回 [`PortError::Cancelled`]。
pub fn run_as_another_user(path: &Path, owner: isize) -> PortResult<()> {
    run_elevated(path, owner, "runasuser")
}

fn run_elevated(path: &Path, owner: isize, verb: &str) -> PortResult<()> {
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

    // SAFETY: 两个 HSTRING 在调用期间存活；owner 由发起操作的窗口提供。
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| {
        if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
            PortError::Cancelled
        } else {
            PortError::Io(error.message())
        }
    })
}

/// 原生地址栏行为：输入不是可解析路径时按程序名启动，工作目录是当前文件夹。
///
/// 资源管理器里在地址栏输入 `cmd`、`notepad` 或一个已注册的应用名，回车就会在那个
/// 目录里启动它。`ShellExecuteW` 的 `lpDirectory` 正好是这条语义，不拆参数：原生也把
/// 整段输入当一个文件名（要带参数得去命令行）。
///
/// 与 [`launch`] 一样**不经过 Shell STA**：DDE 程序可能把 `ShellExecuteW` 拖住几秒。
pub fn launch_command(command: &str, working_dir: &Path) -> PortResult<()> {
    // 地址栏允许「裸程序名 + 参数」（`cmd /k`、`notepad "a b.txt"`）：拆出程序名与参数，
    // 参数原样交给 Shell，程序仍按当前目录找（工作目录不变）。
    let (program, params) =
        cabin_core::cli::split_bare_command(command).unwrap_or((command.trim(), ""));
    let file = HSTRING::from(program);
    let params = (!params.is_empty()).then(|| HSTRING::from(params));
    let directory = HSTRING::from(working_dir.to_string_lossy().as_ref());
    // SAFETY: 三个 HSTRING 在调用期间存活；`ShellExecuteW` 不要求先 CoInitialize。
    let result = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            &file,
            params
                .as_ref()
                .map_or(PCWSTR::null(), |params| PCWSTR(params.as_ptr())),
            &directory,
            SW_SHOWNORMAL,
        )
    };
    let code = result.0 as isize;
    if code <= SHELL_EXECUTE_MIN_SUCCESS {
        return Err(PortError::Io(format!("ShellExecuteW 返回 {code}")));
    }
    Ok(())
}

/// 「在终端中打开」（Win11 背景菜单）：优先 Windows Terminal，没有就退回 PowerShell。
///
/// `wt.exe` 在 Windows 11 上是出厂自带的执行别名；Win10 装了 Store 版也在
/// `%LOCALAPPDATA%\Microsoft\WindowsApps` 里。都没有时 `ShellExecuteW` 返回
/// `SE_ERR_FNF`，这时退到 [`open_terminal`] 而不是报错——用户要的是"在这个目录里
/// 敲命令"，给一个 PowerShell 比给一句错误有用。
pub fn open_in_terminal(dir: &Path) -> PortResult<()> {
    // 用户在「设置 → 系统 → 开发者选项 / 终端」里把默认终端改成 Windows 控制台宿主时，
    // 硬推 wt.exe 会违背这个设置（原生「在终端中打开」也跟默认终端走）。
    if console_host_preferred() {
        return open_terminal(Some(dir));
    }
    // `-d` 是 wt 的「起始目录」。引号必须自己加：`ShellExecuteW` 的 lpParameters 是一整串，
    // 带空格的路径不加引号会被拆成多个参数。
    let params = format!("-d \"{}\"", dir.display());
    launch_program("wt.exe", Some(&params)).or_else(|_| open_terminal(Some(dir)))
}

/// 以管理员身份在指定目录打开终端（Files 的 `OpenTerminalAsAdminAction`）。
///
/// 提权用 `runas` 谓词启动 `powershell.exe`：`wt.exe` 在部分机器上不接受 `runas`，
/// 而 PowerShell 被系统终端宿主接管时同样会出现在 Windows Terminal 里。
/// 目录参数沿用 `powershell_params` 的单引号转义；UAC 取消映射为 `Cancelled`。
pub fn open_terminal_as_admin(dir: Option<&Path>, owner: isize) -> PortResult<()> {
    let params = match dir {
        Some(dir) => powershell_params(dir),
        None => "-NoExit".to_string(),
    };
    let file = HSTRING::from("powershell.exe");
    let verb = HSTRING::from("runas");
    let params = HSTRING::from(params);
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
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| {
        if error.code() == HRESULT::from_win32(ERROR_CANCELLED.0) {
            PortError::Cancelled
        } else {
            PortError::Io(error.message())
        }
    })
}

/// 打开系统的「格式化」对话框（Files 的 `FormatDriveAction`）。
///
/// `SHFormatDriveW` 自己负责确认与进度，用户取消返回 `SHFMT_CANCEL`，失败返回
/// `SHFMT_ERROR` / `SHFMT_NOFORMAT`。它是模态对话框，必须在 UI 线程、带发起窗口的
/// owner 调用（与右键菜单同一条线程约束）。
pub fn open_format_drive_dialog(drive: &Path, owner: isize) -> PortResult<()> {
    let letter = drive
        .to_string_lossy()
        .chars()
        .next()
        .map(|ch| ch.to_ascii_uppercase())
        .filter(|ch| ch.is_ascii_uppercase())
        .ok_or(PortError::Unsupported(cabin_core::i18n::tr_key("无效的驱动器盘符")))?;
    let index = letter as u32 - 'A' as u32;
    let window = HWND(owner as *mut core::ffi::c_void);
    // SAFETY: `owner` 由发起窗口提供，调用发生在 UI 线程；盘符索引来自上面的字母校验。
    let outcome = SHFMT_RET(unsafe { SHFormatDrive(window, index, SHFMT_ID_DEFAULT, SHFMT_OPT(0)) });
    if outcome == SHFMT_CANCEL {
        return Err(PortError::Cancelled);
    }
    if outcome == SHFMT_ERROR || outcome == SHFMT_NOFORMAT {
        return Err(PortError::Io(
            cabin_core::i18n::tr("无法格式化该驱动器").to_string(),
        ));
    }
    Ok(())
}

/// 检测到的 Visual Studio Code 可执行文件（整个会话只查一次）。
///
/// 查注册表的 `App Paths\Code.exe`（当前用户优先，再机器级），都没有时退回常见安装路径。
/// 不依赖 `cmd` 的 PATH 解析，启动时也不需要额外子进程。
pub fn vscode_path() -> Option<PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(locate_vscode).clone()
}

fn locate_vscode() -> Option<PathBuf> {
    let key = windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\Code.exe");
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Some(value) = registry_default_string(root, key) {
            let path = PathBuf::from(value.trim().trim_matches('"'));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    let mut candidates = Vec::new();
    for variable in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        let Some(base) = std::env::var_os(variable) else {
            continue;
        };
        let base = PathBuf::from(base);
        candidates.push(base.join("Programs").join("Microsoft VS Code").join("Code.exe"));
        candidates.push(base.join("Microsoft VS Code").join("Code.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

fn registry_default_string(root: HKEY, key: PCWSTR) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    // SAFETY: key 与缓冲区在调用期间存活；默认值名传空串由 `PCWSTR::null()` 表达。
    let status = unsafe {
        RegGetValueW(
            root,
            key,
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = buffer.iter().position(|unit| *unit == 0).unwrap_or(buffer.len());
    String::from_utf16(&buffer[..length]).ok()
}

/// 用 Visual Studio Code 打开当前文件夹（Files 的 `OpenInIDEAction` 默认实现）。
///
/// 直接 spawn 而不是经命令行解释器：不弹控制台窗口，路径里的空格与特殊字符
/// 由 `Command::arg` 原样传递，不需要再拼引号。
pub fn open_in_vscode(dir: &Path) -> PortResult<()> {
    let executable = vscode_path().ok_or(PortError::Unsupported(
        cabin_core::i18n::tr_key("未检测到 Visual Studio Code"),
    ))?;
    std::process::Command::new(&executable)
        .arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|error| PortError::Io(error.to_string()))
}

/// 用户是否把「默认终端应用」选成了 Windows 控制台宿主。
///
/// `HKCU\Console\%%Startup\DelegationTerminal` 是 GUID 字符串：
/// 控制台宿主是 `{B23D10C0-E52E-411E-9D5B-C09FDF709C7D}`，Windows Terminal 是
/// `{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}`，全零 GUID 表示"让 Windows 决定"。
/// 读不到键（老系统、从未改过）同样按"让 Windows 决定"处理——那时优先 Terminal
/// 与资源管理器的既有观感一致。
fn console_host_preferred() -> bool {
    let mut value = [0u16; 64];
    let mut bytes = std::mem::size_of_val(&value) as u32;
    // SAFETY: 键与值名都是带 NUL 的静态宽字符串，缓冲区按字节数给出容量。
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Console\\%%Startup"),
            windows::core::w!("DelegationTerminal"),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return false;
    }
    let length = value.iter().position(|unit| *unit == 0).unwrap_or(value.len());
    is_console_host(&String::from_utf16_lossy(&value[..length]))
}

/// 默认终端 GUID 是否是 Windows 控制台宿主。
///
/// 只认这一个 GUID 取反：其余取值（含 Windows Terminal 与"让 Windows 决定"）
/// 都保持现有行为，避免把没见过的 GUID 误判成"不要 Terminal"。
pub(crate) fn is_console_host(guid: &str) -> bool {
    guid.trim()
        .trim_matches(|ch| ch == '{' || ch == '}')
        .eq_ignore_ascii_case("B23D10C0-E52E-411E-9D5B-C09FDF709C7D")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::id::Pidl;

    #[test]
    fn drive_properties_require_an_owner_before_invoking_the_shell() {
        assert!(matches!(
            open_drive_properties(Path::new(r"C:\"), 0),
            Err(PortError::Unsupported(_))
        ));
    }

    #[test]
    fn drive_properties_close_quietly_but_keep_real_errors() {
        use windows::Win32::Foundation::E_ACCESSDENIED;
        use windows::core::Error;

        assert!(drive_properties_result(Ok(())).is_ok());
        for code in [HRESULT::from_win32(ERROR_CANCELLED.0), E_ABORT] {
            assert!(drive_properties_result(Err(Error::from_hresult(code))).is_ok());
        }
        assert!(matches!(
            drive_properties_result(Err(Error::from_hresult(E_ACCESSDENIED))),
            Err(PortError::AccessDenied)
        ));
    }

    /// 商店搜索链接：FileExt 不带点、空扩展名不生成链接、特殊字符要转义。
    #[test]
    fn store_search_uri_uses_the_bare_extension() {
        assert_eq!(
            store_search_uri("txt").as_deref(),
            Some("ms-windows-store://assoc/?FileExt=txt")
        );
        assert_eq!(
            store_search_uri(".PDF").as_deref(),
            Some("ms-windows-store://assoc/?FileExt=PDF")
        );
        assert_eq!(store_search_uri(""), None);
        assert_eq!(store_search_uri("   "), None);
        assert_eq!(store_search_uri("."), None);
        assert_eq!(
            store_search_uri("a b&c").as_deref(),
            Some("ms-windows-store://assoc/?FileExt=a%20b%26c")
        );
    }

    /// 只有「Windows 控制台宿主」这一个 GUID 会关掉 wt.exe；全零 GUID
    /// （让 Windows 决定）与 Terminal 自己的 GUID 都保持现有行为。
    #[test]
    fn console_host_guid_is_recognised_in_any_case_and_brace_style() {
        assert!(is_console_host("{B23D10C0-E52E-411E-9D5B-C09FDF709C7D}"));
        assert!(is_console_host("{b23d10c0-e52e-411e-9d5b-c09fdf709c7d}"));
        assert!(is_console_host(" B23D10C0-E52E-411E-9D5B-C09FDF709C7D "));
        // Windows Terminal 自己、以及"让 Windows 决定"的全零 GUID 都不算控制台宿主。
        assert!(!is_console_host("{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}"));
        assert!(!is_console_host("{00000000-0000-0000-0000-000000000000}"));
        assert!(!is_console_host(""));
    }

    #[test]
    fn network_commands_validate_discovery_data_without_launching() {
        assert_eq!(computer_name(Some("PC-17.example")).unwrap(), "PC-17.example");
        for name in ["", "pc /admin", "pc\n", "..", r"\\host\share", "a\"b", "host:123"] {
            assert!(computer_name(Some(name)).is_err());
        }
        assert!(crate::netpath::device_webpage("https://device.local:8443/status"));
        for url in ["file:///C:/test", "ms-settings:about", "http://", "https:///path", "http://host\0"] {
            assert!(!crate::netpath::device_webpage(url));
        }
    }

    #[test]
    fn virtual_items_are_rejected_without_side_effects() {
        // 绝不能在这里真的启动程序：只验"虚拟项不进 ShellExecute"这一条。
        let id = EntryId::from_pidl(Pidl::from_bytes([1u8, 2, 3, 0, 0].as_slice()));
        let error = launch(&id).unwrap_err();
        assert!(matches!(error, PortError::Unsupported(_)), "{error:?}");
        // 谓词版本同理
        let error = launch_with(&id, "edit").unwrap_err();
        assert!(matches!(error, PortError::Unsupported(_)), "{error:?}");
    }

    #[test]
    fn running_a_missing_file_as_admin_reports_failure() {
        // 文件不存在时 Shell 在弹 UAC 之前就失败；不能静默成功。
        let missing = std::env::temp_dir().join("cabin-no-such-admin-target-9c1.exe");
        let error = run_as_admin(&missing, 0).expect_err("不存在的程序不该报告成功");
        assert!(matches!(error, PortError::Io(_)), "{error:?}");
    }

    #[test]
    fn launching_a_missing_command_reports_failure() {
        // 不存在的命令走 `SE_ERR_FNF`，由调用方在状态栏报错，不会静默成功。
        let error = launch_command("cabin-no-such-command-5f2a", &std::env::temp_dir())
            .expect_err("不存在的命令不该报告成功");
        assert!(matches!(error, PortError::Io(_)), "{error:?}");
    }

    #[test]
    fn compatibility_troubleshooter_targets_the_selected_program() {
        assert_eq!(
            compat_msdt_params(Path::new(r"C:\Tools\run.bat")),
            r#"/id PCWDiagnostic /skip force /param "IT_LaunchMethod=ContextMenu IT_BrowseForFile=\"C:\Tools\run.bat\"""#
        );
        // 带空格与中文的目录也不能被拆开。
        let params = compat_msdt_params(Path::new(r"C:\我的 工具\运行.bat"));
        assert!(params.ends_with(r#"IT_BrowseForFile=\"C:\我的 工具\运行.bat\"""#));
    }

    #[test]
    fn compatibility_troubleshooter_uri_encodes_the_program_path() {
        let uri = compat_support_uri(Path::new(r"C:\Tools\run.bat"));
        assert_eq!(
            uri,
            "ms-contact-support://compattroubleshooter/InvocationContextMenu/?Product=Windows&dialog_ExePath=C%3A%5CTools%5Crun.bat"
        );
        let chinese = compat_support_uri(Path::new("C:\\测试 目录\\运行.bat"));
        assert!(chinese.contains("dialog_ExePath=C%3A%5C%E6%B5%8B%E8%AF%95%20%E7%9B%AE%E5%BD%95%5C"));
        assert!(!chinese.contains(' '));
    }

    #[test]
    fn powershell_paths_are_single_quoted_and_escaped() {
        let params = powershell_params(Path::new(r"C:\Users\O'Brien\我的 文件"));
        assert_eq!(
            params,
            r"-NoExit -Command Set-Location -LiteralPath 'C:\Users\O''Brien\我的 文件'"
        );
    }
}
