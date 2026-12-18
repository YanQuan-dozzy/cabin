//! Shell 命名空间变化通知（`SHChangeNotifyRegister`）。
//!
//! 导航窗格里的「桌面镜像」「快速访问」「此电脑」来自 Shell 命名空间，不是当前目录的
//! 文件系统枚举：用户在 Explorer 里固定 / 取消固定文件夹、往桌面拖一个目录、插一张
//! 网络位置，Cabin 的 `ReadDirectoryChangesW` 监听一条都收不到。此前只能在窗口重新
//! 激活或用户按 `F5` 时补一次枚举（`Msg::WindowActivationChanged` 里的注释），
//! 与原生「导航根即时跟随」仍有差距。
//!
//! 这里复用 [`crate::device`] 的同一条路子：`SetWindowSubclass` 挂自己的子类过程，
//! 用 `SHChangeNotifyRegister` 把桌面 / 快速访问 / 库这几个命名空间根挂到窗口上，
//! 事件到达时在本线程回调。消息号由调用方指定（`wMsg` 参数），我们用
//! [`WM_CABIN_SHELL_NOTIFY`]，不碰 shell32 自己的 `WM_SHNOTIFY`。
//!
//! 只注册 Shell 级与直接子项的增删改：当前目录的深层文件变化由目录监听负责，
//! `SHCNRF_RecursiveInterrupt` 会把整棵用户目录挂进来，通知量翻几倍却换不到新信息。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{
    DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, SHChangeNotifyDeregister,
    SHChangeNotifyEntry, SHChangeNotifyRegister, SHCNE_ASSOCCHANGED, SHCNE_DRIVEADD,
    SHCNE_DRIVEREMOVED, SHCNE_MKDIR, SHCNE_RENAMEFOLDER, SHCNE_RENAMEITEM, SHCNE_RMDIR,
    SHCNE_UPDATEDIR, SHCNE_UPDATEITEM, SHCNRF_InterruptLevel, SHCNRF_ShellLevel,
};
use windows::Win32::UI::WindowsAndMessaging::{WM_APP, WM_NCDESTROY};

use crate::{com, pidl};

/// 注册在同一个窗口上的子类过程 id（与 `device.rs` / `window.rs` 的区分开）。
const SHELL_SUBCLASS_ID: usize = 0xCA81_0005;

/// `SHChangeNotifyRegister` 的 `wMsg`：事件到达时投递到窗口的消息。
///
/// 不用 shell32 文档里的 `WM_SHNOTIFY`：那是所有订阅方共用的值，之后若要接
/// `SHCNRF_NewDelivery`（带 PIDL 负载）会与这里"只当刷新信号"的语义混在一起。
pub const WM_CABIN_SHELL_NOTIFY: u32 = WM_APP + 2;

/// 导航根：桌面（含桌面上的用户文件夹 / 库 / 回收站等）、快速访问、库。
///
/// 解析失败的项直接跳过——精简系统镜像里没有库是正常情况，不该因此整块不注册。
const WATCHED_ROOTS: [&str; 3] = [
    "shell:Desktop",
    // 快速访问（主页）的命名空间 GUID：Explorer 固定 / 取消固定文件夹时变更在这里。
    "shell:::{679F85CB-0220-4080-B29B-5540CC05AAB6}",
    "shell:Libraries",
];

struct ShellWatcher {
    registration: u32,
    /// 注册时给出的 PIDL 由我们持有：即使 shell32 内部只保存指针，释放也在注销之后。
    _pidls: Vec<pidl::OwnedPidl>,
    callback: Box<dyn Fn()>,
}

thread_local! {
    /// 回调只在本线程（窗口所属 UI 线程）上执行，所以用 thread-local 而不是全局锁。
    static WATCHERS: RefCell<HashMap<isize, ShellWatcher>> = RefCell::new(HashMap::new());
}

/// 值得让导航根重读的事件。
///
/// 桌面镜像关心目录增删 / 重命名 / 目录内容变化；快速访问关心固定项变化（也走
/// `SHCNE_UPDATEDIR`）；盘符增删影响「此电脑」。关联变化会让固定项图标失效，一并收。
fn event_mask() -> i32 {
    (SHCNE_UPDATEDIR.0
        | SHCNE_MKDIR.0
        | SHCNE_RMDIR.0
        | SHCNE_RENAMEITEM.0
        | SHCNE_RENAMEFOLDER.0
        | SHCNE_UPDATEITEM.0
        | SHCNE_DRIVEADD.0
        | SHCNE_DRIVEREMOVED.0
        | SHCNE_ASSOCCHANGED.0) as i32
}

