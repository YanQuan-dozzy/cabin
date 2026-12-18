//! 通过真实 Shell 文件夹视图调用虚拟目录的粘贴命令。

use std::cell::Cell;
use std::collections::HashMap;
use std::mem::size_of;
use std::rc::Rc;
use std::time::{Duration, Instant};

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, RECT, WAIT_FAILED};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
use windows::Win32::UI::Shell::{
    CMF_EXPLORE, CMF_NODEFAULT, CMF_OPTIMIZEFORINVOKE, CMINVOKECOMMANDINFO,
    EBO_NOBORDER, EBO_NOPERSISTVIEWSTATE, EBO_NOTRAVELLOG, ExplorerBrowser,
    IContextMenu, IExplorerBrowser, IExplorerBrowserEvents, IExplorerBrowserEvents_Impl, IFolderView2,
    IPersistFolder2, IShellFolder, IShellItem, IShellView, SBSP_ABSOLUTE, SEE_MASK_NOASYNC,
    SHCreateItemFromIDList, SHGDN_FORPARSING, SHGDN_INFOLDER, SHGDNF, SICHINT_CANONICAL, StrRetToStrW,
    SVGIO_ALLVIEW, SVGIO_BACKGROUND, SVGIO_SELECTION, SVSI_DESELECTOTHERS, SVSI_NOTAKEFOCUS,
    SVSI_SELECT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DestroyMenu, DestroyWindow, DispatchMessageW, HMENU, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostQuitMessage,
    QS_ALLINPUT, SW_SHOWNORMAL, TranslateMessage, WM_QUIT, WS_CLIPCHILDREN, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{Interface, PWSTR, Ref, implement, s, w};

use crate::{com, fileop, pidl};

const NAVIGATION_TIMEOUT: Duration = Duration::from_secs(5);

/// 在 Shell STA 让目标视图处理当前系统剪贴板。成功表示命令已提交。
/// Windows 管理本次传输的冲突和剪切反馈，调用方无需清空剪贴板。
pub(crate) fn paste(owner: isize, dest: &EntryId, sequence: u32) -> PortResult<()> {
    if !dest.is_known_virtual() {
        return Err(PortError::Unsupported("系统视图粘贴只用于虚拟文件夹"));
    }
    check_clipboard(sequence)?;
    let browser = Browser::new()?;
    let view = browser.navigate(dest)?;
    let (menu, _popup) = background_menu(&view)?;
    let owner = if owner == 0 { browser.window } else { HWND(owner as *mut _) };
    let info = CMINVOKECOMMANDINFO {
        cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
        // 让提供程序做完本次命令调用后再释放视图。文件传输的后续反馈仍由 Shell 负责。
        fMask: SEE_MASK_NOASYNC,
        hwnd: owner,
        lpVerb: s!("paste"),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // 导航或构造菜单可能泵出剪贴板更新。最后一次检查贴近真正读取剪贴板的命令。
    check_clipboard(sequence)?;
    // SAFETY: 视图、菜单和临时宿主均在当前 Shell STA 上有效。
    unsafe { menu.InvokeCommand(&info) }
        .map_err(fileop::operation_error)
}

fn check_clipboard(sequence: u32) -> PortResult<()> {
    // SAFETY: 读取系统序号不打开剪贴板对象，且调用位于 Shell STA。
    let current = unsafe { GetClipboardSequenceNumber() };
    if sequence == 0 || current != sequence {
        return Err(PortError::Io("剪贴板已变化，请重新粘贴".into()));
    }
    Ok(())
}

struct Browser {
    browser: IExplorerBrowser,
    window: HWND,
    initialized: bool,
}

impl Browser {
    fn new() -> PortResult<Self> {
        // SAFETY: ExplorerBrowser 在已经初始化 OLE 的 STA 上实例化，粘贴和经典菜单各用其原有线程。
        let browser = unsafe { CoCreateInstance(&ExplorerBrowser, None, CLSCTX_INPROC_SERVER) }
            .map_err(com::map_error)?;
        // SAFETY: STATIC 是系统类。此隐藏窗口只承载本 STA 的 Shell 视图。
        let window = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, w!("STATIC"), None, WS_POPUP | WS_CLIPCHILDREN,
                0, 0, 640, 480, None, None, None, None,
            )
        }.map_err(com::map_error)?;
        let mut host = Self { browser, window, initialized: false };
        let bounds = RECT { left: 0, top: 0, right: 640, bottom: 480 };
        // SAFETY: 窗口属于本线程，边界在 Initialize 调用期间有效。
        unsafe {
            host.browser.SetOptions(EBO_NOBORDER | EBO_NOPERSISTVIEWSTATE | EBO_NOTRAVELLOG)
                .map_err(com::map_error)?;
            host.browser.Initialize(host.window, &bounds, None).map_err(com::map_error)?;
        }
        host.initialized = true;
        Ok(host)
    }

    fn navigate(&self, dest: &EntryId) -> PortResult<IShellView> {
        let target = pidl::OwnedPidl::new(&com::pidl_bytes(dest)?)?;
        self.navigate_pidl(&target)
    }

    fn navigate_pidl(&self, target: &pidl::OwnedPidl) -> PortResult<IShellView> {
        // SAFETY: PIDL 由 target 持有，在浏览与比较期间均有效。
        let expected = unsafe { SHCreateItemFromIDList::<IShellItem>(target.as_ptr()) }
            .map_err(com::map_error)?;
        let state = Rc::new(Cell::new(NavigationState::Pending));
        let sink: IExplorerBrowserEvents = Navigation(Rc::clone(&state)).into();
        // SAFETY: Advise 注册的是当前 STA 的事件对象，由 guard 回收 cookie。
        let cookie = unsafe { self.browser.Advise(&sink) }.map_err(com::map_error)?;
        let _subscription = Subscription { browser: &self.browser, cookie };
        let deadline = Instant::now() + NAVIGATION_TIMEOUT;
        // SAFETY: 浏览器已初始化，相对于桌面的目标 PIDL 仍在作用域内。
        unsafe { self.browser.BrowseToIDList(target.as_ptr(), SBSP_ABSOLUTE) }.map_err(com::map_error)?;
        loop {
            pump_navigation()?;
            match state.get() {
                NavigationState::Failed => return Err(PortError::Io("Windows 无法打开目标文件夹视图".into())),
                NavigationState::Complete => {
                    // SAFETY: 这是本 STA 刚完成导航的浏览器；调用仍在隐藏宿主的生命周期内。
                    if let Ok(view) = unsafe { self.browser.GetCurrentView::<IShellView>() } {
                        if view_matches(&view, &expected) {
                            return Ok(view);
                        }
                    }
                }
                NavigationState::Pending => {}
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(PortError::Io("等待 Windows 确认目标文件夹超时".into()));
            }
            // SAFETY: 无外部等待句柄。让导航通知和视图窗口消息唤醒这条 STA。
            let wait = unsafe {
                MsgWaitForMultipleObjectsEx(None, remaining.as_millis().min(25) as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            };
            if wait == WAIT_FAILED {
                return Err(com::map_error(windows::core::Error::from_thread()));
            }
        }
    }
}

/// 供经典右键调用线程使用。菜单及原生视图由同一宿主保留到命令处理结束。
pub(crate) struct SelectedItemMenu {
    pub(crate) menu: IContextMenu,
    _view: IShellView,
    _browser: Browser,
}

/// 为需要真实视图站点的系统命令提供完整、已核对的选区。
pub(crate) fn selected_item_menu(
    parent: &pidl::OwnedPidl,
    relatives: &[*const ITEMIDLIST],
) -> PortResult<SelectedItemMenu> {
    if relatives.is_empty() {
        return Err(PortError::NotFound);
    }
    let browser = Browser::new()?;
    let view = browser.navigate_pidl(parent)?;
    let folder: IFolderView2 = view.cast().map_err(com::map_error)?;
    // SAFETY: 真实视图已确认导航到 parent；其提供程序可以解释同父的输入相对 PIDL。
    let provider: IShellFolder = unsafe { folder.GetFolder() }.map_err(com::map_error)?;
    let expected: HashMap<_, _> = relatives.iter().enumerate().map(|(index, &child)| {
        child_identity(&provider, child).map(|name| (name, index))
    }).collect::<PortResult<_>>()?;
    if expected.len() != relatives.len() {
        return Err(PortError::Unsupported("相对项目身份重复，无法确认完整选区"));
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut confirmed = 0;
    let mut selected_count = 0;
    loop {
        let children = view_children(&folder, &provider, &expected)?;
        let matches = children.len();
        if matches == expected.len() {
            // SAFETY: 浏览器视图属于本 STA。先清空选择，然后逐项选择真实视图给出的相对 PIDL。
            unsafe { folder.SelectItem(-1, SVSI_DESELECTOTHERS.0 as u32) }.map_err(com::map_error)?;
            let flags = (SVSI_SELECT.0 | SVSI_NOTAKEFOCUS.0) as u32;
            for child in &children {
                // SAFETY: 该项目来自同一 IShellView，缓冲区仍由 children 持有。
                unsafe { view.SelectItem(child.0, flags) }.map_err(com::map_error)?;
            }
            // SAFETY: 视图在当前 STA 有效，查询选中的总数和各项目自己的选择状态。
            selected_count = unsafe { folder.ItemCount(SVGIO_SELECTION) }.map_err(com::map_error)?;
            confirmed = 0;
            for child in &children {
                // SAFETY: 每个 child 都是此视图返回的同父项目，仍由 children 持有。
                let state = unsafe { folder.GetSelectionState(child.0) }.map_err(com::map_error)?;
                confirmed += usize::from(state & SVSI_SELECT.0 as u32 != 0);
            }
            if confirmed == expected.len() && usize::try_from(selected_count) == Ok(confirmed) {
                break;
            }
        }
        // 导航完成可能早于虚拟文件夹填充完列表，先处理消息再有限等待。
        pump_navigation()?;
        if Instant::now() >= deadline {
            return Err(PortError::Io(format!(
                "系统视图无法确认整组选区（匹配 {matches}/{} 项，选中 {selected_count} 项，确认 {confirmed} 项）",
                expected.len(),
            )));
        }
        // SAFETY: 不传外部句柄，只等待本 STA 的视图消息，最长 20 毫秒。
        if unsafe { MsgWaitForMultipleObjectsEx(None, 20, QS_ALLINPUT, MWMO_INPUTAVAILABLE) } == WAIT_FAILED {
            return Err(com::map_error(windows::core::Error::from_thread()));
        }
    }
    // SAFETY: 本 STA 上的视图已被核对，仅请求当前选区的菜单接口。
    let menu = unsafe { view.GetItemObject(SVGIO_SELECTION) }.map_err(com::map_error)?;
    Ok(SelectedItemMenu { menu, _view: view, _browser: browser })
}

fn child_identity(folder: &IShellFolder, child: *const ITEMIDLIST) -> PortResult<Vec<u16>> {
    let mut name = STRRET::default();
    let mut text = PWSTR::null();
    // SAFETY: child 与 folder 相对，STRRET 及输出字符串由 Shell 写入。StrRetToStrW 消耗 STRRET 所持资源。
    unsafe {
        let flags = SHGDNF(SHGDN_INFOLDER.0 | SHGDN_FORPARSING.0);
        folder.GetDisplayNameOf(child, flags, &mut name).map_err(com::map_error)?;
        StrRetToStrW(&mut name, Some(child), &mut text).map_err(com::map_error)?;
        if text.is_null() {
            return Err(PortError::NotFound);
        }
        // 相对解析名只用于在同一 Shell 文件夹内识别项目，可能根本不是文件系统路径。
        let key = text.as_wide().to_vec();
        CoTaskMemFree(Some(text.0.cast()));
        if key.is_empty() { Err(PortError::NotFound) } else { Ok(key) }
    }
}

struct ViewChild(*mut ITEMIDLIST);

impl Drop for ViewChild {
    fn drop(&mut self) {
        // SAFETY: 指针来自 IFolderView::Item 并由此类型独占。
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

fn view_children(
    folder: &IFolderView2, provider: &IShellFolder, expected: &HashMap<Vec<u16>, usize>,
) -> PortResult<Vec<ViewChild>> {
    let mut slots: Vec<_> = (0..expected.len()).map(|_| None).collect();
    // SAFETY: 读本 STA 实际文件夹视图的项目数量，并按其可用下标取得相对 PIDL。
    let count = unsafe { folder.ItemCount(SVGIO_ALLVIEW) }.map_err(com::map_error)?;
    for index in 0..count {
        // SAFETY: index 在实际视图的数量范围内。视图仍在填充时，重试可以补读尚未可用的行。
        let Ok(raw) = (unsafe { folder.Item(index) }) else { continue };
        if raw.is_null() {
            continue;
        }
        let child = ViewChild(raw);
        let Ok(identity) = child_identity(provider, child.0) else { continue };
        let Some(&slot) = expected.get(&identity) else { continue };
        if slots[slot].replace(child).is_some() {
            return Err(PortError::Unsupported("系统视图返回了重复的项目身份"));
        }
    }
    Ok(slots.into_iter().flatten().collect())
}

impl Drop for Browser {
    fn drop(&mut self) {
        // SAFETY: 先释放 ExplorerBrowser 的窗口资源，再销毁它的所属窗口，均在创建线程。
        unsafe {
            if self.initialized {
                let _ = self.browser.Destroy();
            }
            let _ = DestroyWindow(self.window);
        }
    }
}

struct Subscription<'a> {
    browser: &'a IExplorerBrowser,
    cookie: u32,
}

impl Drop for Subscription<'_> {
    fn drop(&mut self) {
        // SAFETY: cookie 由同一浏览器的 Advise 返回，此处只撤销一次注册。
        let _ = unsafe { self.browser.Unadvise(self.cookie) };
    }
}

#[derive(Clone, Copy)]
enum NavigationState {
    Pending,
    Complete,
    Failed,
}

#[implement(IExplorerBrowserEvents)]
struct Navigation(Rc<Cell<NavigationState>>);

#[allow(non_snake_case)]
impl IExplorerBrowserEvents_Impl for Navigation_Impl {
    fn OnNavigationPending(&self, _: *const ITEMIDLIST) -> windows::core::Result<()> {
        self.0.set(NavigationState::Pending);
        Ok(())
    }

    fn OnViewCreated(&self, _: Ref<IShellView>) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnNavigationComplete(&self, _: *const ITEMIDLIST) -> windows::core::Result<()> {
        self.0.set(NavigationState::Complete);
        Ok(())
    }

    fn OnNavigationFailed(&self, _: *const ITEMIDLIST) -> windows::core::Result<()> {
        self.0.set(NavigationState::Failed);
        Ok(())
    }
}

fn view_matches(view: &IShellView, expected: &IShellItem) -> bool {
    let Ok(folder) = view.cast::<IFolderView2>() else { return false };
    // SAFETY: 所有对象来自本 STA 的已创建视图。GetCurFolder 返回的缓冲区只释放一次。
    let actual = unsafe {
        folder.GetFolder::<IShellItem>().or_else(|_| {
            let persist: IPersistFolder2 = folder.GetFolder()?;
            let pidl = persist.GetCurFolder()?;
            if pidl.is_null() {
                return Err(windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL));
            }
            let item = SHCreateItemFromIDList::<IShellItem>(pidl);
            CoTaskMemFree(Some(pidl.cast()));
            item
        })
    };
    // SAFETY: 两个 IShellItem 来自当前 STA，只比较规范化身份。
    actual.is_ok_and(|actual| unsafe { actual.Compare(expected, SICHINT_CANONICAL.0 as u32) } == Ok(0))
}

fn pump_navigation() -> PortResult<()> {
    let mut msg = MSG::default();
    // 即使某个提供程序不断发消息，也要定期回到导航超时检查。
    for _ in 0..64 {
        // SAFETY: 消息写入本栈的有效缓冲区，随后交给标准消息分发。
        unsafe {
            if !PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                break;
            }
            if msg.message == WM_QUIT {
                PostQuitMessage(msg.wParam.0 as i32);
                return Err(PortError::Cancelled);
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }
    Ok(())
}

struct Popup(HMENU);

impl Drop for Popup {
    fn drop(&mut self) {
        // SAFETY: 与 CreatePopupMenu 配对，调用过程没有显示或转移句柄。
        let _ = unsafe { DestroyMenu(self.0) };
    }
}

fn background_menu(view: &IShellView) -> PortResult<(IContextMenu, Popup)> {
    // SAFETY: 真实视图与菜单在当前线程，查询只用于初始化规范谓词的命令表。
    unsafe {
        let menu: IContextMenu = view.GetItemObject(SVGIO_BACKGROUND).map_err(com::map_error)?;
        let popup = Popup(CreatePopupMenu().map_err(com::map_error)?);
        com::check(
            menu.QueryContextMenu(popup.0, 0, 1, 0x7fff, CMF_EXPLORE | CMF_NODEFAULT | CMF_OPTIMIZEFORINVOKE),
            "查询系统文件夹背景命令",
        )?;
        Ok((menu, popup))
    }
}

/// 核查临时视图与背景菜单，供测试确认目标身份和原生菜单入口。
#[cfg(test)]
pub(crate) fn query_background_menu(dest: &EntryId) -> PortResult<()> {
    let browser = Browser::new()?;
    let view = browser.navigate(dest)?;
    let _menu = background_menu(&view)?;
    Ok(())
}
