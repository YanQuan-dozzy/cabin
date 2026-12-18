//! 视图构建：`view()` 的各个分区。
//!
//! 每个文件自带 `use super::super::*;`，方法统一 `pub(in crate::explorer)`。
mod address_bar;
mod backstage;
mod command_bar;
mod dialogs;
mod home;
mod listing;
mod nav_pane;
mod preview_pane;
mod qat;
mod ribbon;
mod rows;
mod search_ribbon;
mod shell;
mod settings_view;
mod this_pc;
mod title_bar;

// 视图辅助函数跨分区使用（标题栏按钮、空态、文本宽度），统一在父模块汇一处。
pub(in crate::explorer) use command_bar::*;
pub(in crate::explorer) use dialogs::*;
#[cfg(test)]
pub(in crate::explorer) use home::home_filters;
pub(in crate::explorer) use listing::*;
pub(in crate::explorer) use nav_pane::*;
pub(in crate::explorer) use preview_pane::*;
pub(in crate::explorer) use ribbon::*;
pub(in crate::explorer) use rows::*;
pub(in crate::explorer) use settings_view::*;
pub(in crate::explorer) use shell::*;
