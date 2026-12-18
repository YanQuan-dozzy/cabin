//! 发起系统拖放（把行拖到资源管理器 / 桌面 / 其它程序，也支持拖回本程序）。
//!
//! ## 与其它 Shell 调用的分工不同
//!
//! `SHDoDragDrop` 会接管鼠标并跑一个嵌套消息循环。**这个循环不能跑在 UI 线程的派发回调
//! 里**：WinUI 的输入管线与 DispatcherQueue 不接受嵌套模态循环，现场表现是拖影不跟手、
//! 松手后循环没有出口、整个窗口只剩忙碌光标。
//! 所以入口是 [`start_detached`]：在一次性 STA 线程上跑完整个拖放，UI 线程只等结果消息。
//!
//! 另有一条硬约束：**起拖时左键必须真的按着**。OLE 只在按键 / 键盘状态变化时回调
//! `IDropSource::QueryContinueDrag`，如果进循环时已经松手，那次"变化"就永远不会再来：
//! 拖影停在屏幕上、程序不再响应点击（§24）。
//!
//! 本函数不碰 `IShellFolder` 的自有缓存，只在内部让 shell32 组装 `IDataObject`，
//! 因此不会破坏"STA 线程独占枚举/文件操作"的约束。
//!
//! 前提：调用线程已经 `OleInitialize`；`start_detached` 会在自己的工作线程上完成。

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, HWND,
};
use windows::Win32::System::Com::{CoTaskMemFree, IDataObject};
use windows::Win32::System::Ole::{
    DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, IDropSource, IDropSource_Impl, OleInitialize,
    OleUninitialize,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON, VK_SHIFT,
};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{ILCreateFromPathW, SHCreateDataObject, SHDoDragDrop};
use windows::core::{BOOL, HRESULT, Interface, PCWSTR, implement};

use crate::com;
use crate::pidl;

mod preview;

/// 左键当前是否按着。
///
/// 用 `GetAsyncKeyState` 而不是 `GetKeyState`：后者反映的是本线程消息队列的处理进度，
/// 松手消息可能还排在队列里没派发，那一瞬间会误判成"还在按"。
pub fn left_button_down() -> bool {
    // SAFETY: 只读一次物理按键状态，没有副作用。
    unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000 != 0 }
}

/// 与 OLE 手势绑定的起拖按键。右拖不能用左键松开来判断投放。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragButton {
    Left,
    Right,
}

impl DragButton {
    /// 拖放线程没有收到最初的按键消息，只能检查物理键态。
    pub fn down(self) -> bool {
        match self {
            Self::Left => left_button_down(),
            // SAFETY: 只读物理右键状态。
            Self::Right => unsafe { GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0 },
        }
    }

    /// Esc 或追加按下另一键时取消拖动。
    pub fn cancelled(self) -> bool {
        escape_down() || match self {
            Self::Right => left_button_down(),
            Self::Left => Self::Right.down(),
        }
    }
}

/// Esc 当前是否按着。
///
/// 同 `left_button_down`：OLE 给的 `fEscapePressed` 也来自调用线程的队列状态，拖放跑在
/// 专用线程上时读不到真实的 Esc，取消就只能靠这里自己查。
fn escape_down() -> bool {
    // SAFETY: 只读一次物理按键状态，没有副作用。
    unsafe { GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000 != 0 }
}

/// drop 落下那一刻按住的修饰键。
///
/// Reactor 的 drop 回调不给键态（`DragDropPolicy` 在渲染时就固定成 Copy），所以只能
/// 在落点读一次物理按键。用 `GetAsyncKeyState` 而不是 `GetKeyState`：drop 之后
/// UI 线程的消息队列不一定处理过按键消息。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DropModifiers {
    pub ctrl: bool,
    pub shift: bool,
}

/// 读当前物理键态（Shift / Ctrl）。
pub fn drop_modifiers() -> DropModifiers {
    // SAFETY: 只读物理按键状态，没有副作用。
    let down = |key: i32| unsafe { GetAsyncKeyState(key) as u16 & 0x8000 != 0 };
    DropModifiers {
        ctrl: down(VK_CONTROL.0 as i32),
        shift: down(VK_SHIFT.0 as i32),
    }
}

