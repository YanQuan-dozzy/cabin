//! 系统剪贴板：保留文件系统路径与 Shell 命名空间的完整选区。
//!
//! 普通文件保留 CF_HDROP 快路径。压缩包、MTP 等项目使用 Shell IDList Array，
//! 由真实父文件夹生成数据对象。测试不打开用户的剪贴板。

use std::ffi::OsString;
use std::mem::ManuallyDrop;
use std::mem::size_of;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::time::Duration;

use cabin_core::clipboard::{ClipMode, ClipboardContent};
use cabin_core::id::{EntryId, Pidl};
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT, OleSetClipboard};
use windows::Win32::System::SystemServices::{SFGAO_CANCOPY, SFGAO_CANMOVE, SFGAO_DROPTARGET, SFGAO_FILESYSTEM, SFGAO_FOLDER};
use windows::Win32::UI::Shell::{CFSTR_PREFERREDDROPEFFECT, CFSTR_SHELLIDLIST, DROPFILES, DragQueryFileW, HDROP, SIGDN_FILESYSPATH};

use crate::{com, context_menu, pidl};

/// `DROPEFFECT_COPY` / `DROPEFFECT_MOVE`。剪贴板里的 `Preferred DropEffect`
/// 就用这两个值告诉接收方"这是复制还是剪切"。
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const DROPEFFECT_LINK: u32 = 4;

/// 约束命名空间格式的输入和展开大小，父 PIDL 会被每个相对子项复用。
const MAX_IDLIST_BYTES: usize = 64 * 1024 * 1024;

/// 单条路径的缓冲区上限。`MAX_PATH` 不够（长路径可达 32767），按 `\\?\` 上限取。
const MAX_PATH_UNITS: usize = 32_768;

/// 剪贴板被别的进程短暂占用时重试的次数与间隔。
///
/// `OpenClipboard` 不是排队调用：谁在开着就谁赢，直接失败。Explorer 的做法是重试。
const OPEN_RETRIES: u32 = 8;
const OPEN_RETRY_DELAY_MS: u64 = 15;

