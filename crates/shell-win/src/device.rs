//! 卷设备变化通知（`WM_DEVICECHANGE`）。
//!
//! 为什么不用轮询顶上：`GetLogicalDrives` 两秒一次虽然便宜，但插拔 U 盘到界面更新
//! 最坏要等两秒，用户能明确感觉到"插了没反应"。Reactor 0.108 不暴露窗口过程，这里
//! 复用 [`crate::window`] 的同一条路子——`SetWindowSubclass` 挂自己的子类过程，
//! 收到 `WM_DEVICECHANGE` 后回调 UI 线程。
//!
//! 只注册**卷**（`DBT_DEVTYP_VOLUME`）：键盘 / 鼠标 / 蓝牙设备的变化与本程序无关，
//! 注册成 `DEVICE_NOTIFY_ALL_INTERFACE_CLASSES` 会让每次插拔外设都触发一次整树重绘。
//!
//! 轮询**不删**：设备通知在卷还没挂载完时可能先到（`DBT_DEVICEARRIVAL` 之后盘符才出现），
//! UI 侧会在收到通知后再补一次短延迟核查，长轮询留作兜底（见 `explorer::navigation`）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVNODES_CHANGED, DBT_DEVTYP_VOLUME,
    DEVICE_NOTIFY_WINDOW_HANDLE, DEV_BROADCAST_HDR, DEV_BROADCAST_VOLUME, HDEVNOTIFY,
    RegisterDeviceNotificationW, UnregisterDeviceNotification, WM_DEVICECHANGE, WM_NCDESTROY,
};

/// 注册在同一个窗口上的子类过程 id（与 `window.rs` 的销毁子类区分开）。
const DEVICE_SUBCLASS_ID: usize = 0xCA81_0003;

struct VolumeWatcher {
    notify: HDEVNOTIFY,
    callback: Box<dyn Fn()>,
}

thread_local! {
    /// 回调只在本线程（窗口所属 UI 线程）上执行，所以用 thread-local 而不是全局锁。
    static WATCHERS: RefCell<HashMap<isize, VolumeWatcher>> = RefCell::new(HashMap::new());
}

/// 这条 `WM_DEVICECHANGE` 是否值得刷新盘符列表。
///
/// `DBT_DEVNODES_CHANGED` 不带 `DEV_BROADCAST_HDR`（`lparam` 为 0），只能当作"有设备树
/// 变化"的提示；真正的盘符集合是否变化由 UI 侧比对位图决定，避免无谓重绘。
pub fn is_volume_event(event: u32) -> bool {
    matches!(
        event,
        DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE | DBT_DEVNODES_CHANGED
    )
}

/// 事件带的广播结构是不是"卷"。
///
/// `DBT_DEVTYP_VOLUME` 的 `dbcv_unitmask` 是本次变化的盘符位图；其他设备类型（串口、
/// 网络、句柄）与盘符无关，直接忽略。
fn is_volume_payload(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        // `DBT_DEVNODES_CHANGED` 没有负载，按"可能影响盘符"处理。
        return true;
    }
    // SAFETY: WM_DEVICECHANGE 的 lparam 按约定指向 DEV_BROADCAST_HDR（系统保证在消息
    // 处理期间有效）。只读头部，不假设更长的结构。
    let header = unsafe { &*(lparam.0 as *const DEV_BROADCAST_HDR) };
    header.dbch_devicetype == DBT_DEVTYP_VOLUME
}

/// 在 `hwnd` 上监听卷的插入 / 移除，事件到达时在本线程调用 `callback`。
///
/// 同一个窗口重复注册会**替换**回调，不会叠加通知（第二次 `RegisterDeviceNotificationW`
/// 的句柄会被释放）。
pub fn watch_volumes(hwnd: isize, callback: impl Fn() + 'static) {
    if hwnd == 0 {
        return;
    }
    let window = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: `dbcv_size` / `dbcv_devicetype` 是注册通知的必填字段；结构体在调用期间存活。
    let filter = DEV_BROADCAST_VOLUME {
        dbcv_size: size_of::<DEV_BROADCAST_VOLUME>() as u32,
        dbcv_devicetype: DBT_DEVTYP_VOLUME.0,
        ..Default::default()
    };
    // SAFETY: 窗口属于本线程；`DEVICE_NOTIFY_WINDOW_HANDLE` 表示把消息发给这个窗口。
    let notify = match unsafe {
        RegisterDeviceNotificationW(
            HANDLE(window.0),
            (&raw const filter).cast(),
            DEVICE_NOTIFY_WINDOW_HANDLE,
        )
    } {
        Ok(notify) => notify,
        Err(error) => {
            // 注册失败只让"即时刷新"失效，两秒轮询仍在兜底。
            tracing::warn!(%error, "卷设备通知注册失败，退回盘符轮询");
            return;
        }
    };

    let replaced = WATCHERS.with(|watchers| {
        watchers.borrow_mut().insert(
            hwnd,
            VolumeWatcher {
                notify,
                callback: Box::new(callback),
            },
        )
    });
    if let Some(old) = replaced {
        // 同一个窗口第二次注册：旧句柄必须注销，否则系统会一直往这个窗口投消息。
        // SAFETY: 句柄由上一次 `RegisterDeviceNotificationW` 创建，尚未注销。
        unsafe { let _ = UnregisterDeviceNotification(old.notify); }
    }

    // SAFETY: hwnd 由调用方保证是本线程的窗口；回调表在 thread-local 里，生命周期覆盖窗口。
    unsafe {
        let _ = SetWindowSubclass(window, Some(device_proc), DEVICE_SUBCLASS_ID, 0);
    }
}

unsafe extern "system" fn device_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _refdata: usize,
) -> LRESULT {
    if message == WM_DEVICECHANGE {
        let event = wparam.0 as u32;
        if is_volume_event(event) && is_volume_payload(lparam) {
            // 回调只发一条消息（`ComponentCompletion`），不做文件 / COM 调用。
            WATCHERS.with(|watchers| {
                if let Some(watcher) = watchers.borrow().get(&(hwnd.0 as isize)) {
                    (watcher.callback)();
                }
            });
        }
    } else if message == WM_NCDESTROY {
        if let Some(watcher) = WATCHERS.with(|watchers| watchers.borrow_mut().remove(&(hwnd.0 as isize))) {
            // SAFETY: 与 `watch_volumes` 的注册配对；窗口正在销毁，必须先注销。
            unsafe {
                let _ = UnregisterDeviceNotification(watcher.notify);
                let _ = RemoveWindowSubclass(hwnd, Some(device_proc), DEVICE_SUBCLASS_ID);
            }
        }
    }
    // SAFETY: 转发给原窗口过程（Reactor 的）。
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_events_are_exactly_the_three_shapes() {
        assert!(is_volume_event(DBT_DEVICEARRIVAL));
        assert!(is_volume_event(DBT_DEVICEREMOVECOMPLETE));
        assert!(is_volume_event(DBT_DEVNODES_CHANGED));
        // 配置变化 / 查询移除等事件与盘符列表无关，不该触发刷新。
        assert!(!is_volume_event(0x0001));
        assert!(!is_volume_event(0x8001));
        assert!(!is_volume_event(0x8003));
    }

    #[test]
    fn generic_node_change_has_no_payload_and_is_accepted() {
        // `DBT_DEVNODES_CHANGED` 的 lparam 为 0：没有广播头可读，按可能影响盘符处理。
        assert!(is_volume_payload(LPARAM(0)));
    }
}
