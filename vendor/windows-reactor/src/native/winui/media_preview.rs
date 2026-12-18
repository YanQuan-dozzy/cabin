//! [cabin patch] MediaPlayerElement 属于 XAML 树，播放器与预览 Border 一起释放。

use super::*;
use core::ffi::c_void;
use core::mem::MaybeUninit;
use windows_core::imp::{ConstBuffer, FactoryCache, IGenericFactory, Type};
use windows_core::{IInspectable_Vtbl, RuntimeName, RuntimeType};

impl WinUiAdapter {
    pub(super) fn set_media_preview(
        &mut self,
        target: ObjectId,
        preview: Option<&MediaPreview>,
    ) -> Result<(), WinUiError> {
        let Some(Handle::Generated(GeneratedHandle::Border(control))) = self.handles.get(&target) else {
            return Err(WinUiError::InvalidObject(target));
        };
        if let (Some(current), Some(preview)) = (self.media_previews.get(&target), preview)
            && current.file_uri == preview.file_uri
            && current.revision == preview.revision
        {
            current.callback.replace(preview.failure.clone());
            return Ok(());
        }
        if let Some(current) = self.media_previews.remove(&target)
            && current.playback.is_some()
        {
            control.value.SetChild(None::<&native::UIElement>)?;
        }
        if let Some(preview) = preview {
            let mut current = NativeMediaPreview::new(preview)?;
            match NativePlayback::open(&control.value, &current) {
                Ok(playback) => current.playback = Some(playback),
                Err(error) => current.report(error.message().to_string()),
            }
            self.media_previews.insert(target, current);
        }
        Ok(())
    }
}

pub(super) struct NativeMediaPreview {
    file_uri: String,
    revision: u64,
    callback: Rc<RefCell<Option<Callback<String>>>>,
    pending_failure: Arc<Mutex<Option<String>>>,
    dispatcher_work: Option<UiCallback>,
    playback: Option<NativePlayback>,
}

impl NativeMediaPreview {
    fn new(preview: &MediaPreview) -> windows_core::Result<Self> {
        let dispatcher = native::DispatcherQueue::GetForCurrentThread()?;
        let callback = Rc::new(RefCell::new(preview.failure.clone()));
        let pending_failure = Arc::new(Mutex::new(None));
        let dispatcher_work = UiCallback::new(&dispatcher, {
            let callback = callback.clone();
            let pending = pending_failure.clone();
            move || {
                let message = pending.lock().ok().and_then(|mut message| message.take());
                let callback = callback.borrow().clone();
                if let (Some(message), Some(callback)) = (message, callback) {
                    callback.call(message);
                }
            }
        });
        Ok(Self {
            file_uri: preview.file_uri.clone(),
            revision: preview.revision,
            callback,
            pending_failure,
            dispatcher_work: Some(dispatcher_work),
            playback: None,
        })
    }

    fn report(&self, message: String) {
        if let Some(work) = &self.dispatcher_work {
            report_failure(&self.pending_failure, work, message);
        }
    }

    fn failure_handler(&self) -> native::TypedEventHandler<MediaPlayer, MediaFailedArgs> {
        let pending = self.pending_failure.clone();
        let work = self.dispatcher_work.clone();
        // MediaFailed 可来自解码线程。那里只读取错误，再把字符串交回 XAML 线程。
        native::TypedEventHandler::new(move |_, args: Ref<MediaFailedArgs>| {
            if let Some(work) = &work {
                let message = args.as_ref().map_or_else(String::new, MediaFailedArgs::message);
                report_failure(&pending, work, message);
            }
        })
    }
}

fn report_failure(
    pending: &Mutex<Option<String>>,
    work: &UiCallback,
    message: String,
) {
    if let Ok(mut pending) = pending.lock() {
        *pending = Some(message);
    }
    let _ = work.try_wake();
}

impl Drop for NativeMediaPreview {
    fn drop(&mut self) {
        // 让已排队的旧错误失效，再解绑播放器事件和输入源。
        if let Some(work) = self.dispatcher_work.take() {
            work.cancel();
        }
    }
}

struct NativePlayback {
    element: MediaPlayerElement,
    player: MediaPlayer,
    failed: Option<i64>,
}

