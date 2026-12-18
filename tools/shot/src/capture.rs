use crate::ffi::*;
use std::ffi::c_void;
use std::fs::File;
use std::io::BufWriter;
use std::thread::sleep;
use std::path::Path;
use std::collections::HashSet;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------- 窗口枚举

unsafe extern "system" fn enum_cb(h: HWND, p: isize) -> i32 {
    if IsWindowVisible(h) == 0 {
        return 1;
    }
    let mut buf = [0u16; 64];
    let n = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
        return 1;
    }
    let class = String::from_utf16_lossy(&buf[..n as usize]);
    if class == "CabinetWClass" {
        let out = &mut *(p as *mut Vec<HWND>);
        out.push(h);
    }
    1
}

pub(crate) fn cabinet_windows() -> Vec<HWND> {
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        EnumWindows(Some(enum_cb), &mut v as *mut _ as isize);
    }
    v
}

pub(crate) fn window_title(h: HWND) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

/// 等新窗口。优先返回标题匹配的那一个——explorer 可能同时冒出别的窗口。
unsafe extern "system" fn enum_menu(h: HWND, p: isize) -> i32 {
    if IsWindowVisible(h) == 0 {
        return 1;
    }
    let mut buf = [0u16; 32];
    let n = GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
        return 1;
    }
    // Win32 弹出菜单的窗口类名固定是 #32768
    if String::from_utf16_lossy(&buf[..n as usize]) == "#32768" {
        let mut r = RECT::default();
        if GetWindowRect(h, &mut r) != 0 {
            (*(p as *mut Vec<RECT>)).push(r);
        }
    }
    1
}

pub(crate) fn menu_rects() -> Vec<RECT> {
    let mut v: Vec<RECT> = Vec::new();
    unsafe {
        EnumWindows(Some(enum_menu), &mut v as *mut _ as isize);
    }
    v
}

// ------------------------------------------------- 独立对话框（属性页等）

/// 收集当前所有可见的顶层窗口
pub(crate) fn top_windows() -> Vec<HWND> {
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        EnumWindows(Some(enum_all), &mut v as *mut _ as isize);
    }
    v
}

unsafe extern "system" fn enum_all(h: HWND, p: isize) -> i32 {
    if IsWindowVisible(h) != 0 {
        (*(p as *mut Vec<HWND>)).push(h);
    }
    1
}

pub(crate) fn window_class(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
}

/// 等一个新出现的对话框：标题含 `expect`，且有内容（排除 0×0 的隐身窗口）
pub(crate) fn wait_dialog(before: &HashSet<HWND>, expect: &str, timeout_ms: u64) -> Option<HWND> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        for h in top_windows() {
            if before.contains(&h) {
                continue;
            }
            let title = window_title(h);
            if !title.contains(expect) {
                continue;
            }
            let mut r = RECT::default();
            if unsafe { GetWindowRect(h, &mut r) } != 0 && r.w() > 40 && r.h() > 40 {
                return Some(h);
            }
        }
        sleep(Duration::from_millis(120));
    }
    None
}

/// 取窗口可见边框（DWM 扩展边框不含投影；拿不到就退回 GetWindowRect）
pub(crate) fn frame_of(h: HWND) -> RECT {
    let mut r = RECT::default();
    let hr = unsafe {
        DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if hr != 0 {
        unsafe { GetWindowRect(h, &mut r) };
    }
    r
}

pub(crate) fn wait_window(before: &HashSet<HWND>, expect: &str, timeout_ms: u64) -> Option<(HWND, String)> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut fallback: Option<(HWND, String)> = None;
    while Instant::now() < deadline {
        for h in cabinet_windows() {
            if before.contains(&h) {
                continue;
            }
            let t = window_title(h);
            if !expect.is_empty() && t.contains(expect) {
                return Some((h, t));
            }
            if fallback.is_none() {
                fallback = Some((h, t));
            }
        }
        sleep(Duration::from_millis(120));
    }
    fallback
}

pub(crate) fn version_string() -> String {
    let mut v = OSVERSIONINFOW::default();
    v.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
    let ok = unsafe { RtlGetVersion(&mut v) } == 0;
    if !ok {
        return "unknown".into();
    }
    format!(
        "{}.{}.{}",
        v.dwMajorVersion, v.dwMinorVersion, v.dwBuildNumber
    )
}


// ------------------------------------------------- 按标题抓窗口（Cabin 等非 Explorer 窗口）

