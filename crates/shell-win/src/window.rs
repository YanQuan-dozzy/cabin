//! 窗口位置采样：把 `GetWindowPlacement` 的结果转成屏幕像素，供设置文件持久化。
//!
//! 为什么不用 `GetWindowRect`：最大化时它给的是铺满屏幕的矩形，"记住"它会把下次启动
//! 变成用最大化尺寸再最大化；`WINDOWPLACEMENT.rcNormalPosition` 始终是还原后的矩形。
//!
//! 坐标换算：`rcNormalPosition` 是 **workspace 坐标**（任务栏在左侧 / 上方时被整体平移过），
//! 而 Reactor 的 `WindowVisuals::initial_placement` 要的是屏幕像素。两者差当前显示器的
//! `rcWork - rcMonitor`，这里补上。

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;
use std::rc::Rc;

use cabin_core::settings::WindowPlacement;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, ScreenToClient,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowPlacement, SW_SHOWMAXIMIZED,
    WA_INACTIVE, WINDOWPLACEMENT, WM_ACTIVATE, WM_NCDESTROY, WindowFromPoint,
};

const ACTIVATION_SUBCLASS_ID: usize = 0xCA81_0004;

type ActivationCallback = Rc<dyn Fn(bool)>;

thread_local! {
    static ACTIVATION_CALLBACKS: RefCell<HashMap<isize, ActivationCallback>> = RefCell::new(HashMap::new());
}

/// 在窗口所属线程监听激活变化。重复注册会替换回调，窗口销毁时注销。
pub fn watch_window_activation(hwnd: isize, callback: impl Fn(bool) + 'static) {
    if hwnd == 0 {
        return;
    }
    let window = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: 子类过程只在窗口所属线程安装，窗口销毁时解除注册。
    if unsafe { SetWindowSubclass(window, Some(activation_proc), ACTIVATION_SUBCLASS_ID, 0) }
        .as_bool()
    {
        ACTIVATION_CALLBACKS.with(|callbacks| {
            callbacks.borrow_mut().insert(hwnd, Rc::new(callback));
        });
    }
}

unsafe extern "system" fn activation_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _refdata: usize,
) -> LRESULT {
    let key = hwnd.0 as isize;
    if message == WM_ACTIVATE {
        let callback = ACTIVATION_CALLBACKS.with(|callbacks| callbacks.borrow().get(&key).cloned());
        if let Some(callback) = callback {
            // 高位是最小化标记。低位才区分激活、单击激活与停用。
            callback(u32::from(wparam.0 as u16) != WA_INACTIVE);
        }
    } else if message == WM_NCDESTROY {
        // SAFETY: 与本窗口的子类注册配对，后续消息交回原来的窗口过程。
        unsafe { let _ = RemoveWindowSubclass(hwnd, Some(activation_proc), ACTIVATION_SUBCLASS_ID); }
        ACTIVATION_CALLBACKS.with(|callbacks| callbacks.borrow_mut().remove(&key));
    }
    // SAFETY: 在子类过程中转发本条消息给其余窗口过程。
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// 读取前台窗口句柄，无前台窗口时返回 0。只查询系统状态，可以跨线程调用。
pub fn foreground_window() -> isize {
    // SAFETY: 不改变窗口的所有权、焦点或激活状态。
    unsafe { GetForegroundWindow() }.0 as isize
}

/// 查询物理屏幕坐标下最上层的窗口，子窗口归到自己的顶层窗口。
pub fn window_at_screen_point(screen: (i32, i32)) -> isize {
    let point = POINT { x: screen.0, y: screen.1 };
    // SAFETY: 只查询此坐标的可见窗口及其父链，不改变激活和命中状态。
    unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) }.0 as isize
}

/// 鼠标当前所在的客户区坐标（DIP）。
///
/// 命令栏的下拉菜单是「点按钮 → 在按钮下方弹层」，而按钮的 `on_click` 回调不带坐标，
/// 拿不到指针事件的位置，只能问系统要光标位置再换算成客户区 DIP。
/// 键盘触发（如有）会落在上次鼠标位置，和 Win32 菜单的行为一致。
pub fn cursor_client_dip(hwnd: isize) -> Option<(f64, f64)> {
    if hwnd == 0 {
        return None;
    }
    let mut point = POINT::default();
    // SAFETY: point 是本函数的局部变量，作为系统调用的输出。
    unsafe { GetCursorPos(&mut point) }.ok()?;
    screen_client_dip(hwnd, (point.x, point.y))
}

