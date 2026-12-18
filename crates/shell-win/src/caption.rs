//! 自绘标题栏：点击区、拖动兜底、菜单之后的激活恢复。
//!
//! WinUI 的 `TitleBar` 会把整块区域注册成窗口标题栏（caption）：拖动、双击最大化、
//! 系统菜单都由非客户区处理。`SetAutoRefreshDragRegions(true)` 只能自动排除它认得的
//! 交互控件（`Button` 等），用 `Border` + 指针事件画的按钮不在名单里——点下去会被
//! 当成"拖动窗口"，按钮永远收不到事件。
//!
//! 这里给窗口挂一个子类过程，处理三件事：
//!
//! 1. 左上角的快速访问工具栏或标签条改回 `HTCLIENT`，按钮才收得到指针事件；
//! 2. 右端的系统标题按钮原样交给框架；
//! 3. 中间只剩标题文字的那一段，**窗口没激活时**把框架的「客户区」兜底成 `HTCAPTION`。
//!    第 3 条是给"右键菜单之后标题栏拖不动"准备的：菜单期间前台被交给 Shell 线程上
//!    那块 0×0 隐藏 owner，主窗口被取消激活，WinUI 的 caption 区随之失效。拖动本身会把窗口重新激活，框架随后自己就把区域补回来。
//!
//! 兜底只在「本线程没有活动窗口」时生效：那是唯一确定"框架答客户区是错"的状态，
//! 窗口正常激活时一动不动，免得和 WinUI 的命中测试互相改答案。

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, HTCAPTION, HTCLIENT, WM_NCDESTROY, WM_NCHITTEST,
};

/// 子类过程的身份，避免和别处（第三方 UI 库）撞 id。
const SUBCLASS_ID: usize = 0x0CAB_1E01;

/// 标题栏里由本子类过程接手的区间（物理像素，客户区坐标系）。
#[derive(Clone, Copy)]
struct HitArea {
    /// 左侧交给客户区的一条：快速访问工具栏或标签条。
    left: i32,
    /// 右端留给框架的一条：最小化 / 最大化 / 关闭。
    right: i32,
    /// 标题栏高度；只有这一段之内才接手。
    height: i32,
}

thread_local! {
    /// 同一 UI 线程可有多个窗口，各自的外观和标签数量决定命中区。
    static HIT_AREAS: RefCell<HashMap<isize, HitArea>> = RefCell::new(HashMap::new());
}

/// 登记标题栏里三条区间的宽度（DIP）：`left` 交给客户区、`right` 留给框架，
/// 中间的标题文字段做拖动兜底。`height` 是标题栏高度，0 表示这个 profile 没有自绘标题栏。
///
/// 可重复调用：区间按窗口更新，窗口销毁时移除。返回 `false` 表示挂子类
/// 失败（调用方只记日志即可，界面照常工作，只是这块区域点不动）。
pub fn enable_client_hit_area(hwnd: isize, left: f64, right: f64, height: f64) -> bool {
    if hwnd == 0 {
        return false;
    }
    // 传进来的是 DIP（与布局同一套数字），`WM_NCHITTEST` 用的是物理像素。
    let window = HWND(hwnd as *mut core::ffi::c_void);
    // SAFETY: hwnd 由调用方传入且是有效窗口；`GetDpiForWindow` 只读窗口属性。
    let dpi = unsafe { GetDpiForWindow(window) };
    let scale = if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 };
    // DIP → 物理像素；负值没有意义，挡成 0。
    let to_px = |value: f64| -> i32 {
        #[allow(clippy::cast_possible_truncation)]
        let px = (value * scale).round();
        px.max(0.0) as i32
    };
    let area = HitArea {
        left: to_px(left),
        right: to_px(right),
        height: to_px(height),
    };
    let installed = HIT_AREAS.with(|areas| areas.borrow_mut().insert(hwnd, area).is_some());
    if installed {
        return true;
    }
    // SAFETY: hwnd 由调用方保证属于本线程；子类过程通过 HWND 查询命中区。
    let installed =
        unsafe { SetWindowSubclass(window, Some(hit_test_proc), SUBCLASS_ID, 0) }.as_bool();
    if !installed {
        HIT_AREAS.with(|areas| areas.borrow_mut().remove(&hwnd));
    }
    installed
}

