//! # cabin-ui
//!
//! WinUI 3 视图层（Reactor 组件）。
//!
//! 硬规矩：
//! - **不写颜色/尺寸字面量**，一律从 `cabin_ui_kit::Tokens` 取；
//! - **不做 Shell/IO 调用**，一律 `spawn_background` 交给线程池，UI 线程只做渲染；
//! - 业务逻辑（选择语义、排序、命令可用性）在 `cabin_core`，这里只做映射。

mod config;
pub mod explorer;
mod format;
mod icon;
mod instance_windows;
mod menu;
mod session_book;

pub use explorer::{ExplorerView, Msg, Startup};
/// 选定本进程的会话文件（主实例 `session.txt` / 二次进程 `session-<pid>.txt`）。
///
/// 必须在 `App::run_component` 之前调用；窗口创建时就会读写会话。
pub use session_book::scope_to_process as scope_session_to_process;