/// 位置 → 绝对 PIDL 字节。
///
/// 本地路径先走 `ILCreateFromPathW`：它只按路径解析，不创建 `IShellItem`、也不绑定命名空间
/// 扩展；`SHCreateItemFromParsingName` 会加载第三方 Shell 扩展，在云盘 / 网络目录上单次就能
/// 卡几百毫秒，而这些调用以前是整个拖放手势里最慢的一段。
/// 解析失败（超长路径等）再退回 Shell，行为与以前一致。
fn absolute_bytes(id: &EntryId) -> PortResult<Vec<u8>> {
    if let EntryId::Path(path) = id {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: 传入以 0 结尾的 UTF-16；返回的 PIDL 归任务分配器所有，读完即释放。
        let raw = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
        if !raw.is_null() {
            // SAFETY: raw 是 `ILCreateFromPathW` 分配的完整 PIDL 链。
            let bytes = unsafe { pidl::to_bytes(raw) };
            // SAFETY: 与 `ILCreateFromPathW` 的分配约定配对，只释放一次。
            unsafe { CoTaskMemFree(Some(raw as *const c_void)) };
            if !bytes.is_empty() {
                return Ok(bytes);
            }
        }
    }
    com::pidl_bytes(id)
}

/// 拖放源：把鼠标按键状态翻译成 OLE 的"继续 / 放下 / 取消"。
#[implement(IDropSource)]
struct DragSource { button: DragButton }

impl IDropSource_Impl for DragSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, _grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() || self.button.cancelled() {
            return DRAGDROP_S_CANCEL;
        }
        // **只看物理按键，不看 `grfkeystate`。** 后者是 OLE 用 `GetKeyState` 拼出来的，
        // 读的是**调用线程**的消息队列状态；拖放现在跑在一次性的专用线程上，那条线程从没
        // 处理过"鼠标按下"消息，`GetKeyState` 会一直报左键抬起。照它判断的话拖放在第一轮
        // 就被 DROP 掉——表现为连拖影都不出现。
        // 进循环前已经在 UI 线程复核过按键，所以这里"物理抬起"只可能是用户真的松手。
        if !self.button.down() {
            return DRAGDROP_S_DROP;
        }
        HRESULT(0)
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        // 让系统画拖影与光标；自绘拖影不在本批范围。
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// 从 `folder` 下的 `items` 发起拖放，返回系统协商的复制、移动、链接或取消。
///
/// `hwnd` 只是 `SHDoDragDrop` 取拖影用的窗口（文档原文：*the window used to obtain the drag
/// image*），不需要在调用线程上。调用线程必须是已 `OleInitialize` 的 STA，且要有消息泵——
/// `SHDoDragDrop` 自己会在这个线程上跑嵌套循环。
pub fn start(hwnd: isize, folder: &EntryId, items: &[EntryId]) -> PortResult<DROPEFFECT> {
    start_with_button(hwnd, folder, items, DragButton::Left)
}

fn start_with_button(hwnd: isize, folder: &EntryId, items: &[EntryId], button: DragButton) -> PortResult<DROPEFFECT> {
    if items.is_empty() {
        return Ok(DROPEFFECT(0));
    }
    // 调用方会把本函数排到输入事件之后跑，快速甩一下的手势可能在排队期间就松了手。
    // 这时进 `SHDoDragDrop` 要么在光标位置直接"落下"（等于把文件复制 / 移动到随便哪个目录），
    // 要么起拖后永远等不到松手（§24）。按键已经不在了，就当这次手势没发生。
    if !button.down() || button.cancelled() {
        return Ok(DROPEFFECT(0));
    }
    let data = drag_data_object(folder, items)?;

    // 组装数据对象可能花掉几百毫秒（Shell 解析 / 命名空间扩展）。这段时间里松手的话，
    // OLE 会带着"按键已经抬起"的状态进拖放循环：它只在按键状态**变化**时问
    // `QueryContinueDrag`，而那一次变化已经过去了，于是永远收不到 DROP——拖影一直浮在
    // 屏幕上、整个程序不再响应点击（窗口还在重绘，所以不是"未响应"）。
    // 进 OLE 之前必须按物理按键再复核一次。
    if !button.down() || button.cancelled() {
        return Ok(DROPEFFECT(0));
    }

    let source: IDropSource = DragSource { button }.into();
    // SAFETY: hwnd 由调用方保证是当前线程的窗口；data / source 在调用期间存活。
    let effect = unsafe {
        SHDoDragDrop(
            Some(HWND(hwnd as *mut c_void)),
            &data,
            &source,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
        )
    }
    .map_err(com::map_error)?;
    Ok(effect)
}

