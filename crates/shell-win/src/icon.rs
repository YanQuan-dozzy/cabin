//! 图标：`IShellItemImageFactory` → HBITMAP → 32bpp BGRA → `IconBitmap`。
//!
//! ## 实际文件与扩展名图标
//!
//! 「新建」菜单没有实际文件可绑定，用 `SHGetFileInfoW` 查询扩展名的系统图标。
//! 实际文件需要按项解析图标，且大图标视图需要 48/96/256px 多档尺寸，走
//! `IShellItemImageFactory::GetImage`（Explorer 自己也是这条路）。
//!
//! ## 怎么拿到 `IShellItemImageFactory`
//!
//! **`IShellItem` 对象本身实现了它**，直接 `QueryInterface`（本文件用 `cast`）。
//! 两条看起来更"正规"的路都是死的（2026-11 实测）：
//! - `IShellFolder::GetUIObjectOf(父, [子PIDL], IID_IShellItemImageFactory)` → `E_NOTIMPL`；
//! - `IShellItem::BindToHandler(BHID_SFObject, IID_IShellItemImageFactory)` → `E_NOTIMPL`。
//!
//! `GetImage` 配上 `SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK` 后，文件、文件夹、盘根三类对象
//! 都能出图（盘根不能用 `SIIGBF_THUMBNAILONLY`，会 `0x8004B200`）。
//!
//! ## 缩略图先问系统缓存
//!
//! 缩略图先走 `LocalThumbnailCache`（`IThumbnailCache::GetThumbnail`，`WTS_EXTRACT`），
//! 也就是资源管理器自己用的那份缓存：同一张图看第二次不再解码，跨进程也能复用。
//! 缓存不给（没有缩略图处理器 / 盘根）再退回 `IShellItemImageFactory`。
//! alpha 判定的三档逻辑借自 ZSDesk 的 `icons.rs`（MIT，见
//! `crates/shell-win/THIRD-PARTY-NOTICES.md`）：缓存返回的位图可能是 RGB（无 alpha）、
//! 预乘 ARGB 或直通 ARGB，一律按预乘处理会把直通图压暗一圈。

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;

use cabin_core::id::EntryId;
use cabin_core::ports::{IconBitmap, PortError, PortResult, ShellIcon};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    GetObjectW, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SHGetImageList, SHGFI_ADDOVERLAYS, SHGFI_LINKOVERLAY, SHGFI_OVERLAYINDEX, SHGFI_SYSICONINDEX,
    SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE, SHIL_SMALL,
    ISharedBitmap, IShellItem, IShellItemImageFactory, IThumbnailCache, LocalThumbnailCache,
    SHDefExtractIconW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SMALLICON,
    SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIIGBF_THUMBNAILONLY, WTSAT_ARGB, WTSAT_RGB, WTS_EXTRACT, WTS_ALPHATYPE,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
use windows::core::{HSTRING, Interface};

use crate::com::{self, map_error};

/// 取一个项的图标。
///
/// `px` 是**像素**边长，不是 DIP：调用方按 DPI 缩放后再传（见 `Tokens::icon_px`）。
///
/// 本地项会顺带问一次系统角标（`SHGFI_OVERLAYINDEX`）：有角标就额外从系统图像列表
/// 取一张合成图（`badged`），同时仍交出不带角标的那张——同扩展名的其它文件要用它。
pub(crate) fn load(id: &EntryId, px: u32) -> PortResult<ShellIcon> {
    let path = id.as_path();
    if let Some(path) = path.filter(|path| {
        path.extension().and_then(|s| s.to_str()).is_some_and(is_link)
    }) {
        if let Ok(bitmap) = link_icon(path, px) {
            // 快捷方式箭头已经合成在这张图里，再叠一次会画两个箭头。
            return Ok(ShellIcon {
                bitmap,
                badged: None,
                overlay: overlay_of(path),
            });
        }
    }
    let item = com::item(id)?;
    let bitmap = image_of(&item, px, SIIGBF(SIIGBF_ICONONLY.0 | SIIGBF_BIGGERSIZEOK.0))?;
    // 普通文件 / 目录 / 盘根都可能带角标（OneDrive 同步状态、共享标记）。
    let overlay = path.and_then(overlay_of);
    let badged = match (overlay, path) {
        (Some(overlay), Some(path)) => overlay_icon(path, px, overlay),
        _ => None,
    };
    Ok(ShellIcon {
        bitmap,
        badged,
        overlay,
    })
}

/// 只问一个项的系统角标号，供图标缓存分桶用。非本地项（虚拟命名空间）没有角标。
pub(crate) fn overlay(id: &EntryId) -> Option<u8> {
    id.as_path().and_then(overlay_of)
}

