use super::*;

/// 自绘对话框的类型。新建与重命名共用一套 `ContentDialog`，只有标题与提交动作不同。
#[derive(Debug)]
pub(in crate::explorer) enum DialogKind {
    NewFolder,
    /// 用所选项目新建文件夹：先建目录，再把打开对话框时选中的项目移进去。
    NewFolderWithSelection { parent: PathBuf, items: Vec<EntryId> },
    /// 展平文件夹的确认框。只展示说明，主按钮才执行。
    FlattenFolder { path: PathBuf, name: String },
    /// 保存发起位置，避免在对话框打开后切换目录时把快捷方式写到其他地方。
    NewShortcut { parent: PathBuf, tab: Option<TabId> },
    CompressArchive {
        source: super::archive_creation::ArchiveSource,
        options: cabin_core::archive::ArchiveOptions,
        suggested_stem: String,
    },
    Rename { item: EntryId, original: String },
    /// 卷 GUID 与显示用盘符分开保存，换盘时不会改到新盘。
    RenameVolume {
        target: cabin_fs_win::VolumeLabelTarget,
        drive: String,
    },
    /// 永久删除确认（Shift+Delete）。系统确认框需要泵消息，这里自绘。
    PermanentDelete { items: Vec<EntryId>, count: usize },
    /// 回收确认（开启「显示回收确认」后的 Delete）：确认后再移入回收站，可撤销。
    RecycleDelete { items: Vec<EntryId>, count: usize },
    /// 属性对话框。`items` 为 `None` 表示还在读。
    Properties {
        item: EntryId,
        items: Option<Vec<PropertyItem>>,
        error: Option<String>,
        summary: Option<String>,
    },
    /// 清空回收站确认。**不可撤销**，所以默认按钮落在「取消」。
    EmptyRecycleBin { count: usize },
    /// 还原所有项目的确认只对弹框时列出的项目有效。
    RestoreAll { items: Vec<EntryId> },
    /// 断开网络驱动器时"有打开的文件"（系统错误 1201）。
    ///
    /// 原生这里会问一句再强制断开。我们照做，但默认按钮落在「取消」：强制断开会让
    /// 正在写文件的程序突然丢句柄，不能靠一次回车就毁掉别人的工作。
    ForceDisconnect { drive: char },
    /// 复制 / 移动的同名冲突确认。
    ///
    /// 为什么必须在 UI 层问：`IFileOperation` 在 Shell 线程上带 `FOF_NOCONFIRMATION` 跑，
    /// 系统冲突框会被抑制且默认覆盖——不先问就会静默丢数据。
    Conflict {
        op: TransferOp,
        conflicts: Vec<String>,
    },
    /// 只读的快捷键帮助。
    Shortcuts,
    /// 记录打开共享面板时的选择，复制时仍使用同一批项目。
    Share {
        items: Vec<EntryId>,
        name: Option<String>,
        reason: String,
    },
    /// 设置窗口。改动先落在 `draft` 上，点「确定」才写回。
    ///
    /// 草稿装箱：`Settings` 有几十个字段，直接内联会把 `DialogKind` 撑到近 400 字节，
    /// 每次复制 / 匹配对话框都要搬一整份。
    /// `clear_thumbnails` 是动作而不是设置字段：勾选后随「确定」执行、随「取消」丢弃。
    Settings { draft: Box<Settings>, menu_only: bool, clear_thumbnails: bool },
    /// 「选择详细信息」：勾选列 + 上下移动。
    ///
    /// 与设置窗口同一套草稿语义：内部每一次点击只改 `draft`，取消 / 关闭直接丢弃，
    /// 否则用户点了「↑」再点取消，列顺序已经回不去了。
    Columns { draft: ColumnSet },
    /// 「管理集锦」：在「图片」之外再添加 / 移除图库收录的目录。
    ///
    /// 同样只改草稿，点「完成」才落盘并重扫；「添加文件夹…」只把路径塞进草稿，
    /// 用户在对话框里就能改主意。
    Gallery { draft: cabin_core::gallery::GalleryRoots },
    /// 「映射网络驱动器」对话框。
    ///
    /// `drive_text` 是盘符输入框的原文（空 = 自动）：用户可能填 `Z:`、`z`、`Z:////`，
    /// 解析放在 `MapDriveDraft::parse_drive`，错误就地显示在框下面。
    MapDrive {
        draft: MapDriveDraft,
        drive_text: String,
    },
    /// 撤销 / 重做会覆盖已有同名项。
    ///
    /// 覆盖的三种来源：撤销删除（原位置又被占住）、撤销移动（移回的地方有新同名项）、
    /// 重做移动 / 复制（目标目录里有新同名项）。都不能照原样执行：
    /// `IFileOperation` 带 `FOF_NOCONFIRMATION` 会直接覆盖，用户的新文件就没了。
    /// 这里先问一句：「替换」把占位项删进回收站再继续，「跳过」只处理不冲突的项。
    ///
    /// `action` 在弹框期间仍在原栈顶（取消时什么都不用做），确认后才取走。
    RestoreConflict {
        action: UndoAction,
        conflicts: Vec<PathBuf>,
        /// 一次撤销 / 重做里总共处理多少项（决定「跳过」之后还剩几项）。
        total: usize,
        /// 这次是重做：动作从重做栈取，执行 `forward_op`。
        redo: bool,
    },
    /// 批量重命名 / 规则批处理。草稿装箱的理由同 `Settings`：字段太多。
    BatchRename {
        state: Box<super::batch_rename::BatchRenameState>,
    },
    /// 批量操作的结果：成功 / 失败统计，失败项逐条列出。
    BatchReport {
        summary: String,
        failures: Vec<cabin_core::batch_rule::BatchFailure>,
    },
    /// 「查找重复文件…」的进度与结果。装箱的理由同 `Settings`：报告里有整份分组表。
    Duplicates {
        state: Box<super::dedupe::DedupeState>,
    },
    /// 要删的副本位于没有回收站的位置（网络共享 / 非本地磁盘卷）：先确认永久删除。
    DuplicatePermanentDelete {
        paths: Vec<PathBuf>,
        bytes: u64,
    },
    /// 命名工作区（B4）：正文里保存 / 恢复 / 删除，主按钮只负责收起。
    ///
    /// 草稿放在 `kind` 里而不是 `DialogState::draft`：保存后要把草稿换成规范化后的名字，
    /// 而 `DialogState::draft` 是「当前输入框原文」的唯一来源，对话框没有输入框时不该占着它。
    Workspaces { draft: String },
    /// 删除工作区确认。**不可撤销**，所以默认按钮落在「取消」；
    /// 确认后只删这条保存的工作区，不动任何文件。
    WorkspaceDeleteConfirm { name: String },
    /// 恢复工作区确认：会关掉当前窗口所有标签，先问一句再动手。
    WorkspaceRestoreConfirm { name: String, tabs: usize },
    /// 本应用内的文件变更时间线（B7），只读。
    Activity,
    /// 文件哈希：一次读盘算六种摘要，对话框里可粘贴摘要比对。
    Hashes {
        state: Box<super::tools::HashState>,
    },
    /// NTFS 数据流：列出全部流与内容预览，可新建空流 / 删除自建流。
    DataStreams {
        state: Box<super::tools::DataStreamState>,
    },
}