/// 把事件采样的物理屏幕坐标转换成窗口客户区的 DIP。
pub fn screen_client_dip(hwnd: isize, screen: (i32, i32)) -> Option<(f64, f64)> {
    let (x, y) = screen_client_pixels(hwnd, screen)?;
    let window = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: 单纯的查询，没有前置条件；0 表示调用失败，按 96 DPI 处理。
    let dpi = unsafe { GetDpiForWindow(window) };
    let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };
    Some((f64::from(x) / scale, f64::from(y) / scale))
}

/// 将物理屏幕坐标换成窗口客户区物理像素，供原生控件边界命中。
pub fn screen_client_pixels(hwnd: isize, screen: (i32, i32)) -> Option<(i32, i32)> {
    if hwnd == 0 {
        return None;
    }
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let mut point = POINT {
        x: screen.0,
        y: screen.1,
    };
    // SAFETY: point 是本函数的局部变量，坐标转换只读取窗体位置。
    if !unsafe { ScreenToClient(window, &mut point) }.as_bool() {
        return None;
    }
    Some((point.x, point.y))
}

/// 采样当前窗口的位置 / 大小（屏幕像素）。`hwnd` 无效或系统调用失败时返回 `None`。
pub fn window_placement(hwnd: isize) -> Option<WindowPlacement> {
    if hwnd == 0 {
        return None;
    }
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: length 已按结构体大小填写，是 `GetWindowPlacement` 的契约。
    if unsafe { GetWindowPlacement(window, &mut placement) }.is_err() {
        return None;
    }
    let saved = to_screen(placement.rcNormalPosition, workspace_offset(window));
    if !saved.is_valid() {
        return None;
    }
    Some(WindowPlacement {
        maximized: placement.showCmd == SW_SHOWMAXIMIZED.0 as u32,
        ..saved
    })
}

/// 按松手点所在显示器的工作区计算拖出标签后的初始窗口位置。
///
/// 松手点和返回的矩形都用物理屏幕像素。窗口沿用来源窗口的还原尺寸，
/// 跨屏时按目标屏幕的缩放调整，让内容区的逻辑尺寸尽量接近。
pub fn tab_detach_placement(hwnd: isize, screen: (i32, i32)) -> Option<WindowPlacement> {
    let source = window_placement(hwnd)?;
    let point = POINT {
        x: screen.0,
        y: screen.1,
    };
    // SAFETY: 只查询松手点附近的显示器和来源窗口。
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let work = monitor_info(monitor)?.rcWork;
    let window = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: window_placement 已用同一个句柄成功查询过来源窗口。
    let source_dpi = unsafe { GetDpiForWindow(window) };
    let source_dpi = if source_dpi == 0 { 96 } else { source_dpi };
    // 目标窗口尚未创建，只能按显示器查询 DPI。调用失败时沿用来源窗口的比例。
    let mut target_dpi = 0;
    let mut target_dpi_y = 0;
    // SAFETY: 显示器句柄已用于取得工作区，两个输出指针在调用期间有效。
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut target_dpi, &mut target_dpi_y) }
        .is_err()
        || target_dpi == 0
    {
        target_dpi = source_dpi;
    }
    detached_bounds(source, point, work, source_dpi, target_dpi)
}

fn detached_bounds(
    source: WindowPlacement,
    point: POINT,
    work: RECT,
    source_dpi: u32,
    target_dpi: u32,
) -> Option<WindowPlacement> {
    let work_width = work.right.checked_sub(work.left)?;
    let work_height = work.bottom.checked_sub(work.top)?;
    if work_width <= 0 || work_height <= 0 {
        return None;
    }
    let scale = f64::from(target_dpi) / f64::from(source_dpi);
    // 来源窗口最大化时留出可见桌面，让松手后仍能立即拖动两个窗口。
    let limit = |extent| {
        if source.maximized {
            (f64::from(extent) * 0.75) as i32
        } else {
            extent
        }
    };
    let width = ((f64::from(source.width) * scale).round() as i32).min(limit(work_width));
    let height = ((f64::from(source.height) * scale).round() as i32).min(limit(work_height));
    // 把松手点留在标题栏的前段，再约束到工作区（包含左侧或上方的任务栏）。
    let title_offset = (24.0 * f64::from(target_dpi) / 96.0).round() as i32;
    let placement = WindowPlacement {
        x: point
            .x
            .saturating_sub(width / 6)
            .clamp(work.left, work.right - width),
        y: point
            .y
            .saturating_sub(title_offset)
            .clamp(work.top, work.bottom - height),
        width,
        height,
        maximized: false,
    };
    placement.is_valid().then_some(placement)
}

