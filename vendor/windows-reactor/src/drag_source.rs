//! [cabin patch] 原生拖放源的宿主钩子。
//!
//! `Border::can_drag(true)` 会让 WinUI 在该元素上自己发起拖放；框架在起拖前触发
//! `DragStarting`，本模块把事件与拖放载荷一起交给宿主注册的钩子，由宿主填入文件列表和拖影。
//!
//! 为什么用全局钩子而不是组件消息：`DragStarting` 必须**同步**填好数据，而宿主拿到的是
//! WinRT 的 `DataPackage`，在 `cabin-ui` 里没有对应绑定。钩子运行在 UI 线程。
//!
//! 详见 vendor/README.md。

use std::cell::RefCell;
use std::rc::Rc;
use windows_core::{IInspectable, Interface};

use crate::native::{DataPackageOperation, DragStartingEventArgs};

mod bitmap;
mod payload;
pub use payload::{DragItems, DragPayload};

/// 一个待拖出的条目：绝对路径 + 是否目录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragItem {
    pub path: Rc<str>,
    pub is_dir: bool,
}

/// 起拖事件的同步句柄。只在 WinUI 的起拖回调期间有效。
pub struct DragStarting<'a> {
    args: &'a DragStartingEventArgs,
    data: Option<IInspectable>,
}

impl DragStarting<'_> {
    /// 取出 `Windows.ApplicationModel.DataTransfer.DataPackage` 的接口指针。
    /// 调用方取得一个 COM 引用，必须在兼容的接口包装中接管并释放它。
    pub fn take_data(&mut self) -> Option<isize> {
        self.data.take().map(|data| data.into_raw() as isize)
    }

    /// 取消这次起拖，例如无法准备有效文件数据时。
    pub fn cancel(&self) -> windows_core::Result<()> {
        self.args.SetCancel(true)
    }

    /// [cabin patch] 允许文件落点选择 Link 效果，同时保留框架已有的操作。
    pub fn allow_link(&self) -> windows_core::Result<()> {
        self.args.AddAllowedOperation(DataPackageOperation::Link)
    }

    /// 把逐行、直通 alpha 的 BGRA 位图设置成拖影。
    pub fn set_preview(&self, width: u32, height: u32, bgra: &[u8]) -> windows_core::Result<()> {
        let bitmap = bitmap::software_bitmap(width, height, bgra)?;
        self.args.DragUI()?.SetContentFromSoftwareBitmap(&bitmap)
    }

    /// 用系统生成的数据格式图标作为拖影。
    pub fn set_content_from_data_package(&self) -> windows_core::Result<()> {
        self.args.DragUI()?.SetContentFromDataPackage()
    }
}

type Handler = Rc<dyn Fn(DragPayload, DragStarting<'_>)>;

thread_local! {
    static HANDLER: RefCell<Option<Handler>> = const { RefCell::new(None) };
}

/// 注册 / 清除原生拖放的起拖钩子（每个 UI 线程一份，注册一次即可）。
pub fn set_handler(handler: Option<Handler>) {
    HANDLER.with(|slot| *slot.borrow_mut() = handler);
}

pub(crate) fn notify(payload: DragPayload, args: &DragStartingEventArgs) {
    let handler = HANDLER.with(|slot| slot.borrow().clone());
    if let (Some(handler), Ok(data)) = (handler, args.Data()) {
        handler(
            payload,
            DragStarting {
                args,
                data: Some(data),
            },
        );
    } else {
        let _ = args.SetCancel(true);
    }
}
