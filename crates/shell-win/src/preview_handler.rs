//! 预览处理程序留在系统 COM 代理进程中，代理对象及 `IStream` 仅在 Shell STA 上持有。

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cabin_core::file_favorites::path_key;
use cabin_core::id::EntryId;
use cabin_core::ports::{CancelToken, PortError, PortResult};
use windows::core::{implement, w, Error, Interface, BOOL, GUID, IUnknown, PCWSTR, PWSTR};
use windows::Win32::Foundation::{
    ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_SUCCESS, E_FAIL, E_NOINTERFACE,
    E_NOTIMPL, FILETIME, HWND, RECT, REGDB_E_CLASSNOTREG, RPC_E_CALL_CANCELED, S_FALSE,
};
use windows::Win32::System::Com::{
    CLSCTX_ACTIVATE_32_BIT_SERVER, CLSCTX_LOCAL_SERVER, CLSIDFromString, CoCancelCall, CoCreateInstance,
    CoDisableCallCancellation, CoEnableCallCancellation, CoInitializeEx, CoUninitialize, IStream,
    COINIT_MULTITHREADED, STGM_READ, STGM_SHARE_DENY_NONE, StringFromGUID2,
};
use windows::Win32::System::Ole::{IObjectWithSite, IOleWindow, IOleWindow_Impl};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_ANY, RRF_SUBKEY_WOW6432KEY,
    RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};
use windows::Win32::System::Threading::{
    CloseThreadpoolTimer, CreateThreadpoolTimer, GetCurrentProcessId, GetCurrentThreadId,
    PTP_CALLBACK_INSTANCE, PTP_TIMER, SetThreadpoolTimer, WaitForThreadpoolTimerCallbacks,
};
use windows::Win32::UI::Shell::{
    AssocQueryStringW, ASSOCF_NOTRUNCATE, ASSOCSTR_SHELLEXTENSION, IInitializeWithItem,
    IPreviewHandler, IPreviewHandlerFrame, IPreviewHandlerFrame_Impl, PREVIEWHANDLERFRAMEINFO,
    REST_ENFORCESHELLEXTSECURITY, SHCreateStreamOnFileEx, SHRestricted,
    PropertiesSystem::{IInitializeWithFile, IInitializeWithStream},
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, MSG};

use crate::{com, is_local_file_path, ShellHost};

/// 一个预览窗格的 Shell 会话。释放句柄立即使旧结果失效，并在 Shell STA 上卸载处理程序。
pub struct ShellPreview {
    host: ShellHost,
    state: Arc<Request>,
    close: Option<Arc<CloseWaiters>>,
}

impl std::fmt::Debug for ShellPreview {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("ShellPreview")
            .field("id", &self.state.id)
            .field("cancelled", &self.state.cancel.is_cancelled())
            .finish()
    }
}

impl ShellPreview {
    /// 以宿主客户区像素更新处理程序大小。拖动窗口时，队列中只保留最近一次尺寸。
    pub fn resize(&self, width: i32, height: i32) {
        let size = pack_size(width, height);
        if self.state.size.swap(size, Ordering::AcqRel) != size
            && !self.state.cancel.is_cancelled()
            && !self.state.resize_queued.swap(true, Ordering::AcqRel)
        {
            let _ = self.host.enqueue(crate::Job::PreviewHandler(Job::Resize(self.state.clone())));
        }
    }

    /// 让当前处理程序把键盘焦点放进其原生子窗口。
    pub fn focus(&self) {
        if !self.state.cancel.is_cancelled() {
            let _ = self.host.enqueue(crate::Job::PreviewHandler(Job::Focus(self.state.id)));
        }
    }

    /// 请求卸载。处理程序和流释放后调用回调，之后方可销毁宿主 HWND。
    /// 回调通常在 Shell STA 上执行。STA 已退出或已卸载完毕时也可能在调用线程执行。
    pub fn close_with(&mut self, on_closed: impl FnOnce() + Send + 'static) {
        self.request_close().after_close(Box::new(on_closed));
    }

