//! Win10 功能区和快速访问工具栏的原生弹出菜单。
//!
//! `TrackPopupMenuEx` 是模态调用，必须在 UI 线程上以主窗口为 owner。

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, GetCursorPos, HMENU, MENU_ITEM_FLAGS, MF_CHECKED,
    MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN,
    TrackPopupMenuEx,
};
use windows::core::PCWSTR;

/// 功能区或工具栏按钮右键菜单的命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RibbonMenuChoice {
    AddOrRemove,
    TogglePosition,
    ToggleCollapsed,
}

/// 右键菜单的目标决定首项。已添加的功能区命令仍显示「添加」，但置灰。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RibbonMenuTarget {
    Background,
    Command { pinned: bool },
    QuickAccessButton,
}

/// 在鼠标位置打开功能区或快速访问工具栏的右键菜单。
pub fn ribbon_context_menu(
    owner: isize,
    target: RibbonMenuTarget,
    below: bool,
    collapsed: bool,
) -> PortResult<Option<RibbonMenuChoice>> {
    let menu = PopupMenu::new()?;
    let command_item = match target {
        RibbonMenuTarget::Background => None,
        RibbonMenuTarget::Command { pinned } => Some((
            "添加到快速访问工具栏(&A)",
            if pinned {
                MF_STRING | MF_GRAYED
            } else {
                MF_STRING
            },
        )),
        RibbonMenuTarget::QuickAccessButton => Some(("从快速访问工具栏中删除(&R)", MF_STRING)),
    };
    if let Some((label, flags)) = command_item {
        menu.item(1, label, flags)?;
        menu.separator()?;
    }
    menu.layout_items(2, below, collapsed)?;
    Ok(match menu.track(owner)? {
        1 => Some(RibbonMenuChoice::AddOrRemove),
        2 => Some(RibbonMenuChoice::TogglePosition),
        3 => Some(RibbonMenuChoice::ToggleCollapsed),
        _ => None,
    })
}

/// 快速访问工具栏下拉菜单的命令。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QatMenuChoice {
    ToggleCommand(usize),
    TogglePosition,
    ToggleCollapsed,
}

/// 弹出工具栏下拉菜单。`entries` 按候选顺序提供文字和勾选状态，取消返回 `None`。
pub fn qat_menu(
    owner: isize,
    entries: &[(String, bool)],
    below: bool,
    collapsed: bool,
) -> PortResult<Option<QatMenuChoice>> {
    let menu = PopupMenu::new()?;
    for (index, (label, checked)) in entries.iter().enumerate() {
        let flags = if *checked {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        menu.item(index + 1, label, flags)?;
    }
    if !entries.is_empty() {
        menu.separator()?;
    }
    let position = entries.len() + 1;
    menu.layout_items(position, below, collapsed)?;
    let command = menu.track(owner)?;
    Ok(match command {
        _ if command == position => Some(QatMenuChoice::TogglePosition),
        _ if command == position + 1 => Some(QatMenuChoice::ToggleCollapsed),
        _ => command
            .checked_sub(1)
            .filter(|index| *index < entries.len())
            .map(QatMenuChoice::ToggleCommand),
    })
}

/// 系统弹出菜单的一项：勾选、置灰和分隔线都由系统按 Win10 原生样式绘制。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PopupMenuEntry {
    Item {
        label: String,
        checked: bool,
        enabled: bool,
    },
    Separator,
}

/// 弹出带勾选 / 置灰 / 分隔线的系统菜单，返回选中项在 `entries` 中的下标。
///
/// Win10 观感的功能区下拉（导航窗格 / 删除 / 重命名 / 更多）走这条路：
/// 外观由系统决定，而不是套 Win11 自绘弹层。
pub fn popup_menu(owner: isize, entries: &[PopupMenuEntry]) -> PortResult<Option<usize>> {
    let menu = PopupMenu::new()?;
    let mut has_item = false;
    for (index, entry) in entries.iter().enumerate() {
        match entry {
            PopupMenuEntry::Separator => menu.separator()?,
            PopupMenuEntry::Item {
                label,
                checked,
                enabled,
            } => {
                let mut flags = MF_STRING;
                if *checked {
                    flags |= MF_CHECKED;
                }
                if !*enabled {
                    flags |= MF_GRAYED;
                }
                menu.item(index + 1, label, flags)?;
                has_item = true;
            }
        }
    }
    if !has_item {
        return Ok(None);
    }
    let command = menu.track(owner)?;
    Ok(command
        .checked_sub(1)
        .filter(|&index| matches!(entries.get(index), Some(PopupMenuEntry::Item { .. }))))
}