/// 在 `hwnd` 上监听 Shell 命名空间的变化，事件到达时在本线程调用 `callback`。
///
/// `roots` 由 [`crate::ShellHost::shell_watch_roots`] 在 STA 线程上解析后传入：
/// 窗口属于 UI 线程，注册与子类过程都必须在这个线程上发生，解析名则不适合在 UI 线程跑。
/// 同一个窗口重复注册会**替换**回调与注册号，不会叠加通知。
pub fn watch_shell_namespace(
    hwnd: isize,
    roots: Vec<(Vec<u8>, bool)>,
    callback: impl Fn() + 'static,
) {
    watch_entries(hwnd, roots, callback);
}

/// 解析 [`WATCHED_ROOTS`]，返回「绝对 PIDL 字节 + 是否递归」。
///
/// 只在 Shell STA 线程上调用（`Job::ShellWatchRoots`）；单测会显式初始化 COM。
pub(crate) fn watch_roots() -> Vec<(Vec<u8>, bool)> {
    WATCHED_ROOTS
        .iter()
        .filter_map(|name| {
            let id = com::resolve(name).ok()?;
            let bytes = com::pidl_bytes(&id).ok()?;
            (bytes.len() > 2).then_some((bytes, false))
        })
        .collect()
}

/// 注册一批 PIDL。返回是否真的注册成功，供测试断言。
fn watch_entries(
    hwnd: isize,
    entries: Vec<(Vec<u8>, bool)>,
    callback: impl Fn() + 'static,
) -> bool {
    if hwnd == 0 || entries.is_empty() {
        return false;
    }
    let window = HWND(hwnd as *mut c_void);

    let mut pidls = Vec::with_capacity(entries.len());
    let mut raw = Vec::with_capacity(entries.len());
    for (bytes, recursive) in entries {
        let Ok(owned) = pidl::OwnedPidl::new(&bytes) else {
            continue;
        };
        raw.push(SHChangeNotifyEntry {
            pidl: owned.as_ptr() as *mut _,
            fRecursive: recursive.into(),
        });
        // 指针指向任务分配器内存，结构体本身搬动不影响它。
        pidls.push(owned);
    }
    if raw.is_empty() {
        return false;
    }

    // SAFETY: 窗口属于本线程；PIDL 缓冲区在 watcher 里活到注销之后。
    let registration = unsafe {
        SHChangeNotifyRegister(
            window,
            SHCNRF_InterruptLevel | SHCNRF_ShellLevel,
            event_mask(),
            WM_CABIN_SHELL_NOTIFY,
            raw.len() as i32,
            raw.as_ptr(),
        )
    };
    if registration == 0 {
        // 只影响"即时刷新"，窗口激活与 F5 仍是兜底。
        tracing::warn!("Shell 命名空间通知注册失败，导航根退回按需刷新");
        return false;
    }

    let replaced = WATCHERS.with(|watchers| {
        watchers.borrow_mut().insert(
            hwnd,
            ShellWatcher {
                registration,
                _pidls: pidls,
                callback: Box::new(callback),
            },
        )
    });
    if let Some(old) = replaced {
        // 同一个窗口第二次注册：旧注册必须先注销，否则系统会继续往这里投消息。
        // SAFETY: 注册号由上一次 `SHChangeNotifyRegister` 创建，尚未注销。
        unsafe {
            let _ = SHChangeNotifyDeregister(old.registration);
        }
    }

    // SAFETY: hwnd 由调用方保证是本线程的窗口；回调表在 thread-local 里，生命周期覆盖窗口。
    if !unsafe { SetWindowSubclass(window, Some(shell_proc), SHELL_SUBCLASS_ID, 0) }.as_bool() {
        // 子类没挂上就收不到消息，注册号必须当场退回，否则直到进程退出都不会被注销。
        // SAFETY: 注册号由上面刚创建、尚未注销。
        unsafe {
            let _ = SHChangeNotifyDeregister(registration);
        }
        WATCHERS.with(|watchers| watchers.borrow_mut().remove(&hwnd));
        return false;
    }
    true
}

