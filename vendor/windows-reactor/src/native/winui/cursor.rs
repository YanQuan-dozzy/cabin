//! [cabin patch] 分隔线光标随 XAML 命中和指针捕获切换。

use core::ffi::c_void;
use windows_core::imp::{FactoryCache, Type};
use windows_core::{HRESULT, IInspectable, IInspectable_Vtbl, Interface, RuntimeName};

use super::native;

pub(super) fn set_horizontal_resize_cursor(
    border: &native::Border,
    enabled: bool,
) -> windows_core::Result<()> {
    let element = border.cast::<UiElementProtected>()?;
    let cursor = enabled.then(horizontal_resize_cursor).transpose()?;
    let raw_cursor = cursor
        .as_ref()
        .map_or(core::ptr::null_mut(), Interface::as_raw);
    // XAML 在命中或捕获的元素间切换光标，拖出分隔线后也无需接管整个窗口的光标。
    // SAFETY: 接口和光标都在 XAML 线程上使用，cursor 的引用在 setter 返回前有效。
    unsafe { (element.vtable().set_protected_cursor)(element.as_raw(), raw_cursor).ok() }
}

fn horizontal_resize_cursor() -> windows_core::Result<InputCursor> {
    static FACTORY: FactoryCache<InputSystemCursorClass, InputSystemCursorStatics> =
        FactoryCache::new();
    const SIZE_WEST_EAST: i32 = 10;
    // SAFETY: Create 返回 IInputSystemCursor（派生 WinRT 类的默认接口）的自有引用。
    let system_cursor: IInspectable = FACTORY.call(|factory| unsafe {
        let mut out = core::ptr::null_mut();
        (factory.vtable().create)(factory.as_raw(), SIZE_WEST_EAST, &mut out)
            .and_then(|| Type::from_abi(out))
    })?;
    system_cursor.cast()
}

// Microsoft.UI.Xaml.winmd：IUIElementProtected 的前两槽是 ProtectedCursor 的 getter/setter。
windows_core::imp::define_interface!(
    UiElementProtected,
    UiElementProtectedVtbl,
    0x8f69b9e9_1f00_5834_9bf1_a9257bed39f0
);
#[repr(C)]
pub struct UiElementProtectedVtbl {
    base: IInspectable_Vtbl,
    _get_protected_cursor: usize,
    set_protected_cursor: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
}

// Microsoft.UI.winmd：ProtectedCursor 接收基类 InputCursor 的默认接口。
windows_core::imp::define_interface!(
    InputCursor,
    IInspectable_Vtbl,
    0x359b15f9_19c2_5714_8432_75176826406b
);

enum InputSystemCursorClass {}
impl RuntimeName for InputSystemCursorClass {
    const NAME: &'static str = "Microsoft.UI.Input.InputSystemCursor";
}

windows_core::imp::define_interface!(
    InputSystemCursorStatics,
    InputSystemCursorStaticsVtbl,
    0xd3860bb6_698a_5814_aedd_c2fa8bba5a02
);
#[repr(C)]
pub struct InputSystemCursorStaticsVtbl {
    base: IInspectable_Vtbl,
    create: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT,
}