fn drag_data_object(folder: &EntryId, items: &[EntryId]) -> PortResult<IDataObject> {
    let folder_bytes = absolute_bytes(folder)?;
    let folder_buffer = pidl::OwnedPidl::new(&folder_bytes)?;
    let mut buffers = Vec::with_capacity(items.len());
    for item in items {
        let bytes = absolute_bytes(item)?;
        let Some(relative) = pidl::relative_to(&folder_bytes, &bytes) else {
            // 跨目录搜索结果不能套用当前目录的 PIDL。使用真实同父或经核对的完整 PIDL。
            return crate::context_menu::selection_data_object(items, HWND::default());
        };
        buffers.push(pidl::OwnedPidl::new(&relative)?);
    }
    let relatives: Vec<*const ITEMIDLIST> = buffers.iter().map(pidl::OwnedPidl::as_ptr).collect();
    // SAFETY: 指针都指向本作用域内存活的对象，Shell 复制 PIDL 组成数据对象。
    unsafe {
        SHCreateDataObject::<_, IDataObject>(Some(folder_buffer.as_ptr()), Some(&relatives), None)
    }
    .map_err(com::map_error)
}

/// 在**独立 STA 线程**上发起一次拖放，结果经 `done` 送回调用方线程。
///
/// 为什么不能留在 UI 线程：`SHDoDragDrop` 是一个接管鼠标的嵌套模态循环，会持续泵整条线程
/// 的消息队列。WinUI 的输入管线与 DispatcherQueue 不允许在派发回调里跑这种循环——现场表现
/// 是拖影停在屏幕上不跟手、松手后循环仍然没有出口，随后整窗的鼠标变成忙碌光标。
/// 把循环挪到专用线程后，UI 线程始终正常派发消息，拖放本身
/// 在哪条线程上跑都不影响源窗口——`hwnd` 只用于取拖影。
///
/// 线程是一次性的：`OleInitialize` → 拖放 → `OleUninitialize`，拖完即退出。
/// 返回 `false` 表示线程没起来（此时不会回调 `done`）。
pub fn start_detached(
    hwnd: isize,
    folder: EntryId,
    items: Vec<EntryId>,
    done: impl FnOnce(PortResult<DROPEFFECT>) + Send + 'static,
) -> bool {
    start_button_detached(hwnd, folder, items, DragButton::Left, done)
}

/// 按起拖键复用相同的 STA 拖放循环。
pub fn start_button_detached(
    hwnd: isize,
    folder: EntryId,
    items: Vec<EntryId>,
    button: DragButton,
    done: impl FnOnce(PortResult<DROPEFFECT>) + Send + 'static,
) -> bool {
    std::thread::Builder::new()
        .name("cabin-drag".to_string())
        .spawn(move || {
            // SAFETY: 这是一条刚创建、还没有初始化过 COM 的线程；下面严格配对反初始化。
            let result = match unsafe { OleInitialize(None) } {
                Ok(()) => {
                    let result = start_with_button(hwnd, &folder, &items, button);
                    // SAFETY: 与本线程上面的 `OleInitialize` 配对。
                    unsafe { OleUninitialize() };
                    result
                }
                Err(error) => Err(PortError::shell(
                    error.code().0,
                    format!("OleInitialize 失败：{error}"),
                )),
            };
            done(result);
        })
        .is_ok()
}

/// 拖出的一项：本地路径 + 是否目录。
///
/// 目录要用 `StorageFolder::GetFolderFromPathAsync`，文件用 `StorageFile::…`；两者都实现
/// `IStorageItem`，最后交给 `DataPackage::SetStorageItems`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragFile {
    pub path: std::path::PathBuf,
    pub is_dir: bool,
}

/// 数据包中不可落下的目录（起拖目录以及选中的文件夹）。
pub const EXCLUDED_DROP_FOLDERS_PROPERTY: &str = "Cabin.ExcludedDropFolders";

