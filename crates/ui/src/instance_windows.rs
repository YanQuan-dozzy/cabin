//! 在仍存活的浏览窗口之间分发进程内消息。

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use cabin_core::cli::OpenRequest;
use windows_reactor::ComponentCompletion;

use crate::Msg;

static WINDOWS: Mutex<Vec<WindowEndpoint>> = Mutex::new(Vec::new());

/// 每次登记都有独立的身份，旧消息不会因系统重用 HWND 而投错窗口。
#[derive(Clone)]
pub(crate) struct WindowEndpoint(Arc<Registration>);

struct Registration {
    hwnd: isize,
    live: AtomicBool,
    completion: ComponentCompletion<Msg>,
}

impl WindowEndpoint {
    pub(crate) fn hwnd(&self) -> isize {
        self.0.hwnd
    }

    pub(crate) fn is_live(&self) -> bool {
        self.0.live.load(Ordering::Acquire)
    }

    pub(crate) fn send(&self, message: Msg) -> bool {
        self.is_live() && self.0.completion.clone().complete(message)
    }
}

impl fmt::Debug for WindowEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowEndpoint")
            .field("hwnd", &self.hwnd())
            .field("live", &self.is_live())
            .finish()
    }
}

pub(crate) fn endpoint(hwnd: isize) -> Option<WindowEndpoint> {
    WINDOWS.lock().unwrap_or_else(|error| error.into_inner())
        .iter()
        .find(|target| target.hwnd() == hwnd)
        .cloned()
}

pub(crate) fn register(hwnd: isize, completion: ComponentCompletion<Msg>) {
    {
        let mut windows = WINDOWS.lock().unwrap_or_else(|error| error.into_inner());
        let registered = WindowEndpoint(Arc::new(Registration {
            hwnd,
            live: AtomicBool::new(true),
            completion,
        }));
        if let Some(target) = windows.iter_mut().find(|target| target.hwnd() == hwnd) {
            target.0.live.store(false, Ordering::Release);
            *target = registered;
            return;
        }
        windows.push(registered);
    }
    // 接收端在进程内只能取一次。分发线程独立于窗口，关掉最早的窗口后仍然接收请求。
    let Some(requests) = cabin_shell_win::instance_requests() else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name("cabin-instance-ui".to_string())
        .spawn(move || {
            while let Ok(request) = requests.recv() {
                dispatch(request);
            }
        });
    if let Err(error) = spawned {
        tracing::warn!(%error, "单实例请求线程启动失败，后续启动无法复用窗口");
    }
}

pub(crate) fn unregister(hwnd: isize) {
    let mut windows = WINDOWS.lock().unwrap_or_else(|error| error.into_inner());
    if let Some(index) = windows.iter().position(|target| target.hwnd() == hwnd) {
        windows.remove(index).0.live.store(false, Ordering::Release);
    }
}

fn dispatch(request: OpenRequest) {
    let foreground = cabin_shell_win::foreground_window();
    let mut targets = WINDOWS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    if let Some(index) = targets.iter().position(|target| target.hwnd() == foreground) {
        let active = targets.remove(index);
        targets.push(active);
    }
    if !targets
        .into_iter()
        .rev()
        .any(|target| target.send(Msg::OpenPaths(request.clone())))
    {
        tracing::warn!("没有可接收重复启动请求的窗口");
    }
}
