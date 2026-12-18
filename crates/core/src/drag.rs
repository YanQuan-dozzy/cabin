//! 拖入语义：修饰键 + 卷 → 复制 / 移动。
//!
//! 原生资源管理器按卷决定默认效果：同一卷内拖动默认**移动**，跨卷默认**复制**；
//! `Ctrl` 强制复制，`Shift` 强制移动（`Ctrl+Shift` 是"创建快捷方式"，由 WinUI 的
//! `ShortcutItems` 分支先接走）。
//!
//! Reactor 0.108 的 `DragDropPolicy` 在渲染时固定成 Copy，回调里拿不到修饰键，
//! 所以落点仍要读物理键态（`cabin_shell_win::drop_modifiers`）。拖影/光标是系统协商
//! 的复制效果，实际执行的动作以这里为准。

use std::path::{Component, Path};

use crate::clipboard::ClipMode;
use crate::id::EntryId;

/// 右键落下后显式选择的命令，取消没有对应操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RightDropAction {
    Copy,
    Move,
    Link,
}

/// 来源权限与落点约束共同决定菜单项。不能向自己的子树复制或移动。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RightDropOptions {
    pub copy: bool,
    pub move_items: bool,
    pub link: bool,
}

impl RightDropOptions {
    /// 文件系统路径才可以接收快捷方式。重名复制仍走原有冲突确认。
    pub fn for_target(mut self, items: &[EntryId], dest: &EntryId) -> Self {
        let Some(target) = dest.as_path() else {
            self.link = false;
            return self;
        };
        let target = crate::folder_view::file_path_key(target);
        for id in items {
            let Some(source) = id.as_path() else {
                self.link = false;
                continue;
            };
            let normalized = crate::folder_view::file_path_key(source);
            if Path::new(&target).starts_with(Path::new(&normalized)) {
                self.copy = false;
                self.move_items = false;
            }
            if source.parent().is_some_and(|parent| {
                crate::folder_view::file_path_key(parent) == target
            }) {
                self.move_items = false;
            }
        }
        self
    }

    /// 弹出菜单和分派命令都要核对该项是否可用。
    pub fn allows(self, action: RightDropAction) -> bool {
        match action {
            RightDropAction::Copy => self.copy,
            RightDropAction::Move => self.move_items,
            RightDropAction::Link => self.link,
        }
    }
}

/// 一次拖入要执行的操作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropIntent {
    Copy,
    Move,
}

impl DropIntent {
    /// 修饰键 + 是否同卷 → 意图。
    ///
    /// - `Ctrl` = 复制（即使同卷）；
    /// - `Shift` = 移动（即使跨卷）；
    /// - 都不按 = 同卷移动、跨卷复制（原生默认）。
    pub fn from_modifiers(ctrl: bool, shift: bool, same_volume: bool) -> Self {
        if ctrl {
            Self::Copy
        } else if shift || same_volume {
            Self::Move
        } else {
            Self::Copy
        }
    }

    /// 复用已有的复制 / 剪切执行链路。
    pub fn clip_mode(self) -> ClipMode {
        match self {
            Self::Copy => ClipMode::Copy,
            Self::Move => ClipMode::Cut,
        }
    }

    /// 状态栏 / 失败提示里的动词。
    pub fn label(self) -> &'static str {
        match self {
            Self::Copy => "复制",
            Self::Move => "移动",
        }
    }
}

/// 所有源与目标是否都在同一个卷上。
///
/// 原生按卷切换默认效果；源跨越多个卷时按"跨卷"处理（默认复制），不把另一块盘上的
/// 文件悄悄移走。虚拟位置（MTP、压缩包、回收站）没有盘符，一律按跨卷处理。
pub fn same_volume(sources: &[EntryId], dest: &EntryId) -> bool {
    let Some(dest) = dest.as_path().and_then(volume_key) else {
        return false;
    };
    !sources.is_empty()
        && sources.iter().all(|source| {
            source
                .as_path()
                .and_then(volume_key)
                .is_some_and(|key| key == dest)
        })
}

