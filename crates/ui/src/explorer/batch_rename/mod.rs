//! 批量改名与规则批处理。
//!
//! 两条入口共用同一份预览与执行路径：
//! - `F2` /「重命名」在多选时仍走行内编辑器的「编号改名」（行为不变）；
//! - 「批量重命名…」打开对话框，做查找替换（Top5-1）与规则批处理（B6）。
//!
//! 预览、冲突检测与执行统计都在 `cabin_core::batch_rule`，这里只负责把 UI 草稿编译成
//! 规则、逐项调用 Shell，并把结果翻译成提示与撤销记录。

use std::time::SystemTime;

use cabin_core::batch_rule::{
    self, BatchAction, BatchExecutor, BatchItem, BatchPreview, BatchReport, BatchRules,
    PreviewContext, PreviewState,
};
use cabin_core::entry::{FileAttrs, FileTime};
use cabin_core::naming::{FindReplace, RenameChange};
use cabin_core::undo::AttributeChange;
use cabin_shell_win::{RenameBatchReport, RenameBatchRequest, is_local_file_path};

use super::update::file_operation_notice;
use super::view::{form_field, settings_chip, static_text};
use super::*;

pub(super) struct BatchRenameDraft {
    dir: PathBuf,
    sources: Vec<(String, bool)>,
}

/// 批量工具对话框的草稿。所有字段都能在界面上改，预览每次编辑后重算。
#[derive(Debug)]
pub(super) struct BatchRenameState {
    pub(super) dir: PathBuf,
    pub(super) items: Vec<BatchItem>,
    /// 源目录中的全部名字，用于改名冲突检测。
    pub(super) existing: Vec<String>,
    /// 目标目录中的名字；`None` 表示目录不可读或还没填。
    pub(super) destination_names: Option<Vec<String>>,
    /// 预览的「最近 N 天」基准：打开对话框时取一次，会话期间不跳。
    pub(super) now: FileTime,
    pub(super) find: String,
    pub(super) replace: String,
    pub(super) match_case: bool,
    pub(super) regex: bool,
    /// 正则写法错误的原因（界面提示并阻止执行；字面量模式恒为 `None`）。
    pub(super) regex_error: Option<String>,
    pub(super) action: BatchActionKind,
    pub(super) destination: String,
    pub(super) extensions: String,
    pub(super) name_contains: String,
    pub(super) min_size_kb: String,
    pub(super) max_size_kb: String,
    pub(super) modified_days: String,
    pub(super) match_readonly: bool,
    pub(super) match_hidden: bool,
    pub(super) include_dirs: bool,
    pub(super) set_readonly: bool,
    pub(super) set_hidden: bool,
    pub(super) clear_readonly: bool,
    pub(super) clear_hidden: bool,
    pub(super) preview: BatchPreview,
}

#[derive(Debug)]
pub enum BatchRenameHistory {
    New,
    Undo(UndoAction),
    Redo(UndoAction),
}

/// 批量规则执行的结果：执行统计与属性修改的可撤销记录。
pub(super) struct BatchOutcome {
    pub report: BatchReport,
    pub attribute_changes: Vec<AttributeChange>,
}

mod actions;
mod executor;
mod state;
mod view;

pub(in crate::explorer) use view::batch_rename_view;
use executor::*;