/// 只问角标号，不取图：`iIcon` 的高字节是一基的角标索引，0 表示没有。
///
/// 不带 `SHGFI_ICON` 就不会产生要释放的 HICON；这条路径在图标按扩展名去重后
/// 每个请求只走一次，代价是一次本地 Shell 查询。
fn overlay_of(path: &std::path::Path) -> Option<u8> {
    let name = HSTRING::from(path.as_os_str());
    let mut info = SHFILEINFOW::default();
    // SAFETY: 路径与输出结构体在同步调用期间有效；不请求 HICON，无句柄需要释放。
    let result = unsafe {
        SHGetFileInfoW(
            &name,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_OVERLAYINDEX,
        )
    };
    if result == 0 {
        return None;
    }
    let overlay = (info.iIcon as u32) >> 24;
    (1..=15).contains(&overlay).then_some(overlay as u8)
}

/// 从系统图像列表取「图标 + 指定角标」的合成图。
///
/// 角标只能由 Shell 的图像列表合成：`IShellItemImageFactory` 出来的图不带角标。
/// 取不到（列表没准备好、索引越界、jumbo 档位不支持角标）返回 `None`，调用方退回
/// 不带角标的图标。
fn overlay_icon(path: &std::path::Path, px: u32, overlay: u8) -> Option<IconBitmap> {
    // jumbo 图像列表不提供叠加索引：`ILD_… | (overlay << 8)` 在这一档被忽略，
    // `GetIcon` 照样成功，只是返回**不带角标**的图。把它当成合成结果会让 `load()`
    // 把 `badged` 填成 `Some(无角标图)`——不是"退回无角标"，而是谎报已有角标。
    // 大图标档位（192/256）直接交回 `None`，由 UI 用无角标图标；`overlay` 仍带出去，
    // 需要时 UI 可以自己画。这是平台限制。
    if px > 48 {
        return None;
    }
    let name = HSTRING::from(path.as_os_str());
    let mut info = SHFILEINFOW::default();
    let size = if px <= 16 { SHGFI_SMALLICON } else { SHGFI_LARGEICON };
    // SAFETY: 同一路径在同步调用期间有效；只读索引，不产生 HICON。
    let result = unsafe {
        SHGetFileInfoW(
            &name,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_OVERLAYINDEX | size,
        )
    };
    if result == 0 {
        return None;
    }
    // 低 24 位是图标索引，高字节是角标——这里要的是不带角标的基础图标号。
    let index = (info.iIcon as u32) & 0x00ff_ffff;
    let list = if px > 32 {
        SHIL_EXTRALARGE
    } else if px > 16 {
        SHIL_LARGE
    } else {
        SHIL_SMALL
    };
    // SAFETY: 索引取自上面的 SHGetFileInfoW；GetIcon 返回独立 HICON，由 take_hicon 释放。
    let icon = unsafe {
        SHGetImageList::<IImageList>(list as i32).and_then(|images| {
            images.GetIcon(index as i32, ILD_TRANSPARENT.0 | ((overlay as u32) << 8))
        })
    };
    icon.ok().and_then(|icon| take_hicon(icon).ok())
}

fn is_link(extension: &str) -> bool {
    extension.eq_ignore_ascii_case("lnk") || extension.eq_ignore_ascii_case("url")
}

/// Shell 在系统图像列表中保存目标图标及独立的叠加索引。小图直接用已合成的 HICON。
fn link_icon(path: &std::path::Path, px: u32) -> PortResult<IconBitmap> {
    let name = HSTRING::from(path.as_os_str());
    let size = if px <= 16 { SHGFI_SMALLICON } else { SHGFI_LARGEICON };
    let mut info = SHFILEINFOW::default();
    // SAFETY: 路径与输出结构体在同步调用期间有效，返回的系统图像列表归 Shell 所有。
    let result = unsafe {
        SHGetFileInfoW(
            &name,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_ADDOVERLAYS | SHGFI_SYSICONINDEX | SHGFI_OVERLAYINDEX | size,
        )
    };
    if result == 0 {
        return Err(PortError::Io("读取快捷方式图标失败".into()));
    }
    let index = info.iIcon as u32;
    let overlay = index >> 24;
    if px > 32 && (1..=15).contains(&overlay) {
        let base = (index & 0x00ff_ffff) as i32;
        let larger = if px > 48 {
            match image_list_icon(base, overlay as u8, SHIL_JUMBO as i32) {
                // 旧式小图标在 jumbo 列表里是 48px 组合图原样贴在 256px 画布左上角，
                // 并未放大；直接交出去在图标格子里只剩一小块。改取 48px 组合图并放大，
                // 与资源管理器对旧图标的表现一致。
                Some(bitmap) if !legacy_jumbo(&bitmap) => Some(bitmap),
                _ => image_list_icon(base, overlay as u8, SHIL_EXTRALARGE as i32)
                    .map(|small| upscale_icon(&small, px)),
            }
        } else {
            image_list_icon(base, overlay as u8, SHIL_EXTRALARGE as i32)
        };
        if let Some(bitmap) = larger {
            // SAFETY: 大图已取到，释放 SHGetFileInfoW 的小图副本。
            unsafe { let _ = DestroyIcon(info.hIcon); }
            return Ok(bitmap);
        }
    }
    take_hicon(info.hIcon)
}