    fn request_close(&mut self) -> &CloseWaiters {
        self.close.get_or_insert_with(|| {
            self.state.cancel.cancel();
            let waiters = Arc::new(CloseWaiters::default());
            let _ = self.host.enqueue(crate::Job::PreviewHandler(Job::Close {
                id: self.state.id,
                notify: CloseNotification(waiters.clone()),
            }));
            waiters
        })
    }
}

impl Drop for ShellPreview {
    fn drop(&mut self) {
        self.request_close();
    }
}

impl ShellHost {
    /// 按文件关联打开 Shell 预览。宿主应为本进程的子 HWND；回调在 Shell STA 上送达。
    pub fn open_shell_preview(
        &self,
        path: PathBuf,
        hwnd: isize,
        width: i32,
        height: i32,
        on_ready: impl FnOnce(PortResult<()>) + Send + 'static,
    ) -> PortResult<ShellPreview> {
        static NEXT_PREVIEW: AtomicU64 = AtomicU64::new(1);
        let state = Arc::new(Request {
            id: NEXT_PREVIEW.fetch_add(1, Ordering::Relaxed),
            window: hwnd,
            size: AtomicU64::new(pack_size(width, height)),
            resize_queued: AtomicBool::new(false),
            cancel: CancelToken::new(),
        });
        self.enqueue(crate::Job::PreviewHandler(Job::Open {
            state: state.clone(),
            path,
            on_ready: Box::new(on_ready),
        }))?;
        Ok(ShellPreview { host: self.clone(), state, close: None })
    }
}

pub(super) enum Job {
    Open {
        state: Arc<Request>,
        path: PathBuf,
        on_ready: Box<dyn FnOnce(PortResult<()>) + Send>,
    },
    Resize(Arc<Request>),
    Focus(u64),
    Close { id: u64, notify: CloseNotification },
}

type AfterClose = Box<dyn FnOnce() + Send>;

struct CloseWaiters(Mutex<Option<Vec<AfterClose>>>);

impl Default for CloseWaiters {
    fn default() -> Self {
        Self(Mutex::new(Some(Vec::new())))
    }
}

impl CloseWaiters {
    fn after_close(&self, callback: AfterClose) {
        {
            let mut pending = self.0.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(waiters) = pending.as_mut() {
                waiters.push(callback);
                return;
            }
        }
        callback();
    }
}

pub(super) struct CloseNotification(Arc<CloseWaiters>);

impl Drop for CloseNotification {
    fn drop(&mut self) {
        // 队列退出时同样会销毁未处理的任务。此时已先释放 STA 上的活动会话。
        let mut pending = self.0.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(waiters) = pending.take() {
            drop(pending);
            for callback in waiters {
                callback();
            }
        }
    }
}

pub(super) struct Request {
    id: u64,
    window: isize,
    size: AtomicU64,
    resize_queued: AtomicBool,
    cancel: CancelToken,
}

impl Request {
    fn hwnd(&self) -> PortResult<HWND> {
        self.cancel.check()?;
        owned_hwnd(self.window).ok_or(PortError::Cancelled)
    }

    fn rect(&self) -> RECT {
        let size = self.size.load(Ordering::Acquire);
        RECT { left: 0, top: 0, right: (size >> 32) as i32, bottom: size as i32 }
    }
}

fn pack_size(width: i32, height: i32) -> u64 {
    (u64::from(width.max(1) as u32) << 32) | u64::from(height.max(1) as u32)
}

fn owned_hwnd(value: isize) -> Option<HWND> {
    let window = HWND(value as *mut _);
    let mut process = 0;
    // SAFETY: 这里仅查询 HWND 的归属。窗口关闭时查询失败，调用方会放弃请求。
    let own = unsafe {
        GetWindowThreadProcessId(window, Some(&mut process)) != 0 && process == GetCurrentProcessId()
    };
    own.then_some(window)
}

#[derive(Default)]
pub(super) struct Sessions(HashMap<u64, ActivePreview>);