/// `OpenClipboard` 的 RAII 守卫：任何路径退出都要 `CloseClipboard`，
/// 否则整个系统在你进程活着期间都粘不了东西。
struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> PortResult<Self> {
        let mut last: Option<windows::core::Error> = None;
        for _ in 0..OPEN_RETRIES {
            // SAFETY: hwnd 传 null（无属主窗口）是标准用法。
            match unsafe { OpenClipboard(None) } {
                Ok(()) => return Ok(Self),
                Err(error) => {
                    last = Some(error);
                    std::thread::sleep(Duration::from_millis(OPEN_RETRY_DELAY_MS));
                }
            }
        }
        Err(PortError::Io(format!(
            "剪贴板被占用：{}",
            last.map(|error| error.message()).unwrap_or_default()
        )))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: 与 `open` 的 OpenClipboard 配对。
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// 一次打开剪贴板读到的完整选区和系统序号。
#[derive(Debug)]
pub struct ClipboardSnapshot {
    pub content: ClipboardContent,
    pub sequence: u32,
}

/// 读取文件和 Shell 命名空间项目。空内容表示剪贴板里没有可粘贴的选区。
pub(crate) fn read() -> PortResult<Option<ClipboardSnapshot>> {
    let idlist_format = idlist_format();
    if !format_available(CF_HDROP.0.into()) && !format_available(idlist_format) {
        return Ok(None);
    }

    let guard = ClipboardGuard::open()?;
    let idlists = read_idlists(idlist_format)?;
    let paths = if format_available(CF_HDROP.0.into()) {
        match read_paths() {
            Ok(paths) => paths,
            Err(_) if idlists.is_some() => Vec::new(),
            Err(error) => return Err(error),
        }
    } else {
        Vec::new()
    };
    let mode = read_mode().unwrap_or(ClipMode::Copy);
    // SAFETY: 序号在同一把剪贴板锁下采样，延迟渲染已结束。
    let sequence = unsafe { GetClipboardSequenceNumber() };
    drop(guard);

    // 同时提供两种格式时，HDROP 可能只含实际文件系统子集。
    let items = match idlists {
        Some(items) if paths.len() != items.len() => {
            items.into_iter().map(idlist_entry).collect()
        }
        _ => paths.into_iter().map(EntryId::from).collect(),
    };
    Ok(ClipboardContent::new(mode, items).map(|content| ClipboardSnapshot { content, sequence }))
}

fn read_paths() -> PortResult<Vec<PathBuf>> {
    // SAFETY: 剪贴板已打开；返回的句柄属于剪贴板，**不能**释放。
    let handle = unsafe { GetClipboardData(CF_HDROP.0 as u32) }.map_err(|error| {
        PortError::Io(format!("读取 CF_HDROP 失败：{}", error.message()))
    })?;
    let drop = HDROP(handle.0);

    // SAFETY: 传 -1（u32::MAX）查询条目数，不写缓冲区。
    let count = unsafe { DragQueryFileW(drop, u32::MAX, None) };
    let mut paths = Vec::with_capacity(count as usize);
    let mut buffer = vec![0u16; MAX_PATH_UNITS];
    for index in 0..count {
        // SAFETY: buffer 长度与传入的容量一致；DragQueryFileW 会自己截断。
        let len = unsafe { DragQueryFileW(drop, index, Some(&mut buffer)) } as usize;
        if len == 0 || len >= buffer.len() {
            return Err(PortError::Io("剪贴板中的文件路径不完整".into()));
        }
        paths.push(PathBuf::from(OsString::from_wide(&buffer[..len])));
    }
    Ok(paths)
}

fn idlist_format() -> u32 {
    // SAFETY: 注册系统定义的剪贴板格式。
    unsafe { RegisterClipboardFormatW(CFSTR_SHELLIDLIST) }
}

fn format_available(format: u32) -> bool {
    // SAFETY: 只查询已公开的格式，不改动剪贴板。
    format != 0 && unsafe { IsClipboardFormatAvailable(format) }.is_ok()
}

fn read_idlists(format: u32) -> PortResult<Option<Vec<Vec<u8>>>> {
    if !format_available(format) {
        return Ok(None);
    }
    // SAFETY: 剪贴板已打开，句柄由系统持有。锁定期间只读取分配长度以内的数据。
    let handle = HGLOBAL(unsafe { GetClipboardData(format) }.map_err(com::map_error)?.0);
    idlists_from_global(handle).map(Some)
}

fn idlists_from_global(handle: HGLOBAL) -> PortResult<Vec<Vec<u8>>> {
    // SAFETY: handle 是刚取到的剪贴板 HGLOBAL，句柄归剪贴板所有，这里只查询长度。
    let len = unsafe { GlobalSize(handle) };
    if !(8..=MAX_IDLIST_BYTES).contains(&len) {
        return Err(invalid_idlist());
    }
    // SAFETY: 与 GlobalSize 同一个句柄；锁定后无论结果如何都会在下面配对解锁。
    let pointer = unsafe { GlobalLock(handle) }.cast::<u8>();
    if pointer.is_null() {
        return Err(invalid_idlist());
    }
    // SAFETY: pointer 非空，GlobalLock 保证至少 len 字节可读，且解锁前不会被释放。
    let items = parse_idlists(unsafe { std::slice::from_raw_parts(pointer, len) });
    // SAFETY: 与 GlobalLock 配对。
    let _ = unsafe { GlobalUnlock(handle) };
    items.ok_or_else(invalid_idlist)
}

fn invalid_idlist() -> PortError {
    PortError::Io("剪贴板的 Shell 项目列表无效或超过容量".into())
}

/// CIDA 的第一个偏移指向绝对父 PIDL，后续偏移分别指向相对 PIDL。
fn parse_idlists(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let count = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
    let header_end = count.checked_add(2)?.checked_mul(4)?;
    let offsets = bytes.get(4..header_end)?.as_chunks::<4>().0;
    let mut ranges = Vec::new();
    for offset in offsets {
        let start = u32::from_le_bytes(*offset) as usize;
        if start < header_end {
            return None;
        }
        let len = pidl::bounded_len(bytes.get(start..)?)?;
        ranges.push(start..start + len);
    }
    let mut sorted = ranges.clone();
    sorted.sort_unstable_by_key(|range| range.start);
    if sorted.windows(2).any(|pair| pair[0].end > pair[1].start) {
        return None;
    }
    let (parent, children) = ranges.split_first()?;
    let parent = bytes.get(parent.clone())?;
    let mut total = 0usize;
    children.iter().map(|range| {
        let child = bytes.get(range.clone())?;
        let len = parent.len() - 2 + child.len();
        total = total.checked_add(len)?;
        if child.len() == 2 || len > pidl::MAX_PIDL_BYTES || total > MAX_IDLIST_BYTES {
            return None;
        }
        Some(pidl::combine(parent, child))
    }).collect()
}

fn idlist_entry(bytes: Vec<u8>) -> EntryId {
    let id = EntryId::from_pidl(Pidl::from_bytes(bytes));
    let path = com::item(&id).ok().and_then(|item| {
        // SAFETY: item 由当前 Shell STA 打开，属性位用于区分真实路径和压缩包等解析名称。
        let attrs = unsafe { item.GetAttributes(SFGAO_FILESYSTEM) }.ok()?;
        (attrs.0 & SFGAO_FILESYSTEM.0 != 0)
            .then(|| com::display_name(&item, SIGDN_FILESYSPATH)).flatten()
    });
    path.map(PathBuf::from).map(EntryId::from).unwrap_or(id)
}

/// 读 `Preferred DropEffect`。没有这个格式时按"复制"处理——与 Explorer 一致
/// （从浏览器/其它程序复制过来的文件也应当能粘）。
fn read_mode() -> Option<ClipMode> {
    // SAFETY: 注册剪贴板格式是纯字符串查询，没有句柄与所有权。
    let format = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if format == 0 {
        return None;
    }

    // SAFETY: 剪贴板已打开；句柄所有权仍属于剪贴板。
    let handle = unsafe { GetClipboardData(format) }.ok()?;
    let handle = HGLOBAL(handle.0);
    // SAFETY: 在锁定前检查外部数据块至少含一个 DWORD。
    if unsafe { GlobalSize(handle) } < size_of::<u32>() {
        return None;
    }
    // SAFETY: 与上面的 GlobalSize 是同一个剪贴板句柄，锁定后立即在下面配对解锁。
    let pointer = unsafe { GlobalLock(handle) };
    if pointer.is_null() {
        return None;
    }
    // SAFETY: 指向至少 4 字节的 DWORD。
    let effect = unsafe { std::ptr::read_unaligned(pointer as *const u32) };
    // SAFETY: 与 GlobalLock 配对。
    unsafe {
        let _ = GlobalUnlock(handle);
    }

    Some(if effect & (DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK) == DROPEFFECT_MOVE {
        ClipMode::Cut
    } else {
        ClipMode::Copy
    })
}

/// 写剪贴板：文件列表 + 复制/剪切标记。
pub(crate) fn write(content: &ClipboardContent) -> PortResult<()> {
    if content.is_empty() {
        return Err(PortError::Unsupported("剪贴板选区为空"));
    }
    let Some(paths) = content.items.iter().map(|id| id.as_path().map(ToOwned::to_owned)).collect::<Option<Vec<_>>>() else {
        let data = namespace_data(content)?;
        // SAFETY: 数据对象由当前已初始化 OLE 的 Shell STA 生成，系统持有延迟渲染所需的引用。
        return unsafe { OleSetClipboard(&data) }.map_err(com::map_error);
    };

    let _guard = ClipboardGuard::open()?;
    // SAFETY: 剪贴板已打开，可以清空。
    unsafe { EmptyClipboard() }.map_err(|error| {
        PortError::Io(format!("清空剪贴板失败：{}", error.message()))
    })?;

    set_bytes(CF_HDROP.0 as u32, &build_hdrop(&paths))?;

    // SAFETY: 同上，纯字符串查询。
    let format = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if format != 0 {
        let effect = match content.mode {
            ClipMode::Copy => DROPEFFECT_COPY,
            ClipMode::Cut => DROPEFFECT_MOVE,
        };
        // 这一项失败不算致命：没有它，接收方会按"复制"处理，语义只退化成复制，
        // 但文件已经在剪贴板里了，不该整笔失败。
        if let Err(error) = set_bytes(format, &effect.to_ne_bytes()) {
            tracing::warn!(%error, "写入 Preferred DropEffect 失败，按复制处理");
        }
    }

    Ok(())
}

fn namespace_data(content: &ClipboardContent) -> PortResult<IDataObject> {
    let attribute = match content.mode {
        ClipMode::Copy => SFGAO_CANCOPY,
        ClipMode::Cut => SFGAO_CANMOVE,
    };
    for id in content.items.iter().filter(|id| id.as_path().is_none()) {
        let item = com::item(id)?;
        // SAFETY: 只查询系统提供程序是否允许本次操作，项目在 Shell STA 上有效。
        let capabilities = unsafe { item.GetAttributes(attribute) }.map_err(com::map_error)?;
        if capabilities.0 & attribute.0 == 0 {
            return Err(PortError::Unsupported("所选 Shell 项目不支持该剪贴板操作"));
        }
    }
    let data = context_menu::selection_data_object(&content.items, HWND::default())?;
    let idlist_format = idlist_format();
    if idlist_format == 0 {
        return Err(PortError::Io("无法注册 Shell 剪贴板格式".into()));
    }
    // SAFETY: 在同一 Shell STA 验证数据对象保留了命名空间身份。
    com::check(unsafe { data.QueryGetData(&format_descriptor(idlist_format)) }, "查询 Shell IDList Array")?;
    set_preferred_effect(&data, content.mode)?;
    Ok(data)
}

fn set_preferred_effect(data: &IDataObject, mode: ClipMode) -> PortResult<()> {
    // SAFETY: 注册 Shell 已定义的格式，描述符只在下方 COM 调用期间借用。
    let format = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if format == 0 {
        return Err(PortError::Io("无法注册 Shell 剪贴板格式".into()));
    }
    let mask = match mode {
        ClipMode::Copy => DROPEFFECT_COPY,
        ClipMode::Cut => DROPEFFECT_MOVE,
    };
    let memory = alloc_bytes(&mask.to_le_bytes())?;
    let medium = STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: memory },
        pUnkForRelease: ManuallyDrop::new(None),
    };
    // SAFETY: fRelease 为 true，调用成功后由 IDataObject 持有 memory，失败时仍由调用者释放。
    if let Err(error) = unsafe { data.SetData(&format_descriptor(format), &medium, true) } {
        // SAFETY: SetData 失败时 medium 仍归调用者所有，这里负责释放这份全局内存。
        let _ = unsafe { GlobalFree(Some(memory)) };
        return Err(com::map_error(error));
    }
    Ok(())
}