/// 所有可见且有标题的顶层窗口。
unsafe extern "system" fn enum_titled(h: HWND, p: isize) -> i32 {
    if IsWindowVisible(h) == 0 {
        return 1;
    }
    let mut buf = [0u16; 512];
    let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
    if n > 0 {
        let out = &mut *(p as *mut Vec<(HWND, String)>);
        out.push((h, String::from_utf16_lossy(&buf[..n as usize])));
    }
    1
}

pub(crate) fn titled_windows() -> Vec<(HWND, String)> {
    let mut v: Vec<(HWND, String)> = Vec::new();
    unsafe { EnumWindows(Some(enum_titled), &mut v as *mut _ as isize) };
    v
}

/// 用 `PrintWindow(PW_RENDERFULLCONTENT)` 抓客户区。
///
/// 为什么不用 BitBlt：窗口被遮挡时会抓到别人的像素；WinUI 3 走合成器，
/// `PW_RENDERFULLCONTENT`(2) 是唯一能拿到完整内容的标志。
pub(crate) fn print_window(h: HWND) -> Option<Bitmap> {
    // 用**整窗矩形**而不是客户区：`PrintWindow` 渲染的是整个窗口（含标题栏与非客户区），
    // 按客户区开位图会把底部裁掉，看起来就像"状态栏消失了"。这个坑踩过一次。
    let mut r = RECT::default();
    unsafe { GetWindowRect(h, &mut r) };
    let (w, hgt) = (r.w(), r.h());
    if w <= 0 || hgt <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(0);
        if screen == 0 {
            return None;
        }
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -hgt;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, 0, 0);
        if hbm == 0 || bits.is_null() {
            ReleaseDC(0, screen);
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        let old = SelectObject(mem, hbm);
        let ok = PrintWindow(h, mem, 2);

        let mut rgba = vec![0u8; (w * hgt * 4) as usize];
        if ok != 0 {
            let src = std::slice::from_raw_parts(bits as *const u8, (w * hgt * 4) as usize);
            for i in (0..src.len()).step_by(4) {
                rgba[i] = src[i + 2];
                rgba[i + 1] = src[i + 1];
                rgba[i + 2] = src[i];
                rgba[i + 3] = 255;
            }
        }

        SelectObject(mem, old);
        DeleteObject(hbm);
        DeleteDC(mem);
        ReleaseDC(0, screen);

        if ok == 0 {
            return None;
        }
        Some(Bitmap { w, h: hgt, rgba })
    }
}

// ---------------------------------------------------------------- 抓图

pub(crate) struct Bitmap {
    pub(crate) w: i32,
    pub(crate) h: i32,
    pub(crate) rgba: Vec<u8>,
}

/// 从屏幕指定矩形抓一块。
pub(crate) fn grab(x: i32, y: i32, w: i32, h: i32) -> Option<Bitmap> {
    if w <= 0 || h <= 0 {
        return None;
    }
    unsafe {
        let screen = GetDC(0);
        if screen == 0 {
            return None;
        }
        let mut bi = BITMAPINFO::default();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = w;
        bi.bmiHeader.biHeight = -h; // 负数 = 自上而下
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        bi.bmiHeader.biCompression = BI_RGB;

        let mut bits: *mut c_void = std::ptr::null_mut();
        let hbm = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, 0, 0);
        if hbm == 0 || bits.is_null() {
            ReleaseDC(0, screen);
            return None;
        }
        let mem = CreateCompatibleDC(screen);
        let old = SelectObject(mem, hbm);
        let ok = BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY);

        let mut rgba = vec![0u8; (w * h * 4) as usize];
        if ok != 0 {
            let src = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize);
            for i in (0..src.len()).step_by(4) {
                rgba[i] = src[i + 2]; // B -> R
                rgba[i + 1] = src[i + 1]; // G
                rgba[i + 2] = src[i]; // R -> B
                rgba[i + 3] = 255; // GDI 不写 alpha
            }
        }

        SelectObject(mem, old);
        DeleteObject(hbm);
        DeleteDC(mem);
        ReleaseDC(0, screen);

        if ok == 0 {
            return None;
        }
        Some(Bitmap { w, h, rgba })
    }
}

pub(crate) fn save_png(bmp: &Bitmap, path: &Path) -> std::io::Result<()> {
    let f = File::create(path)?;
    let w = BufWriter::new(f);
    let mut enc = png::Encoder::new(w, bmp.w as u32, bmp.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc
        .write_header()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    wr.write_image_data(&bmp.rgba)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    Ok(())
}
