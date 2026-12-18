//! [cabin patch] A floating tab label for the captured-pointer drag.

use core::ffi::c_void;
use core::ptr::null_mut;

use windows_core::{BOOL, PCWSTR, PWSTR, Result, w};

use super::bindings::{
    GetDpiForWindow, HWND, LWA_ALPHA, RECT, SWP_NOACTIVATE, SWP_NOZORDER,
    SetLayeredWindowAttributes, SetWindowPos, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use super::{PhysicalCoordinates, ScreenPoint};

windows_core::link!("user32.dll" "system" fn BeginPaint(hwnd: HWND, paint: *mut PaintStruct) -> *mut c_void);
windows_core::link!("user32.dll" "system" fn EndPaint(hwnd: HWND, paint: *const PaintStruct) -> BOOL);
windows_core::link!("user32.dll" "system" fn GetClientRect(hwnd: HWND, rect: *mut RECT) -> BOOL);
windows_core::link!("user32.dll" "system" fn GetSysColor(index: i32) -> u32);
windows_core::link!("user32.dll" "system" fn GetSysColorBrush(index: i32) -> *mut c_void);
windows_core::link!("user32.dll" "system" fn FillRect(dc: *mut c_void, rect: *const RECT, brush: *mut c_void) -> i32);
windows_core::link!("user32.dll" "system" fn FrameRect(dc: *mut c_void, rect: *const RECT, brush: *mut c_void) -> i32);
windows_core::link!("user32.dll" "system" fn DrawTextW(dc: *mut c_void, text: PWSTR, length: i32, rect: *mut RECT, format: u32) -> i32);
windows_core::link!("gdi32.dll" "system" fn CreateFontW(height: i32, width: i32, escapement: i32, orientation: i32, weight: i32, italic: u32, underline: u32, strike_out: u32, charset: u32, output_precision: u32, clip_precision: u32, quality: u32, pitch_and_family: u32, face: PCWSTR) -> *mut c_void);
windows_core::link!("gdi32.dll" "system" fn SelectObject(dc: *mut c_void, object: *mut c_void) -> *mut c_void);
windows_core::link!("gdi32.dll" "system" fn DeleteObject(object: *mut c_void) -> BOOL);
windows_core::link!("gdi32.dll" "system" fn SetBkMode(dc: *mut c_void, mode: i32) -> i32);
windows_core::link!("gdi32.dll" "system" fn SetTextColor(dc: *mut c_void, color: u32) -> u32);

const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
const WS_EX_TRANSPARENT: u32 = 0x0020;
const SWP_SHOWWINDOW: u32 = 0x0040;
const WM_PAINT: u32 = 0x000f;
const WM_DPICHANGED: u32 = 0x02e0;
const COLOR_WINDOW: i32 = 5;
const COLOR_WINDOWTEXT: i32 = 8;
const COLOR_3DSHADOW: i32 = 16;
const TRANSPARENT: i32 = 1;
const DEFAULT_CHARSET: u32 = 1;
const ANTIALIASED_QUALITY: u32 = 4;
const FW_NORMAL: i32 = 400;
const DT_VCENTER: u32 = 0x0004;
const DT_SINGLELINE: u32 = 0x0020;
const DT_NOPREFIX: u32 = 0x0800;
const DT_END_ELLIPSIS: u32 = 0x8000;

const LABEL_WIDTH_DIP: i32 = 200;
const LABEL_HEIGHT_DIP: i32 = 32;
const LABEL_INSET_DIP: i32 = 10;
const LABEL_TEXT_SIZE_DIP: i32 = 13;
const POINTER_OFFSET_DIP: i32 = 12;

#[repr(C)]
struct PaintStruct {
    hdc: *mut c_void,
    erase: BOOL,
    paint_rect: RECT,
    restore: BOOL,
    inc_update: BOOL,
    reserved: [u8; 32],
}

pub(super) struct TabDragPreview(windows_window::Window);

impl TabDragPreview {
    pub(super) fn new(title: &str, point: ScreenPoint) -> Result<Self> {
        let _coordinates = PhysicalCoordinates::enter()?;
        let mut title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let window = windows_window::Window::new("")
            .style(WS_POPUP)
            .ex_style(
                WS_EX_LAYERED as u32
                    | WS_EX_TOPMOST as u32
                    | WS_EX_TOOLWINDOW as u32
                    | WS_EX_NOACTIVATE
                    | WS_EX_TRANSPARENT,
            )
            .size(LABEL_WIDTH_DIP, LABEL_HEIGHT_DIP)
            .visible(false)
            .quit_on_close(false)
            .on_message(move |hwnd, message, _, lparam| match message {
                WM_PAINT => {
                    paint(hwnd.cast(), &mut title);
                    Some(0)
                }
                WM_DPICHANGED if lparam != 0 => {
                    // Win32 supplies a RECT for the new monitor for this message only.
                    let rect = unsafe { &*(lparam as *const RECT) };
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd.cast(),
                            null_mut(),
                            rect.left,
                            rect.top,
                            rect.right - rect.left,
                            rect.bottom - rect.top,
                            (SWP_NOACTIVATE | SWP_NOZORDER) as u32,
                        );
                    }
                    Some(0)
                }
                _ => None,
            })
            .create()?;
        let hwnd = window.hwnd().cast();
        // A transparent layered window passes mouse input through even over another app.
        unsafe { SetLayeredWindowAttributes(hwnd, 0, 232, LWA_ALPHA as u32).ok()? };
        let preview = Self(window);
        preview.position(point, SWP_SHOWWINDOW)?;
        Ok(preview)
    }

    pub(super) fn move_to(&self, point: ScreenPoint) {
        let Ok(_coordinates) = PhysicalCoordinates::enter() else {
            return;
        };
        let _ = self.position(point, 0);
    }

    fn position(&self, point: ScreenPoint, flags: u32) -> Result<()> {
        let hwnd = self.0.hwnd().cast();
        let dpi = window_dpi(hwnd);
        let offset = scaled(POINTER_OFFSET_DIP, dpi);
        // Keep the pointer outside the preview and avoid activating its top-level window.
        unsafe {
            SetWindowPos(
                hwnd,
                null_mut(),
                point.x.saturating_add(offset),
                point.y.saturating_add(offset),
                scaled(LABEL_WIDTH_DIP, dpi),
                scaled(LABEL_HEIGHT_DIP, dpi),
                flags | (SWP_NOACTIVATE | SWP_NOZORDER) as u32,
            )
            .ok()
        }
    }
}

