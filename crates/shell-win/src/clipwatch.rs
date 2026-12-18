//! 剪贴板变化监听：`AddClipboardFormatListener` + 一条自带消息泵的线程。
//!
//! ## 为什么单独起线程和消息窗口
//!
//! `AddClipboardFormatListener` 只把 `WM_CLIPBOARDUPDATE` 投给**注册它的那个窗口**，而窗口属于
//! Reactor 的 UI 线程、窗口过程不归我们管。这里用一个 message-only 窗口（`HWND_MESSAGE`）挂在
//! 自己的线程上，只用来收这一条消息；收到后把"变了"这个事实丢给回调，具体读什么由调用方决定。
//!
//! 回调通过 `ComponentCompletion` 投递到 UI 线程（`Arc` 队列，组件销毁后发送自动失败），
//! 与目录监听（`cabin_fs_win::DirWatcher`）是同一套模式。

use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::sync::mpsc;
use std::thread::JoinHandle;

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, TranslateMessage, WINDOW_EX_STYLE,
    WM_CLOSE, WM_CLIPBOARDUPDATE, WM_DESTROY, WNDCLASSW, WS_OVERLAPPED,
};
use windows::core::{PCWSTR, w};

/// 启动上限：窗口线程没在时限内注册监听就认为失败。
const STARTUP_TIMEOUT_MS: u64 = 3_000;

const CLASS_NAME: PCWSTR = w!("CabinClipboardWatcher");

thread_local! {
    /// 窗口过程只能拿到 `HWND`，回调放线程局部最省事：一个监听线程只有一个监听器。
    static SINK: RefCell<Option<Box<dyn FnMut() + Send>>> = const { RefCell::new(None) };
}

/// 剪贴板监听句柄。`Drop` 时关窗口、停线程。
pub struct ClipboardWatcher {
    hwnd: Arc<Mutex<Option<isize>>>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for ClipboardWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClipboardWatcher").finish_non_exhaustive()
    }
}

impl ClipboardWatcher {
    /// 起监听。`sink` 在每次剪贴板变化时被调用（监听线程上执行，必须尽快返回）。
    pub fn start(sink: impl FnMut() + Send + 'static) -> PortResult<Self> {
        let (ready_tx, ready_rx) = mpsc::channel::<PortResult<()>>();
        let slot = Arc::new(Mutex::new(None::<isize>));
        let slot_for_thread = Arc::clone(&slot);

        let thread = std::thread::Builder::new()
            .name("cabin-clipboard".to_string())
            .spawn(move || run(sink, ready_tx, slot_for_thread))
            .map_err(|error| PortError::Io(format!("无法创建剪贴板监听线程：{error}")))?;

        match ready_rx.recv_timeout(std::time::Duration::from_millis(STARTUP_TIMEOUT_MS)) {
            Ok(Ok(())) => Ok(Self {
                hwnd: slot,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                // 线程可能还卡在建窗；不 join，交给进程退出时回收。
                Err(PortError::Io("剪贴板监听启动超时".to_string()))
            }
        }
    }

    /// 请求停止并等线程退出。
    pub fn stop(&mut self) {
        let Some(thread) = self.thread.take() else {
            return;
        };
        let raw = self.hwnd.lock().ok().and_then(|slot| *slot);
        if let Some(raw) = raw {
            // SAFETY: 句柄属于监听线程的窗口；跨线程 PostMessage 是允许的，参数都由本函数持有。
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(raw as *mut core::ffi::c_void)),
                    WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        let _ = thread.join();
    }
}

impl Drop for ClipboardWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run(
    sink: impl FnMut() + Send + 'static,
    ready: mpsc::Sender<PortResult<()>>,
    slot: Arc<Mutex<Option<isize>>>,
) {
    // SAFETY: GetModuleHandleW(None) 取当前进程模块。
    let instance = match unsafe { GetModuleHandleW(None) } {
        Ok(module) => HINSTANCE(module.0),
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
        tracing::debug!("剪贴板监听窗口类已存在，继续");
    }

    // SAFETY: 使用上面注册的类建一个 message-only 窗口。
    let hwnd = match unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            CLASS_NAME,
            w!("Cabin Clipboard Watcher"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance),
            None,
        )
    } {
        Ok(hwnd) => hwnd,
        Err(error) => {
            let _ = ready.send(Err(PortError::Io(format!("建监听窗口失败：{error}"))));
            return;
        }
    };

    // SAFETY: hwnd 是本线程创建的窗口。
    if let Err(error) = unsafe { AddClipboardFormatListener(hwnd) } {
        let _ = ready.send(Err(PortError::Io(format!("注册剪贴板监听失败：{error}"))));
        // SAFETY: 与 CreateWindowExW 配对。
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    }

    if let Ok(mut stored) = slot.lock() {
        *stored = Some(hwnd.0 as isize);
    }
    SINK.with(|sink_slot| *sink_slot.borrow_mut() = Some(Box::new(sink)));
    let _ = ready.send(Ok(()));

    // SAFETY: 标准消息泵；窗口过程在上面注册。
    unsafe {
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        let _ = RemoveClipboardFormatListener(hwnd);
    }
    SINK.with(|sink_slot| *sink_slot.borrow_mut() = None);
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CLIPBOARDUPDATE => {
            // 回调在监听线程上执行；调用方负责把它转成"投递到 UI 线程"。
            SINK.with(|slot| {
                if let Some(sink) = slot.borrow_mut().as_mut() {
                    sink();
                }
            });
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: 来自本线程窗口的消息。
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: 标准收尾，让 GetMessageW 返回 0。
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: 其余消息交给默认过程。
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watcher_registers_and_stops_without_touching_the_clipboard() {
        // 只验证「建窗 → AddClipboardFormatListener → WM_CLOSE → 线程退出」这条生命周期。
        // 刻意不改剪贴板内容：测试抹掉用户正在复制的东西是不可接受的（见 clipboard.rs 模块注释）。
        let mut watcher = ClipboardWatcher::start(|| {}).expect("剪贴板监听应能启动");
        watcher.stop();
    }
}
