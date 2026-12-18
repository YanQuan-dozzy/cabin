//! 系统主题变化通知（强调色 / 高对比度 / 主题包）。
//!
//! Reactor 只把「亮 / 暗」变化通过 `on_color_scheme` 交回来；改系统强调色、开关高对比度
//! 或换主题包都不一定经过那条回调，Cabin 的 token 于是要等下次启动才跟上。这里复用
//! [`crate::device`] 的子类过程路子，在窗口上监听 `WM_SETTINGCHANGE` / `WM_THEMECHANGED`：
//!
//! - 强调色变化：`WM_SETTINGCHANGE`，`lParam` 指向字符串 `ImmersiveColorSet`；
//! - 高对比度开关：`WM_SETTINGCHANGE`，`wParam == SPI_SETHIGHCONTRAST`；
//! - 主题包 / 系统主题变化：`WM_THEMECHANGED`。
//!
//! 回调只表示"系统外观可能变了"，具体重建由 UI 侧比较 token 决定；不是每次
//! `WM_SETTINGCHANGE` 都值得重排（鼠标速度、键盘重复率也走这条消息）。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_SETHIGHCONTRAST, WM_NCDESTROY, WM_SETTINGCHANGE, WM_THEMECHANGED,
};
use windows::core::PCWSTR;

/// 注册在同一个窗口上的子类过程 id（与 `device.rs` / `shellnotify.rs` 的区分开）。
const THEME_SUBCLASS_ID: usize = 0xCA81_0006;

/// 强调色变化时 `WM_SETTINGCHANGE` 的 `lParam` 字符串。
const IMMERSIVE_COLOR_SET: &str = "ImmersiveColorSet";

struct ThemeWatcher {
    callback: Box<dyn Fn()>,
}

thread_local! {
    /// 回调只在本线程（窗口所属 UI 线程）上执行。
    static WATCHERS: RefCell<HashMap<isize, ThemeWatcher>> = RefCell::new(HashMap::new());
}

/// 这条消息是否意味着"系统外观变了"。
///
/// 纯函数便于单测：`WM_SETTINGCHANGE` 覆盖几十种系统设置，只有高对比度与强调色
/// 与 token 有关；`WM_THEMECHANGED` 总是主题包切换。
pub fn is_theme_change(message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    if message == WM_THEMECHANGED {
        return true;
    }
    if message != WM_SETTINGCHANGE {
        return false;
    }
    if wparam.0 as u32 == SPI_SETHIGHCONTRAST.0 {
        return true;
    }
    if lparam.0 == 0 {
        return false;
    }
    // SAFETY: `WM_SETTINGCHANGE` 的 lParam 按约定是 0 结尾的宽字符串；只读。
    let text = unsafe { PCWSTR(lparam.0 as *const u16).to_string() };
    text.ok().as_deref() == Some(IMMERSIVE_COLOR_SET)
}

/// 在 `hwnd` 上监听系统外观变化，事件到达时在本线程调用 `callback`。
///
/// 同一个窗口重复注册会替换回调。
pub fn watch_system_theme(hwnd: isize, callback: impl Fn() + 'static) {
    if hwnd == 0 {
        return;
    }
    let window = HWND(hwnd as *mut c_void);
    let replaced = WATCHERS.with(|watchers| {
        watchers.borrow_mut().insert(
            hwnd,
            ThemeWatcher {
                callback: Box::new(callback),
            },
        )
    });
    // 旧 watcher 只是被替换，没有系统句柄要注销。
    drop(replaced);
    // SAFETY: hwnd 由调用方保证是本线程的窗口；回调表在 thread-local 里，生命周期覆盖窗口。
    unsafe {
        let _ = SetWindowSubclass(window, Some(theme_proc), THEME_SUBCLASS_ID, 0);
    }
}

