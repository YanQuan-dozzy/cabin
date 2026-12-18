//! 在 Shell STA 上读取 Windows 11 主页的收藏和推荐，并执行收藏命令。

use std::collections::HashSet;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use cabin_core::file_favorites::{FavoritePathMatch, find_path, path_key};
use cabin_core::id::{EntryId, Pidl};
use cabin_core::ports::{
    ContextMenuOutcome, FileFavoriteChange, FileFavorites, HomeRecommendation, PortError, PortResult,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, PROPERTYKEY};
use windows::Win32::Storage::EnhancedStorage::{HOMEGROUPING_RECOMMENDATIONS, PKEY_Home_Grouping};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CoCreateInstance, CoTaskMemFree,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    ECS_ENABLED, IContextMenu, IEnumIDList, IExplorerCommand, IShellFolder, IShellItem, IShellItem2,
    IShellItemArray, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SHCONTF_FOLDERS, SHCONTF_NONFOLDERS,
    SHCreateItemFromParsingName, SHCreateItemWithParent, SHCreateShellItemArrayFromShellItem,
    SHELLEXECUTEINFOW, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, Interface, PCWSTR, w};

use crate::{com, context_menu, is_local_file_path, pidl, quick, recent::registry_dword};

const MAX_CANDIDATES_PER_NAMESPACE: usize = 256;
const FAVORITES_UNAVAILABLE: PortError = PortError::Unsupported("当前系统未提供文件收藏");
// Windows SDK 10.0.26100.0 propkey.h；windows 0.62 没有生成这一项。
const HOME_RECOMMENDED: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x30c8eef4_a832_41e2_ab32_e3c3ca28fd29),
    pid: 20,
};

enum PinCommand {
    FileVerb,
    CommandStore(GUID),
}

pub(crate) fn read() -> PortResult<FileFavorites> {
    if pin_command().is_none() {
        return Ok(FileFavorites::default());
    }

    let mut unique = HashSet::new();
    let paths = HomeFiles::open()?
        .favorites()?
        .into_iter()
        .map(|(_, path)| path)
        .filter(|path| {
            let key = path_key(path).map_or_else(|| path.as_os_str().to_owned(), Into::into);
            unique.insert(key)
        })
        .collect();
    Ok(FileFavorites { available: true, paths })
}

/// 读取 Explorer 的推荐与账号内容开关，以及设备的账号文件数据策略。
pub fn explorer_shows_home_recommendations() -> bool {
    let explorer = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer");
    let policy = w!(r"Software\Policies\Microsoft\Windows\Explorer");
    recommendations_allowed(
        registry_dword(HKEY_CURRENT_USER, explorer, w!("ShowRecommendations")),
        registry_dword(HKEY_CURRENT_USER, explorer, w!("ShowCloudFilesInQuickAccess")),
        registry_dword(HKEY_LOCAL_MACHINE, policy, w!("DisableGraphRecentItems")),
    )
}

fn recommendations_allowed(
    section: Result<Option<u32>, ()>,
    account_files: Result<Option<u32>, ()>,
    account_policy: Result<Option<u32>, ()>,
) -> bool {
    // 推荐属性没有公开的本地/账号来源值。禁止账号内容时不读取无法判定来源的列表。
    matches!(section, Ok(None | Some(1..)))
        && matches!(account_files, Ok(None | Some(1..)))
        && matches!(account_policy, Ok(None | Some(0)))
}

pub(crate) fn read_recommendations() -> PortResult<Vec<HomeRecommendation>> {
    if !explorer_shows_home_recommendations() {
        return Ok(Vec::new());
    }
    // 使用新版 Home 自己的枚举。旧 Quick Access 的最近项和常用项不具备推荐语义。
    let id = com::resolve(quick::HOME_NAMESPACE)?;
    let home = HomeFiles::enumerate(quick::bind_namespace(&id)?, id)?;
    let mut unique_ids = HashSet::new();
    let mut unique_paths = HashSet::new();
    let mut recommended = Vec::new();
    home.scan(|relative| {
        let Some(item) = home.recommended_item(&relative) else { return };
        if !unique_ids.insert(item.id.clone()) {
            return;
        }
        let path = item.path.as_deref().map(|path| {
            path_key(path).map_or_else(|| path.as_os_str().to_owned(), Into::into)
        });
        if path.is_none_or(|path| unique_paths.insert(path)) {
            recommended.push(item);
        }
    })?;
    if !explorer_shows_home_recommendations() {
        recommended.clear();
    }
    Ok(recommended)
}

