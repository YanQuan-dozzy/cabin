//! [cabin patch] 用 XAML 的实际布局位置对齐独立的原生子窗口。

use super::*;
use core::ffi::c_void;
use windows_core::imp::Type;

pub(super) fn root_origin(element: &native::UIElement) -> windows_core::Result<[f64; 2]> {
    let transform = element.TransformToRoot()?.cast::<GeneralTransform>()?;
    let bounds = transform.bounds(DipRect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 })?;
    Ok([f64::from(bounds.x), f64::from(bounds.y)])
}

windows_core::link!("user32.dll" "system" fn GetClientRect(hwnd: native::HWND, rect: *mut native::RECT) -> windows_core::BOOL);
windows_core::link!("user32.dll" "system" fn ScreenToClient(hwnd: native::HWND, point: *mut native::POINT) -> windows_core::BOOL);

impl WinUiAdapter {
    pub(super) fn set_native_bounds_observer(
        &mut self,
        object: ObjectId,
        callback: Option<&Callback<Option<NativeBounds>>>,
    ) -> Result<(), WinUiError> {
        let Some(callback) = callback else {
            self.native_bounds_observers.remove(&object);
            return Ok(());
        };
        if let Some(observer) = self.native_bounds_observers.get(&object) {
            // A component can redeclare its callback in response to a bounds event. Replaying
            // the unchanged bounds here would enqueue a new render for that same event.
            observer.state.callback.replace(callback.clone());
        } else {
            let observer = NativeBoundsObserver::new(
                self.ui_element(object)?,
                Rc::clone(&self.windows),
                callback.clone(),
            )?;
            self.native_bounds_observers.insert(object, observer);
        }
        Ok(())
    }
}

pub(super) struct NativeBoundsObserver {
    state: Rc<BoundsState>,
    work: UiCallback,
    layout: Option<windows_core::EventRevoker>,
    loaded: Option<windows_core::EventRevoker>,
    unloaded: Option<windows_core::EventRevoker>,
}

impl NativeBoundsObserver {
    fn new(
        element: native::UIElement,
        windows: Rc<RefCell<Vec<Weak<NativeWindowState>>>>,
        callback: Callback<Option<NativeBounds>>,
    ) -> windows_core::Result<Self> {
        let framework = element.cast::<native::IFrameworkElement>()?;
        let state = Rc::new(BoundsState {
            element,
            framework: framework.clone(),
            windows,
            callback: RefCell::new(callback),
            root_changed: RefCell::new(None),
            last: Cell::new(None),
            queued: Cell::new(false),
        });
        let dispatcher = native::DispatcherQueue::GetForCurrentThread()?;
        let work = UiCallback::new(&dispatcher, {
            let state = Rc::downgrade(&state);
            move || {
                if let Some(state) = state.upgrade() {
                    state.queued.set(false);
                    let current = state.measure();
                    if state.last.replace(Some(current)) != Some(current) {
                        let callback = state.callback.borrow().clone();
                        callback.call(current);
                    }
                }
            }
        });
        let mut observer = Self {
            state,
            work,
            layout: None,
            loaded: None,
            unloaded: None,
        };
        observer.layout = Some(framework.LayoutUpdated(local::handler({
            let state = Rc::downgrade(&observer.state);
            let work = observer.work.clone();
            move |_, _| {
                if let Some(state) = state.upgrade() {
                    state.schedule(&work);
                }
            }
        }))?);
        observer.loaded = Some(framework.Loaded(local::handler({
            let state = Rc::downgrade(&observer.state);
            let work = observer.work.clone();
            move |_, _| {
                if let Some(state) = state.upgrade() {
                    state.observe_root(&work);
                    state.schedule(&work);
                }
            }
        }))?);
        observer.unloaded = Some(framework.Unloaded(local::handler({
            let state = Rc::downgrade(&observer.state);
            let work = observer.work.clone();
            move |_, _| {
                if let Some(state) = state.upgrade() {
                    state.root_changed.borrow_mut().take();
                    state.schedule(&work);
                }
            }
        }))?);
        observer.state.observe_root(&observer.work);
        observer.state.schedule(&observer.work);
        Ok(observer)
    }
}

impl Drop for NativeBoundsObserver {
    fn drop(&mut self) {
        self.work.clone().cancel();
        if self.state.last.get().flatten().is_some() {
            let callback = self.state.callback.borrow().clone();
            // 从适配器的更新批次退出后再报告卸载，避免回调重入当前批次。
            if let Ok(work) = UiCallback::once(move || callback.call(None))
                && !matches!(work.try_wake(), Ok(true))
            {
                work.cancel();
            }
        }
    }
}

struct BoundsState {
    element: native::UIElement,
    framework: native::IFrameworkElement,
    windows: Rc<RefCell<Vec<Weak<NativeWindowState>>>>,
    callback: RefCell<Callback<Option<NativeBounds>>>,
    root_changed: RefCell<Option<windows_core::EventRevoker>>,
    // 外层 None 表示当前观察者还没有收到坐标，内层 None 表示元素不可见。
    last: Cell<Option<Option<NativeBounds>>>,
    queued: Cell<bool>,
}

