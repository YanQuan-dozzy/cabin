//! [cabin patch] 起拖前同步构造 SoftwareBitmap。BitmapImage 的异步解码来不及进入首帧。

use core::ffi::c_void;
use windows_core::imp::{FactoryCache, Type, define_interface};
use windows_core::{
    Error, HRESULT, IInspectable, IInspectable_Vtbl, IUnknown_Vtbl, Interface, RuntimeName,
};

const E_INVALIDARG: HRESULT = HRESULT(0x8007_0057_u32 as i32);
const BGRA8: i32 = 87;
const PREMULTIPLIED: i32 = 0;

pub(super) fn software_bitmap(
    width: u32,
    height: u32,
    pixels: &[u8],
) -> windows_core::Result<IInspectable> {
    let width = i32::try_from(width).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
    let height = i32::try_from(height).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
    let size = u32::try_from(pixels.len()).map_err(|_| Error::from_hresult(E_INVALIDARG))?;
    if size == 0 || i64::from(width) * i64::from(height) != i64::from(size) / 4 || size % 4 != 0 {
        return Err(Error::from_hresult(E_INVALIDARG));
    }

    let buffer = BUFFER_FACTORY.call(|factory| unsafe {
        let mut result = core::ptr::null_mut();
        (factory.vtable().create)(factory.as_raw(), size, &mut result)
            .and_then(|| IBuffer::from_abi(result))
    })?;
    let bytes = buffer.cast::<IBufferByteAccess>()?;
    // SAFETY: Buffer owns `size` writable bytes for this scope. No other caller can access it yet.
    unsafe {
        let mut data = core::ptr::null_mut();
        (bytes.vtable().buffer)(bytes.as_raw(), &mut data).ok()?;
        if data.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let target = core::slice::from_raw_parts_mut(data, pixels.len());
        for (source, target) in pixels.chunks_exact(4).zip(target.chunks_exact_mut(4)) {
            let alpha = u16::from(source[3]);
            for channel in 0..3 {
                target[channel] = ((u16::from(source[channel]) * alpha + 127) / 255) as u8;
            }
            target[3] = source[3];
        }
        (buffer.vtable().set_length)(buffer.as_raw(), size).ok()?;
    }

    BITMAP_FACTORY.call(|factory| unsafe {
        let mut result = core::ptr::null_mut();
        (factory.vtable().create_copy_with_alpha_from_buffer)(
            factory.as_raw(),
            buffer.as_raw(),
            BGRA8,
            width,
            height,
            PREMULTIPLIED,
            &mut result,
        )
        .and_then(|| IInspectable::from_abi(result))
    })
}

// 这几张方法表来自 Windows SDK 的 WinRT 元数据。未用到的方法保留槽位。
struct Buffer;
impl RuntimeName for Buffer {
    const NAME: &'static str = "Windows.Storage.Streams.Buffer";
}
static BUFFER_FACTORY: FactoryCache<Buffer, IBufferFactory> = FactoryCache::new();
define_interface!(IBufferFactory, BufferFactoryVtbl, 0x71af914d_c10f_484b_bc50_14bc623b3a27);
#[repr(C)]
pub struct BufferFactoryVtbl {
    base: IInspectable_Vtbl,
    create: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> HRESULT,
}

define_interface!(IBuffer, BufferVtbl, 0x905a0fe0_bc53_11df_8c49_001e4fc686da);
#[repr(C)]
pub struct BufferVtbl {
    base: IInspectable_Vtbl,
    capacity: usize,
    length: usize,
    set_length: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
}

define_interface!(IBufferByteAccess, BufferByteAccessVtbl, 0x905a0fef_bc53_11df_8c49_001e4fc686da);
#[repr(C)]
pub struct BufferByteAccessVtbl {
    base: IUnknown_Vtbl,
    buffer: unsafe extern "system" fn(*mut c_void, *mut *mut u8) -> HRESULT,
}

struct SoftwareBitmap;
impl RuntimeName for SoftwareBitmap {
    const NAME: &'static str = "Windows.Graphics.Imaging.SoftwareBitmap";
}
static BITMAP_FACTORY: FactoryCache<SoftwareBitmap, ISoftwareBitmapStatics> = FactoryCache::new();
define_interface!(ISoftwareBitmapStatics, SoftwareBitmapStaticsVtbl, 0xdf0385db_672f_4a9d_806e_c2442f343e86);
#[repr(C)]
pub struct SoftwareBitmapStaticsVtbl {
    base: IInspectable_Vtbl,
    copy: usize,
    convert: usize,
    convert_with_alpha: usize,
    create_copy_from_buffer: usize,
    create_copy_with_alpha_from_buffer: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        i32,
        i32,
        i32,
        i32,
        *mut *mut c_void,
    ) -> HRESULT,
}