/// 子类过程：只改标题栏那一段的 `WM_NCHITTEST`，其余原样转发。
unsafe extern "system" fn hit_test_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _refdata: usize,
) -> LRESULT {
    let key = hwnd.0 as isize;
    match message {
        WM_NCDESTROY => {
            HIT_AREAS.with(|areas| areas.borrow_mut().remove(&key));
            // SAFETY: 窗口正在销毁，解除与 enable_client_hit_area 配对的子类挂钩。
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(hit_test_proc), SUBCLASS_ID);
            }
        }
        WM_NCHITTEST => {
            let area = HIT_AREAS.with(|areas| areas.borrow().get(&key).copied());
            if let Some(area) = area {
                // SAFETY: 参数原样来自系统发给本窗口的 WM_NCHITTEST。
                return unsafe { hit_test(hwnd, wparam, lparam, area) };
            }
        }
        _ => {}
    }
    // SAFETY: 转发给原窗口过程。
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

unsafe fn hit_test(hwnd: HWND, wparam: WPARAM, lparam: LPARAM, area: HitArea) -> LRESULT {
    // lParam 是屏幕坐标：低 16 位 x、高 16 位 y（都是有符号）。
    #[allow(clippy::cast_possible_truncation)]
    let mut point = POINT {
        x: i32::from(lparam.0 as i16),
        y: i32::from((lparam.0 >> 16) as i16),
    };
    // SAFETY: hwnd 有效；point 是本函数的局部变量。
    if !unsafe { ScreenToClient(hwnd, &mut point) }.as_bool()
        || point.x < 0
        || point.y < 0
        || point.y >= area.height
    {
        // SAFETY: 无法定位或在标题栏之外，转发给原窗口过程。
        return unsafe { DefSubclassProc(hwnd, WM_NCHITTEST, wparam, lparam) };
    }

    // 左侧交回客户区，让快速访问工具栏或标签条收得到点击。
    if point.x < area.left {
        return LRESULT(HTCLIENT as isize);
    }

    // SAFETY: 转发给原来的窗口过程（框架在这里决定 caption / 标题按钮）。
    let framework = unsafe { DefSubclassProc(hwnd, WM_NCHITTEST, wparam, lparam) };
    let mut client = RECT::default();
    // SAFETY: client 是本函数的局部变量；hwnd 有效。
    let right_start = match unsafe { GetClientRect(hwnd, &mut client) } {
        Ok(()) => client.right - area.right,
        // 拿不到客户区尺寸就不要兜底（宁可少一块可拖区，也不能把按钮抢掉）。
        Err(_) => i32::MIN,
    };
    // 本线程有没有活动窗口：`GetActiveWindow` 取的就是这条线程的活动窗口，
    // 只有它空着（或不是自己）时才说明「框架答客户区」有问题。
    // SAFETY: 纯查询，没有前置条件。
    let inactive = unsafe { GetActiveWindow() } != hwnd;
    match override_hit(point.x, right_start, inactive, framework) {
        Some(value) => LRESULT(value),
        None => framework,
    }
}