/// `C:\`、`\\server\share\` 这样只保留卷的部分，大小写折叠成可比较的键。
fn volume_key(path: &Path) -> Option<String> {
    let mut components = path.components();
    let Component::Prefix(prefix) = components.next()? else {
        return None;
    };
    let mut key = prefix.as_os_str().to_string_lossy().to_lowercase();
    if matches!(components.next(), Some(Component::RootDir)) {
        key.push('\\');
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    // 只有下面两个走 Windows 路径语义的用例用得上。
    #[cfg(windows)]
    fn id(path: &str) -> EntryId {
        EntryId::from_path(std::sync::Arc::from(Path::new(path)))
    }

    // 右键拖放的"同卷 / 嵌套"判断走盘符与 UNC 前缀，依赖 Windows 路径语义。
    #[cfg(windows)]
    #[test]
    fn right_drop_respects_source_permissions_and_folder_boundaries() {
        let all = RightDropOptions { copy: true, move_items: true, link: true };
        let items = [id(r"C:\Test\Child")];
        let nested = all.for_target(&items, &id(r"c:\test\child\sub"));
        assert!(!nested.copy && !nested.move_items && nested.link);
        let parent = all.for_target(&items, &id(r"c:\test"));
        assert!(parent.copy && !parent.move_items && parent.link);
        let limited = RightDropOptions { link: false, move_items: false, ..all };
        assert_eq!(limited.for_target(&items, &id(r"D:\dest")), limited);
        assert_eq!(all.for_target(&items, &id(r"C:\Test\Child2")), all);
        assert!(!all.for_target(&items, &EntryId::RecycleBin).link);
    }

    #[test]
    fn ctrl_forces_copy_and_shift_forces_move() {
        // Ctrl 永远复制，即使同卷。
        assert_eq!(DropIntent::from_modifiers(true, false, true), DropIntent::Copy);
        assert_eq!(DropIntent::from_modifiers(true, false, false), DropIntent::Copy);
        // Shift 永远移动，即使跨卷。
        assert_eq!(DropIntent::from_modifiers(false, true, false), DropIntent::Move);
        assert_eq!(DropIntent::from_modifiers(false, true, true), DropIntent::Move);
        // Ctrl+Shift 由快捷方式分支先接走；走到这里按复制兜底。
        assert_eq!(DropIntent::from_modifiers(true, true, true), DropIntent::Copy);
    }

    #[test]
    fn default_follows_the_volume_like_explorer() {
        assert_eq!(DropIntent::from_modifiers(false, false, true), DropIntent::Move);
        assert_eq!(DropIntent::from_modifiers(false, false, false), DropIntent::Copy);
    }

    #[cfg(windows)]
    #[test]
    fn volume_compares_drive_letters_and_unc_shares() {
        assert!(same_volume(&[id("C:/a/x.txt")], &id("C:/b")));
        assert!(same_volume(&[id("c:/a/x.txt")], &id("C:/b")), "盘符大小写不敏感");
        assert!(!same_volume(&[id("C:/a/x.txt")], &id("D:/b")));
        assert!(
            !same_volume(&[id("C:/a/x.txt"), id("D:/a/y.txt")], &id("C:/b")),
            "源跨卷时按跨卷处理"
        );
        assert!(same_volume(
            &[id("//server/share/a/x.txt")],
            &id("//server/share/b")
        ));
        assert!(
            !same_volume(
                &[id("//server/share/a/x.txt")],
                &id("//server/other/b")
            ),
            "不同共享不是同一个卷"
        );
        // 虚拟位置没有盘符：按跨卷处理。
        assert!(!same_volume(&[EntryId::ThisPc], &id("C:/b")));
        assert!(!same_volume(&[id("C:/a/x.txt")], &EntryId::Home));
        assert!(!same_volume(&[], &id("C:/b")));
    }

    #[test]
    fn intents_map_to_existing_clip_modes() {
        assert_eq!(DropIntent::Copy.clip_mode(), ClipMode::Copy);
        assert_eq!(DropIntent::Move.clip_mode(), ClipMode::Cut);
        assert_eq!(DropIntent::Move.label(), "移动");
    }
}