fn explicitly_recommended(marker: Option<bool>, group: Option<u32>) -> bool {
    marker == Some(true) || group == Some(HOMEGROUPING_RECOMMENDATIONS)
}

pub(crate) fn set(owner: isize, path: &Path, favorite: bool) -> PortResult<FileFavoriteChange> {
    let command = pin_command().ok_or(FAVORITES_UNAVAILABLE)?;
    if !is_local_file_path(path) {
        return Err(PortError::Unsupported("收藏夹只支持本地文件"));
    }
    let owner = HWND(owner as *mut core::ffi::c_void);
    if favorite {
        pin(owner, path, command).map(|()| FileFavoriteChange::Changed)
    } else {
        unpin(owner, path)
    }
}

fn pin_command() -> Option<PinCommand> {
    // 文件关联谓词和精简菜单的 CommandStore 指向同一个系统功能，注册方式随版本变化。
    if registered_guid(
        HKEY_CLASSES_ROOT,
        w!(r"*\shell\pintohomefile\command"),
        w!("DelegateExecute"),
    )
    .or_else(|| {
        registered_guid(
            HKEY_CLASSES_ROOT,
            w!(r"*\shell\pintohomefile"),
            w!("ExplorerCommandHandler"),
        )
    })
    .is_some()
    {
        return Some(PinCommand::FileVerb);
    }
    registered_guid(
        HKEY_LOCAL_MACHINE,
        w!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\CommandStore\shell\Windows.PinToHomeFile"),
        w!("ExplorerCommandHandler"),
    )
    .map(PinCommand::CommandStore)
}