impl Sessions {
    pub(super) fn handle(&mut self, job: Job) {
        match job {
            Job::Open { state, path, on_ready } => {
                let result = open(&state, &path).and_then(|preview| {
                    state.hwnd()?;
                    self.0.insert(state.id, preview);
                    Ok(())
                });
                if !state.cancel.is_cancelled() {
                    on_ready(result);
                }
            }
            Job::Resize(state) => {
                state.resize_queued.store(false, Ordering::Release);
                if let Some(preview) = self.0.get(&state.id).filter(|_| state.hwnd().is_ok()) {
                    // SAFETY: 处理程序及客户区矩形存活至调用返回，且仍在创建它的 STA。
                    let _ = with_deadline(|| unsafe { preview.handler.SetRect(&state.rect()) });
                }
            }
            Job::Focus(id) => {
                if let Some(preview) = self.0.get(&id).filter(|preview| preview.state.hwnd().is_ok()) {
                    // SAFETY: 处理程序与父窗口仍属于活动请求，焦点命令由其子窗口处理。
                    let _ = with_deadline(|| unsafe { preview.handler.SetFocus() });
                }
            }
            Job::Close { id, notify } => {
                self.0.remove(&id);
                drop(notify);
            }
        }
    }
}

#[implement(IPreviewHandlerFrame, IOleWindow)]
struct PreviewFrame {
    state: Arc<Request>,
}

impl IPreviewHandlerFrame_Impl for PreviewFrame_Impl {
    fn GetWindowContext(&self) -> windows::core::Result<PREVIEWHANDLERFRAMEINFO> {
        Ok(PREVIEWHANDLERFRAMEINFO::default())
    }

    fn TranslateAccelerator(&self, _message: *const MSG) -> windows::core::Result<()> {
        // S_FALSE 让处理程序继续按自己的键盘规则处置。宿主没有提供 Win32 加速键表。
        Err(Error::from_hresult(S_FALSE))
    }
}

impl IOleWindow_Impl for PreviewFrame_Impl {
    fn GetWindow(&self) -> windows::core::Result<HWND> {
        // 卸载过程中仍可能从站点获取父窗口。宿主在 Unload 返回后才销毁。
        owned_hwnd(self.state.window).ok_or_else(|| E_FAIL.into())
    }

