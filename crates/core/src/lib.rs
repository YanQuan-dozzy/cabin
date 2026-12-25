//! # cabin-core
//!
//! 与平台无关的应用核心：位置标识、目录项模型、端口 trait、标签/历史/选择/排序/命令。
//!
//! 设计约束：
//! - **不依赖 `windows`**：所有平台能力从 [`ports`] 注入，纯核心可以单测、可以 mock。
//! - **路径不是事实，PIDL 才是**：见 [`id::EntryId`] 与 D2。
//! - **视图层不写颜色/尺寸字面量**：那一层在 `cabin-ui-kit` 的 token 里。

pub mod activity;
pub mod app;
pub mod archive;
pub mod batch_rule;
pub mod breadcrumb;
pub mod cli;
pub mod clipboard;
pub mod cloud;
pub mod columns;
pub mod command;
pub mod drag;
pub mod entry;
pub mod extract_batch;
pub mod file_favorites;
pub mod file_kinds;
pub mod folder_kind;
pub mod folder_view;
pub mod gallery;
pub mod hash;
pub mod home_filter;
pub mod id;
pub mod i18n;
pub mod menu;
pub mod naming;
pub mod netdrive;
pub mod palette;
pub mod ports;
pub mod preview;
pub mod quick_access;
pub mod recent;
pub mod reconcile;
pub mod regex;
pub mod saved_search;
pub mod scan_budget;
pub mod search_index;
pub mod selection;
pub mod session;
pub mod settings;
pub mod shortcuts;
pub mod sort;
pub mod streams;
pub mod typeahead;
pub mod tab;
pub mod this_pc;
pub mod undo;
pub mod view_mode;
pub mod workspace;

pub use app::AppCore;
pub use breadcrumb::{Crumb, breadcrumbs};
pub use clipboard::{ClipMode, ClipboardContent};
pub use columns::ColumnSet;
pub use entry::{Entry, EntryState, FileAttrs, FileTime, IconKey, IconKind};
pub use folder_kind::FolderKind;
pub use id::{EntryId, Pidl};
pub use i18n::{Lang, Language, tr, tr_args, tr_fill, tr_in};
pub use ports::{
    CancelToken, NavPlace, PortError, PortResult, PropertyItem, PropertyKey, PropValue, ShellPort,
    ThisPcKind, ThisPcPlace,
};
pub use preview::{MediaKind, PreviewDoc, PreviewInline, PreviewKind, PreviewParagraph};
pub use quick_access::PinnedFolders;
pub use reconcile::{DeltaStats, SnapshotDelta, split_change};
pub use scan_budget::{ScanBudget, ScanBudgetLevel};
pub use search_index::{
    IndexProblem, IndexStatus, VolumeIndexState, VolumeStatusRow,
};
pub use selection::SelectionModel;
pub use session::{Session, SessionBook};
pub use settings::{
    ColumnId, ColumnWidths, ProfileChoice, Settings, TextSize, ThemeChoice, Toggle,
    WindowPlacement,
};
pub use sort::{FolderOrder, NameOrder, SortKey, SortSpec};
pub use tab::{TabId, TabManager, TabStatus};
pub use undo::{UndoAction, UndoStack};
pub use view_mode::{ThemeFamily, ViewMode};

/// 常用类型的集中导入。
pub mod prelude {
    pub use crate::app::AppCore;
    pub use crate::clipboard::{ClipMode, ClipboardContent};
    pub use crate::columns::ColumnSet;
    pub use crate::command::{CommandContext, CommandId, CommandState};
    pub use crate::drag::{DropIntent, same_volume};
    pub use crate::entry::{Entry, FileAttrs, FileTime, IconKey};
    pub use crate::folder_kind::FolderKind;
    pub use crate::id::EntryId;
    pub use crate::netdrive::{MapDriveDraft, MapRequest, drive_label};
    pub use crate::ports::{
        CancelToken, NavPlace, PortError, PortResult, PropertyItem, PropertyKey, PropValue, ShellPort,
        ThisPcKind, ThisPcPlace,
    };
    pub use crate::selection::SelectionModel;
    pub use crate::i18n::{Lang, Language};
    pub use crate::settings::{
        ColumnId, ColumnWidths, ProfileChoice, Settings, TextSize, ThemeChoice, Toggle,
        WindowPlacement,
    };
    pub use crate::sort::{SortDirection, SortKey, SortSpec};
    pub use crate::tab::{TabId, TabStatus};
    pub use crate::undo::UndoAction;
    pub use crate::view_mode::{ThemeFamily, ViewMode};
}
