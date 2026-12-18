//! 从 Windows 的 CommandStore 调用资源管理器原生幻灯片。

use cabin_core::folder_kind::is_picture_name;
use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::HWND;
use windows::core::{PCWSTR, w};

use crate::command_store::CommandStore;
use crate::context_menu::{CommandStoreMenu, query_command_store};
use crate::is_local_file_path;

const KEY: PCWSTR = w!("shell\\Windows.slideshow\\command");
const DELEGATE: &str = "{80c68d96-366b-11dc-9eaa-00161718cf63}";
const UNAVAILABLE: PortError = PortError::Unsupported("此 Windows 版本未提供系统幻灯片命令");

pub(super) fn available() -> bool {
    CommandStore::open_registered(KEY, DELEGATE).is_some()
}

pub(super) fn invoke(items: &[EntryId]) -> PortResult<()> {
    if items.is_empty()
        || items.iter().any(|id| {
            !id.as_path().is_some_and(|path| {
                is_local_file_path(path)
                    && path
                        .file_name()
                        .is_some_and(|name| is_picture_name(&name.to_string_lossy()))
            })
        })
    {
        return Err(PortError::Unsupported("幻灯片需要本地图片"));
    }
    let store = CommandStore::open_registered(KEY, DELEGATE).ok_or(UNAVAILABLE)?;
    // 交给 Shell 初始化 DelegateExecute、命令属性与选中项，避免猜私有 COM 对象的宿主协议。
    let command = query(items, &store)?;
    command.invoke(HWND::default())
}

fn query<'a>(items: &[EntryId], store: &'a CommandStore) -> PortResult<CommandStoreMenu<'a>> {
    const NAMES: &[&str] = &[
        "Windows.slideshow",
        "slideshow",
        "{73BCE053-3BBC-4AD7-9FE7-7A7C212C98E6}",
    ];
    query_command_store(items, store.key(), NAMES, "查询系统幻灯片命令")?
        .ok_or(PortError::Unsupported("系统幻灯片命令当前不可用"))
}

#[cfg(test)]
pub(super) fn check(items: &[EntryId]) -> PortResult<()> {
    let store = CommandStore::open_registered(KEY, DELEGATE).ok_or(UNAVAILABLE)?;
    query(items, &store).map(|_| ())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{Job, ShellHost};

    #[test]
    fn registered_slideshow_provider_offers_command_for_two_jpegs() {
        let _guard = crate::context_menu::MENU_TEST_LOCK.lock().unwrap();
        let host = ShellHost::spawn().expect("启动 Shell STA");
        if !host.picture_slideshow_available().expect("读取系统幻灯片注册") {
            return;
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("工作区目录");
        let fixture = root.join("fixtures/FT-Fixture/04-缩略图");
        let items = ["照片-01.jpg", "照片-02.jpg"]
            .into_iter()
            .map(|name| {
                let path = fixture.join(name);
                assert!(path.is_file(), "缺少测试照片：{}", path.display());
                EntryId::from_path(path)
            })
            .collect();
        // 只查询隐藏菜单里的命令，验证多选通路，不启动全屏播放器。
        host.call(|reply| Job::CheckPictureSlideshow { items, reply })
            .expect("系统幻灯片命令对两张 JPEG 可用");
    }
}