    fn ContextSensitiveHelp(&self, _enter_mode: BOOL) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

struct ActivePreview {
    handler: IPreviewHandler,
    site_link: IObjectWithSite,
    _site: IPreviewHandlerFrame,
    stream: Option<IStream>,
    state: Arc<Request>,
    connected: bool,
    initialized: bool,
}

impl Drop for ActivePreview {
    fn drop(&mut self) {
        if self.initialized {
            // SAFETY: 即使 DoPreview 失败也可能打开了窗口或文件，Unload 负责释放这些资源。
            let _ = with_deadline(|| unsafe { self.handler.Unload() });
        }
        if self.connected {
            // SAFETY: 解绑此前传入的站点；流和站点引用会在解绑之后释放。
            let _ = with_deadline(|| unsafe { self.site_link.SetSite(None::<&IUnknown>) });
        }
    }
}

fn open(state: &Arc<Request>, original: &Path) -> PortResult<ActivePreview> {
    state.hwnd()?;
    let path = local_preview_path(original)?;
    if (is_html(original) || is_html(&path)) && has_internet_zone(&path)? {
        return Err(PortError::Io("来自 Internet 的 HTML 需要在信任文件后才能预览".into()));
    }
    let clsid = preview_handler_clsid(original).ok_or(PortError::Unsupported("此文件没有系统预览处理程序"))?;
    if is_blocked_handler(&clsid) {
        return Err(PortError::AccessDenied);
    }

    let mut idle_handler = None;
    let mut last_error = PortError::Unsupported("系统处理程序没有兼容的预览接口");
    for method in [Method::Stream, Method::File, Method::Item] {
        state.hwnd()?;
        let handler = match idle_handler.take() {
            Some(handler) => handler,
            None => activate(&clsid)?,
        };
        let Some(initializer) = method.query(&handler)? else {
            idle_handler = Some(handler);
            continue;
        };
        // 一次初始化可能失败在中途。换接口前重新激活，避免在半初始化对象上再次 Initialize。
        match prepare(state, &path, handler, initializer) {
            Ok(preview) => return Ok(preview),
            Err(error @ (PortError::Cancelled | PortError::AccessDenied | PortError::NotFound)) => return Err(error),
            Err(PortError::Shell { hr, .. }) if hr == RPC_E_CALL_CANCELED.0 => {
                return Err(PortError::Io("系统预览处理程序响应超时".into()));
            }
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

#[derive(Clone, Copy)]
enum Method {
    Stream,
    File,
    Item,
}

impl Method {
    fn query(self, handler: &IPreviewHandler) -> PortResult<Option<Initializer>> {
        let result = match self {
            Self::Stream => with_deadline(|| handler.cast()).map(Initializer::Stream),
            Self::File => with_deadline(|| handler.cast()).map(Initializer::File),
            Self::Item => with_deadline(|| handler.cast()).map(Initializer::Item),
        };
        match result {
            Ok(initializer) => Ok(Some(initializer)),
            Err(error) if error.code() == E_NOINTERFACE || error.code() == E_NOTIMPL => Ok(None),
            Err(error) => Err(com::map_error(error)),
        }
    }
}

fn activate(clsid: &GUID) -> PortResult<IPreviewHandler> {
    // SAFETY: 仅使用系统配置的本机 COM 服务器或代理，不加载预览 DLL 到 Cabin。
    let result = with_deadline(|| unsafe { CoCreateInstance(clsid, None, CLSCTX_LOCAL_SERVER) });
    if matches!(&result, Err(error) if error.code() == REGDB_E_CLASSNOTREG) {
        // SAFETY: 只在默认激活没有注册时尝试 32 位代理，仍然禁止加载进程内 DLL。
        return with_deadline(|| unsafe {
            CoCreateInstance(clsid, None, CLSCTX_LOCAL_SERVER | CLSCTX_ACTIVATE_32_BIT_SERVER)
        }).map_err(com::map_error);
    }
    result.map_err(com::map_error)
}

fn prepare(
    state: &Arc<Request>,
    path: &Path,
    handler: IPreviewHandler,
    initializer: Initializer,
) -> PortResult<ActivePreview> {
    let site_link: IObjectWithSite = with_deadline(|| handler.cast()).map_err(com::map_error)?;
    let site: IPreviewHandlerFrame = PreviewFrame { state: state.clone() }.into();
    let mut preview = ActivePreview {
        handler, site_link, _site: site, stream: None, state: state.clone(), connected: false, initialized: false,
    };
    state.hwnd()?;
    preview.connected = true;
    // SAFETY: 站点在 Shell STA 创建，和处理程序会话同寿命。
    with_deadline(|| unsafe { preview.site_link.SetSite(&preview._site) }).map_err(com::map_error)?;
    state.hwnd()?;
    preview.initialized = true;
    preview.stream = initializer.initialize(path)?;

    let hwnd = state.hwnd()?;
    // SAFETY: 父 HWND 仍是当前请求的窗口，RECT 为它的客户区。
    with_deadline(|| unsafe { preview.handler.SetWindow(hwnd, &state.rect()) }).map_err(com::map_error)?;
    state.hwnd()?;
    // SAFETY: 已完成站点、只读数据与窗口的绑定。
    with_deadline(|| unsafe { preview.handler.DoPreview() }).map_err(com::map_error)?;
    state.hwnd()?;
    Ok(preview)
}

enum Initializer {
    Stream(IInitializeWithStream),
    File(IInitializeWithFile),
    Item(IInitializeWithItem),
}

impl Initializer {
    fn initialize(self, path: &Path) -> PortResult<Option<IStream>> {
        let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let name = PCWSTR(name.as_ptr());
        match self {
            Self::Stream(handler) => {
                // SAFETY: 本地已存在的文件用只读模式打开，其他进程仍可读写。
                let stream = unsafe {
                    SHCreateStreamOnFileEx(name, (STGM_READ | STGM_SHARE_DENY_NONE).0, 0, false, None::<&IStream>)
                }.map_err(com::map_error)?;
                // SAFETY: 处理程序和流都由本 STA 创建，且流由会话保持到 Unload。
                with_deadline(|| unsafe { handler.Initialize(&stream, STGM_READ.0) }).map_err(com::map_error)?;
                Ok(Some(stream))
            }
            Self::File(handler) => {
                // SAFETY: NUL 结尾的客户路径在调用期间存活，请求只读预览。
                with_deadline(|| unsafe { handler.Initialize(name, STGM_READ.0) }).map_err(com::map_error)?;
                Ok(None)
            }
            Self::Item(handler) => {
                let item = com::item(&EntryId::from_path(path))?;
                // SAFETY: Shell 项由同一 STA 创建，请求只读预览。
                with_deadline(|| unsafe { handler.Initialize(&item, STGM_READ.0) }).map_err(com::map_error)?;
                Ok(None)
            }
        }
    }
}

fn preview_handler_clsid(path: &Path) -> Option<GUID> {
    let mut extension = vec![u16::from(b'.')];
    extension.extend(path.extension()?.encode_wide());
    extension.push(0);
    let extension = PCWSTR(extension.as_ptr());
    let category = w!("{8895B1C6-B41F-4C1C-A562-0D564250836F}");
    // 关联结果是带大括号的 GUID。固定上限避免为无效关联分配不受限的缓冲区。
    let mut result = [0u16; 64];
    let mut length = result.len() as u32;
    // SAFETY: 两个输入字符串以 NUL 结尾；result 的长度与传入数值一致。
    unsafe {
        AssocQueryStringW(
            ASSOCF_NOTRUNCATE, ASSOCSTR_SHELLEXTENSION, extension, category,
            Some(PWSTR(result.as_mut_ptr())), &mut length,
        ).ok().ok()?;
        CLSIDFromString(PCWSTR(result.as_ptr())).ok()
    }
}

pub(super) fn is_blocked_handler(clsid: &GUID) -> bool {
    const BLOCKED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked");
    const APPROVED: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Approved");
    let mut name = [0; 39];
    // SAFETY: GUID 标准格式含 NUL 共 39 个 UTF-16 单元。
    if unsafe { StringFromGUID2(clsid, &mut name) } == 0 {
        return true;
    }
    let listed = |key| {
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().any(|hive| {
            [RRF_SUBKEY_WOW6464KEY, RRF_SUBKEY_WOW6432KEY].into_iter().any(|view| {
                let mut bytes = 0;
                // SAFETY: 仅查询值是否存在；缓冲区与字符串在调用时有效。
                let status = unsafe {
                    RegGetValueW(hive, key, PCWSTR(name.as_ptr()), RRF_RT_ANY | view, None, None, Some(&mut bytes))
                };
                status == ERROR_SUCCESS
            })
        })
    };
    if listed(BLOCKED) {
        return true;
    }
    // SAFETY: 读取 Explorer 的「只允许每用户或获批准的 Shell 扩展」组策略。
    let requires_approval = unsafe { SHRestricted(REST_ENFORCESHELLEXTSECURITY) } != 0;
    requires_approval && !listed(APPROVED)
}

pub(super) fn local_preview_path(original: &Path) -> PortResult<PathBuf> {
    if path_key(original).is_none() || !is_local_file_path(original) {
        return Err(PortError::Unsupported("该位置的系统预览"));
    }
    let resolved = original.canonicalize().map_err(io_error)?;
    // 链接也必须落在本地文件上，避免把本地路径转给处理程序时隐式访问网络。
    if path_key(&resolved).is_none()
        || !is_local_file_path(&resolved)
        || !resolved.metadata().map_err(io_error)?.is_file()
    {
        return Err(PortError::Unsupported("该位置的系统预览"));
    }
    Ok(resolved)
}

fn is_html(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|extension| {
        ["htm", "html", "xht", "xhtml", "shtm", "shtml", "mht", "mhtml"]
            .iter().any(|html| extension.eq_ignore_ascii_case(html))
    })
}

fn has_internet_zone(path: &Path) -> PortResult<bool> {
    let mut stream_path = path.as_os_str().to_os_string();
    stream_path.push(":Zone.Identifier");
    let stream = match File::open(stream_path) {
        Ok(stream) => stream,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) if error.raw_os_error().is_some_and(|code| {
            code == ERROR_INVALID_FUNCTION.0 as i32 || code == ERROR_NOT_SUPPORTED.0 as i32
        }) => return Ok(false),
        Err(error) => return Err(io_error(error)),
    };
    let mut bytes = Vec::new();
    stream.take(4097).read_to_end(&mut bytes).map_err(io_error)?;
    if bytes.len() > 4096 {
        return Ok(true);
    }
    let zone = if let Some(utf16) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units = utf16.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect::<Vec<_>>();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    Ok(internet_zone(&zone))
}

fn internet_zone(text: &str) -> bool {
    let mut zone_transfer = false;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with('[') {
            zone_transfer = line.eq_ignore_ascii_case("[ZoneTransfer]");
        } else if zone_transfer {
            if let Some((name, value)) = line.split_once('=') {
                if name.trim().eq_ignore_ascii_case("ZoneId") && value.trim().parse::<u32>().is_ok_and(|id| id >= 3) {
                    return true;
                }
            }
        }
    }
    false
}

fn io_error(error: io::Error) -> PortError {
    match error.kind() {
        io::ErrorKind::NotFound => PortError::NotFound,
        io::ErrorKind::PermissionDenied => PortError::AccessDenied,
        _ => PortError::Io(error.to_string()),
    }
}

fn with_deadline<T>(call: impl FnOnce() -> T) -> T {
    const RPC_TIMEOUT_MS: i64 = 5_000;
    // SAFETY: 仅为本 STA 的这一次外部预览调用开启 COM 取消。
    if unsafe { CoEnableCallCancellation(None) }.is_err() {
        return call();
    }
    // SAFETY: 用户数据是非零 Win32 线程号，定时器回调将它转回整数，绝不解引用。
    let timer = unsafe {
        let thread = GetCurrentThreadId();
        CreateThreadpoolTimer(Some(cancel_overdue_call), Some(thread as usize as *mut _), None)
    }.ok();
    if let Some(timer) = timer {
        let relative = (-RPC_TIMEOUT_MS * 10_000) as u64;
        let due = FILETIME { dwLowDateTime: relative as u32, dwHighDateTime: (relative >> 32) as u32 };
        // SAFETY: Win32 拷贝负的 FILETIME 相对期限；执行结束后会等待回调退出再处理下一条 Shell 请求。
        unsafe { SetThreadpoolTimer(timer, Some(&due), 1000, None); }
    }
    let result = call();
    // SAFETY: 先撤销定时器并回收回调，避免在后续无关的 COM 操作上执行取消。
    unsafe {
        if let Some(timer) = timer {
            SetThreadpoolTimer(timer, None, 0, None);
            WaitForThreadpoolTimerCallbacks(timer, true);
            CloseThreadpoolTimer(timer);
        }
        let _ = CoDisableCallCancellation(None);
    }
    result
}

unsafe extern "system" fn cancel_overdue_call(
    _instance: PTP_CALLBACK_INSTANCE,
    context: *mut core::ffi::c_void,
    _timer: PTP_TIMER,
) {
    // SAFETY: 这个回调只撤销 STA 上的请求，不持有或调用任何 Shell 对象。
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED);
        if initialized.is_ok() {
            let _ = CoCancelCall(context as usize as u32, 0);
            CoUninitialize();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internet_mark_reads_the_zone_transfer_section_only() {
        assert!(internet_zone("\u{feff}[ZoneTransfer]\r\nZoneId = 3\r\nHostUrl=http://example.test\r\n"));
        assert!(internet_zone("[zonetransfer]\nzoneid=4"));
        assert!(!internet_zone("[ZoneTransfer]\nZoneId=2\n[Other]\nZoneId=4"));
        assert!(!internet_zone("[Other]\nZoneId=3"));
    }

    #[test]
    fn preview_close_notifies_both_pending_and_late_waiters() {
        let waiters = Arc::new(CloseWaiters::default());
        let notify = CloseNotification(waiters.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let first = tx.clone();
        waiters.after_close(Box::new(move || { first.send(1).expect("callback receiver"); }));
        assert!(rx.try_recv().is_err());

        drop(notify);
        waiters.after_close(Box::new(move || { tx.send(2).expect("callback receiver"); }));
        assert_eq!(rx.try_recv().unwrap(), 1);
        assert_eq!(rx.try_recv().unwrap(), 2);
    }
}
