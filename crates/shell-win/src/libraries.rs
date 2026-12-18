//! 导航窗格「库」节点的子项枚举。
//!
//! 原生 Win11 的「库」是可展开节点：文档 / 音乐 / 图片 / 视频四个默认库，加上用户自己
//! 新建的库。这份清单随机器而变，名字还是本地化的（中文系统是「文档」，不是
//! `Documents.library-ms`），所以只能问 Shell，不能照抄 `FOLDERID_*Library` 常量。
//!
//! 每个库真正的位置用 `IShellLibrary::GetDefaultSaveFolder` 取：库是聚合视图，一个库可以
//! 挂多个位置；Cabin 没有聚合页，只能落到"新建文件默认存到哪里"那个目录。取不到文件系统
//! 路径的库（位置全在已拔出的可移动盘、纯网络位置）跳过——这与原生「点开是空库」不同，
//! 但比画一行点了报错更诚实。

use std::path::PathBuf;

use cabin_core::ports::{CancelToken, LibraryPlace, PortResult};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STGM_READ};
use windows::Win32::UI::Shell::{
    DSFT_DETECT, IShellItem, IShellLibrary, ShellLibrary, SIGDN_FILESYSPATH,
};

use crate::com;

pub(crate) fn read() -> PortResult<Vec<LibraryPlace>> {
    let id = com::resolve("shell:Libraries")?;
    let entries = com::enumerate(&id, &CancelToken::new())?;
    let mut places = Vec::with_capacity(entries.len());
    for entry in entries {
        let Ok(item) = com::item(&entry.id) else {
            continue;
        };
        let Some(path) = default_save_folder(&item) else {
            continue;
        };
        places.push(LibraryPlace { name: entry.name().to_string(), path });
    }
    Ok(places)
}

/// 库的默认保存位置（`DSFT_DETECT`：用户设过就用设的，没设过取第一个位置）。
fn default_save_folder(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: 在 Shell STA 上；library 与 save 都是本函数持有的接口，作用域内有效。
    unsafe {
        let library: IShellLibrary = CoCreateInstance(&ShellLibrary, None, CLSCTX_INPROC_SERVER).ok()?;
        library.LoadLibraryFromItem(item, STGM_READ.0).ok()?;
        let save: IShellItem = library.GetDefaultSaveFolder(DSFT_DETECT).ok()?;
        com::display_name(&save, SIGDN_FILESYSPATH).map(PathBuf::from)
    }
}