fn registered_guid(root: HKEY, key: PCWSTR, name: PCWSTR) -> Option<GUID> {
    let mut data = [0u16; 40];
    let mut size = core::mem::size_of_val(&data) as u32;
    // SAFETY: key 和 name 都是 NUL 结尾的常量，data 与 size 是有效的出参。
    let status = unsafe {
        RegGetValueW(
            root,
            key,
            name,
            RRF_RT_REG_SZ,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let end = data.iter().position(|unit| *unit == 0)?;
    let text = String::from_utf16(&data[..end]).ok()?;
    GUID::try_from(text.trim_matches(['{', '}'])).ok()
}

fn pin(owner: HWND, path: &Path, command: PinCommand) -> PortResult<()> {
    let metadata = std::fs::metadata(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => PortError::NotFound,
        std::io::ErrorKind::PermissionDenied => PortError::AccessDenied,
        _ => PortError::Io(error.to_string()),
    })?;
    if !metadata.is_file() {
        return Err(PortError::Unsupported("收藏夹只支持文件"));
    }
    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let file = PCWSTR(file.as_ptr());
    match command {
        PinCommand::FileVerb => {
            let mut info = SHELLEXECUTEINFOW {
                cbSize: core::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_FLAG_NO_UI,
                hwnd: owner,
                lpVerb: w!("pintohomefile"),
                lpFile: file,
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            // SAFETY: NUL 结尾的路径在此次调用期间存活；只调用注册过的收藏谓词。
            unsafe { ShellExecuteExW(&mut info) }.map_err(com::map_error)
        }
        PinCommand::CommandStore(clsid) => {
            // SAFETY: 这些对象在 Shell STA 中创建和使用，路径缓冲区覆盖整个绑定过程。
            let (command, items) = unsafe {
                let command: IExplorerCommand =
                    CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER)
                        .map_err(com::map_error)?;
                let item: IShellItem =
                    SHCreateItemFromParsingName(file, None).map_err(com::map_error)?;
                let items: IShellItemArray =
                    SHCreateShellItemArrayFromShellItem(&item).map_err(com::map_error)?;
                (command, items)
            };
            // SAFETY: command 与 items 属于本 STA。只有系统处理器允许时才执行。
            if unsafe { command.GetState(&items, true) }.map_err(com::map_error)?
                != ECS_ENABLED.0 as u32
            {
                return Err(PortError::Unsupported("系统未为此文件启用收藏命令"));
            }
            // SAFETY: 用户选择的文件保留在 items，调用方已检查命令状态。
            unsafe { command.Invoke(&items, None) }.map_err(com::map_error)
        }
    }
}

fn unpin(owner: HWND, path: &Path) -> PortResult<FileFavoriteChange> {
    let home = HomeFiles::open()?;
    let rows = home.favorites()?;
    let candidates = rows.iter().map(|(_, path)| path.as_path());
    let matching = matching_path(path, candidates)?.ok_or(PortError::NotFound)?;
    let mut fallback = None;
    for (pidl, _) in rows
        .iter()
        .filter(|(_, candidate)| candidate.as_os_str() == matching.as_os_str())
    {
        if fallback.is_none() {
            fallback = Some(home.child_id(pidl)?);
        }
        // SAFETY: pidl 属于 home.folder，COM 处理者与调用方都在此 STA。
        let menu: IContextMenu = match unsafe { home.folder.GetUIObjectOf(owner, &[pidl.0], None) } {
            Ok(menu) => menu,
            Err(_) => continue,
        };
        if context_menu::invoke_known_command(&menu, owner, is_remove_verb)? {
            return Ok(FileFavoriteChange::Changed);
        }
    }
    fallback.map(FileFavoriteChange::UseSystemMenu).ok_or(PortError::NotFound)
}

/// 用主页命名空间里仍然已收藏的文件弹出系统菜单。
///
/// `item` 必须来自收藏端口返回的 `UseSystemMenu`。菜单是模态的，必须在 owner 所在的 UI 线程调用。
pub fn file_favorite_menu(
    item: &EntryId,
    owner: isize,
    position: (i32, i32),
) -> PortResult<ContextMenuOutcome> {
    if owner == 0 {
        return Err(PortError::Unsupported("窗口尚未就绪"));
    }
    let EntryId::Pidl(item) = item else {
        return Err(PortError::NotFound);
    };
    let owner = HWND(owner as *mut core::ffi::c_void);
    for namespace in quick::NAMESPACES.into_iter().rev() {
        let Ok(parent) = com::resolve(namespace) else {
            continue;
        };
        let EntryId::Pidl(parent_pidl) = &parent else {
            continue;
        };
        let Some(relative) = pidl::relative_to(parent_pidl.as_bytes(), item.as_bytes()) else {
            continue;
        };
        let folder = quick::bind_namespace(&parent)?;
        let child = pidl::OwnedPidl::new(&relative)?;
        // SAFETY: relative 来自这一 Home 父项下由 Shell 枚举到的 PIDL，且缓冲区保持存活。
        if unsafe { favorite_path(&folder, child.as_ptr()) }.is_none() {
            return Err(PortError::NotFound);
        }
        // SAFETY: owner 属于当前 UI 线程，child 在 GetUIObjectOf 与菜单交互期间有效。
        let menu: IContextMenu = unsafe { folder.GetUIObjectOf(owner, &[child.as_ptr()], None) }
            .map_err(com::map_error)?;
        return context_menu::popup_item_menu(
            &menu,
            owner,
            position,
            1,
            false,
            &cabin_core::menu::ClassicMenuFilter::default(),
        );
    }
    Err(PortError::NotFound)
}

fn matching_path<'a>(
    path: &Path,
    candidates: impl Iterator<Item = &'a Path>,
) -> PortResult<Option<&'a Path>> {
    match find_path(path, candidates) {
        FavoritePathMatch::Exact(candidate) => Ok(Some(candidate)),
        FavoritePathMatch::Missing => Ok(None),
        FavoritePathMatch::Uncertain => {
            Err(PortError::Unsupported("无法确认收藏项，请在主页选择对应文件"))
        }
    }
}

fn is_remove_verb(verb: &str) -> bool {
    // 只接受主页命名空间为确认为收藏的文件给出的取消固定或收藏专用命令。
    // removefromhome 也用于隐藏主页历史项，因此不能当作取消收藏。
    [
        "unpinfromhomefile",
        "unpinfromhome",
        "removefromfavorites",
        "unpinfromfavorites",
    ]
    .iter()
    .any(|candidate| verb.eq_ignore_ascii_case(candidate))
}

struct HomeFiles {
    id: EntryId,
    folder: IShellFolder,
    enumerator: Option<IEnumIDList>,
}

