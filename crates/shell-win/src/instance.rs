//! 单实例：第二个进程把「要打开的目录」交给已在运行的窗口。
//!
//! ## 为什么用命名互斥体 + 隐藏窗口 + `WM_COPYDATA`
//!
//! - **互斥体**只回答"是不是第一个实例"，不去猜窗口标题；
//! - **隐藏窗口**（不是 message-only）挂在独立的服务线程上，`FindWindowW` 能跨进程找到它，
//!   而它自己只跑一个标准消息泵，与 UI 线程、Shell STA 线程都不共享消息循环；
//! - **`WM_COPYDATA`** 由系统负责跨进程编组，接收方在服务线程上同步解析完就返回，
//!   不需要共享内存，也不会把发送方卡在"等 UI 线程处理"上。
//!
//! 千万不要把这条消息直接投给主窗口：Reactor 的窗口过程不归我们管，自定义消息拿不到
//! 分发点（与 `WM_DEVICECHANGE` 同一个限制）。服务线程收到后再经 `ComponentCompletion`
//! 投递到 UI（`instance_requests` 的接收端），这条路径与剪贴板监听一致。

use std::cell::RefCell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::Duration;

use cabin_core::cli::OpenRequest;
use cabin_core::ports::{PortError, PortResult};
use crossbeam_channel::{Receiver, Sender, unbounded};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW, GetMessageW, IsIconic,
    RegisterClassW, SW_RESTORE, SendMessageW, SetForegroundWindow, ShowWindow, TranslateMessage,
    WINDOW_EX_STYLE, WM_COPYDATA, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

/// 互斥体与窗口都放在 `Local\` 命名空间：每个登录会话一个实例，互不影响。
const MUTEX_NAME: PCWSTR = w!("Local\\Cabin.Instance.v1");
const CLASS_NAME: PCWSTR = w!("Cabin.InstanceWindow");
/// `WM_COPYDATA` 的 `dwData` 标记，用来挡掉别的程序发来的无关数据。
const PAYLOAD_MAGIC: usize = 0x4341_424E; // "CABN"

/// 负载里每段的类型标记：普通目录 / `/select,` 目标。
///
/// 同一条负载里带两种语义，是因为 `OpenRequest` 要保持「打开哪个目录、选中哪些项」
/// 的区分；旧版本只发裸路径（没有标记），解码端按普通目录读，升级期间不会丢请求。
/// 旧版本的转发路径都是绝对路径（入口先转绝对），首字符是盘符或 `\\`，不会和这两个
/// 标记撞上。
const KIND_PATH: u16 = b'p' as u16;
const KIND_SELECT: u16 = b's' as u16;

/// 服务启动上限：窗口线程没在时限内建好窗口就当失败。
const STARTUP_TIMEOUT_MS: u64 = 3_000;

thread_local! {
    /// 窗口过程只能拿到 `HWND`；发送端放线程局部，一个服务线程只有一个。
    static SERVER_TX: RefCell<Option<Sender<OpenRequest>>> = const { RefCell::new(None) };
}

/// 请求接收端。只有第一个实例会启动服务，所以只应有一个调用方把它取走。
static REQUESTS: OnceLock<Mutex<Option<Receiver<OpenRequest>>>> = OnceLock::new();

/// 本进程服务窗口的句柄（单测直接发给它，不经过 `FindWindowW`）。
static SERVER_HWND: OnceLock<isize> = OnceLock::new();

/// 指定进程是否还在运行。
///
/// 会话文件按进程分文件后，主进程合并残留的 `session-<pid>.txt` 前要排除还活着的
/// 二次进程：抢走活进程的文件会让退出时再写一份，下次启动恢复出重复窗口。
/// 查询失败（进程已退出、或权限不足）按"不在运行"处理——最坏只是少合并一次。
pub fn process_is_running(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: 只查询存在性；失败时句柄无效，不进入 CloseHandle。
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(handle) => {
                let _ = CloseHandle(handle);
                true
            }
            Err(_) => false,
        }
    }
}