fn format_descriptor(format: u32) -> FORMATETC {
    FORMATETC {
        cfFormat: format as u16,
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
        ..Default::default()
    }
}

/// 验证剪贴板的数据对象，不把它发布到系统剪贴板。
#[cfg(test)]
pub(crate) fn test_namespace_selection(content: &ClipboardContent) -> PortResult<Vec<EntryId>> {
    use windows::Win32::System::Ole::ReleaseStgMedium;

    let data = namespace_data(content)?;
    // SAFETY: Shell STA 上获取传输介质，读完后归还给提供程序。
    let mut medium = unsafe { data.GetData(&format_descriptor(idlist_format())) }.map_err(com::map_error)?;
    let result = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
        // SAFETY: tymed 决定联合体中生效的成员。
        idlists_from_global(unsafe { medium.u.hGlobal })
            .map(|items| items.into_iter().map(idlist_entry).collect())
    } else {
        Err(invalid_idlist())
    };
    // SAFETY: GetData 成功后恰好释放一次。
    unsafe { ReleaseStgMedium(&mut medium) };
    result
}

/// 写纯文本（`CF_UNICODETEXT`）。「复制路径」用它。
pub(crate) fn write_text(text: &str) -> PortResult<()> {
    let _guard = ClipboardGuard::open()?;
    // SAFETY: 剪贴板已打开，可以清空。
    unsafe { EmptyClipboard() }.map_err(|error| {
        PortError::Io(format!("清空剪贴板失败：{}", error.message()))
    })?;

    set_bytes(CF_UNICODETEXT.0 as u32, &encode_unicode_text(text))
}