impl NativePlayback {
    fn open(border: &native::Border, preview: &NativeMediaPreview) -> windows_core::Result<Self> {
        static PLAYER: FactoryCache<MediaPlayer, IGenericFactory> = FactoryCache::new();
        let source = media_source(&preview.file_uri)?;
        let element = media_element()?;
        let player = PLAYER.call(|factory| factory.ActivateInstance::<MediaPlayer>())?;
        let mut playback = Self { element, player, failed: None };
        let player = &playback.player;
        let element = &playback.element;
        let handler = preview.failure_handler();
        // SAFETY: 这些接口和 URI 都由当前 STA 创建。vtable 来自对应的 WinMD，入参在调用期间存活。
        unsafe {
            (player.vtable().set_auto_play)(player.as_raw(), false).ok()?;
            (element.vtable().set_auto_play)(element.as_raw(), false).ok()?;
            (element.vtable().set_controls_enabled)(element.as_raw(), true).ok()?;
            (element.vtable().set_media_player)(element.as_raw(), player.as_raw()).ok()?;
            let mut token = 0;
            (player.vtable().add_failed)(player.as_raw(), handler.as_raw(), &mut token).ok()?;
            playback.failed = Some(token);
            (element.vtable().set_source)(element.as_raw(), source.as_raw()).ok()?;
        }
        // 使用同一个实际播放器元素，保留 XAML 的裁切、布局、焦点与原生控制条。
        border.SetChild(&element.cast::<native::UIElement>()?)?;
        Ok(playback)
    }
}

impl Drop for NativePlayback {
    fn drop(&mut self) {
        // SAFETY: 播放器在拥有它的 XAML 线程上暂停、解绑并关闭。
        unsafe {
            if let Some(token) = self.failed {
                let _ = (self.player.vtable().remove_failed)(self.player.as_raw(), token);
            }
            let _ = (self.player.vtable().pause)(self.player.as_raw());
            let _ = (self.element.vtable().set_source)(self.element.as_raw(), core::ptr::null_mut());
            if let Ok(closable) = self.player.cast::<MediaClosable>() {
                let _ = (closable.vtable().close)(closable.as_raw());
            }
        }
    }
}

fn media_source(uri: &str) -> windows_core::Result<MediaPlaybackSource> {
    static FACTORY: FactoryCache<MediaSourceClass, MediaSourceStatics> = FactoryCache::new();
    let uri = native::Uri::CreateUri(uri)?;
    // SAFETY: CreateFromUri 返回 MediaSource 的 COM 引用；Source 属性需要 IMediaPlaybackSource。
    let source: IInspectable = FACTORY.call(|factory| unsafe {
        let mut out = core::ptr::null_mut();
        (factory.vtable().create_from_uri)(factory.as_raw(), uri.as_raw(), &mut out)
            .and_then(|| Type::from_abi(out))
    })?;
    source.cast()
}

fn media_element() -> windows_core::Result<MediaPlayerElement> {
    static FACTORY: FactoryCache<MediaPlayerElement, MediaPlayerElementFactory> = FactoryCache::new();
    // SAFETY: MediaPlayerElement 是可组合 WinRT 类。和 StackPanel 一样走默认的空外层，
    // 并分别接收内部引用及默认接口，由 Rust 在各自作用域内释放。
    FACTORY.call(|factory| unsafe {
        let mut inner = None::<IInspectable>;
        let mut out = core::ptr::null_mut();
        (factory.vtable().create_instance)(
            factory.as_raw(),
            core::ptr::null_mut(),
            (&mut inner as *mut Option<IInspectable>).cast(),
            &mut out,
        )
        .and_then(|| Type::from_abi(out))
    })
}

// Microsoft.UI.Xaml.winmd (Reactor cd03f936、Windows App SDK WinUI 2.3.6)。
windows_core::imp::define_interface!(MediaPlayerElementFactory, MediaPlayerElementFactoryVtbl, 0x51aca342_65a0_5db6_8082_bd54a8d14999);
#[repr(C)]
pub struct MediaPlayerElementFactoryVtbl {
    base: IInspectable_Vtbl,
    create_instance: unsafe extern "system" fn(
        *mut c_void, *mut c_void, *mut *mut c_void, *mut *mut c_void,
    ) -> HRESULT,
}