/// 标题栏中段的命中兜底（纯函数，便于测试）。
///
/// `Some(value)` 表示本子类过程改写框架给出的答案，`None` 表示照抄框架的答案。
///
/// 规则只有一条：**窗口没激活** + 落在中间（右端保留带之外）+ 框架答「客户区」，
/// 才改成 `HTCAPTION`。
///
/// 三个条件缺一不可：
/// - 没激活是"框架答客户区"唯一确定错的场合——菜单把前台交给了隐藏 owner，主窗口被
///   取消激活，WinUI 的 caption 区随之失效；窗口激活时它的答案一律照抄，绝不和框架
///   抢着改，免得来回改答案把命中测试拖进死循环。
/// - 右端是设置齿轮与系统标题按钮，抢成拖动就点不动了。
/// - 中间只剩标题文字，拖动没有任何歧义；拖一下就把窗口重新激活，框架随后自己补回区域。
fn override_hit(x: i32, right_start: i32, inactive: bool, framework: LRESULT) -> Option<isize> {
    if !inactive || x >= right_start {
        return None;
    }
    (framework.0 == HTCLIENT as isize).then_some(HTCAPTION as isize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WS_OVERLAPPED,
    };
    use windows::core::w;

    fn area(left: i32, right: i32, height: i32) -> HitArea {
        HitArea {
            left,
            right,
            height,
        }
    }

    #[test]
    fn caption_hit_areas_are_scoped_to_live_windows() {
        struct MessageWindow(HWND);

        impl MessageWindow {
            fn new() -> Self {
                // SAFETY: 使用系统内置 STATIC 类创建仅消息窗口，不显示界面。
                Self(unsafe {
                    CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("STATIC"),
                        w!("Caption hit test"),
                        WS_OVERLAPPED,
                        0,
                        0,
                        0,
                        0,
                        Some(HWND_MESSAGE),
                        None,
                        None,
                        None,
                    )
                    .expect("创建仅消息窗口")
                })
            }
        }

        impl Drop for MessageWindow {
            fn drop(&mut self) {
                // SAFETY: 在创建窗口的同一线程销毁它。
                unsafe {
                    let _ = DestroyWindow(self.0);
                }
            }
        }

        let first = MessageWindow::new();
        let second = MessageWindow::new();
        let first_hwnd = first.0.0 as isize;
        let second_hwnd = second.0.0 as isize;
        let width = |hwnd| HIT_AREAS.with(|areas| areas.borrow().get(&hwnd).map(|area| area.left));

        assert!(enable_client_hit_area(first_hwnd, 210.0, 140.0, 48.0));
        let first_width = width(first_hwnd).expect("第一个窗口的命中区");
        assert!(enable_client_hit_area(second_hwnd, 690.0, 140.0, 48.0));
        let second_width = width(second_hwnd).expect("第二个窗口的命中区");
        assert!(second_width > first_width);
        assert!(enable_client_hit_area(second_hwnd, 820.0, 140.0, 48.0));
        assert!(width(second_hwnd).is_some_and(|width| width > second_width));
        assert_eq!(width(first_hwnd), Some(first_width));

        drop(second);
        assert_eq!(width(second_hwnd), None);
        assert_eq!(width(first_hwnd), Some(first_width));
    }

    /// 中段：框架答客户区就兜底成 caption（菜单之后标题栏拖不动的救援），
    /// 框架答 caption 时不动它。
    #[test]
    fn middle_of_title_bar_falls_back_to_caption() {
        let bar = area(130, 176, 32);
        let right_start = 1200 - bar.right;
        // 标题文字那一带：框架说客户区（caption 区失效）→ 改成可拖动。
        assert_eq!(
            override_hit(600, right_start, true, LRESULT(HTCLIENT as isize)),
            Some(HTCAPTION as isize)
        );
        // 窗口是激活的：框架的答案一律照抄，绝不抢着改（否则可能来回改答案）。
        assert_eq!(
            override_hit(600, right_start, false, LRESULT(HTCLIENT as isize)),
            None
        );
        // 框架本来就给了 caption（健康状态）→ 照抄。
        assert_eq!(
            override_hit(600, right_start, true, LRESULT(HTCAPTION as isize)),
            None
        );
        // 最小化按钮：框架答 HTMINBUTTON，不能被抢成拖动。
        const HTMINBUTTON: isize = 8;
        assert_eq!(
            override_hit(1180, right_start, true, LRESULT(HTMINBUTTON)),
            None
        );
    }

    /// 右端保留带里的「客户区」答案也不改：那可能是齿轮按钮，抢成拖动就点不动了。
    #[test]
    fn right_band_keeps_framework_answer() {
        let bar = area(130, 176, 32);
        let right_start = 1200 - bar.right;
        assert_eq!(
            override_hit(1190, right_start, true, LRESULT(HTCLIENT as isize)),
            None
        );
        // 拿不到客户区尺寸时 `right_start` 是 i32::MIN，等于整条都听框架的。
        assert_eq!(
            override_hit(600, i32::MIN, true, LRESULT(HTCLIENT as isize)),
            None
        );
    }
}
