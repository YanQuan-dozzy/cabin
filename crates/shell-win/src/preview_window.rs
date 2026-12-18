//! XAML 占位区域对应的原生宿主。子窗口和主窗口留在同一 UI 线程。

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetParent, GetWindowThreadProcessId, HWND_TOP, IsIconic,
    PostMessageW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetWindowPos,
    ShowWindow, WINDOW_EX_STYLE, WM_CLOSE, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
};
use windows::core::{PCWSTR, w};

use crate::com::map_error;

/// 保存预览处理程序的子窗口。须从创建主窗口的 UI 线程操作。
#[derive(Debug)]
pub struct PreviewWindow {
    owner: HWND,
    hwnd: HWND,
}

impl PreviewWindow {
    /// 创建初始隐藏的预览区域，处理程序准备好之后再显示。
    pub fn new(owner: isize) -> PortResult<Self> {
        let owner = HWND(owner as *mut _);
        // SAFETY: 先核对主窗口线程，再以它为父创建同线程的子窗口。
        let hwnd = unsafe {
            if GetWindowThreadProcessId(owner, None) != GetCurrentThreadId() {
                return Err(PortError::NotFound);
            }
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("Static"),
                PCWSTR::null(),
                WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                0, 0, 0, 0,
                Some(owner),
                None,
                None,
                None,
            )
        }
        .map_err(map_error)?;
        Ok(Self { owner, hwnd })
    }

    /// 获取交给预览处理程序的 HWND。
    pub fn raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// 使用主窗口客户区内的物理像素定位原生预览区。
    pub fn move_to(&self, x: i32, y: i32, width: i32, height: i32) -> PortResult<()> {
        // SAFETY: 本对象持有属于当前线程的子窗口。其内容由处理程序自行布局。
        unsafe {
            SetWindowPos(
                self.hwnd, Some(HWND_TOP), x, y, width, height, SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            )
        }
        .map_err(map_error)
    }

    /// 在应用的模态界面和菜单下隐藏宿主，同时保留当前预览进度。
    pub fn set_visible(&self, visible: bool) {
        // SAFETY: 子窗口由本对象持有。无激活显示把键盘焦点保留给原控件。
        unsafe {
            let command = if visible && !IsIconic(self.owner).as_bool() {
                SW_SHOWNOACTIVATE
            } else {
                SW_HIDE
            };
            let _ = ShowWindow(self.hwnd, command);
        }
    }

    /// 隐藏宿主，等处理程序 Unload 后再通知 UI 线程销毁窗口。
    pub fn defer_destroy(&mut self) -> impl FnOnce() + Send + 'static {
        self.set_visible(false);
        let owner = self.owner.0 as isize;
        let raw = std::mem::take(&mut self.hwnd).0 as isize;
        move || {
            let hwnd = HWND(raw as *mut _);
            // SAFETY: 查询仍然有效的父窗口，异步交还由窗口线程处理，不从 Shell STA 销毁。
            unsafe {
                if GetParent(hwnd).is_ok_and(|parent| parent.0 as isize == owner) {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
    }
}

impl Drop for PreviewWindow {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            // SAFETY: HWND 与本对象同线程。关闭顶层窗口时系统也可能已经回收这个子窗口。
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}