/// 往原生拖放的 `DataPackage` 里写拖出内容。
///
/// 首选真正的文件项（`StorageItems`）：资源管理器 / 桌面收到后会按文件处理（复制 / 移动）。
/// 拿不到就退回纯文本（一行一个路径），至少记事本之类的目标还能粘出路径。
///
/// `data` 是 `Windows.ApplicationModel.DataTransfer.DataPackage` 的接口指针，**所有权归
/// 本函数**（内部会正常释放）。
pub fn set_data_for_drag(
    data: isize,
    items: &[DragFile],
    source_folder: Option<&Path>,
) -> PortResult<()> {
    // SAFETY: 调用方承诺把 `DataPackage` 的所有权转交过来；包装对象在本函数结束时释放。
    let data = unsafe { windows::core::IInspectable::from_raw(data as *mut c_void) };
    let package = data
        .cast::<windows::ApplicationModel::DataTransfer::DataPackage>()
        .map_err(com::map_error)?;

    // 属性可在 DragOver 同步读取，避免为了判断光标效果就解析整批 StorageItems。
    // 路径不能包含 NUL，因此用它连接起拖目录和选中的文件夹。
    let excluded_folders = source_folder
        .into_iter()
        .chain(
            items
                .iter()
                .filter(|item| item.is_dir)
                .map(|item| item.path.as_path()),
        )
        .map(|folder| cabin_core::folder_view::normalize(&folder.to_string_lossy()))
        .collect::<Vec<_>>()
        .join("\0");
    if !excluded_folders.is_empty() {
        let folders = windows::core::HSTRING::from(excluded_folders);
        let property = windows::core::HSTRING::from(EXCLUDED_DROP_FOLDERS_PROPERTY);
        let result = windows::Foundation::PropertyValue::CreateString(&folders)
            .and_then(|value| package.Properties()?.Insert(&property, &value));
        if let Err(error) = result {
            tracing::debug!(%error, "写入不可落下的目录失败");
        }
    }

    let storage = resolve_storage_items(items);
    if !storage.is_empty() {
        // 工作线程给的是敏捷引用，在这里（UI 套间）换回可用的接口再交给数据包。
        let resolved: Vec<Option<windows::Storage::IStorageItem>> = storage
            .iter()
            .map(|item| item.as_ref().and_then(AgileItem::resolve))
            .collect();
        if resolved.iter().all(Option::is_some) {
            let iterable =
                windows_collections::IIterable::<windows::Storage::IStorageItem>::from(resolved);
            // `readonly = false`：拖到目标之后源文件仍然是同一个文件，不是只读流。
            if package.SetStorageItems(&iterable, false).is_ok() {
                return Ok(());
            }
        }
    }

    let text = items
        .iter()
        .map(|item| item.path.to_string_lossy())
        .collect::<Vec<_>>()
        .join("\r\n");
    package
        .SetText(&windows::core::HSTRING::from(text))
        .map_err(com::map_error)
}

/// 拖出时最多放多少个文件项。
///
/// 上千项时逐个 `GetFileFromPathAsync` 会让起拖明显延迟；超过上限直接退回纯文本，
/// 宁可少一层能力，也不把界面卡在起拖上（原生没有这个限制，见 README 已知限制）。
const MAX_STORAGE_ITEMS: usize = 512;

/// 在 UI 线程上等待组装文件项的上限。超时就退回文本。
const STORAGE_ITEMS_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(300);

/// 跨线程搬运的存储项引用。
///
/// `IStorageItem` 不是 `Send`，windows 0.62 也没有导出 `AgileReference` 包装；而
/// `IAgileReference` 的契约本来就是「可在任意套间 Resolve」。外面包一层并注明 `Send`
/// 是安全的：真正的接口只在 UI 线程（`resolve`）取出来用。
#[derive(Debug)]
pub(crate) struct AgileItem(windows::Win32::System::WinRT::IAgileReference);

// SAFETY: 见类型注释；`IAgileReference` 专为跨套间传递设计。
unsafe impl Send for AgileItem {}
// SAFETY: 同上：读取的只是 `IAgileReference`（本身线程安全），不暴露内部接口。
unsafe impl Sync for AgileItem {}

