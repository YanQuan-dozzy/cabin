//! Win10「音乐工具 / 视频工具」的播放命令。
//!
//! 两个页签的命令来自文件关联注册的规范谓词：`play`（播放 / 全部播放）与
//! `enqueue`（添加到播放列表，Windows Media Player 注册）。查询与执行都走
//! Shell 为整个选区提供的隐藏菜单（与「打印」同一条路），多选时一次交给播放器；
//! 逐个 `ShellExecute` 会起多个播放器实例，也就丢掉了「全部播放」的语义。
//!
//! 没有 `enqueue` 的系统（不装 WMP、只装了 Store 播放器）把「添加到播放列表」置灰。

use cabin_core::id::EntryId;
use cabin_core::ports::{PortError, PortResult};
use cabin_core::preview::MediaKind;
use windows::Win32::Foundation::S_FALSE;
use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR_COMMAND, AssocQueryStringW};
use windows::core::PCWSTR;

use crate::context_menu;

/// 当前媒体文件可用的播放命令。
///
/// 只报「添加到播放列表」：播放本身总能退回默认打开，不需要按关联置灰。
#[derive(Clone, Copy, Debug, Default)]
pub struct MediaCapabilities {
    pub enqueue: bool,
}

/// 在 Shell STA 上查询文件关联为这个媒体注册的播放谓词。
pub(super) fn capabilities(id: &EntryId) -> MediaCapabilities {
    let Some(extension) = local_media_extension(id) else {
        return MediaCapabilities::default();
    };
    MediaCapabilities {
        enqueue: has_verb(&extension, "enqueue"),
    }
}

/// 播放整个选区；文件类型没有注册 `play` 时退回默认打开第一项。
pub(super) fn play(items: &[EntryId]) -> PortResult<()> {
    let Some(first) = items.first() else {
        return Ok(());
    };
    if context_menu::invoke_selection_verb(items, "play", true)? {
        return Ok(());
    }
    // 第三方播放器常只注册 open：点「播放」至少要把文件交给它，而不是留下没反应的按钮。
    crate::open::launch(first)
}

/// 把整个选区加入系统播放器的播放列表。
pub(super) fn enqueue(items: &[EntryId]) -> PortResult<()> {
    if items.is_empty() {
        return Ok(());
    }
    if context_menu::invoke_selection_verb(items, "enqueue", true)? {
        Ok(())
    } else {
        Err(PortError::Unsupported("系统没有为这些文件注册「添加到播放列表」"))
    }
}

/// 本地媒体文件的关联扩展名（带点）。目录、非媒体与虚拟位置都不给命令。
fn local_media_extension(id: &EntryId) -> Option<String> {
    let path = id.as_path()?;
    if !crate::is_local_file_path(path) {
        return None;
    }
    MediaKind::for_name(&path.file_name()?.to_string_lossy())?;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    Some(format!(".{}", path.extension()?.to_str()?))
}

fn has_verb(extension: &str, verb: &str) -> bool {
    let extension: Vec<_> = extension.encode_utf16().chain(Some(0)).collect();
    let verb: Vec<_> = verb.encode_utf16().chain(Some(0)).collect();
    let mut length = 0;
    // SAFETY: 两个参数都是带 NUL 的 UTF-16。只查询命令长度时，S_FALSE 表示找到了关联。
    let result = unsafe {
        AssocQueryStringW(
            ASSOCF_NONE,
            ASSOCSTR_COMMAND,
            PCWSTR(extension.as_ptr()),
            PCWSTR(verb.as_ptr()),
            None,
            &mut length,
        )
    };
    result == S_FALSE && length > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_existing_local_media_files_get_commands() {
        let dir = std::env::temp_dir();
        let mp3 = dir.join("cabin-media-probe.mp3");
        std::fs::write(&mp3, b"x").expect("建临时媒体文件");
        assert_eq!(
            local_media_extension(&EntryId::from_path(mp3.clone())).as_deref(),
            Some(".mp3")
        );

        let notes = dir.join("cabin-media-probe.txt");
        std::fs::write(&notes, b"x").expect("建临时文本文件");
        assert_eq!(local_media_extension(&EntryId::from_path(notes.clone())), None);
        // 目录与不存在的媒体都不该出现音乐 / 视频工具命令。
        assert_eq!(local_media_extension(&EntryId::from_path(dir.clone())), None);
        assert_eq!(
            local_media_extension(&EntryId::from_path(dir.join("cabin-missing-9f2a.mp4"))),
            None
        );

        let _ = std::fs::remove_file(mp3);
        let _ = std::fs::remove_file(notes);
    }

    #[test]
    fn empty_selections_do_not_touch_the_shell() {
        // 没有目标时不能退回到「默认打开第一项」，也不该报失败。
        assert!(play(&[]).is_ok());
        assert!(enqueue(&[]).is_ok());
    }
}