/// 从系统图像列表取「基础图标索引 + 叠加角标」的合成图。失败返回 `None`。
fn image_list_icon(index: i32, overlay: u8, list: i32) -> Option<IconBitmap> {
    // SAFETY: 高字节为一基角标号，低 24 位为图标索引。GetIcon 返回独立副本。
    let icon = unsafe {
        SHGetImageList::<IImageList>(list).and_then(|images| {
            images.GetIcon(index, ILD_TRANSPARENT.0 | ((overlay as u32) << 8))
        })
    };
    icon.ok().and_then(|icon| take_hicon(icon).ok())
}

/// `SHIL_JUMBO` 返回的 256px 位图是否只是把旧式小图标贴在左上角。
///
/// 没有 256px 资源的图标，jumbo 列表不会放大它，只把约 48px 的组合图贴在画布左上角；
/// 且这枚小图会随进程 DPI 感知缩放（125% 时约 55×49px），所以不能写死 48px 边界，
/// 按「内容包围盒相对画布足够小、且贴着左上角」判定。正常 256px 图标（有高清资源的
/// 快捷方式）会铺满画布，不会命中。
fn legacy_jumbo(bitmap: &IconBitmap) -> bool {
    if bitmap.width < 96 || bitmap.height < 96 {
        return false;
    }
    let (width, height) = (bitmap.width as usize, bitmap.height as usize);
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0usize, 0usize);
    for y in 0..height {
        for x in 0..width {
            if bitmap.pixels[(y * width + x) * 4 + 3] == 0 {
                continue;
            }
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    if right == 0 || bottom == 0 {
        return false;
    }
    let small = right <= width * 2 / 3 && bottom <= height * 2 / 3;
    let anchored = left <= width / 4 && top <= height / 4;
    small && anchored
}

/// 把旧式小图标放大到请求边长（上限 256px）。
///
/// 在预乘 alpha 空间做双线性插值再还原直通 alpha，避免透明边缘混入黑色产生色边；
/// 放大倍数通常为 2–5（48 → 96/192/256），与 Shell 自己放大旧图标的观感一致。
fn upscale_icon(bitmap: &IconBitmap, px: u32) -> IconBitmap {
    let edge = px.clamp(1, 256);
    let (sw, sh) = (bitmap.width as usize, bitmap.height as usize);
    let (dw, dh) = (edge as usize, edge as usize);
    if sw == 0 || sh == 0 || bitmap.pixels.len() < sw * sh * 4 {
        return bitmap.clone();
    }
    if sw == dw && sh == dh {
        return bitmap.clone();
    }
    let sample = |x: usize, y: usize| -> [f32; 4] {
        let offset = (y.min(sh - 1) * sw + x.min(sw - 1)) * 4;
        let pixel = &bitmap.pixels[offset..offset + 4];
        let alpha = pixel[3] as f32 / 255.0;
        [
            pixel[0] as f32 * alpha,
            pixel[1] as f32 * alpha,
            pixel[2] as f32 * alpha,
            pixel[3] as f32,
        ]
    };
    let mut pixels = vec![0u8; dw * dh * 4];
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;
    for y in 0..dh {
        let fy = ((y as f32 + 0.5) * scale_y - 0.5).max(0.0);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let ty = fy - y0 as f32;
        for x in 0..dw {
            let fx = ((x as f32 + 0.5) * scale_x - 0.5).max(0.0);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let tx = fx - x0 as f32;
            let (p00, p10) = (sample(x0, y0), sample(x1, y0));
            let (p01, p11) = (sample(x0, y1), sample(x1, y1));
            let mut blended = [0f32; 4];
            for (channel, value) in blended.iter_mut().enumerate() {
                let top = p00[channel] * (1.0 - tx) + p10[channel] * tx;
                let bottom = p01[channel] * (1.0 - tx) + p11[channel] * tx;
                *value = top * (1.0 - ty) + bottom * ty;
            }
            let alpha = blended[3].clamp(0.0, 255.0);
            let offset = (y * dw + x) * 4;
            if alpha > 0.0 {
                let ratio = alpha / 255.0;
                for channel in 0..3 {
                    pixels[offset + channel] =
                        (blended[channel] / ratio).round().clamp(0.0, 255.0) as u8;
                }
            }
            pixels[offset + 3] = alpha.round() as u8;
        }
    }
    IconBitmap {
        width: edge,
        height: edge,
        pixels,
    }
}

/// 不需要访问实际文件，按扩展名取系统小图标或大图标。
pub(crate) fn load_file_type(extension: &str, px: u32) -> PortResult<IconBitmap> {
    let extension = extension.trim_start_matches('.');
    let name = HSTRING::from(format!("File.{extension}"));
    let size = if px <= 16 {
        SHGFI_SMALLICON
    } else {
        SHGFI_LARGEICON
    };
    let mut info = SHFILEINFOW::default();
    // SAFETY: USEFILEATTRIBUTES 只使用扩展名和普通文件属性，不检查示例文件是否存在。
    let result = unsafe {
        SHGetFileInfoW(
            &name,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | size
                | if is_link(extension) { SHGFI_LINKOVERLAY } else { Default::default() },
        )
    };
    if result == 0 {
        return Err(PortError::Io("读不到文件类型图标".to_string()));
    }
    take_hicon(info.hIcon)
}

/// 通用文件夹图标（新建菜单的「文件夹」与位置下拉用）。
///
/// 传 `FILE_ATTRIBUTE_DIRECTORY` + `SHGFI_USEFILEATTRIBUTES`：不要求磁盘上真有同名项，
/// 只取系统为该属性显示的文件夹图标。
pub(crate) fn load_folder(px: u32) -> PortResult<IconBitmap> {
    let name = HSTRING::from("Folder");
    let size = if px <= 16 {
        SHGFI_SMALLICON
    } else {
        SHGFI_LARGEICON
    };
    let mut info = SHFILEINFOW::default();
    // SAFETY: 名称与输出结构体在调用期间有效；成功时 `hIcon` 由 `take_hicon` 释放。
    let result = unsafe {
        SHGetFileInfoW(
            &name,
            FILE_ATTRIBUTE_DIRECTORY,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_USEFILEATTRIBUTES | SHGFI_ICON | size,
        )
    };
    if result == 0 {
        return Err(PortError::Io("读不到文件夹图标".to_string()));
    }
    take_hicon(info.hIcon)
}

/// 读取 `ShellNew\IconPath` 显式指定的图标资源，兼容文件内的负数资源 ID。
pub(crate) fn load_registered(location: &str, px: u32) -> PortResult<IconBitmap> {
    let (file, index) = location
        .rsplit_once(',')
        .and_then(|(file, index)| Some((file, index.trim().parse::<i32>().ok()?)))
        .unwrap_or((location, 0));
    let mut path = PathBuf::from(file.trim().trim_start_matches('@').trim_matches('"'));
    if !path.is_absolute() {
        let resource = path
            .file_name()
            .filter(|name| *name == path.as_os_str())
            .ok_or_else(|| PortError::Io("新建项目的图标资源路径无效".to_string()))?;
        // 部分系统注册项只指定 DLL 名。按系统目录解析，避免由当前工作目录决定图标来源。
        let system_root = std::env::var_os("SystemRoot")
            .ok_or_else(|| PortError::Io("找不到 Windows 系统目录".to_string()))?;
        path = PathBuf::from(system_root).join("System32").join(resource);
    }
    load_location(&path, index, px)
}

/// 从指定文件的图标资源里取一张图（`SHDefExtractIconW`）。
///
/// 路径来自注册项或 `IAssocHandler::GetIconLocation`；`index` 允许为负的资源 ID。
pub(crate) fn load_location(path: &std::path::Path, index: i32, px: u32) -> PortResult<IconBitmap> {
    let name = HSTRING::from(path.as_os_str());
    let mut icon = HICON::default();
    // SAFETY: 字符串和 HICON 出参均在调用期间有效。低字指定首个出参所需的像素尺寸。
    let result = unsafe {
        SHDefExtractIconW(&name, index, 0, Some(&mut icon), None, px.clamp(1, 256))
    };
    if let Err(error) = result.ok() {
        if !icon.is_invalid() {
            // SAFETY: 若提取失败前写出了句柄，仍由调用方释放。
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
        return Err(map_error(error));
    }
    take_hicon(icon)
}

/// 按路径取 Shell 为该文件显示的图标（快捷方式解析到目标，程序取可执行文件图标）。
pub(crate) fn load_path_icon(path: &std::path::Path, px: u32) -> PortResult<IconBitmap> {
    let name = HSTRING::from(path.as_os_str());
    let size = if px <= 16 { SHGFI_SMALLICON } else { SHGFI_LARGEICON };
    let mut info = SHFILEINFOW::default();
    // SAFETY: 路径与输出结构体在同步调用期间有效；成功时 `hIcon` 由 `take_hicon` 释放。
    let result = unsafe {
        SHGetFileInfoW(
            &name,
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut info),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | size,
        )
    };
    if result == 0 {
        return Err(PortError::Io("读不到文件图标".to_string()));
    }
    take_hicon(info.hIcon)
}

/// 把菜单项上挂着的 `HBITMAP` 拷成独立位图。
///
/// 调用方持有句柄；这里只读像素，不释放它。菜单位图经常没有 alpha 通道（旧图标把
/// 透明区涂成背景色，alpha 全 0），按像素实测决定是否补 alpha，而不是一律当预乘。
pub(crate) fn bitmap_from_hbitmap(handle: HBITMAP) -> PortResult<IconBitmap> {
    to_icon_with(handle, Some(WTS_ALPHATYPE(0)))
}

fn take_hicon(icon: HICON) -> PortResult<IconBitmap> {
    if icon.is_invalid() {
        return Err(PortError::Io("Shell 未返回有效图标".to_string()));
    }
    let mut info = ICONINFO::default();
    // SAFETY: GetIconInfo 新建由调用方释放的位图。原 HICON 用完即释放。
    let result = unsafe {
        let result = GetIconInfo(icon, &mut info);
        let _ = DestroyIcon(icon);
        result
    };
    result.map_err(map_error)?;
    let result = pixels_from_icon(&info);
    for bitmap in [info.hbmColor, info.hbmMask] {
        if !bitmap.is_invalid() {
            // SAFETY: GetIconInfo 交给调用方的位图仅在这里释放。
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
        }
    }
    result
}

fn pixels_from_icon(info: &ICONINFO) -> PortResult<IconBitmap> {
    let (width, height, mut pixels) = if info.hbmColor.is_invalid() {
        // 单色图标只有一个双倍高度的位图。前半是 AND 掩码，后半是黑白像素。
        let (width, mask_height, mut mask) = read_pixels(info.hbmMask)?;
        if mask_height % 2 != 0 {
            return Err(PortError::Io("单色图标的透明掩码高度无效".to_string()));
        }
        let height = mask_height / 2;
        let mut pixels = mask.split_off(width as usize * height as usize * 4);
        apply_icon_mask(&mut pixels, &mask);
        (width, height, pixels)
    } else {
        let (width, height, mut pixels) = read_pixels(info.hbmColor)?;
        if pixels.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0) {
            if classify_pixels(&pixels, WTSAT_ARGB) == AlphaMode::Premultiplied {
                unpremultiply(&mut pixels);
            }
        } else {
            // 旧图标的颜色位图没有 alpha，透明区域要从单独的 AND 掩码读。
            let (mask_width, mask_height, mask) = read_pixels(info.hbmMask)?;
            if (width, height) != (mask_width, mask_height) {
                return Err(PortError::Io("图标和透明掩码的尺寸不一致".to_string()));
            }
            apply_icon_mask(&mut pixels, &mask);
        }
        (width, height, pixels)
    };
    // 全透明像素的颜色可能是旧掩码留下的值，避免缩放时产生色边。
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if pixel[3] == 0 {
            pixel.fill(0);
        }
    }
    Ok(IconBitmap {
        width,
        height,
        pixels,
    })
}

