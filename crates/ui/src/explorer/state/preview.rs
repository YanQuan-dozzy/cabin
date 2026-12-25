use super::*;

/// 预览窗格的边界状态。
///
/// `key` 是「当前该显示什么」的判等键：单选项用 `Entry`，空选/多选/不支持用 `Message`。
/// 每次 `update` 结束后重算一次，键没变就不触发读取——否则光标每动一下都会重读文件。
pub(in crate::explorer) struct PreviewState {
    pub(in crate::explorer) visible: bool,
    pub(in crate::explorer) key: Option<PreviewKey>,
    pub(in crate::explorer) request_generation: u64,
    pub(in crate::explorer) task: Option<ComponentTask>,
    pub(in crate::explorer) shell_slot: Option<PreviewShellSlot>,
    pub(in crate::explorer) shell_bounds: Option<NativeBounds>,
    pub(in crate::explorer) shell_deadline: Option<ComponentTimer>,
    /// 标题与元数据在发起请求时算一次，后台结果回来时不用再去列表里按 id 找。
    pub(in crate::explorer) title: Option<String>,
    pub(in crate::explorer) meta: Option<String>,
    pub(in crate::explorer) content: PreviewContent,
    /// 标题下方的补充说明（编码、截断）。
    pub(in crate::explorer) note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum PreviewKey {
    Message(String),
    Entry {
        tab: Option<TabId>,
        id: EntryId,
        modified: FileTime,
        bytes: u64,
    },
}

/// 就地重命名。同一时刻至多一行处于编辑态。
///
/// 为什么记 `item` 而不只记索引：目录刷新后索引会指向别的项，提交前必须确认
/// 改的还是原来那个文件。
pub(in crate::explorer) struct InlineRename {
    pub(in crate::explorer) index: usize,
    pub(in crate::explorer) item: EntryId,
    /// 原文件名，用来判断「没改动直接退出」。
    pub(in crate::explorer) original: String,
    pub(in crate::explorer) draft: String,
    /// 进编辑态时要选中的 UTF-16 单元数（只选主干，见 [`rename_selection_len`]）。
    pub(in crate::explorer) select: u32,
    /// 多选时编辑同一主干，选择快照决定编号顺序。
    pub(in crate::explorer) batch: Option<super::batch_rename::BatchRenameDraft>,
}

/// 行内编辑态该选中多少个 UTF-16 单元。
///
/// 与列表显示保持一致才符合原生手感：列表只画主干（隐藏了已知扩展名）时，
/// 进编辑态也只选主干——直接打字替换名字，后缀不会被吃掉；列表画全名时整段选中。
/// 单位必须用 UTF-16：`TextBox::SelectionLength` 就是按这个数的，中文一字算 1。
pub(in crate::explorer) fn rename_selection_len(name: &str, hide_extension: bool) -> u32 {
    let end = if hide_extension {
        cabin_core::entry::display_stem(name).len()
    } else {
        name.len()
    };
    u32::try_from(name[..end].encode_utf16().count()).unwrap_or(u32::MAX)
}

pub(in crate::explorer) enum PreviewContent {
    Empty,
    Loading,
    Image(Arc<[u8]>),
    Document(RichText),
    Media {
        uri: String,
        audio_only: bool,
    },
    Shell {
        path: PathBuf,
        fallback: cabin_core::preview::DocumentFallback,
    },
    Pdf(PreviewPdf),
    Message(String),
}

impl PreviewContent {
    /// 预览失败是常态。系统诊断只写调试日志，窗格保留当前文件名与元数据。
    pub(in crate::explorer) fn unsupported() -> Self {
        Self::Message(tr("不支持预览").to_owned())
    }

    pub(in crate::explorer) fn failed(error: impl std::fmt::Display) -> Self {
        tracing::debug!(%error, "预览不可用");
        Self::unsupported()
    }
}

pub(in crate::explorer) struct PreviewShellSlot {
    pub(in crate::explorer) session: cabin_shell_win::ShellPreview,
    pub(in crate::explorer) window: cabin_shell_win::preview_window::PreviewWindow,
    pub(in crate::explorer) bounds: NativeBounds,
    pub(in crate::explorer) ready: bool,
    pub(in crate::explorer) visible: bool,
}

impl Drop for PreviewShellSlot {
    fn drop(&mut self) {
        self.session.close_with(self.window.defer_destroy());
    }
}

pub(in crate::explorer) struct PreviewPdf {
    pub(in crate::explorer) path: PathBuf,
    pub(in crate::explorer) page: u32,
    pub(in crate::explorer) page_count: u32,
    pub(in crate::explorer) image: Option<cabin_shell_win::pdf::PdfPagePreview>,
    pub(in crate::explorer) failed: bool,
}

/// 一次预览请求：界面线程计算标题与元数据，后台解析文件或读取预览内容。
pub(in crate::explorer) struct PreviewRequest {
    pub(in crate::explorer) id: EntryId,
    pub(in crate::explorer) title: String,
    pub(in crate::explorer) meta: String,
    pub(in crate::explorer) modified: FileTime,
    pub(in crate::explorer) bytes: u64,
    pub(in crate::explorer) kind: PreviewKind,
    pub(in crate::explorer) path: Option<PathBuf>,
}

pub(in crate::explorer) enum PreviewPlan {
    Message(String),
    Request(PreviewRequest),
}

impl Default for PreviewState {
    fn default() -> Self {
        Self {
            visible: false,
            key: None,
            request_generation: 0,
            task: None,
            shell_slot: None,
            shell_bounds: None,
            shell_deadline: None,
            title: None,
            meta: None,
            content: PreviewContent::Empty,
            note: None,
        }
    }
}

impl PreviewState {
    pub(in crate::explorer) fn invalidate_request(&mut self) {
        self.request_generation = self.request_generation.wrapping_add(1);
        if let Some(task) = self.task.take() {
            task.cancel();
        }
        self.clear_shell();
    }

    pub(in crate::explorer) fn clear_shell(&mut self) {
        self.shell_slot = None;
        self.shell_bounds = None;
        self.shell_deadline = None;
    }

    pub(in crate::explorer) fn accepts(&self, generation: u64) -> bool {
        self.visible && self.request_generation == generation
    }

    pub(in crate::explorer) fn clear(&mut self) {
        self.invalidate_request();
        self.key = None;
        self.title = None;
        self.meta = None;
        self.content = PreviewContent::Empty;
        self.note = None;
    }
}

#[test]
fn preview_failures_never_show_system_diagnostics() {
    for error in [
        PortError::shell(0x80040154u32 as i32, "没有注册类"),
        PortError::Unsupported("此文件没有系统预览处理程序"),
        PortError::Io("读取失败".to_owned()),
        PortError::NotText,
    ] {
        let PreviewContent::Message(text) = PreviewContent::failed(error) else {
            panic!("预览不可用时应显示提示");
        };
        assert_eq!(text, "不支持预览");
    }
}