/// 菜单构建中途失败或用户按 Esc 时都需要销毁句柄。
struct PopupMenu(HMENU);

impl PopupMenu {
    fn new() -> PortResult<Self> {
        // SAFETY: `Self` 持有返回的菜单句柄，并在 Drop 中释放。
        unsafe { CreatePopupMenu() }
            .map(Self)
            .map_err(|error| PortError::Io(format!("CreatePopupMenu: {error}")))
    }

    fn item(&self, command: usize, label: &str, flags: MENU_ITEM_FLAGS) -> PortResult<()> {
        let label: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
        // SAFETY: `self` 持有有效句柄，且以 NUL 结尾的文字在调用期间存活。
        unsafe { AppendMenuW(self.0, flags, command, PCWSTR(label.as_ptr())) }
            .map_err(|error| PortError::Io(format!("AppendMenuW: {error}")))
    }

    fn separator(&self) -> PortResult<()> {
        // SAFETY: `self` 持有有效句柄，分隔线无需命令号或文字。
        unsafe { AppendMenuW(self.0, MF_SEPARATOR, 0, PCWSTR::null()) }
            .map_err(|error| PortError::Io(format!("AppendMenuW: {error}")))
    }

    fn layout_items(&self, position: usize, below: bool, collapsed: bool) -> PortResult<()> {
        let position_label = if below {
            "在功能区上方显示快速访问工具栏(&S)"
        } else {
            "在功能区下方显示快速访问工具栏(&S)"
        };
        let collapse_flags = if collapsed {
            MF_STRING | MF_CHECKED
        } else {
            MF_STRING
        };
        self.item(position, position_label, MF_STRING)?;
        self.separator()?;
        self.item(position + 1, "最小化功能区(&N)", collapse_flags)
    }

    fn track(&self, owner: isize) -> PortResult<usize> {
        let mut point = POINT::default();
        // SAFETY: `point` 是本函数的局部变量，可写入光标的屏幕坐标。
        unsafe { GetCursorPos(&mut point) }
            .map_err(|error| PortError::Io(format!("GetCursorPos: {error}")))?;
        self.track_at(owner, point)
    }

    fn track_at(&self, owner: isize, point: POINT) -> PortResult<usize> {
        // SAFETY: self 持有有效句柄，调用方在 owner 的 UI 线程上。
        // `TPM_RETURNCMD` 让返回值直接是命令号（取消时为 0）。
        let command = unsafe {
            TrackPopupMenuEx(
                self.0,
                TPM_RETURNCMD.0 | TPM_LEFTALIGN.0 | TPM_TOPALIGN.0 | TPM_RIGHTBUTTON.0,
                point.x,
                point.y,
                HWND(owner as *mut core::ffi::c_void),
                None,
            )
        };
        Ok(command.0 as usize)
    }
}

impl Drop for PopupMenu {
    fn drop(&mut self) {
        // SAFETY: `self` 持有该句柄，且菜单已经退出模态调用。
        unsafe {
            let _ = DestroyMenu(self.0);
        }
    }
}

/// 右键拖入菜单在 owner 的 UI 线程显示。退出菜单和「取消」均不产生默认操作。
pub fn right_drop_menu(
    owner: isize,
    position: (i32, i32),
    options: cabin_core::drag::RightDropOptions,
) -> PortResult<Option<cabin_core::drag::RightDropAction>> {
    use cabin_core::drag::RightDropAction::{Copy, Link, Move};
    let menu = PopupMenu::new()?;
    let actions = [(Copy, "复制到当前位置(&C)"), (Move, "移动到当前位置(&M)"), (Link, "在当前位置创建快捷方式(&S)")];
    for (index, &(action, label)) in actions.iter().enumerate() {
        let flags = if options.allows(action) { MF_STRING } else { MF_STRING | MF_GRAYED };
        menu.item(index + 1, label, flags)?;
    }
    menu.separator()?;
    menu.item(actions.len() + 1, "取消", MF_STRING)?;
    let command = menu.track_at(owner, POINT { x: position.0, y: position.1 })?;
    Ok(command.checked_sub(1).and_then(|i| actions.get(i))
        .map(|&(action, _)| action).filter(|&action| options.allows(action)))
}