unsafe extern "system" fn theme_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _refdata: usize,
) -> LRESULT {
    if is_theme_change(message, wparam, lparam) {
        // 回调只发一条消息（`ComponentCompletion`），不做文件 / COM 调用。
        WATCHERS.with(|watchers| {
            if let Some(watcher) = watchers.borrow().get(&(hwnd.0 as isize)) {
                (watcher.callback)();
            }
        });
    } else if message == WM_NCDESTROY {
        WATCHERS.with(|watchers| watchers.borrow_mut().remove(&(hwnd.0 as isize)));
        // SAFETY: 与 `watch_system_theme` 的注册配对；窗口正在销毁。
        unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(theme_proc), THEME_SUBCLASS_ID);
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
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW,
        RegisterClassW, SendMessageW, MSG, PM_REMOVE, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPED,
    };

    #[test]
    fn only_theme_related_settings_are_accepted() {
        assert!(is_theme_change(WM_THEMECHANGED, WPARAM(0), LPARAM(0)));
        assert!(is_theme_change(
            WM_SETTINGCHANGE,
            WPARAM(SPI_SETHIGHCONTRAST.0 as usize),
            LPARAM(0)
        ));
        // 强调色：lParam 指向 "ImmersiveColorSet"。
        let text: Vec<u16> = "ImmersiveColorSet\0".encode_utf16().collect();
        assert!(is_theme_change(
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(text.as_ptr() as isize)
        ));
        // 鼠标速度、键盘重复率等设置与 token 无关，不该触发重排。
        assert!(!is_theme_change(WM_SETTINGCHANGE, WPARAM(0x0003), LPARAM(0)));
        let other: Vec<u16> = "MouseSpeed\0".encode_utf16().collect();
        assert!(!is_theme_change(
            WM_SETTINGCHANGE,
            WPARAM(0),
            LPARAM(other.as_ptr() as isize)
        ));
        assert!(!is_theme_change(0x0010, WPARAM(0), LPARAM(0)));
    }

    unsafe extern "system" fn test_proc(
        hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // SAFETY: 测试窗口的默认过程。
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
    }

    fn create_test_window() -> HWND {
        // SAFETY: 取当前进程模块作为窗口类实例。
        let instance = unsafe { GetModuleHandleW(None) }.expect("模块句柄");
        let class = WNDCLASSW {
            lpfnWndProc: Some(test_proc),
            hInstance: instance.into(),
            lpszClassName: w!("CabinSystemThemeTest"),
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
                w!("CabinSystemThemeTest"),
                w!("Cabin system theme"),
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

    /// 抽消息直到收到信号或超时；返回是否收到。
    fn pump(rx: &mpsc::Receiver<()>, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        // SAFETY: 标准 PeekMessage / DispatchMessage 组合。
        unsafe {
            while Instant::now() < deadline {
                if rx.try_recv().is_ok() {
                    return true;
                }
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = DispatchMessageW(&message);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        false
    }

    #[test]
    fn high_contrast_setting_change_reaches_the_callback() {
        let hwnd = create_test_window();
        let (tx, rx) = mpsc::channel();
        watch_system_theme(hwnd.0 as isize, move || {
            let _ = tx.send(());
        });

        // SAFETY: 设置变更属于"只能同步发送"的系统消息，用 SendMessage 直接走窗口过程。
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETTINGCHANGE,
                Some(WPARAM(SPI_SETHIGHCONTRAST.0 as usize)),
                Some(LPARAM(0)),
            )
        };
        assert!(pump(&rx, Duration::from_secs(2)), "高对比度变化应到达回调");

        // 非主题设置不触发：同一条消息、不同 wParam。
        // SAFETY: 同上。
        unsafe {
            SendMessageW(
                hwnd,
                WM_SETTINGCHANGE,
                Some(WPARAM(0x0003)),
                Some(LPARAM(0)),
            )
        };
        assert!(!pump(&rx, Duration::from_millis(300)), "鼠标设置不该触发主题重装");

        // SAFETY: 与 CreateWindowExW 配对；销毁时移除子类。
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}