impl AgileItem {
    /// 在当前套间里换回可用的存储项。只能在已初始化 COM 的线程上调用（UI 线程）。
    pub(crate) fn resolve(&self) -> Option<windows::Storage::IStorageItem> {
        // SAFETY: 调用方保证当前线程已初始化 COM（UI 线程），
        // 且 `IAgileReference::Resolve` 的契约就是允许任意套间调用。
        unsafe { self.0.Resolve::<windows::Storage::IStorageItem>().ok() }
    }

    pub(crate) fn from_item(item: windows::Storage::IStorageItem) -> Option<Self> {
        // SAFETY: item 在调用期间存活；返回的敏捷引用自己持有对象。
        unsafe {
            windows::Win32::System::WinRT::RoGetAgileReference(
                windows::Win32::System::WinRT::AGILEREFERENCE_DEFAULT,
                &<windows::Storage::IStorageItem as windows::core::Interface>::IID,
                &item,
            )
        }
        .ok()
        .map(Self)
    }
}

/// 把选中的路径变成 WinRT 存储项（在工作线程上做）。
///
/// **为什么放到一次性 MTA 线程上**：`IAsyncOperation::join` 等的是内核事件，而 WinRT 会把
/// 完成回调派发到调用 `SetCompleted` 的套间。UI 线程是 STA，回调要经消息泵才能跑，
/// 在同一线程上阻塞等待就会互等（起拖直接冻住）。MTA 的完成回调由线程池派发，不依赖消息泵。
fn resolve_storage_items(items: &[DragFile]) -> Vec<Option<AgileItem>> {
    if items.is_empty() || items.len() > MAX_STORAGE_ITEMS {
        return Vec::new();
    }
    let specs: Vec<(String, bool)> = items
        .iter()
        .map(|item| (item.path.to_string_lossy().into_owned(), item.is_dir))
        .collect();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name("cabin-drag-storage".to_string())
        .spawn(move || {
            let _ = tx.send(load_storage_items(&specs));
        });
    if spawned.is_err() {
        return Vec::new();
    }
    rx.recv_timeout(STORAGE_ITEMS_TIMEOUT).unwrap_or_default()
}