fn window_dpi(hwnd: HWND) -> i32 {
    match unsafe { GetDpiForWindow(hwnd) } {
        0 => 96,
        dpi => dpi as i32,
    }
}

fn scaled(dip: i32, dpi: i32) -> i32 {
    (dip * dpi + 48) / 96
}

fn paint(hwnd: HWND, title: &mut [u16]) {
    // The paint structure and client rect are stack locals. The OS owns the color brushes.
    unsafe {
        let mut state: PaintStruct = core::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut state);
        let mut rect = RECT::default();
        if !dc.is_null() && GetClientRect(hwnd, &mut rect).as_bool() {
            FillRect(dc, &rect, GetSysColorBrush(COLOR_WINDOW));
            FrameRect(dc, &rect, GetSysColorBrush(COLOR_3DSHADOW));
            let dpi = window_dpi(hwnd);
            let inset = scaled(LABEL_INSET_DIP, dpi);
            rect.left += inset;
            rect.right -= inset;
            let font = CreateFontW(
                -scaled(LABEL_TEXT_SIZE_DIP, dpi),
                0,
                0,
                0,
                FW_NORMAL,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                0,
                0,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            );
            let old_font = if font.is_null() {
                null_mut()
            } else {
                SelectObject(dc, font)
            };
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(dc, GetSysColor(COLOR_WINDOWTEXT));
            DrawTextW(
                dc,
                PWSTR(title.as_mut_ptr()),
                -1,
                &mut rect,
                DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            if !font.is_null() {
                if !old_font.is_null() {
                    SelectObject(dc, old_font);
                }
                let _ = DeleteObject(font);
            }
        }
        let _ = EndPaint(hwnd, &state);
    }
}
