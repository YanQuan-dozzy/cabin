use std::ffi::c_void;

// ---------------------------------------------------------------- Win32 FFI

pub(crate) type HWND = isize;
pub(crate) type HDC = isize;
pub(crate) type HGDIOBJ = isize;
pub(crate) type HBITMAP = isize;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub(crate) struct RECT {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) right: i32,
    pub(crate) bottom: i32,
}

impl RECT {
    pub(crate) fn w(&self) -> i32 {
        self.right - self.left
    }
    pub(crate) fn h(&self) -> i32 {
        self.bottom - self.top
    }
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub(crate) struct POINT {
    pub(crate) x: i32,
    pub(crate) y: i32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct BITMAPINFOHEADER {
    pub(crate) biSize: u32,
    pub(crate) biWidth: i32,
    pub(crate) biHeight: i32,
    pub(crate) biPlanes: u16,
    pub(crate) biBitCount: u16,
    pub(crate) biCompression: u32,
    pub(crate) biSizeImage: u32,
    pub(crate) biXPelsPerMeter: i32,
    pub(crate) biYPelsPerMeter: i32,
    pub(crate) biClrUsed: u32,
    pub(crate) biClrImportant: u32,
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct BITMAPINFO {
    pub(crate) bmiHeader: BITMAPINFOHEADER,
    pub(crate) bmiColors: [u32; 1],
}

#[repr(C)]
pub(crate) struct OSVERSIONINFOW {
    pub(crate) dwOSVersionInfoSize: u32,
    pub(crate) dwMajorVersion: u32,
    pub(crate) dwMinorVersion: u32,
    pub(crate) dwBuildNumber: u32,
    pub(crate) dwPlatformId: u32,
    pub(crate) szCSDVersion: [u16; 128],
}

impl Default for OSVERSIONINFOW {
    fn default() -> Self {
        Self {
            dwOSVersionInfoSize: 0,
            dwMajorVersion: 0,
            dwMinorVersion: 0,
            dwBuildNumber: 0,
            dwPlatformId: 0,
            szCSDVersion: [0u16; 128],
        }
    }
}

pub(crate) const DIB_RGB_COLORS: u32 = 0;
pub(crate) const BI_RGB: u32 = 0;
pub(crate) const SRCCOPY: u32 = 0x00CC_0020;
pub(crate) const SW_RESTORE: i32 = 9;
pub(crate) const SWP_NOZORDER: u32 = 0x0004;
pub(crate) const SWP_NOACTIVATE: u32 = 0x0010;
pub(crate) const SWP_NOSIZE: u32 = 0x0001;
pub(crate) const SWP_NOMOVE: u32 = 0x0002;
pub(crate) const HWND_TOPMOST: isize = -1;
pub(crate) const HWND_NOTOPMOST: isize = -2;
pub(crate) const VK_MENU: u8 = 0x12;
pub(crate) const WM_CLOSE: u32 = 0x0010;
pub(crate) const KEYEVENTF_KEYUP: u32 = 0x0002;
pub(crate) const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
pub(crate) const VK_SHIFT: u8 = 0x10;
pub(crate) const VK_CONTROL: u8 = 0x11;
pub(crate) const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: isize = -4;
pub(crate) const INPUT_KEYBOARD: u32 = 1;
pub(crate) const KEYEVENTF_UNICODE: u32 = 0x0004;
pub(crate) const VK_RETURN: u16 = 0x0D;
pub(crate) const VK_L: u16 = 0x4C;
pub(crate) const MOUSEEVENTF_WHEEL: u32 = 0x0800;
pub(crate) const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
pub(crate) const MOUSEEVENTF_LEFTUP: u32 = 0x0004;

/// 把 `0x28` / `40` / `VK_DOWN` 这类写法统一成虚拟键码。
pub(crate) fn parse_vk(text: &str) -> u8 {
    const NAMED: [(&str, u8); 12] = [
        ("VK_UP", 0x26),
        ("VK_DOWN", 0x28),
        ("VK_LEFT", 0x25),
        ("VK_RIGHT", 0x27),
        ("VK_PRIOR", 0x21),
        ("VK_NEXT", 0x22),
        ("VK_HOME", 0x24),
        ("VK_END", 0x23),
        ("VK_RETURN", 0x0D),
        ("VK_ESCAPE", 0x1B),
        ("VK_F5", 0x74),
        ("VK_F2", 0x71),
    ];
    let upper = text.trim().to_ascii_uppercase();
    if let Some((_, vk)) = NAMED.iter().find(|(name, _)| *name == upper) {
        return *vk;
    }
    let raw = upper
        .trim_start_matches("0X")
        .trim_start_matches("VK_");
    if let Ok(value) = u8::from_str_radix(raw, 16) {
        return value;
    }
    // "DOWN" 这种简写：取首字母，凑合能用
    upper.as_bytes().first().copied().unwrap_or(0)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct KEYBDINPUT {
    pub(crate) wVk: u16,
    pub(crate) wScan: u16,
    pub(crate) dwFlags: u32,
    pub(crate) time: u32,
    pub(crate) dwExtraInfo: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct INPUT {
    pub(crate) type_: u32,
    pub(crate) _pad: u32,
    pub(crate) ki: KEYBDINPUT,
    pub(crate) _tail: [u8; 8],
}

#[link(name = "user32")]
extern "system" {
    pub(crate) fn SetProcessDpiAwarenessContext(ctx: isize) -> i32;
    pub(crate) fn EnumWindows(cb: Option<unsafe extern "system" fn(HWND, isize) -> i32>, p: isize) -> i32;
    pub(crate) fn GetClassNameW(h: HWND, buf: *mut u16, n: i32) -> i32;
    pub(crate) fn GetWindowTextW(h: HWND, buf: *mut u16, n: i32) -> i32;
    pub(crate) fn IsWindowVisible(h: HWND) -> i32;
    pub(crate) fn SetForegroundWindow(h: HWND) -> i32;
    pub(crate) fn GetForegroundWindow() -> HWND;
    pub(crate) fn ShowWindow(h: HWND, cmd: i32) -> i32;
    pub(crate) fn GetWindowRect(h: HWND, p: *mut RECT) -> i32;
    pub(crate) fn GetClientRect(h: HWND, p: *mut RECT) -> i32;
    pub(crate) fn ClientToScreen(h: HWND, p: *mut POINT) -> i32;
    pub(crate) fn SetWindowPos(h: HWND, after: HWND, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    pub(crate) fn GetDC(h: HWND) -> HDC;
    pub(crate) fn GetPixel(dc: HDC, x: i32, y: i32) -> u32;
    pub(crate) fn ReleaseDC(h: HWND, dc: HDC) -> i32;
    pub(crate) fn PostMessageW(h: HWND, msg: u32, w: usize, l: isize) -> i32;
    pub(crate) fn GetDpiForWindow(h: HWND) -> u32;
    pub(crate) fn GetSystemMetrics(i: i32) -> i32;
    pub(crate) fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
    pub(crate) fn SendInput(n: u32, p: *const INPUT, cb: i32) -> u32;
    pub(crate) fn MapVirtualKeyW(code: u32, map: u32) -> u32;
    pub(crate) fn SetCursorPos(x: i32, y: i32) -> i32;
    pub(crate) fn mouse_event(flags: u32, dx: u32, dy: u32, data: u32, extra: usize);
    pub(crate) fn AllowSetForegroundWindow(pid: u32) -> i32;
    pub(crate) fn PrintWindow(h: HWND, dc: HDC, flags: u32) -> i32;
    pub(crate) fn GetWindowThreadProcessId(h: HWND, pid: *mut u32) -> u32;
}

#[link(name = "gdi32")]
extern "system" {
    pub(crate) fn CreateCompatibleDC(dc: HDC) -> HDC;
    pub(crate) fn CreateDIBSection(
        dc: HDC,
        bi: *const BITMAPINFO,
        usage: u32,
        bits: *mut *mut c_void,
        section: isize,
        offset: u32,
    ) -> HBITMAP;
    pub(crate) fn SelectObject(dc: HDC, obj: HGDIOBJ) -> HGDIOBJ;
    pub(crate) fn BitBlt(dst: HDC, x: i32, y: i32, cx: i32, cy: i32, src: HDC, sx: i32, sy: i32, rop: u32)
        -> i32;
    pub(crate) fn DeleteObject(obj: HGDIOBJ) -> i32;
    pub(crate) fn DeleteDC(dc: HDC) -> i32;
}

#[link(name = "dwmapi")]
extern "system" {
    pub(crate) fn DwmGetWindowAttribute(h: HWND, attr: u32, pv: *mut c_void, cb: u32) -> i32;
}

#[link(name = "ntdll")]
extern "system" {
    pub(crate) fn RtlGetVersion(p: *mut OSVERSIONINFOW) -> i32;
}
