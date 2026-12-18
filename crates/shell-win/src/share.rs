//! 系统共享面板按 HWND 绑定。只在后台解析存储项，面板仍从发起共享的 UI 套间显示。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cabin_core::ports::{PortError, PortResult};
use windows::ApplicationModel::DataTransfer::{
    DataPackageOperation, DataRequestedEventArgs, DataTransferManager,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::{IStorageItem, StorageFile};
use windows::Win32::Foundation::{E_FAIL, HWND};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::Shell::IDataTransferManagerInterop;
use windows::core::{Error, HSTRING, Interface, factory};
use windows_collections::IIterable;

use crate::{com::map_error, drag::AgileItem};

/// 已解析的完整共享选择。用敏捷引用在后台线程和管理器的回调套间之间传递。
#[derive(Debug)]
pub struct PreparedShare {
    title: HSTRING,
    items: Vec<AgileItem>,
}

/// 在工作线程准备所有本地文件。任何一项不可读时都不递交部分选择。
pub fn prepare_share_files(
    title: String,
    paths: &[PathBuf],
    cancelled: impl Fn() -> bool,
) -> PortResult<PreparedShare> {
    if paths.is_empty() {
        return Err(PortError::NotFound);
    }
    // SAFETY: 只在后台调用。MTA 的异步完成不依赖在这个线程上泵窗口消息。
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(map_error)?;
    let _apartment = Mta;
    let mut items = Vec::with_capacity(paths.len());
    for path in paths {
        if cancelled() {
            return Err(PortError::Cancelled);
        }
        let item = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_path()))
            .and_then(|operation| operation.join())
            .and_then(|file| file.cast::<IStorageItem>())
            .map_err(map_error)?;
        items.push(AgileItem::from_item(item).ok_or_else(|| {
            PortError::Io("无法把共享文件传给系统面板".into())
        })?);
    }
    Ok(PreparedShare { title: HSTRING::from(title), items })
}

struct Mta;

impl Drop for Mta {
    fn drop(&mut self) {
        // SAFETY: 只在成功初始化的后台线程创建，本析构与那次初始化一对一配对。
        unsafe { RoUninitialize() };
    }
}

/// 某个窗口的共享面板入口。窗口销毁时撤销事件注册。
#[derive(Debug)]
pub struct NativeShare {
    window: HWND,
    interop: IDataTransferManagerInterop,
    manager: DataTransferManager,
    token: i64,
    pending: Arc<Mutex<Option<ShareRequest>>>,
}

#[derive(Debug)]
struct ShareRequest {
    files: PreparedShare,
    created: Instant,
}

impl ShareRequest {
    fn is_current(&self, now: Instant) -> bool {
        // 系统可能关闭了面板却没请求内容。等待中的数据既不能阻断重试，也不能再发给系统。
        now.saturating_duration_since(self.created) < Duration::from_secs(15)
    }
}

impl NativeShare {
    /// 为当前 UI 线程上的窗口注册共享数据提供者。
    pub fn new(window: isize) -> PortResult<Self> {
        if window == 0 {
            return Err(PortError::NotFound);
        }
        let window = HWND(window as *mut _);
        let interop = factory::<DataTransferManager, IDataTransferManagerInterop>()
            .map_err(map_error)?;
        // SAFETY: window 由当前 UI 套间的已创建窗口提供。
        let manager: DataTransferManager = unsafe { interop.GetForWindow(window) }
            .map_err(map_error)?;

        let pending = Arc::new(Mutex::new(None::<ShareRequest>));
        let requested = Arc::clone(&pending);
        let token = manager.DataRequested(&TypedEventHandler::<
            DataTransferManager,
            DataRequestedEventArgs,
        >::new(move |_, args| {
            // 每次系统请求只读取一次显式共享的选择，同一个窗口不会重复提供旧选择。
            let payload = requested.lock().ok().and_then(|mut slot| slot.take())
                .filter(|pending| pending.is_current(Instant::now()));
            let request = args.ok()?.Request()?;
            let Some(ShareRequest { files, .. }) = payload else {
                return request.FailWithDisplayText(&HSTRING::from("没有等待共享的文件"));
            };
            let result = (|| {
                let items: Vec<Option<IStorageItem>> = files.items.iter()
                    .map(|item| item.resolve().map(Some).ok_or_else(|| {
                        Error::new(E_FAIL, "无法读取待共享的文件")
                    }))
                    .collect::<windows::core::Result<_>>()?;
                let data = request.Data()?;
                data.Properties()?.SetTitle(&files.title)?;
                data.SetRequestedOperation(DataPackageOperation::Copy)?;
                data.SetStorageItemsReadOnly(&IIterable::<IStorageItem>::from(items))
            })();
            if let Err(error) = result {
                tracing::debug!(%error, "无法组装系统共享载荷");
                request.FailWithDisplayText(&HSTRING::from("无法读取待共享的文件"))?;
            }
            Ok(())
        })).map_err(map_error)?;
        Ok(Self { window, interop, manager, token, pending })
    }

    /// 从窗口的 UI 线程显示系统面板。文件由 DataRequested 回调交给系统。
    pub fn show(&self, files: PreparedShare) -> PortResult<()> {
        {
            let mut pending = self.pending.lock()
                .map_err(|_| PortError::Io("系统共享状态不可用".into()))?;
            let now = Instant::now();
            if pending.as_ref().is_some_and(|request| request.is_current(now)) {
                return Err(PortError::InUse);
            }
            *pending = Some(ShareRequest { files, created: now });
        }
        // SAFETY: 使用创建时的当前线程窗口。释放锁之后调用，以便系统可以同步请求数据。
        if let Err(error) = unsafe { self.interop.ShowShareUIForWindow(self.window) } {
            if let Ok(mut pending) = self.pending.lock() {
                *pending = None;
            }
            return Err(map_error(error));
        }
        Ok(())
    }
}

impl Drop for NativeShare {
    fn drop(&mut self) {
        // 即使窗口先被销毁，迟到的请求也不应继续持有刚才的文件。
        if let Ok(mut pending) = self.pending.lock() {
            *pending = None;
        }
        let _ = self.manager.RemoveDataRequested(self.token);
    }
}