impl HomeFiles {
    fn open() -> PortResult<Self> {
        let mut last_error = PortError::NotFound;
        for namespace in quick::NAMESPACES.into_iter().rev() {
            let binding = com::resolve(namespace)
                .and_then(|id| quick::bind_namespace(&id).map(|folder| (id, folder)));
            let (id, folder) = match binding {
                Ok(binding) => binding,
                Err(error) => {
                    last_error = error;
                    continue;
                }
            };
            // 绑定新版主页后，以它的单一完整列表为准。枚举失败时改用旧命名空间，
            // 可能把未列出的收藏当作已经移除。
            return Self::enumerate(folder, id);
        }
        Err(last_error)
    }

    fn enumerate(folder: IShellFolder, id: EntryId) -> PortResult<Self> {
        let mut enumerator = None;
        let flags = (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0) as u32;
        // SAFETY: 绑定结果在 STA 内有效；S_FALSE 可表示合法的空命名空间。
        let result = unsafe { folder.EnumObjects(HWND::default(), flags, &mut enumerator) };
        com::check(result, "EnumObjects")?;
        Ok(Self { id, folder, enumerator })
    }

    fn child_id(&self, child: &HomeChildPidl) -> PortResult<EntryId> {
        let EntryId::Pidl(parent) = &self.id else {
            return Err(PortError::NotFound);
        };
        // SAFETY: child 是当前命名空间返回的相对 PIDL；复制的字节可以跨线程。
        let relative = unsafe { pidl::to_bytes(child.0) };
        if relative.is_empty() {
            return Err(PortError::NotFound);
        }
        let absolute = pidl::combine(parent.as_bytes(), &relative);
        Ok(EntryId::from_pidl(Pidl::from_bytes(absolute)))
    }

    fn favorites(&self) -> PortResult<Vec<(HomeChildPidl, PathBuf)>> {
        let mut favorites = Vec::new();
        self.scan(|pidl| {
            // SAFETY: 相对 PIDL 刚由当前文件夹的枚举器返回。
            if let Some(path) = unsafe { favorite_path(&self.folder, pidl.0) } {
                favorites.push((pidl, path));
            }
        })?;
        Ok(favorites)
    }

    fn recommended_item(&self, child: &HomeChildPidl) -> Option<HomeRecommendation> {
        // SAFETY: child 来自当前 STA 中由 self.folder 打开的枚举器，调用不转移 PIDL。
        let item: IShellItem = unsafe { SHCreateItemWithParent(None, Some(&self.folder), child.0) }.ok()?;
        let properties = item.cast::<IShellItem2>().ok()?;
        // SAFETY: 属性接口和 item 都在当前 STA，使用 SDK 的固定键只读两个标记。
        let marked = unsafe { properties.GetBool(&HOME_RECOMMENDED) }.ok().map(|value| value.as_bool());
        if marked != Some(true) {
            // SAFETY: 同一个系统项；分组为 4 也是明确的推荐标记。
            let group = unsafe { properties.GetUInt32(&PKEY_Home_Grouping) }.ok();
            if !explicitly_recommended(marked, group) {
                return None;
            }
        }
        let name = com::display_name(&item, SIGDN_NORMALDISPLAY).filter(|name| !name.trim().is_empty())?;
        let path = com::display_name(&item, SIGDN_FILESYSPATH)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute());
        // SAFETY: 读取文件夹属性。压缩文件也可能有 FOLDER 标志，但 STREAM 仍说明是文件。
        let is_folder = unsafe { item.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM) }.is_ok_and(|attributes| {
            attributes.contains(SFGAO_FOLDER) && !attributes.contains(SFGAO_STREAM)
        });
        Some(HomeRecommendation { id: self.child_id(child).ok()?, name, path, is_folder })
    }

    fn scan(&self, mut visit: impl FnMut(HomeChildPidl)) -> PortResult<()> {
        let Some(enumerator) = &self.enumerator else {
            return Ok(());
        };
        for index in 0..=MAX_CANDIDATES_PER_NAMESPACE {
            let mut pidl = HomeChildPidl(std::ptr::null_mut());
            // SAFETY: 请求一个子项，PIDL 的所有权归调用者。
            let result = unsafe { enumerator.Next(std::slice::from_mut(&mut pidl.0), None) };
            com::check(result, "枚举主页文件")?;
            if result.0 != 0 {
                break;
            }
            if pidl.0.is_null() {
                return Err(PortError::Io("主页返回了空文件标识".to_string()));
            }
            // 截断结果会使本应显示的推荐或收藏看似不存在。
            if index == MAX_CANDIDATES_PER_NAMESPACE {
                return Err(PortError::Unsupported("主页文件数量超过读取上限"));
            }
            visit(pidl);
        }
        Ok(())
    }
}

