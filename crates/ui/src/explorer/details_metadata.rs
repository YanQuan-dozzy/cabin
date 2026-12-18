//! 详情窗格的元数据请求与单字段编辑。Windows 属性存储由 Shell 线程持有。

use std::time::Duration;

use cabin_shell_win::{DetailsMetadata, DetailsMetadataChange, DetailsMetadataSaved};

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetadataField {
    Title,
    Tags,
    Authors,
    /// 系统「备注」（`PKEY_Comment`）。单行文本，空串清除属性。
    Comment,
    /// 系统「主题」（`PKEY_Subject`）。单行文本，空串清除属性。
    Subject,
}

impl MetadataField {
    /// 详情窗格里可按写权限逐项编辑的字段，顺序即显示顺序。
    pub(super) const ALL: [Self; 5] = [
        Self::Title,
        Self::Tags,
        Self::Authors,
        Self::Comment,
        Self::Subject,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Title => "标题",
            Self::Tags => "标记",
            Self::Authors => "作者",
            Self::Comment => "备注",
            Self::Subject => "主题",
        }
    }

    /// 多行编辑的字段：标记 / 作者每行一个，其余单行。
    pub(super) fn multiline(self) -> bool {
        matches!(self, Self::Tags | Self::Authors)
    }

    pub(super) fn writable(self, snapshot: &DetailsMetadata) -> bool {
        match self {
            Self::Title => snapshot.title_writable,
            Self::Tags => snapshot.tags_writable,
            Self::Authors => snapshot.authors_writable,
            Self::Comment => snapshot.comment_writable,
            Self::Subject => snapshot.subject_writable,
        }
    }

    pub(super) fn display(self, snapshot: &DetailsMetadata) -> String {
        match self {
            Self::Title => snapshot.title.clone().unwrap_or_default(),
            Self::Tags => snapshot.tags.join(tr(cabin_core::entry::ATTRIBUTE_SEPARATOR)),
            Self::Authors => snapshot.authors.join(tr(cabin_core::entry::ATTRIBUTE_SEPARATOR)),
            Self::Comment => snapshot.comment.clone().unwrap_or_default(),
            Self::Subject => snapshot.subject.clone().unwrap_or_default(),
        }
    }

    fn draft(self, snapshot: &DetailsMetadata) -> String {
        match self {
            Self::Title => self.display(snapshot),
            Self::Tags => snapshot.tags.join("\n"),
            Self::Authors => snapshot.authors.join("\n"),
            Self::Comment | Self::Subject => self.display(snapshot),
        }
    }

    fn changed_value(self, snapshot: &DetailsMetadata, input: &str) -> Option<DetailsMetadataChange> {
        match self {
            Self::Title => (snapshot.title.as_deref().unwrap_or_default() != input)
                .then(|| DetailsMetadataChange::Title(input.to_owned())),
            Self::Authors => {
                let authors = split_tags(input);
                (snapshot.authors != authors).then_some(DetailsMetadataChange::Authors(authors))
            }
            Self::Tags => {
                let tags = split_tags(input);
                (snapshot.tags != tags).then_some(DetailsMetadataChange::Tags(tags))
            }
            Self::Comment => (snapshot.comment.as_deref().unwrap_or_default() != input)
                .then(|| DetailsMetadataChange::Comment(input.to_owned())),
            Self::Subject => (snapshot.subject.as_deref().unwrap_or_default() != input)
                .then(|| DetailsMetadataChange::Subject(input.to_owned())),
        }
    }
}

fn split_tags(input: &str) -> Vec<String> {
    // WinUI 粘贴和键入换行可能用不同的行尾。分号属于标记本身，照原样保存。
    input.split(['\r', '\n']).filter(|line| !line.trim().is_empty()).map(str::to_owned).collect()
}