/// 当前进程是不是第一个实例。
///
/// 第一个实例会**故意不关**互斥体句柄：句柄随进程退出由系统回收，提前关掉会让
/// 后续启动误以为没有实例。非第一个实例则立刻关掉，避免它撑着互斥体让第一个实例
/// 退出后仍然"看起来有实例"。
pub fn is_first_instance() -> bool {
    // SAFETY: 名字是静态 UTF-16；没有安全属性，非独占创建。
    match unsafe { CreateMutexW(None, false, MUTEX_NAME) } {
        Ok(handle) => {
            // SAFETY: `CreateMutexW` 之后立刻读错误码，中间没有别的系统调用。
            let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if exists {
                // SAFETY: 句柄由本函数创建，之后不再使用。
                unsafe {
                    let _ = CloseHandle(handle);
                }
            }
            !exists
        }
        // 建不出互斥体时按"第一个实例"处理：宁可多开一个窗口，也不要让程序起不来。
        Err(_) => true,
    }
}

/// 启动单实例服务线程。返回后 `instance_requests()` 才能拿到接收端。
pub fn start_instance_server() -> PortResult<()> {
    if REQUESTS.get().is_some() {
        return Ok(());
    }
    let (tx, rx) = unbounded::<OpenRequest>();
    let (ready_tx, ready_rx) = mpsc::channel::<PortResult<()>>();
    std::thread::Builder::new()
        .name("cabin-instance".to_string())
        .spawn(move || run_server(tx, ready_tx))
        .map_err(|error| PortError::Io(format!("无法创建单实例服务线程：{error}")))?;

    match ready_rx.recv_timeout(Duration::from_millis(STARTUP_TIMEOUT_MS)) {
        Ok(Ok(())) => {
            let slot = REQUESTS.get_or_init(|| Mutex::new(None));
            if let Ok(mut slot) = slot.lock() {
                *slot = Some(rx);
            }
            Ok(())
        }
        Ok(Err(error)) => Err(error),
        Err(_) => Err(PortError::Io("单实例服务启动超时".to_string())),
    }
}

/// 取走请求接收端。只有第一个实例返回 `Some`，且只能取到一次。
pub fn instance_requests() -> Option<Receiver<OpenRequest>> {
    REQUESTS.get()?.lock().ok()?.take()
}

/// 把请求交给已在运行的实例。返回 `true` 表示已交付，本次进程应当退出。
///
/// 空请求表示"只是把窗口叫到前面"（用户在已运行时又双击了一次程序）。
pub fn forward_open_request(request: &OpenRequest) -> bool {
    // SAFETY: 类名是静态字符串；标题不参与匹配。
    let Ok(hwnd) = (unsafe { FindWindowW(CLASS_NAME, PCWSTR::null()) }) else {
        return false;
    };
    send_request(hwnd, request)
}

/// 把一组目标发给服务窗口。
///
/// 单独拆出来是为了让单测能直接发给本进程的服务窗口（`FindWindowW` 可能先找到机器上
/// 另一个真实运行的 Cabin），同时保持 `forward_open_request` 的代码路径一致。
fn send_request(hwnd: HWND, request: &OpenRequest) -> bool {
    let mut payload = encode_request(request);
    // 字节数：UTF-16 每个单元 2 字节。空请求也带一个终止符，接收方据此识别"什么都不用开"。
    let Ok(bytes) = u32::try_from(std::mem::size_of_val(payload.as_slice())) else {
        return false;
    };
    let data = COPYDATASTRUCT {
        dwData: PAYLOAD_MAGIC,
        cbData: bytes,
        lpData: payload.as_mut_ptr().cast(),
    };
    // SAFETY: hwnd 来自 FindWindow / 本进程记录；payload 在调用期间一直存活；
    // `WM_COPYDATA` 由系统编组，接收方同步处理完才返回。wparam 是发送方窗口句柄，
    // 这里没有窗口，传 0。
    unsafe {
        SendMessageW(
            hwnd,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM((&raw const data) as isize)),
        )
    }
    .0 != 0
}