fn apply_icon_mask(pixels: &mut [u8], mask: &[u8]) {
    for (pixel, bit) in pixels
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(mask.as_chunks::<4>().0)
    {
        // AND 位是 1 时保留背景，转换成全透明像素。
        pixel[3] = if bit[0] == 0 { 255 } else { 0 };
    }
}

/// 取一个项的缩略图。
///
/// `Ok(None)` = 这个项**没有**缩略图（文本文件、没有处理器、盘根），不是错误：
/// `SIIGBF_THUMBNAILONLY` 在无图可给时就是失败，把它当错误会污染整条加载管线。
pub(crate) fn load_thumbnail(id: &EntryId, px: u32) -> PortResult<Option<IconBitmap>> {
    let item = com::item(id)?;
    // 系统缓存命中就不要再去解码原图：这是与资源管理器共享的缓存，
    // 大目录里滚回去看同一批图片时差别很明显。
    if let Some(bitmap) = system_thumbnail(&item, px) {
        return Ok(Some(bitmap));
    }
    match image_of(
        &item,
        px,
        SIIGBF(SIIGBF_THUMBNAILONLY.0 | SIIGBF_BIGGERSIZEOK.0),
    ) {
        Ok(bitmap) => Ok(Some(bitmap)),
        // Shell 侧的失败在这里都按"没有缩略图"处理；真正的 COM 不可用会在 `com::item` 那步
        // 返回 Io / NotFound，那种错误仍然冒泡。
        Err(PortError::Shell { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn image_of(item: &IShellItem, px: u32, flags: SIIGBF) -> PortResult<IconBitmap> {
    // SAFETY: 只做一次 QueryInterface，不转移所有权。
    let factory: IShellItemImageFactory = item.cast().map_err(map_error)?;

    let edge = px.min(i32::MAX as u32) as i32;
    let size = SIZE {
        cx: edge,
        cy: edge,
    };

    // SAFETY: factory 有效；返回的 HBITMAP 由我们负责 DeleteObject。
    let handle = unsafe { factory.GetImage(size, flags) }.map_err(map_error)?;
    // `GetImage` 的契约就是预乘 alpha，不需要再判。
    let result = to_icon_with(handle, None);
    // SAFETY: 句柄来自 GetImage，且只在这里释放一次（成功与失败都要释放）。
    unsafe {
        let _ = DeleteObject(HGDIOBJ(handle.0));
    }
    result
}

/// 系统缩略图缓存 → 位图。拿不到就返回 `None`，调用方退回 `GetImage`。
///
/// `WTS_EXTRACT` 允许缓存按需生成缩略图（与资源管理器同一份缓存）。
/// 这里不关心"为什么没有"：没有处理器、盘根、被策略禁用都只是"没缩略图"。
fn system_thumbnail(item: &IShellItem, px: u32) -> Option<IconBitmap> {
    // 缓存对象按线程复用：每张缩略图都 `CoCreateInstance` 一次纯属浪费，
    // 而它只在 Shell 线程上用（STA 单线程），不需要加锁。
    thread_local! {
        static CACHE: RefCell<Option<IThumbnailCache>> = const { RefCell::new(None) };
    }
    CACHE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            // SAFETY: Shell 线程已初始化 STA；CLSID 是进程内缩略图缓存。
            *slot = unsafe {
                CoCreateInstance(&LocalThumbnailCache, None, CLSCTX_INPROC_SERVER)
            }
            .ok();
        }
        let cache = slot.as_ref()?.clone();
        thumbnail_from(&cache, item, px)
    })
}

fn thumbnail_from(cache: &IThumbnailCache, item: &IShellItem, px: u32) -> Option<IconBitmap> {
    let mut shared: Option<ISharedBitmap> = None;
    // SAFETY: 出参在栈上，调用期间有效；成功后 `shared` 拥有位图。
    unsafe {
        cache.GetThumbnail(
            item,
            px,
            WTS_EXTRACT,
            Some(&mut shared as *mut Option<ISharedBitmap>),
            None,
            None,
        )
    }
    .ok()?;
    let shared = shared?;
    // 缓存会给出三种 alpha 约定，先问清楚再转换。
    // SAFETY: `shared` 是刚拿到的有效接口；读格式没有副作用。
    let kind = unsafe { shared.GetFormat() }.unwrap_or(WTS_ALPHATYPE(0));
    // SAFETY: Detach 把 HBITMAP 的所有权交给我们（与 ISharedBitmap 脱钩）。
    let handle = unsafe { shared.Detach() }.ok()?;
    let result = to_icon_with(handle, Some(kind));
    // SAFETY: 句柄来自 Detach，只在这里释放一次。
    unsafe {
        let _ = DeleteObject(HGDIOBJ(handle.0));
    }
    result.ok()
}

/// HBITMAP → 32bpp BGRA 像素（top-down）。
///
/// `alpha = None` 表示调用方保证是预乘（`IShellItemImageFactory` 的契约）；
/// `Some(kind)` 用于缩略图缓存，按像素实测决定怎么解释 alpha。
fn to_icon_with(handle: HBITMAP, alpha: Option<WTS_ALPHATYPE>) -> PortResult<IconBitmap> {
    let (width, height, mut pixels) = read_pixels(handle)?;
    match alpha {
        None => unpremultiply(&mut pixels),
        Some(kind) => match classify_pixels(&pixels, kind) {
            AlphaMode::Opaque => make_opaque(&mut pixels),
            // 已经是直通数据，原样交给 PNG 编码器。
            AlphaMode::Straight => {}
            AlphaMode::Premultiplied => unpremultiply(&mut pixels),
        },
    }
    Ok(IconBitmap {
        width,
        height,
        pixels,
    })
}

fn read_pixels(handle: HBITMAP) -> PortResult<(u32, u32, Vec<u8>)> {
    let mut bitmap = BITMAP::default();
    // SAFETY: 标准 GetObjectW 用法，传入与 BITMAP 等长（更大）的缓冲区。
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(handle.0),
            size_of::<BITMAP>() as i32,
            Some(&mut bitmap as *mut BITMAP as *mut c_void),
        )
    };
    if got == 0 || bitmap.bmWidth <= 0 || bitmap.bmHeight <= 0 {
        return Err(PortError::Io("读不到位图尺寸".to_string()));
    }

    let width = bitmap.bmWidth as u32;
    let height = bitmap.bmHeight as u32;

    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = bitmap.bmWidth;
    // 负高度 = top-down。正高度会让 GetDIBits 从最后一行往上写，整张图是倒的；
    // 这个错误在纯色块上根本看不出来，只有带文字的图标才显形。
    info.bmiHeader.biHeight = -bitmap.bmHeight;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB.0;

    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    // GetDIBits 需要一个 DC。对 BI_RGB 的 32bpp DIB 来说屏幕 DC 没有额外作用，但传 null
    // 属于"文档没保证"的用法，取一个再还回去更稳。
    // SAFETY: GetDC/ReleaseDC 成对；缓冲区长度与 BITMAPINFO 一致。
    let dc: HDC = unsafe { GetDC(None) };
    // SAFETY: pixels 的长度正好是 width*height*4（biBitCount=32），且 info 已填好尺寸。
    let lines = unsafe {
        GetDIBits(
            dc,
            handle,
            0,
            height,
            Some(pixels.as_mut_ptr() as *mut c_void),
            &mut info,
            DIB_RGB_COLORS,
        )
    };
    if !dc.is_invalid() {
        // SAFETY: 与上面的 GetDC 配对。
        unsafe {
            let _ = ReleaseDC(None, dc);
        }
    }
    if lines == 0 {
        return Err(PortError::Io("GetDIBits 失败".to_string()));
    }
    Ok((width, height, pixels))
}