/// 在一个已经初始化的 MTA 线程上逐个取存储项。不存在 / 无权限的项留 `None`。
fn load_storage_items(specs: &[(String, bool)]) -> Vec<Option<AgileItem>> {
    // SAFETY: 新线程（或测试线程）第一次初始化 WinRT；下面与 `RoUninitialize` 严格配对。
    let initialized = unsafe {
        windows::Win32::System::WinRT::RoInitialize(
            windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
        )
    }
    .is_ok();
    let mut out = Vec::with_capacity(specs.len());
    for (path, is_dir) in specs {
        let path = windows::core::HSTRING::from(path.as_str());
        let item = if *is_dir {
            windows::Storage::StorageFolder::GetFolderFromPathAsync(&path)
                .and_then(|operation| operation.join())
                .and_then(|folder| folder.cast::<windows::Storage::IStorageItem>())
        } else {
            windows::Storage::StorageFile::GetFileFromPathAsync(&path)
                .and_then(|operation| operation.join())
                .and_then(|file| file.cast::<windows::Storage::IStorageItem>())
        };
        out.push(item.ok().and_then(AgileItem::from_item));
    }
    if initialized {
        // SAFETY: 与上面的 `RoInitialize` 配对。
        unsafe { windows::Win32::System::WinRT::RoUninitialize() };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cabin-drag-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建立临时目录");
        dir
    }

    /// 这条用例同时验证了三件容易出错的事：MTA 线程上 `join` 不会死等、文件 / 文件夹都能
    /// 被包成 WinRT 存储项、以及敏捷引用能在另一个套间里解析回接口。
    #[test]
    fn storage_items_resolve_files_and_folders() {
        // SAFETY: 测试线程第一次初始化 WinRT；与本函数末尾配对。
        let initialized = unsafe {
            windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            )
        }
        .is_ok();
        let dir = scratch("storage");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let items = load_storage_items(&[
            (file.to_string_lossy().into_owned(), false),
            (dir.to_string_lossy().into_owned(), true),
        ]);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(Option::is_some), "文件与文件夹都应拿到存储项");
        // 跨套间搬回来之后要能解析成真实接口（UI 线程拿它去 SetStorageItems）。
        assert!(
            items.iter().flatten().all(|item| item.resolve().is_some()),
            "敏捷引用应能在当前套间解析"
        );

        // 不存在的路径只留 None，不影响其它项。
        let missing = dir.join("missing.txt");
        let items = load_storage_items(&[(missing.to_string_lossy().into_owned(), false)]);
        assert!(items[0].is_none());
        let _ = std::fs::remove_dir_all(&dir);
        if initialized {
            // SAFETY: 与上面的 RoInitialize 配对。
            unsafe { windows::Win32::System::WinRT::RoUninitialize() };
        }
    }

    #[test]
    fn oversized_or_empty_selections_skip_storage_items() {
        assert!(resolve_storage_items(&[]).is_empty());
        let items: Vec<DragFile> = (0..MAX_STORAGE_ITEMS + 1)
            .map(|index| DragFile {
                path: PathBuf::from(format!(r"C:\fake\{index}")),
                is_dir: false,
            })
            .collect();
        assert!(resolve_storage_items(&items).is_empty());
    }

    #[test]
    fn drag_package_exposes_source_and_dragged_folders_on_its_view() {
        // SAFETY: 与函数末尾的 RoUninitialize 配对。
        let initialized = unsafe {
            windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            )
        }
        .is_ok();
        let origin = scratch("source-folder");
        let child = origin.join("Selected Folder");
        std::fs::create_dir(&child).unwrap();
        let package = windows::ApplicationModel::DataTransfer::DataPackage::new().unwrap();
        let data = package.cast::<windows::core::IInspectable>().unwrap();
        set_data_for_drag(
            data.into_raw() as isize,
            &[DragFile {
                path: child.clone(),
                is_dir: true,
            }],
            Some(&origin),
        )
        .unwrap();

        let property = package
            .GetView()
            .unwrap()
            .Properties()
            .unwrap()
            .Lookup(&windows::core::HSTRING::from(EXCLUDED_DROP_FOLDERS_PROPERTY))
            .unwrap()
            .cast::<windows::Foundation::IPropertyValue>()
            .unwrap()
            .GetString()
            .unwrap()
            .to_string_lossy();
        let expected = [origin.as_path(), child.as_path()]
            .map(|folder| cabin_core::folder_view::normalize(&folder.to_string_lossy()));
        assert_eq!(property, expected.join("\0"));
        drop(package);
        let _ = std::fs::remove_dir_all(&origin);
        if initialized {
            // SAFETY: 与上面的 RoInitialize 配对。
            unsafe { windows::Win32::System::WinRT::RoUninitialize() };
        }
    }

    /// 端到端验证「真实文件 → DataPackage 的文件项」：不经过 WinUI，只差拖放本身的握手。
    #[test]
    fn data_package_accepts_real_files_as_storage_items() {
        // SAFETY: 测试线程第一次初始化 WinRT；与本函数末尾配对。
        let initialized = unsafe {
            windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            )
        }
        .is_ok();
        let dir = scratch("package");
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let files = vec![
            DragFile {
                path: file,
                is_dir: false,
            },
            DragFile {
                path: dir.clone(),
                is_dir: true,
            },
        ];
        let storage = resolve_storage_items(&files);
        assert_eq!(storage.len(), 2);
        let resolved: Vec<Option<windows::Storage::IStorageItem>> = storage
            .iter()
            .map(|item| item.as_ref().and_then(AgileItem::resolve))
            .collect();
        assert!(resolved.iter().all(Option::is_some));

        let package = windows::ApplicationModel::DataTransfer::DataPackage::new()
            .expect("创建 DataPackage");
        let iterable =
            windows_collections::IIterable::<windows::Storage::IStorageItem>::from(resolved);
        package
            .SetStorageItems(&iterable, false)
            .expect("DataPackage 应接受真实文件项");

        let _ = std::fs::remove_dir_all(&dir);
        if initialized {
            // SAFETY: 与上面的 RoInitialize 配对。
            unsafe { windows::Win32::System::WinRT::RoUninitialize() };
        }
    }
}