/// workspace 坐标 → 屏幕坐标。纯函数，便于单测。
fn to_screen(rect: RECT, offset: (i32, i32)) -> WindowPlacement {
    WindowPlacement {
        x: rect.left + offset.0,
        y: rect.top + offset.1,
        width: rect.right - rect.left,
        height: rect.bottom - rect.top,
        maximized: false,
    }
}

/// 当前显示器工作区相对屏幕原点的偏移。拿不到显示器信息时按 0 处理（主屏）。
fn workspace_offset(hwnd: HWND) -> (i32, i32) {
    // SAFETY: 纯查询；hwnd 由调用方保证有效。
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let Some(info) = monitor_info(monitor) else {
        return (0, 0);
    };
    (
        info.rcWork.left - info.rcMonitor.left,
        info.rcWork.top - info.rcMonitor.top,
    )
}

fn monitor_info(monitor: HMONITOR) -> Option<MONITORINFO> {
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: cbSize 已填写；info 在调用期间存活。
    unsafe { GetMonitorInfoW(monitor, &mut info) }
        .as_bool()
        .then_some(info)
}

/// 系统的双击判定时间窗（毫秒）。
///
/// 与资源管理器、系统「双击速度」设置共用同一个值（默认 500）。调用方不要自己写死
/// 时间窗：设置改动后本函数立刻反映新值，所以这里不缓存。
#[cfg(windows)]
pub fn double_click_time_ms() -> u32 {
    // SAFETY: 纯查询，没有前置条件。
    let ms = unsafe { GetDoubleClickTime() };
    // 0 只在没有输入桌面的会话里出现；按系统默认值兜底，避免双击永远不成立。
    if ms == 0 { 500 } else { ms }
}

/// 非 Windows 构建（文档 / 交叉检查）下的默认值，与系统默认一致。
#[cfg(not(windows))]
pub fn double_click_time_ms() -> u32 {
    500
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_workspace_rect_to_screen_pixels() {
        let rect = RECT {
            left: 100,
            top: 50,
            right: 1380,
            bottom: 850,
        };
        // 任务栏在左侧且宽 80：workspace 的 x 被整体右移了 80。
        let placement = to_screen(rect, (80, 0));
        assert_eq!(placement.x, 180);
        assert_eq!(placement.y, 50);
        assert_eq!(placement.width, 1280);
        assert_eq!(placement.height, 800);
        assert!(placement.is_valid());
    }

    #[test]
    fn zero_size_rect_is_invalid() {
        let rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        assert!(!to_screen(rect, (0, 0)).is_valid());
    }

    #[test]
    fn detached_bounds_scale_into_the_target_monitor_work_area() {
        let source = WindowPlacement {
            width: 800,
            height: 500,
            ..Default::default()
        };
        let work = RECT {
            left: -1600,
            top: 48,
            right: 0,
            bottom: 960,
        };
        let placement = detached_bounds(source, POINT { x: -100, y: 50 }, work, 96, 144)
            .expect("目标工作区应能容纳窗口");

        assert_eq!(placement.x, -1200);
        assert_eq!(placement.y, work.top);
        assert_eq!(placement.width, 1200);
        assert_eq!(placement.height, 750);
        assert!(!placement.maximized);
    }

    #[test]
    fn detaching_from_a_maximized_window_leaves_room_on_the_desktop() {
        let source = WindowPlacement {
            width: 1800,
            height: 1000,
            maximized: true,
            ..Default::default()
        };
        let work = RECT {
            left: 0,
            top: 0,
            right: 1600,
            bottom: 900,
        };
        let placement = detached_bounds(source, POINT { x: 850, y: 200 }, work, 96, 96)
            .expect("应能得到还原窗口的尺寸");

        assert_eq!(placement.x, 400);
        assert_eq!(placement.y, 176);
        assert_eq!(placement.width, 1200);
        assert_eq!(placement.height, 675);
        assert!(!placement.maximized);
    }
}