/// 缩略图缓存位图的 alpha 约定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AlphaMode {
    /// 没有 alpha 通道（`WTSAT_RGB`）：每个像素都按不透明处理。
    Opaque,
    /// 预乘（`c' = c*a/255`）：要先还原成直通。
    Premultiplied,
    /// 直通：`c` 与 `a` 各自独立，原样可用。
    Straight,
}

/// 按声明 + 像素实测判断 alpha 约定。
///
/// 预乘的硬约束是每个通道 `c <= a`；有任何一个通道超过 alpha，就只能是直通数据。
/// 反过来不成立（直通图恰好满足 `c <= a` 时会被当成预乘），但这种图在预乘还原后
/// 只是把颜色压回不超过 255，肉眼不可见；而把预乘图当直通会整体偏亮，更明显。
fn classify_pixels(pixels: &[u8], kind: WTS_ALPHATYPE) -> AlphaMode {
    if kind == WTSAT_RGB {
        return AlphaMode::Opaque;
    }
    let mut any_alpha = kind == WTSAT_ARGB;
    for pixel in pixels.as_chunks::<4>().0 {
        let alpha = pixel[3];
        if alpha != 0 {
            any_alpha = true;
            if pixel[0] > alpha || pixel[1] > alpha || pixel[2] > alpha {
                return AlphaMode::Straight;
            }
        }
    }
    if any_alpha {
        return AlphaMode::Premultiplied;
    }
    // 一个 alpha 位都没有：要么是 RGB 数据没声明格式，要么整张图全透明。
    // 全透明的 ARGB 按直通处理——否则补 alpha=255 会得到一块黑方块。
    if kind == WTSAT_ARGB {
        AlphaMode::Straight
    } else {
        AlphaMode::Opaque
    }
}

