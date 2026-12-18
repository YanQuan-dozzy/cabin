//! `update` 的分域处理函数。
//!
//! 跨域共用的自由函数（盘符判断、搜索排序、缩略图预算）在这里汇总，
//! 各域通过 `use super::super::*` 间接拿到。
mod file_ops;
mod interaction;
mod layout;
mod menus;
mod navigation;
mod panes;
pub(in crate::explorer) mod preview;
mod preview_shell;
pub(in crate::explorer) mod search;
mod settings;
mod workspaces;

pub(in crate::explorer) use panes::*;
// 纯逻辑：只有单测直接调用它；导航域内部用同模块路径。
#[cfg(test)]
pub(in crate::explorer) use navigation::step_suggestion;
#[cfg(test)]
pub(in crate::explorer) use navigation::inline_suppressed_by_edit;
#[cfg(test)]
pub(in crate::explorer) use navigation::{AddressLocalRoute, address_local_route};
#[cfg(test)]
pub(in crate::explorer) use navigation::filter_network_suggestions;
// 纯逻辑：只有单测直接调用；运行时走 `ExplorerView::middle_open`。
#[cfg(test)]
pub(in crate::explorer) use layout::{MiddleAction, middle_action};
// 纯逻辑：只有单测直接调用；运行时走 `ExplorerView::keyboard_menu`。
#[cfg(test)]
pub(in crate::explorer) use menus::{KeyboardMenuTarget, keyboard_menu_target};
pub(in crate::explorer) use file_ops::file_operation_notice;