/// # Safety
/// `relative` 必须是 `folder` 下有效的相对 PIDL，且指针在调用期间保持有效。
unsafe fn favorite_path(folder: &IShellFolder, relative: *const ITEMIDLIST) -> Option<PathBuf> {
    // SAFETY: 调用方保证相对 PIDL 属于当前文件夹。
    let child: IShellItem = unsafe { SHCreateItemWithParent(None, Some(folder), relative) }.ok()?;
    // 项可能是最近文件，只有明确固定才算收藏。
    if quick::home_is_pinned(&child) != Some(true) {
        return None;
    }
    // ZIP 等文件也可能带 FOLDER 标记，因此同时查 STREAM 来区分真正的目录。
    // SAFETY: child 在当前 STA 上有效；只读外壳属性。
    let attributes = unsafe { child.GetAttributes(SFGAO_FOLDER | SFGAO_STREAM) }.ok()?;
    if attributes.contains(SFGAO_FOLDER) && !attributes.contains(SFGAO_STREAM) {
        return None;
    }
    let path = PathBuf::from(com::display_name(&child, SIGDN_FILESYSPATH)?);
    is_local_file_path(&path).then_some(path)
}

struct HomeChildPidl(*mut ITEMIDLIST);

impl Drop for HomeChildPidl {
    fn drop(&mut self) {
        // SAFETY: PIDL 由 IEnumIDList 通过 COM 任务分配器创建；CoTaskMemFree 接受空指针。
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

#[cfg(test)]
mod tests {
    use super::{explicitly_recommended, is_remove_verb, matching_path, recommendations_allowed};
    use std::path::Path;

    #[test]
    fn home_recommendations_require_explicit_shell_markers() {
        assert!(explicitly_recommended(Some(true), None));
        assert!(explicitly_recommended(None, Some(4)));
        assert!(!explicitly_recommended(None, None));
        for group in [0, 1, 2, 3, 5] {
            assert!(!explicitly_recommended(Some(false), Some(group)));
            assert!(!explicitly_recommended(None, Some(group)));
        }
    }

    #[test]
    fn home_recommendations_follow_shell_privacy() {
        assert!(recommendations_allowed(Ok(None), Ok(None), Ok(None)));
        assert!(recommendations_allowed(Ok(Some(1)), Ok(Some(1)), Ok(Some(0))));
        assert!(!recommendations_allowed(Ok(Some(0)), Ok(Some(1)), Ok(None)));
        assert!(!recommendations_allowed(Ok(Some(1)), Ok(Some(0)), Ok(None)));
        assert!(!recommendations_allowed(Ok(Some(1)), Ok(Some(1)), Ok(Some(1))));
        assert!(!recommendations_allowed(Err(()), Ok(None), Ok(None)));
        assert!(!recommendations_allowed(Ok(None), Err(()), Ok(None)));
        assert!(!recommendations_allowed(Ok(None), Ok(None), Err(())));
    }

    #[test]
    fn favorite_removal_requires_a_collection_verb() {
        assert!(is_remove_verb("UnpinFromHomeFile"));
        assert!(is_remove_verb("removefromfavorites"));
        for verb in [
            "delete",
            "removefromhome",
            "removefromrecent",
            "removefromfrequent",
        ] {
            assert!(!is_remove_verb(verb), "{verb}");
        }
    }

    #[test]
    fn favorite_removal_never_substitutes_a_file_with_different_case() {
        let ordinary = Path::new(r"C:\work\Foo.txt");
        let extended = Path::new(r"\\?\C:\work\Foo.txt");
        let distinct = Path::new(r"C:\work\foo.txt");
        assert_eq!(
            matching_path(extended, [ordinary, ordinary].into_iter()),
            Ok(Some(ordinary))
        );
        assert_eq!(
            matching_path(ordinary, [extended, distinct, ordinary].into_iter()),
            Ok(Some(ordinary))
        );
        assert_eq!(
            matching_path(extended, [ordinary, distinct].into_iter()),
            Ok(Some(ordinary))
        );
        assert!(matching_path(distinct, [ordinary].into_iter()).is_err());
    }
}