/// 没有 alpha 通道的位图：补满 alpha，保留颜色。
fn make_opaque(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
}

/// 把预乘 alpha 还原成直通 alpha（原地）。
///
/// Shell 给的是预乘位图（`c' = c*a/255`），而 PNG 与 `WriteableBitmap` 都按直通解释。
/// 不还原的话，所有半透明像素（图标的抗锯齿边）会偏暗一圈，看着像"图标有黑边"。
fn unpremultiply(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = pixel[3] as u32;
        match alpha {
            0 => {
                // 全透明像素的彩色分量没有意义，但留着会参与双线性插值，清掉更干净。
                pixel[0] = 0;
                pixel[1] = 0;
                pixel[2] = 0;
            }
            255 => {}
            _ => {
                for channel in &mut pixel[..3] {
                    let value = (*channel as u32 * 255 + alpha / 2) / alpha;
                    *channel = value.min(255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unpremultiply_restores_mid_alpha() {
        // alpha=128 的预乘值 64 对应原始 128（64*255/128 = 127.5 → 128）。
        let mut pixels = vec![64, 32, 128, 128];
        unpremultiply(&mut pixels);
        assert_eq!(pixels, vec![128, 64, 255, 128]);
    }

    #[test]
    fn opaque_pixels_are_untouched() {
        let mut pixels = vec![10, 20, 30, 255];
        unpremultiply(&mut pixels);
        assert_eq!(pixels, vec![10, 20, 30, 255]);
    }

    #[test]
    fn rgb_thumbnails_are_treated_as_opaque() {
        // WTSAT_RGB：高字节不是 alpha，不能拿来当 0 处理（否则整张图变黑）。
        let pixels = vec![10, 20, 30, 0, 40, 50, 60, 0];
        assert_eq!(classify_pixels(&pixels, WTSAT_RGB), AlphaMode::Opaque);
        let mut opaque = pixels.clone();
        make_opaque(&mut opaque);
        assert_eq!(opaque, vec![10, 20, 30, 255, 40, 50, 60, 255]);
    }

    #[test]
    fn premultiplied_thumbnails_are_detected_by_channel_bounds() {
        // 预乘：每个通道都不超过 alpha。
        let pixels = vec![64, 32, 128, 128];
        assert_eq!(
            classify_pixels(&pixels, WTSAT_ARGB),
            AlphaMode::Premultiplied
        );
        // 直通：红色 200 > alpha 128，预乘不可能出现。
        let pixels = vec![200, 100, 50, 128];
        assert_eq!(classify_pixels(&pixels, WTSAT_ARGB), AlphaMode::Straight);
    }

    #[test]
    fn fully_transparent_argb_stays_transparent() {
        // 声明了 ARGB 就按有 alpha 处理：全 0 的图还原后仍是全透明，
        // 不会因为"补 alpha=255"变成一块黑方块。
        let mut pixels = vec![0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(classify_pixels(&pixels, WTSAT_ARGB), AlphaMode::Premultiplied);
        unpremultiply(&mut pixels);
        assert_eq!(pixels, vec![0, 0, 0, 0, 0, 0, 0, 0]);

        // 没声明格式且 alpha 全 0：没有可用信息，按不透明处理（icon 的常见情形）。
        assert_eq!(classify_pixels(&pixels, WTS_ALPHATYPE(0)), AlphaMode::Opaque);
    }

    #[test]
    fn transparent_pixels_lose_their_color() {
        let mut pixels = vec![7, 8, 9, 0];
        unpremultiply(&mut pixels);
        assert_eq!(pixels, vec![0, 0, 0, 0]);
    }

    #[test]
    fn legacy_jumbo_requires_small_content_anchored_top_left() {
        let canvas = |width: u32, height: u32, art: &[(u32, u32)]| {
            let mut pixels = vec![0u8; (width * height * 4) as usize];
            for &(x, y) in art {
                let offset = ((y * width + x) * 4) as usize;
                pixels[offset..offset + 4].copy_from_slice(&[10, 20, 30, 255]);
            }
            IconBitmap { width, height, pixels }
        };
        // 旧式 48px 组合图贴在 256 画布左上角 = 旧图标
        assert!(legacy_jumbo(&canvas(256, 256, &[(0, 9), (43, 47)])));
        // DPI 感知下同一枚旧图会放大到约 55×49，仍是左上角小图
        assert!(legacy_jumbo(&canvas(256, 256, &[(0, 11), (54, 59)])));
        // 画布本身不够大、或内容铺开/偏离左上角，都不算旧图标
        assert!(!legacy_jumbo(&canvas(48, 48, &[(0, 0)])));
        assert!(!legacy_jumbo(&canvas(256, 256, &[(0, 0), (180, 180)])));
        assert!(!legacy_jumbo(&canvas(256, 256, &[(0, 0), (172, 10)])));
        assert!(!legacy_jumbo(&canvas(256, 256, &[(80, 80), (100, 100)])));
        let mut faint = canvas(256, 256, &[(0, 0)]);
        faint.pixels[(200 * 256 + 200) * 4 + 3] = 1;
        assert!(!legacy_jumbo(&faint), "低 alpha 边缘像素也算内容");
    }

    #[test]
    fn upscale_icon_fills_requested_edge_and_keeps_straight_alpha_color() {
        let mut pixels = Vec::with_capacity(48 * 48 * 4);
        for _ in 0..48 * 48 {
            pixels.extend_from_slice(&[200, 100, 50, 128]);
        }
        let source = IconBitmap { width: 48, height: 48, pixels };
        let scaled = upscale_icon(&source, 192);
        assert_eq!((scaled.width, scaled.height), (192, 192));
        assert_eq!(scaled.pixels.len(), 192 * 192 * 4);
        // 直通色经预乘插值再还原后不应变暗，也不应被透明区的黑色污染
        let offset = (96 * 192 + 96) * 4;
        let pixel = &scaled.pixels[offset..offset + 4];
        assert_eq!(pixel[3], 128);
        assert!(
            pixel[0].abs_diff(200) <= 1
                && pixel[1].abs_diff(100) <= 1
                && pixel[2].abs_diff(50) <= 1,
            "直通色被插值改变：{pixel:?}"
        );
        // 已经是目标尺寸就不重采样
        assert_eq!(upscale_icon(&scaled, 192).pixels, scaled.pixels);
    }
}
