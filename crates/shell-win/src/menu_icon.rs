//! 经典 Win32 菜单项的图标列：`IconBitmap` → 预乘 BGRA 的 32bpp `HBITMAP`。
//!
//! `SetMenuItemBitmaps` 只接 `HBITMAP`，经典菜单又按预乘 alpha 混合 32bpp 位图；
//! 直通 alpha 交过去会偏亮 / 出现色边，所以先在 [`premultiplied_bgra`] 里按覆盖面积
//! 重采样并预乘，再用 `CreateDIBSection` 建图。
//!
//! `SetMenuItemBitmaps` 不接管位图所有权，菜单销毁后必须逐个 `DeleteObject`——
//! [`MenuBitmaps`] 负责记着这些句柄，调用方只要把它声明在菜单之前（菜单先销毁）即可。

use std::ffi::c_void;
use std::mem::size_of;

use cabin_core::ports::IconBitmap;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetDC,
    HBITMAP, HGDIOBJ, ReleaseDC,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{HMENU, MF_BYPOSITION, SetMenuItemBitmaps};

/// 菜单图标的 96 DPI 边长（DIP）。
const MENU_ICON_DIP: u32 = 16;
/// 位图像素边长上限：200% 缩放对应 32px，与「打开方式」应用图标同档。
const MENU_ICON_MAX_PX: u32 = 32;

/// 经典菜单图标按 16 DIP 随窗口 DPI 放大（位图尺寸是像素）。
pub(crate) fn menu_icon_edge(owner: HWND) -> u32 {
    // SAFETY: owner 是调用线程的窗口句柄；未建好（或为 NULL）时 API 返回 0，用 96 DPI 兜底。
    let dpi = unsafe { GetDpiForWindow(owner) };
    icon_edge_for_dpi(dpi)
}

/// DPI → 位图像素边长：16 DIP 四舍五入，夹在 16–32px（200% 以上不再涨，免得菜单过宽）。
fn icon_edge_for_dpi(dpi: u32) -> u32 {
    let dpi = if dpi == 0 { 96 } else { dpi };
    ((MENU_ICON_DIP as u64 * dpi as u64 + 48) / 96).clamp(16, MENU_ICON_MAX_PX as u64) as u32
}

/// 当前菜单挂着的位图句柄：`SetMenuItemBitmaps` 不接管所有权，这里统一在菜单销毁后释放。
///
/// **声明顺序**：调用方务必在菜单之后销毁菜单（先 `DestroyMenu`，函数返回时才 Drop 本结构），
/// 否则菜单还引用着已删除的位图。
#[derive(Default)]
pub(crate) struct MenuBitmaps(Vec<HBITMAP>);

impl MenuBitmaps {
    /// 给 `menu` 的第 `position` 项（按位置）挂图标；建图失败时静默跳过，该项保持无图标。
    ///
    /// 选中 / 未选中用同一张图：菜单项是普通命令，没有选中态标记要区分。
    pub(crate) fn attach(&mut self, menu: HMENU, position: u32, icon: &IconBitmap, edge: u32) {
        let Some(bitmap) = icon_menu_bitmap(icon, edge) else {
            return;
        };
        self.0.push(bitmap);
        // SAFETY: menu 与位图在菜单销毁前都有效；未选中 / 选中共用同一张图。
        unsafe {
            let _ = SetMenuItemBitmaps(menu, position, MF_BYPOSITION, Some(bitmap), Some(bitmap));
        }
    }
}

impl Drop for MenuBitmaps {
    fn drop(&mut self) {
        for bitmap in self.0.drain(..) {
            // SAFETY: 位图来自本模块的 `CreateDIBSection`，只在这里释放一次。
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
        }
    }
}

/// 图标 → 菜单用的 32bpp 预乘 BGRA DIB。
fn icon_menu_bitmap(icon: &IconBitmap, edge: u32) -> Option<HBITMAP> {
    let (width, height, pixels) = premultiplied_bgra(icon, edge)?;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: info 按 32bpp BI_RGB 填好，bits 是 CreateDIBSection 写的可写指针。
    let handle = {
        // SAFETY: 取屏幕 DC 给 CreateDIBSection 用；失败时传 None 走同一路径。
        let dc = unsafe { GetDC(None) };
        let result = if dc.is_invalid() {
            // SAFETY: info 合法，bits 是本地出参，未拿到 DC 时传 None。
            unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }
        } else {
            // SAFETY: dc 是上一行刚取得的有效 DC，其余同上。
            unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) }
        };
        if !dc.is_invalid() {
            // SAFETY: 与上面的 GetDC 配对。
            unsafe {
                let _ = ReleaseDC(None, dc);
            }
        }
        result
    }
    .ok()?;
    if bits.is_null() {
        // SAFETY: 位图已创建但没拿到像素指针，立刻释放避免泄漏。
        unsafe {
            let _ = DeleteObject(HGDIOBJ(handle.0));
        }
        return None;
    }
    // SAFETY: pixels 的长度正好是 width*height*4，与刚创建的 DIB 像素区一致。
    unsafe {
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
    }
    Some(handle)
}