windows_core::imp::define_interface!(MediaPlayerElement, MediaPlayerElementVtbl, 0xc314a38c_780c_558a_98cd_0a8deb467fcf);
impl RuntimeName for MediaPlayerElement {
    const NAME: &'static str = "Microsoft.UI.Xaml.Controls.MediaPlayerElement";
}
#[repr(C)]
pub struct MediaPlayerElementVtbl {
    base: IInspectable_Vtbl,
    _get_source: usize,
    set_source: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
    _transport_controls: [usize; 3],
    set_controls_enabled: unsafe extern "system" fn(*mut c_void, bool) -> HRESULT,
    _presentation: [usize; 5],
    set_auto_play: unsafe extern "system" fn(*mut c_void, bool) -> HRESULT,
    _window_and_player: [usize; 3],
    set_media_player: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
}

// Windows SDK 10.0.26100.0 Windows.winmd。仅补使用的 vtable 槽。
windows_core::imp::define_interface!(MediaPlayer, MediaPlayerVtbl, 0x381a83cb_6fff_499b_8d64_2885dfc1249e);
impl RuntimeName for MediaPlayer {
    const NAME: &'static str = "Windows.Media.Playback.MediaPlayer";
}
impl RuntimeType for MediaPlayer {
    // 这个类型同时封装运行时类和默认接口，委托签名需直接使用默认接口 IID。
    const SIGNATURE: ConstBuffer = ConstBuffer::from_slice(
        b"rc(Windows.Media.Playback.MediaPlayer;{381a83cb-6fff-499b-8d64-2885dfc1249e})",
    );
}
#[repr(C)]
pub struct MediaPlayerVtbl {
    base: IInspectable_Vtbl,
    _get_auto_play: usize,
    set_auto_play: unsafe extern "system" fn(*mut c_void, bool) -> HRESULT,
    _before_failed: [usize; 21],
    add_failed: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT,
    remove_failed: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT,
    _before_pause: [usize; 15],
    pause: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}

windows_core::imp::define_interface!(MediaFailedArgs, MediaFailedArgsVtbl, 0x2744e9b9_a7e3_4f16_bac4_7914ebc08301);
impl RuntimeName for MediaFailedArgs {
    const NAME: &'static str = "Windows.Media.Playback.MediaPlayerFailedEventArgs";
}
impl RuntimeType for MediaFailedArgs {
    const SIGNATURE: ConstBuffer = ConstBuffer::from_slice(
        b"rc(Windows.Media.Playback.MediaPlayerFailedEventArgs;{2744e9b9-a7e3-4f16-bac4-7914ebc08301})",
    );
}
impl MediaFailedArgs {
    fn message(&self) -> String {
        // SAFETY: 事件参数在回调返回前有效，错误消息的 HSTRING 引用由调用方释放。
        let message: windows_core::Result<HSTRING> = unsafe {
            let mut out = MaybeUninit::<HSTRING>::zeroed();
            (self.vtable().get_message)(self.as_raw(), &mut out).map(|| out.assume_init())
        };
        message.map(|text| text.to_string_lossy()).unwrap_or_default()
    }
}
#[repr(C)]
pub struct MediaFailedArgsVtbl {
    base: IInspectable_Vtbl,
    _error: [usize; 2],
    get_message: unsafe extern "system" fn(*mut c_void, *mut MaybeUninit<HSTRING>) -> HRESULT,
}

struct MediaSourceClass;
impl RuntimeName for MediaSourceClass {
    const NAME: &'static str = "Windows.Media.Core.MediaSource";
}
windows_core::imp::define_interface!(MediaSourceStatics, MediaSourceStaticsVtbl, 0xf77d6fa4_4652_410e_b1d8_e9a5e245a45c);
#[repr(C)]
pub struct MediaSourceStaticsVtbl {
    base: IInspectable_Vtbl,
    _other_sources: [usize; 7],
    create_from_uri: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT,
}

windows_core::imp::define_interface!(MediaPlaybackSource, MediaPlaybackSourceVtbl, 0xef9dc2bc_9317_4696_b051_2bad643177b5);
#[repr(C)]
pub struct MediaPlaybackSourceVtbl {
    base: IInspectable_Vtbl,
}

windows_core::imp::define_interface!(MediaClosable, MediaClosableVtbl, 0x30d5a829_7fa4_4026_83bb_d75bae4ea99e);
#[repr(C)]
pub struct MediaClosableVtbl {
    base: IInspectable_Vtbl,
    close: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}