/// 组装 `CF_UNICODETEXT` 的字节：UTF-16LE + 一个 `u16` 的 NUL（也就是字节层面两个 0）。
///
/// 少这个终止符，接收方会一路读到缓冲区后面的垃圾。
fn encode_unicode_text(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((text.encode_utf16().count() + 1) * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&[0, 0]);
    bytes
}

/// 只清理同一轮粘贴所用的文件数据，保留操作期间新复制的内容。
pub(crate) fn clear(sequence: Option<u32>) -> PortResult<bool> {
    let _guard = ClipboardGuard::open()?;
    // SAFETY: 在剪贴板锁内判断，其他进程无法在检查和清空之间替换内容。
    if sequence.is_some_and(|expected| expected != unsafe { GetClipboardSequenceNumber() })
        || (!format_available(CF_HDROP.0.into()) && !format_available(idlist_format()))
    {
        return Ok(false);
    }
    // SAFETY: 剪贴板已打开，可以清空。
    unsafe { EmptyClipboard() }.map_err(|error| {
        PortError::Io(format!("清空剪贴板失败：{}", error.message()))
    })?;
    Ok(true)
}

pub(crate) fn can_paste_into(id: &EntryId) -> PortResult<bool> {
    let item = com::item(id)?;
    let mask = SFGAO_FOLDER | SFGAO_DROPTARGET;
    // SAFETY: 在 Shell STA 查询此项目的提供程序能力，保持其他虚拟位置命令的原有状态。
    let attrs = unsafe { item.GetAttributes(mask) }.map_err(com::map_error)?;
    Ok(attrs.0 & mask.0 == mask.0)
}