/// 把图标按区域平均缩放到 `edge` × `edge`，输出预乘 alpha 的 BGRA（top-down）。
///
/// 菜单图标只有 16–24 DIP，双线性在这里反而会糊；按覆盖面积平均既保边又兼容任意
/// 源尺寸与目标尺寸。四周透明的像素保持透明，供菜单与背景混合。
fn premultiplied_bgra(bitmap: &IconBitmap, edge: u32) -> Option<(u32, u32, Vec<u8>)> {
    let (sw, sh) = (bitmap.width, bitmap.height);
    if edge == 0 || sw == 0 || sh == 0 {
        return None;
    }
    let expected = (sw as usize).checked_mul(sh as usize)?.checked_mul(4)?;
    if bitmap.pixels.len() != expected {
        return None;
    }
    let edge = edge.min(MENU_ICON_MAX_PX);
    let area = (sw as u64) * (sh as u64);
    let scale = area * 255;
    let mut out = vec![0u8; (edge * edge * 4) as usize];
    for dy in 0..edge {
        let top = dy as u64 * sh as u64;
        let bottom = top + sh as u64;
        let sy0 = top / edge as u64;
        let sy1 = bottom.div_ceil(edge as u64).min(sh as u64);
        for dx in 0..edge {
            let left = dx as u64 * sw as u64;
            let right = left + sw as u64;
            let sx0 = left / edge as u64;
            let sx1 = right.div_ceil(edge as u64).min(sw as u64);
            let mut sum = [0u64; 4];
            for sy in sy0..sy1 {
                let overlap_y = ((sy + 1) * edge as u64).min(bottom) - (sy * edge as u64).max(top);
                if overlap_y == 0 {
                    continue;
                }
                for sx in sx0..sx1 {
                    let overlap_x = ((sx + 1) * edge as u64).min(right) - (sx * edge as u64).max(left);
                    if overlap_x == 0 {
                        continue;
                    }
                    let weight = overlap_x * overlap_y;
                    let pixel = &bitmap.pixels[(sy as usize * sw as usize + sx as usize) * 4..][..4];
                    let alpha = pixel[3] as u64;
                    // 预乘再平均：直通 alpha 直接按面积混合会让半透明边缘偏暗/偏亮。
                    sum[0] += pixel[0] as u64 * alpha * weight;
                    sum[1] += pixel[1] as u64 * alpha * weight;
                    sum[2] += pixel[2] as u64 * alpha * weight;
                    sum[3] += alpha * weight;
                }
            }
            let alpha = ((sum[3] + area / 2) / area).min(255) as u8;
            let index = ((dy * edge + dx) * 4) as usize;
            for channel in 0..3 {
                let value = ((sum[channel] + scale / 2) / scale).min(255) as u8;
                // 预乘通道不能超过 alpha；四舍五入到 1 以上会破坏菜单的混合。
                out[index + channel] = value.min(alpha);
            }
            out[index + 3] = alpha;
        }
    }
    Some((edge, edge, out))
}

/// 菜单 owner 句柄：调用方没有窗口时退回 `NULL`。
pub(crate) fn owner_window(owner: isize) -> HWND {
    if owner != 0 {
        HWND(owner as *mut c_void)
    } else {
        HWND::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 菜单位图要求预乘 BGRA：2×2 缩到 1×1 时按覆盖面积平均，透明像素按 0 权重计。
    #[test]
    fn menu_bitmap_resample_premultiplies_and_averages() {
        // BGRA：红 / 蓝 / 全透明 / 绿。
        let icon = IconBitmap {
            width: 2,
            height: 2,
            pixels: vec![0, 0, 255, 255, 255, 0, 0, 255, 0, 0, 0, 0, 0, 255, 0, 255],
        };
        let (width, height, pixels) = premultiplied_bgra(&icon, 1).expect("可缩放");
        assert_eq!((width, height), (1, 1));
        assert_eq!(pixels[3], 191, "alpha 是四个像素的平均");
        assert_eq!(&pixels[..3], &[64, 64, 64], "三个不透明通道各占四分之一");
        assert!(pixels[..3].iter().all(|&channel| channel <= pixels[3]));
    }

    /// 直通 alpha 进菜单前要乘上 alpha；半透明色直接当预乘交给系统会偏亮。
    #[test]
    fn menu_bitmap_resample_premultiplies_straight_alpha() {
        let icon = IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![100, 50, 200, 128],
        };
        let (_, _, pixels) = premultiplied_bgra(&icon, 1).expect("可缩放");
        assert_eq!(pixels, vec![50, 25, 100, 128]);
    }

    /// 160 DPI（150%）下 16 DIP 对应 24px；上限 32px 防止超大缩放把菜单撑宽。
    #[test]
    fn icon_edge_scales_with_window_dpi_and_caps_at_32() {
        assert_eq!(icon_edge_for_dpi(0), 16, "没取到 DPI 时按 96 兜底");
        assert_eq!(icon_edge_for_dpi(96), 16);
        assert_eq!(icon_edge_for_dpi(120), 20, "125%");
        assert_eq!(icon_edge_for_dpi(144), 24, "150%");
        assert_eq!(icon_edge_for_dpi(192), 32, "200%");
        assert_eq!(icon_edge_for_dpi(288), 32, "300% 不再放大");
    }
}