#[derive(Debug)]
pub enum MetadataMessage {
    Read(u64),
    ReadDone(u64, PortResult<DetailsMetadata>),
    Edit(u64, MetadataField),
    Draft(u64, String),
    Cancel(u64),
    Save(u64),
    /// 直接把评级设成给定星数（0 = 清除）。星级按钮不需要文本草稿。
    SetRating(u64, u8),
    Saved(u64, PortResult<DetailsMetadataSaved>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MetadataTarget {
    tab: Option<TabId>,
    id: EntryId,
    modified: cabin_core::entry::FileTime,
    created: cabin_core::entry::FileTime,
    bytes: u64,
    attrs: cabin_core::entry::FileAttrs,
}

impl MetadataTarget {
    fn same_selection(&self, other: &Self) -> bool {
        self.tab == other.tab && self.id == other.id
    }
}

pub(super) struct MetadataDraft {
    pub(super) id: u64,
    pub(super) field: MetadataField,
    pub(super) text: String,
}

struct MetadataWrite {
    generation: u64,
    /// 正在写的字段名。失败时逐项提示「无法保存备注：…」，而不是一条笼统的错误。
    field: &'static str,
    task: ComponentTask,
}

#[derive(Default)]
pub(super) struct DetailsMetadataState {
    target: Option<MetadataTarget>,
    pub(super) generation: u64,
    pub(super) snapshot: Option<DetailsMetadata>,
    pub(super) draft: Option<MetadataDraft>,
    pub(super) notice: Option<String>,
    pub(super) input_focused: Rc<Cell<bool>>,
    pub(super) input: ElementRef<TextBox>,
    next_draft_id: u64,
    read_timer: Option<ComponentTimer>,
    read_task: Option<ComponentTask>,
    read_cancel: CancelToken,
    writing: Option<MetadataWrite>,
}

impl DetailsMetadataState {
    pub(super) fn saving(&self) -> bool {
        self.writing.is_some()
    }

    pub(super) fn can_save(&self) -> bool {
        !self.saving() && self.requested_change().is_some()
    }

    fn requested_change(&self) -> Option<DetailsMetadataChange> {
        let snapshot = self.snapshot.as_ref()?;
        let draft = self.draft.as_ref()?;
        if !draft.field.writable(snapshot) {
            return None;
        }
        draft.field.changed_value(snapshot, &draft.text)
    }

    fn cancel_read(&mut self) {
        self.read_timer = None;
        self.read_cancel.cancel();
        if let Some(task) = self.read_task.take() {
            task.cancel();
        }
    }

    fn queue_read(&mut self, context: &ComponentContext<ExplorerView>) {
        self.cancel_read();
        if self.target.is_some() {
            self.read_cancel = CancelToken::new();
            // 方向键快速扫过文件时，只打开最后实际停留的处理程序。
            self.read_timer = Some(context.set_timeout(Duration::from_millis(120),
                Msg::DetailsMetadata(MetadataMessage::Read(self.generation))));
        }
    }

    fn close_draft(&mut self) {
        self.draft = None;
        self.input_focused.set(false);
    }

    fn select(&mut self, target: Option<MetadataTarget>, context: &ComponentContext<ExplorerView>) {
        self.target = target;
        self.generation = self.generation.wrapping_add(1);
        self.snapshot = None;
        self.notice = None;
        self.close_draft();
        self.queue_read(context);
    }
}

impl Drop for DetailsMetadataState {
    fn drop(&mut self) {
        self.cancel_read();
    }
}

impl ExplorerView {
    fn details_metadata_target(&self) -> Option<MetadataTarget> {
        if !self.core.settings.details_pane || self.shell.is_none() {
            return None;
        }
        let entry = self.core.single_selected()?;
        if entry.is_dir || entry.is_virtual || entry.id.as_path().is_none()
            || entry.attrs.contains(cabin_core::entry::FileAttrs::OFFLINE)
            || entry.attrs.contains(cabin_core::entry::FileAttrs::REPARSE_POINT)
        {
            return None;
        }
        Some(MetadataTarget {
            tab: self.core.tabs.active_id(),
            id: entry.id.clone(),
            modified: entry.mtime,
            created: entry.ctime,
            bytes: entry.size,
            attrs: entry.attrs,
        })
    }

    pub(super) fn sync_details_metadata(&mut self, context: &ComponentContext<Self>) {
        let target = self.details_metadata_target();
        let metadata = &mut self.details_metadata;
        if metadata.writing.as_ref().is_some_and(|write| write.task.is_rejected())
            && metadata.writing.take().is_some_and(|write| write.generation == metadata.generation)
        {
            metadata.close_draft();
            metadata.snapshot = None;
            metadata.notice = Some(tr("保存结果未返回，正在重新读取实际属性").to_string());
            metadata.queue_read(context);
        }
        let same_item = target.as_ref().zip(metadata.target.as_ref())
            .is_some_and(|(next, prev)| next.same_selection(prev));
        if metadata.target != target && (!same_item || metadata.draft.is_none()) {
            metadata.select(target, context);
            return;
        }
        // 写入前 Shell 会核对版本。编辑时保留草稿，避免监听更新直接丢掉用户输入。
        let rejected = metadata.read_timer.as_ref().is_some_and(ComponentTimer::is_rejected)
            || metadata.read_task.as_ref().is_some_and(ComponentTask::is_rejected);
        if rejected {
            metadata.queue_read(context);
        }
    }

    pub(super) fn update_details_metadata(&mut self, message: MetadataMessage, context: &ComponentContext<Self>) {
        let current = self.details_metadata_target();
        let metadata = &mut self.details_metadata;
        match message {
            MetadataMessage::Read(generation) if generation == metadata.generation => {
                metadata.read_timer = None;
                let Some(path) = metadata.target.as_ref().and_then(|target| target.id.as_path()).map(Path::to_path_buf) else { return };
                let Some(shell) = self.shell.clone() else { return };
                let cancel = metadata.read_cancel.clone();
                metadata.read_task = Some(context.spawn_background(move |_| {
                    let result = shell.read_details_metadata(path, cancel);
                    Msg::DetailsMetadata(MetadataMessage::ReadDone(generation, result))
                }));
            }
            MetadataMessage::ReadDone(generation, result) if generation == metadata.generation => {
                metadata.read_task = None;
                metadata.snapshot = result.ok();
            }
            MetadataMessage::Edit(generation, field) if generation == metadata.generation && !metadata.saving() => {
                let Some(snapshot) = metadata.snapshot.as_ref().filter(|snapshot| field.writable(snapshot)) else { return };
                metadata.next_draft_id = metadata.next_draft_id.wrapping_add(1);
                metadata.notice = None;
                metadata.draft = Some(MetadataDraft { id: metadata.next_draft_id, field, text: field.draft(snapshot) });
            }
            MetadataMessage::Draft(id, text) if !metadata.saving() => {
                if let Some(draft) = metadata.draft.as_mut().filter(|draft| draft.id == id) {
                    draft.text = text;
                }
            }
            MetadataMessage::Cancel(id) if !metadata.saving() && metadata.draft.as_ref().is_some_and(|draft| draft.id == id) => {
                metadata.close_draft();
                if metadata.notice.take().is_some() {
                    metadata.snapshot = None;
                    metadata.queue_read(context);
                }
            }
            MetadataMessage::Save(id) if !metadata.saving() && metadata.draft.as_ref().is_some_and(|draft| draft.id == id) => {
                let Some(target) = metadata.target.as_ref() else { return };
                if !current.as_ref().is_some_and(|item| target.same_selection(item)) {
                    return;
                }
                let Some(path) = target.id.as_path().map(Path::to_path_buf) else { return };
                let Some((original, change)) = metadata.snapshot.clone().zip(metadata.requested_change()) else { return };
                let Some(shell) = self.shell.clone() else { return };
                let generation = metadata.generation;
                let field = metadata.draft.as_ref().map_or("", |draft| draft.field.label());
                metadata.notice = None;
                let task = context.spawn_background(move |_| {
                    let result = shell.write_details_metadata(path, original, change);
                    Msg::DetailsMetadata(MetadataMessage::Saved(generation, result))
                });
                metadata.writing = Some(MetadataWrite { generation, field, task });
            }
            MetadataMessage::SetRating(generation, stars) if generation == metadata.generation && !metadata.saving() => {
                let Some(snapshot) = metadata.snapshot.as_ref().filter(|snapshot| snapshot.rating_writable) else { return };
                if snapshot.rating == stars {
                    return;
                }
                let Some(target) = metadata.target.as_ref() else { return };
                if !current.as_ref().is_some_and(|item| target.same_selection(item)) {
                    return;
                }
                let Some(path) = target.id.as_path().map(Path::to_path_buf) else { return };
                let original = snapshot.clone();
                let Some(shell) = self.shell.clone() else { return };
                metadata.notice = None;
                let task = context.spawn_background(move |_| {
                    let result = shell.write_details_metadata(
                        path,
                        original,
                        DetailsMetadataChange::Rating(stars),
                    );
                    Msg::DetailsMetadata(MetadataMessage::Saved(generation, result))
                });
                metadata.writing = Some(MetadataWrite { generation, field: "评级", task });
            }
            MetadataMessage::Saved(generation, result) => {
                let Some(write) = metadata
                    .writing
                    .take_if(|write| write.generation == generation)
                else {
                    return;
                };
                if generation != metadata.generation {
                    return;
                }
                let field = tr(write.field);
                match result {
                    Err(error) => {
                        // 逐项提示：说清是哪个字段没写进去，用户才知道重试哪一行。
                        metadata.notice = Some(tr_args(
                            "无法保存{field}：{error}",
                            &[("field", field), ("error", &error.to_string())],
                        ));
                    }
                    Ok(saved) => {
                        metadata.close_draft();
                        metadata.target = current;
                        metadata.notice = Some(if saved.snapshot.is_err() {
                            tr("已保存，正在重新读取详细信息").to_string()
                        } else if saved.adjusted {
                            tr("文件格式调整了输入，已显示系统实际保存的值").to_string()
                        } else {
                            tr("已保存").to_string()
                        });
                        metadata.snapshot = saved.snapshot.ok();
                        if metadata.snapshot.is_none() {
                            metadata.queue_read(context);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_keep_literal_semicolons_and_accept_winui_line_endings() {
        assert_eq!(split_tags("风景;雪\r\n\r旅程\n  \n作品"), ["风景;雪", "旅程", "作品"]);
        assert!(split_tags("\r\n \t\n").is_empty());
    }
}