/// 把字节放进 `GlobalAlloc` 的内存块，再交给剪贴板。
///
/// 成功时所有权转移给系统（**不能**再 GlobalFree）；失败时必须自己释放，
/// 否则每次打开剪贴板都漏一小块。
fn set_bytes(format: u32, bytes: &[u8]) -> PortResult<()> {
    let handle = alloc_bytes(bytes)?;
    // SAFETY: 句柄交给系统；失败时句柄仍归我们，必须释放。
    match unsafe { SetClipboardData(format, Some(HANDLE(handle.0))) } {
        Ok(_) => Ok(()),
        Err(error) => {
            // SAFETY: SetClipboardData 失败，所有权没有转移。
            let _ = unsafe { GlobalFree(Some(handle)) };
            Err(PortError::Io(format!("写入剪贴板失败：{}", error.message())))
        }
    }
}

fn alloc_bytes(bytes: &[u8]) -> PortResult<HGLOBAL> {
    // SAFETY: GlobalAlloc 分配一块可移动内存。
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(|error| {
        PortError::Io(format!("分配剪贴板内存失败：{}", error.message()))
    })?;

    // SAFETY: handle 刚分配，长度是 bytes.len()。
    let target = unsafe { GlobalLock(handle) };
    if target.is_null() {
        // SAFETY: 锁不上说明块无效，直接释放。
        unsafe {
            let _ = GlobalFree(Some(handle));
        }
        return Err(PortError::Io("锁定剪贴板内存失败".to_string()));
    }
    // SAFETY: 目标块至少有 bytes.len() 字节，源区间同长度。
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target as *mut u8, bytes.len());
        // GlobalUnlock 在锁计数归零时返回 FALSE（这是成功路径），所以忽略它的返回值。
        let _ = GlobalUnlock(handle);
    }

    Ok(handle)
}