/// 把请求编成 UTF-16：每段 = 类型标记 + 路径 + NUL，末尾再补一个 NUL。
fn encode_request(request: &OpenRequest) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut units = Vec::new();
    let mut push = |kind: u16, path: &Path| {
        units.push(kind);
        units.extend(path.as_os_str().encode_wide());
        units.push(0);
    };
    for path in &request.paths {
        push(KIND_PATH, path);
    }
    for path in &request.select {
        push(KIND_SELECT, path);
    }
    units.push(0);
    units
}

/// 解码 [`encode_request`] 的结果。空的 NUL 段直接丢弃，所以尾部双 NUL 不会产生空路径。
fn decode_request(units: &[u16]) -> OpenRequest {
    let mut request = OpenRequest::default();
    let mut start = 0;
    for (index, unit) in units.iter().enumerate() {
        if *unit != 0 {
            continue;
        }
        if index > start {
            let segment = &units[start..index];
            // 有标记按标记分；没有标记就是旧版本发来的裸路径。
            let (kind, rest) = match segment.first() {
                Some(&KIND_PATH) => (KIND_PATH, &segment[1..]),
                Some(&KIND_SELECT) => (KIND_SELECT, &segment[1..]),
                _ => (KIND_PATH, segment),
            };
            if !rest.is_empty() {
                let path = PathBuf::from(OsString::from_wide(rest));
                if kind == KIND_SELECT {
                    request.select.push(path);
                } else {
                    request.paths.push(path);
                }
            }
        }
        start = index + 1;
    }
    request
}

/// 把窗口叫到前台并解除最小化。**只能在窗口所属的线程上调用**：
/// 这里由 UI 线程处理 `Msg::OpenPaths` 时调用，窗口也属于 UI 线程。
pub fn activate_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: hwnd 是调用方所在线程的窗口；只做恢复与置前。
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