unsafe extern "system" fn shell_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _refdata: usize,
) -> LRESULT {
    if message == WM_CABIN_SHELL_NOTIFY {
        // 回调只发一条消息（`ComponentCompletion`），不做文件 / COM 调用。
        WATCHERS.with(|watchers| {
            if let Some(watcher) = watchers.borrow().get(&(hwnd.0 as isize)) {
                (watcher.callback)();
            }
        });
    } else if message == WM_NCDESTROY {
        if let Some(watcher) =
            WATCHERS.with(|watchers| watchers.borrow_mut().remove(&(hwnd.0 as isize)))
        {
            // SAFETY: 与 `watch_entries` 的注册配对；窗口正在销毁，必须先注销。
            unsafe {
                let _ = SHChangeNotifyDeregister(watcher.registration);
                let _ = RemoveWindowSubclass(hwnd, Some(shell_proc), SHELL_SUBCLASS_ID);
            }
        }
    }
    // SAFETY: 转发给原窗口过程（Reactor 的）。
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows::core::w;
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNF_PATHW};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
        RegisterClassW, MSG, PM_REMOVE, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPED,
    };

    unsafe extern "system" fn test_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: 测试窗口的默认过程。
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    /// 建一个 message-only 窗口，并抽空消息队列直到 `rx` 收到信号或超时。
    fn pump_until(rx: &mpsc::Receiver<()>, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        // SAFETY: 标准 PeekMessage / DispatchMessage 组合。
        unsafe {
            while Instant::now() < deadline {
                if rx.try_recv().is_ok() {
                    return;
                }
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = DispatchMessageW(&message);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        panic!("等待 Shell 命名空间通知超时");
    }

    /// 测试线程不是 Shell STA：`SHParseDisplayName` 必须先初始化 COM。
    fn init_com() {
        // SAFETY: 每个测试线程只初始化一次；重复初始化返回 S_FALSE，也按成功处理。
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
    }

    /// 建一个 message-only 窗口；子类过程挂在它上面。
    fn create_test_window() -> HWND {
        // SAFETY: 取当前进程模块作为窗口类实例。
        let instance = unsafe { GetModuleHandleW(None) }.expect("模块句柄");
        let class = WNDCLASSW {
            lpfnWndProc: Some(test_proc),
            hInstance: instance.into(),
            lpszClassName: w!("CabinShellNotifyTest"),
            ..Default::default()
        };
        // SAFETY: 类名唯一；重复注册（并行测试）返回 0 时类已存在，建窗仍能成功。
        unsafe {
            RegisterClassW(&class);
        }
        // SAFETY: 用上面注册的类建 message-only 窗口。
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("CabinShellNotifyTest"),
                w!("Cabin shell notify"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .expect("应能建测试窗口")
    }

    #[test]
    fn shell_change_notification_reaches_the_callback() {
        init_com();
        let temp = std::env::temp_dir().join(format!(
            "cabin-shellnotify-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&temp).expect("应能建临时目录");
        let id = com::resolve(&temp.to_string_lossy()).expect("临时目录应能解析成 PIDL");
        let bytes = com::pidl_bytes(&id).expect("应能取到 PIDL 字节");

        let hwnd = create_test_window();

        let (tx, rx) = mpsc::channel();
        assert!(
            watch_entries(hwnd.0 as isize, vec![(bytes, true)], move || {
                let _ = tx.send(());
            }),
            "注册应当成功"
        );

        // 真正创建一个子目录并广播给系统：与 Explorer 往桌面放文件夹走同一条通路。
        let child = temp.join("created");
        std::fs::create_dir_all(&child).expect("应能建子目录");
        let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(child.as_os_str())
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: SHCNF_PATHW 要求以 0 结尾的宽字符路径；缓冲区在调用期间有效。
        unsafe {
            SHChangeNotify(
                SHCNE_MKDIR,
                SHCNF_PATHW,
                Some(wide.as_ptr() as *const c_void),
                None,
            );
        }

        pump_until(&rx, Duration::from_secs(5));

        // SAFETY: 与 CreateWindowExW 配对；子类过程会在 WM_NCDESTROY 里注销注册。
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        let _ = std::fs::remove_dir_all(&temp);
    }

    /// 真实的三条导航根必须能被同一个窗口一次性注册上。
    ///
    /// 这是对「桌面 / 快速访问 / 库」混合 PIDL 的验收：`SHChangeNotifyRegister` 只要有一项
    /// 不被接受就可能整体失败，而失败是静默的（只打一条 warn），必须有测试兜住。
    #[test]
    fn real_navigation_roots_can_be_registered_on_a_window() {
        init_com();
        let roots = watch_roots();
        assert!(!roots.is_empty(), "桌面命名空间至少应能解析出一项");
        let hwnd = create_test_window();
        assert!(
            watch_entries(hwnd.0 as isize, roots, || {}),
            "导航根应当能注册到窗口上"
        );
        // SAFETY: 与 CreateWindowExW 配对；销毁时注销注册。
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn watched_roots_are_resolvable_namespace_entries() {
        init_com();
        let roots = watch_roots();
        assert!(!roots.is_empty(), "桌面命名空间至少应能解析出一项");
        for (bytes, recursive) in roots {
            assert!(bytes.len() > 2, "PIDL 不能只有终止符");
            assert!(!recursive, "导航根只订阅直接子项，递归会把通知量放大几倍");
        }
    }
}