/// 组装 `DROPFILES` 结构 + 双 0 结尾的宽字符路径表。
///
/// 布局（Explorer 也是这个）：
/// ```text
/// [DROPFILES 20 字节] [路径1 UTF-16 NUL] [路径2 UTF-16 NUL] … [额外一个 NUL]
/// ```
/// 那个"额外空字符"是列表终止符，少了它很多程序会读到越界。
fn build_hdrop(paths: &[PathBuf]) -> Vec<u8> {
    let files = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        pt: POINT::default(),
        fNC: false.into(),
        // fWide = TRUE：路径按 UTF-16 存，否则非 ASCII 文件名会变成乱码。
        fWide: true.into(),
    };

    let mut out = Vec::with_capacity(
        size_of::<DROPFILES>()
            + paths
                .iter()
                .map(|path| (path.as_os_str().encode_wide().count() + 1) * 2)
                .sum::<usize>()
            + 2,
    );

    // SAFETY: DROPFILES 是 POD（全是整数与 POINT），按字节读出它的内存布局是它存在的意义。
    out.extend_from_slice(unsafe {
        std::slice::from_raw_parts(
            (&files as *const DROPFILES).cast::<u8>(),
            size_of::<DROPFILES>(),
        )
    });

    for path in paths {
        for unit in path.as_os_str().encode_wide() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
    }
    // 列表终止符
    out.extend_from_slice(&[0, 0]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idlist_uses_one_parent_and_keeps_every_child_in_order() {
        let mut data: Vec<_> = [2u32, 16, 28, 22].into_iter()
            .flat_map(u32::to_le_bytes).collect();
        data.extend([4, 0, 1, 2, 0, 0]);
        data.extend([4, 0, 5, 6, 0, 0]);
        data.extend([4, 0, 3, 4, 0, 0]);
        assert_eq!(parse_idlists(&data).unwrap(), [
            vec![4, 0, 1, 2, 4, 0, 3, 4, 0, 0],
            vec![4, 0, 1, 2, 4, 0, 5, 6, 0, 0],
        ]);
        assert!(parse_idlists(&data[..data.len() - 1]).is_none());
        data[8..12].copy_from_slice(&1u32.to_le_bytes());
        assert!(parse_idlists(&data).is_none());
    }

    #[test]
    fn hdrop_layout_has_header_and_double_terminator() {
        let paths = vec![PathBuf::from("C:\\a.txt")];
        let blob = build_hdrop(&paths);

        // 头部第一个字段是列表相对本结构起点的偏移，必须等于结构自身大小。
        let offset = u32::from_ne_bytes([blob[0], blob[1], blob[2], blob[3]]);
        assert_eq!(offset as usize, size_of::<DROPFILES>());

        // fWide 在结构最后 4 个字节（BOOL）。
        assert_eq!(&blob[16..20], &1i32.to_ne_bytes());

        let text = String::from_utf16_lossy(
            &blob[size_of::<DROPFILES>()..]
                .as_chunks::<2>().0
                .iter()
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|unit| *unit != 0)
                .collect::<Vec<u16>>(),
        );
        assert_eq!(text, "C:\\a.txt");

        // 结尾必须是两个 0 单元（路径终止 + 列表终止）。
        assert_eq!(&blob[blob.len() - 4..], &[0, 0, 0, 0]);
    }

    #[test]
    fn hdrop_keeps_every_path() {
        let paths = vec![PathBuf::from("C:\\a"), PathBuf::from("C:\\b")];
        let blob = build_hdrop(&paths);
        let units: Vec<u16> = blob[size_of::<DROPFILES>()..]
            .as_chunks::<2>().0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let text = String::from_utf16_lossy(&units);
        assert_eq!(text, "C:\\a\0C:\\b\0\0");
    }

    #[test]
    fn unicode_text_is_utf16_with_double_terminator() {
        let blob = encode_unicode_text("C:\\a\r\n中");
        let units: Vec<u16> = blob
            .as_chunks::<2>().0
            .iter()
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        // 非 ASCII 必须按 UTF-16 存，否则粘到别的程序会乱码。
        assert_eq!(units, vec![0x43, 0x3A, 0x5C, 0x61, 0x0D, 0x0A, 0x4E2D, 0]);
        assert_eq!(&blob[blob.len() - 2..], &[0, 0]);
    }
}