fn run_server(tx: Sender<OpenRequest>, ready: mpsc::Sender<PortResult<()>>) {
    // SAFETY: GetModuleHandleW(None) 取当前进程模块。
    let instance = match unsafe { GetModuleHandleW(None) } {
        Ok(module) => windows::Win32::Foundation::HINSTANCE(module.0),
        Err(error) => {
            let _ = ready.send(Err(PortError::Io(format!("取模块句柄失败：{error}"))));
            return;
        }
    };
    let class = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: instance,
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    // SAFETY: 类名唯一；重复注册会返回 0，但类已存在时建窗仍能成功。
    if unsafe { RegisterClassW(&class) } == 0 {
        tracing::debug!("单实例窗口类已存在，继续");
    }
    // 隐藏的顶层窗口（没有 WS_VISIBLE）：`FindWindowW` 能跨进程找到，又不会出现在
    // 任务栏 / Alt+Tab 里。用 message-only 窗口的话 `FindWindowW` 找不到它。
    // SAFETY: 使用上面注册的类建窗；父窗口为空表示顶层。
    let hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("Cabin Instance"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    } {
        Ok(hwnd) => hwnd,
        Err(error) => {
            let _ = ready.send(Err(PortError::Io(format!("建单实例窗口失败：{error}"))));
            return;
        }
    };

    SERVER_TX.with(|slot| *slot.borrow_mut() = Some(tx));
    let _ = SERVER_HWND.set(hwnd.0 as isize);
    let _ = ready.send(Ok(()));

    // SAFETY: 标准消息泵；窗口过程在上面注册。
    unsafe {
        let mut message = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while GetMessageW(&mut message, Some(hwnd), 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    SERVER_TX.with(|slot| *slot.borrow_mut() = None);
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COPYDATA => {
            if lparam.0 == 0 {
                return LRESULT(0);
            }
            // lparam 指向系统编组好的 `COPYDATASTRUCT`，只在本消息处理期间有效。
            // SAFETY: 消息是 `WM_COPYDATA` 且 lparam 非空，按契约就是该结构的指针。
            let data = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            let ptr = data.lpData.cast::<u16>();
            let bytes = data.cbData as usize;
            if data.dwData != PAYLOAD_MAGIC
                || ptr.is_null()
                || !ptr.is_aligned()
                || bytes < 2
                || bytes > isize::MAX as usize
                || !bytes.is_multiple_of(2)
            {
                return LRESULT(0);
            }
            // SAFETY: WM_COPYDATA 提供调用期间可读的 cbData 字节，前面确认了长度和对齐。
            let units = unsafe { core::slice::from_raw_parts(ptr, bytes / 2) };
            if units.last() != Some(&0) {
                return LRESULT(0);
            }
            let request = decode_request(units);
            let queued = SERVER_TX.with(|slot| {
                slot.borrow()
                    .as_ref()
                    .is_some_and(|tx| tx.send(request).is_ok())
            });
            LRESULT(queued as isize)
        }
        WM_DESTROY | WM_QUIT => LRESULT(0),
        // SAFETY: 其余消息交给默认过程。
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_round_trips_paths_and_selections_in_order() {
        let request = OpenRequest {
            paths: vec![
                PathBuf::from(r"C:\Windows"),
                PathBuf::from(r"D:\资料\2026 项目"),
            ],
            select: vec![PathBuf::from(r"D:\资料\a.txt")],
        };
        let units = encode_request(&request);
        assert_eq!(decode_request(&units), request);
    }

    /// 旧版本只发裸路径：新接收端要当普通目录读，升级期间不丢请求。
    #[test]
    fn payload_without_kind_marks_is_read_as_plain_paths() {
        let mut units: Vec<u16> = r"C:\Windows"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        units.push(0);
        assert_eq!(decode_request(&units).paths, vec![PathBuf::from(r"C:\Windows")]);
    }

    #[test]
    fn empty_payload_means_nothing_to_open() {
        // 第二次启动不带目录：只要求把窗口叫到前面，请求里两个列表都是空的。
        assert_eq!(decode_request(&encode_request(&OpenRequest::default())), OpenRequest::default());
    }

    /// 端到端（本进程内）：建服务窗口 → `WM_COPYDATA` → 通道 → `OpenRequest`。
    ///
    /// 直接发给 `SERVER_HWND`，不走 `FindWindowW`——机器上可能真有一个 Cabin 在跑，
    /// 那样会转发到别的进程，测试就变成随环境红了。
    #[test]
    fn server_receives_request_over_copy_data() {
        start_instance_server().expect("单实例服务应能启动");
        let requests = instance_requests().expect("首实例应能拿到接收端");
        let raw = *SERVER_HWND.get().expect("服务窗口句柄应已记录");
        let hwnd = HWND(raw as *mut core::ffi::c_void);

        let wanted = OpenRequest {
            paths: vec![PathBuf::from(r"C:\Windows")],
            select: vec![PathBuf::from(r"C:\Windows\notepad.exe")],
        };
        assert!(send_request(hwnd, &wanted));
        let received = requests
            .recv_timeout(Duration::from_secs(3))
            .expect("应能收到转发过来的请求");
        assert_eq!(received, wanted);

        // 空请求：只要求把窗口叫到前面，接收方收到两个空列表。
        assert!(send_request(hwnd, &OpenRequest::default()));
        let received = requests
            .recv_timeout(Duration::from_secs(3))
            .expect("空请求也应投递一次");
        assert_eq!(received, OpenRequest::default());

        drop(requests);
        assert!(!send_request(hwnd, &wanted), "接收端关闭后不能报告转发成功");
    }
}