impl BoundsState {
    fn schedule(&self, work: &UiCallback) {
        // LayoutUpdated 可以在同一个布局批次中反复触发，只检查最终坐标。
        if !self.queued.replace(true) && !matches!(work.try_wake(), Ok(true)) {
            self.queued.set(false);
        }
    }

    fn observe_root(self: &Rc<Self>, work: &UiCallback) {
        let changed = self.element.XamlRoot().ok().and_then(|root| {
            let state = Rc::downgrade(self);
            let work = work.clone();
            root.Changed(local::handler::<native::XamlRoot, _, _>(move |_, _| {
                if let Some(state) = state.upgrade() {
                    state.schedule(&work);
                }
            }))
            .ok()
        });
        self.root_changed.replace(changed);
    }

    fn measure(&self) -> Option<NativeBounds> {
        let root = self.element.XamlRoot().ok()?;
        if !self.framework.IsLoaded().ok()? || !root.IsHostVisible().ok()? {
            return None;
        }
        let width = self.framework.ActualWidth().ok()? as f32;
        let height = self.framework.ActualHeight().ok()? as f32;
        if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
            return None;
        }
        let hwnd = self
            .windows
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .find_map(|window| window.hwnd_for_xaml_root(&root))?;
        let transform = self
            .element
            .TransformToRoot()
            .ok()?
            .cast::<GeneralTransform>()
            .ok()?;
        let bounds = transform
            .bounds(DipRect {
                x: 0.0,
                y: 0.0,
                width,
                height,
            })
            .ok()?;
        let screen = root
            .cast::<XamlRoot3>()
            .ok()?
            .converter()
            .ok()?
            .convert_rect(bounds)
            .ok()?;
        // 由 WinUI 同时换算缩放和根节点屏幕原点，兼容扩展和未扩展标题栏的窗口。
        client_bounds(hwnd, screen)
    }
}

fn client_bounds(hwnd: native::HWND, screen: PixelRect) -> Option<NativeBounds> {
    let _physical = PhysicalCoordinates::enter().ok()?;
    let mut top_left = native::POINT {
        x: screen.x,
        y: screen.y,
    };
    let mut client = native::RECT::default();
    // SAFETY: hwnd 来自当前 XAML 根所属的窗口，两个输出变量在调用期间有效。
    unsafe {
        if native::IsIconic(hwnd).as_bool()
            || !ScreenToClient(hwnd, &mut top_left).as_bool()
            || !GetClientRect(hwnd, &mut client).as_bool()
        {
            return None;
        }
    }
    let x = top_left.x.max(client.left);
    let y = top_left.y.max(client.top);
    let right = top_left.x.saturating_add(screen.width).min(client.right);
    let bottom = top_left.y.saturating_add(screen.height).min(client.bottom);
    (right > x && bottom > y).then(|| NativeBounds {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct DipRect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PixelRect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

// Windows App SDK 2.4.0，Microsoft.UI.Xaml.winmd 与 Microsoft.UI.winmd。
windows_core::imp::define_interface!(
    GeneralTransform,
    GeneralTransformVtbl,
    0x04eedeeb_31e5_54c0_ae3f_8bd06645d339
);
#[repr(C)]
pub struct GeneralTransformVtbl {
    base: windows_core::IInspectable_Vtbl,
    _before_bounds: [usize; 3],
    bounds: unsafe extern "system" fn(*mut c_void, DipRect, *mut DipRect) -> HRESULT,
}

impl GeneralTransform {
    fn bounds(&self, rect: DipRect) -> windows_core::Result<DipRect> {
        let mut out = DipRect::default();
        // SAFETY: 方法与 WinMD 的值类型签名一致，输出变量有效。
        unsafe { (self.vtable().bounds)(self.as_raw(), rect, &mut out).map(|| out) }
    }
}

windows_core::imp::define_interface!(
    XamlRoot3,
    XamlRoot3Vtbl,
    0xb71dbf3b_2e0f_5de0_ac68_f0c1f65114c8
);
#[repr(C)]
pub struct XamlRoot3Vtbl {
    base: windows_core::IInspectable_Vtbl,
    converter: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

impl XamlRoot3 {
    fn converter(&self) -> windows_core::Result<CoordinateConverter> {
        let mut out = core::ptr::null_mut();
        // SAFETY: getter 返回转换器的默认接口，Rust 接管该 WinRT 引用。
        unsafe {
            (self.vtable().converter)(self.as_raw(), &mut out).and_then(|| Type::from_abi(out))
        }
    }
}

windows_core::imp::define_interface!(
    CoordinateConverter,
    CoordinateConverterVtbl,
    0x10a11230_5eb4_5840_a346_570f4a49040f
);
#[repr(C)]
pub struct CoordinateConverterVtbl {
    base: windows_core::IInspectable_Vtbl,
    _before_rect: [usize; 3],
    convert_rect: unsafe extern "system" fn(*mut c_void, DipRect, *mut PixelRect) -> HRESULT,
}

impl CoordinateConverter {
    fn convert_rect(&self, rect: DipRect) -> windows_core::Result<PixelRect> {
        let mut out = PixelRect::default();
        // SAFETY: 方法使用 WinMD 中的 Windows.Foundation.Rect 和 Microsoft.Graphics.RectInt32。
        unsafe { (self.vtable().convert_rect)(self.as_raw(), rect, &mut out).map(|| out) }
    }
}
