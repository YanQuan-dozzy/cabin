use super::*;

impl ShellPort for ShellHost {
    fn resolve(&self, target: &str) -> PortResult<EntryId> {
        let target = target.to_string();
        self.call(|reply| Job::Resolve { target, reply })
    }

    fn enum_folder(&self, id: &EntryId, cancel: &CancelToken) -> PortResult<Vec<Entry>> {
        let id = id.clone();
        let cancel = cancel.clone();
        self.call(|reply| Job::Enumerate { id, cancel, reply })
    }

    fn icon(&self, entry: &Entry, px: u32) -> PortResult<IconBitmap> {
        // 只把 `EntryId` 送过线程：`Entry` 刻意不实现 `Clone`（一项只应有一份），
        // 而取图标只关心"这是哪儿"。
        self.icon_for(&entry.id, px)
    }

    fn thumbnail(&self, entry: &Entry, px: u32) -> PortResult<Option<IconBitmap>> {
        self.thumbnail_for(&entry.id, px)
    }

    /// 本地路径不经过 STA 队列：`ShellExecuteW` 可能被 DDE 程序拖住，见 `open.rs` 的说明。
    ///
    /// 虚拟位置相反——必须先在本线程把 PIDL 解析出来，再交给 Shell 执行默认谓词，
    /// 所以排进 STA 队列（`Job::Open`）。
    fn open(&self, id: &EntryId) -> PortResult<()> {
        if id.as_path().is_some() {
            return open::launch(id);
        }
        let id = id.clone();
        self.call(|reply| Job::Open { id, reply })
    }

    fn open_with(&self, id: &EntryId, verb: &str) -> PortResult<()> {
        open::launch_with(id, verb)
    }

    fn properties(&self, id: &EntryId) -> PortResult<Vec<PropertyItem>> {
        let id = id.clone();
        self.call(|reply| Job::Properties { id, reply })
    }

    fn open_properties(&self, id: &EntryId) -> PortResult<()> {
        sheet::open(id)
    }

    fn customize_folder(&self, id: &EntryId) -> PortResult<()> {
        match id.as_path() {
            Some(path) => customize::open(path),
            // 属性表的「自定义」页只对文件系统文件夹成立。
            None => Err(PortError::Unsupported("虚拟位置的文件夹自定义")),
        }
    }

    fn quick_access(&self) -> PortResult<Vec<NavPlace>> {
        self.call(|reply| Job::QuickAccess { reply })
    }

    fn pictures_folder(&self) -> PortResult<std::path::PathBuf> {
        self.call(|reply| Job::PicturesFolder { reply })
    }

    fn file_favorites(&self) -> PortResult<FileFavorites> {
        self.call(|reply| Job::FileFavorites { reply })
    }

    fn home_recommendations(&self) -> PortResult<Vec<HomeRecommendation>> {
        self.call(|reply| Job::HomeRecommendations { reply })
    }

    fn set_file_favorite(
        &self,
        owner: isize,
        path: &std::path::Path,
        favorite: bool,
    ) -> PortResult<FileFavoriteChange> {
        let path = path.to_path_buf();
        self.call(|reply| Job::SetFileFavorite { owner, path, favorite, reply })
    }

    fn recent_files(&self) -> PortResult<SystemRecentFiles> {
        self.call(|reply| Job::RecentFiles { reply })
    }

    fn this_pc(&self) -> PortResult<Vec<ThisPcPlace>> {
        self.call(|reply| Job::ThisPc { reply })
    }

    fn wsl_places(&self) -> PortResult<WslPlaces> {
        self.call(|reply| Job::WslPlaces { reply })
    }


    fn operate(&self, op: FileOp, sink: Box<dyn ProgressSink>) -> PortResult<AbortHandle> {
        let abort = AbortHandle::default();
        self.operate_with_progress(0, op, sink, abort.clone())?;
        Ok(abort)
    }

    fn clipboard_get(&self) -> PortResult<Option<ClipboardContent>> {
        self.clipboard_snapshot().map(|snapshot| snapshot.map(|snapshot| snapshot.content))
    }

    fn clipboard_set(&self, content: &ClipboardContent) -> PortResult<()> {
        let content = content.clone();
        self.call(|reply| Job::ClipboardSet { content, reply })
    }

    fn clipboard_clear(&self) -> PortResult<()> {
        self.call(|reply| Job::ClipboardClear { sequence: None, reply }).map(|_| ())
    }
}
