//! 虚拟列表缩略图：按 WinUI 当前实现的图标条排队，回收后放弃不再需要的工作。

use std::collections::BTreeMap;

use cabin_thumbs::{ThumbKey, ThumbStamp, ThumbnailCache, encode_png};

use super::*;

// 单张取图可能阻塞 Shell。小批次分开发布，快速滚动也只需等待已开始的一次调用。
const BATCH_SIZE: usize = 8;
const LIVE_BYTE_BUDGET: usize = 48 * 1024 * 1024;

pub(super) type LoadedThumbnails = Vec<(ThumbKey, Option<Arc<[u8]>>)>;

#[derive(Default)]
struct RealizedStrips {
    next: u64,
    keys: BTreeMap<u64, Vec<ThumbKey>>,
}

impl RealizedStrips {
    fn insert(&mut self, keys: Vec<ThumbKey>) -> u64 {
        self.next += 1;
        self.keys.insert(self.next, keys);
        self.next
    }

    fn wanted(&self, limit: usize) -> Vec<ThumbKey> {
        let mut seen = HashSet::new();
        // 滚动刚带进来的条带优先；同一条带保留从左到右的顺序。
        self.keys.values().rev().flatten()
            .filter(|key| seen.insert(*key))
            .take(limit)
            .cloned()
            .collect()
    }
}

struct ThumbnailInterest {
    strips: RefCell<RealizedStrips>,
    wake_queued: Cell<bool>,
    sender: LocalSender<Msg>,
}

impl ThumbnailInterest {
    fn new(sender: LocalSender<Msg>) -> Rc<Self> {
        Rc::new(Self {
            strips: RefCell::default(),
            wake_queued: Cell::default(),
            sender,
        })
    }

    fn wake(&self) {
        if !self.wake_queued.get() {
            self.wake_queued.set(self.sender.send(Msg::VisibleThumbnailDemand));
        }
    }
}

struct RealizedStripLease {
    interest: Rc<ThumbnailInterest>,
    id: u64,
}

impl Drop for RealizedStripLease {
    fn drop(&mut self) {
        self.interest.strips.borrow_mut().keys.remove(&self.id);
        self.interest.wake();
    }
}

#[derive(Clone)]
struct StripBinding {
    interest: Rc<ThumbnailInterest>,
    keys: Vec<ThumbKey>,
}

impl PartialEq for StripBinding {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.interest, &other.interest) && self.keys == other.keys
    }
}

#[derive(Clone, PartialEq)]
struct ThumbnailStripInput {
    binding: StripBinding,
    view: View,
}

struct ThumbnailStrip;

impl Component for ThumbnailStrip {
    type Input = ThumbnailStripInput;
    type Message = ();

    fn create(_: &Self::Input, _: &ComponentContext<Self>) -> Self {
        Self
    }

    fn view(&self, input: &Self::Input, context: &mut ViewContext<Self>) -> View {
        if !input.binding.keys.is_empty() {
            let binding = input.binding.clone();
            // Effect 的寿命和虚拟条带一致，普通行重绘不会重复登记，也无需探测滚动位置。
            context.use_effect_guard("thumbnail-strip", binding.clone(), move || {
                let id = binding.interest.strips.borrow_mut().insert(binding.keys);
                binding.interest.wake();
                RealizedStripLease { interest: binding.interest, id }
            });
        }
        input.view.clone()
    }
}

#[derive(Clone)]
pub(super) struct ThumbnailView {
    px: u32,
    interest: Rc<ThumbnailInterest>,
    cache: Rc<RefCell<ThumbnailCache>>,
}

impl ThumbnailView {
    pub(super) fn apply(&self, entry: &Entry, row: &mut Row) -> Option<ThumbKey> {
        let key = thumbnail_key(entry, self.px)?;
        if let Some(Some(png)) = self.cache.borrow().peek(&key) {
            row.icon = Some(png);
        }
        Some(key)
    }

    pub(super) fn observe(&self, strip: View, keys: Vec<ThumbKey>) -> View {
        View::component::<ThumbnailStrip>(ThumbnailStripInput {
            binding: StripBinding { interest: Rc::clone(&self.interest), keys },
            view: strip,
        })
    }
}

pub(super) fn thumbnail_key(entry: &Entry, px: u32) -> Option<ThumbKey> {
    // 链接目标的缩略图不含 Shell 箭头，会覆盖已合成的快捷方式图标。
    // 索引行不带 `cloud`（见 A-N6），所以属性里的占位标记也要单独判一次：
    // 只信 `entry.cloud` 会让全盘搜索命中的云占位文件在读图时触发水合下载。
    if entry.is_dir
        || entry.icon_key.shortcut.is_some()
        || entry.cloud.is_some_and(|state| !state.ready())
        || entry.attrs.is_cloud_placeholder()
    {
        return None;
    }
    // PIDL 等虚拟项照常问 Shell，只有本地文件系统路径能作为跨会话键。
    let stamp = entry.id.as_path().map(|_| ThumbStamp::new(entry.mtime.0, entry.size));
    Some(ThumbKey::new(entry.id.clone(), px).with_stamp(stamp))
}

struct ThumbnailBatch {
    id: u64,
    keys: Vec<ThumbKey>,
    task: ComponentTask,
    stop: CancelToken,
}

pub(super) struct ListingThumbnails {
    interest: Rc<ThumbnailInterest>,
    cache: Rc<RefCell<ThumbnailCache>>,
    inflight: Option<ThumbnailBatch>,
    batch_id: u64,
    pub(super) revision: u64,
}

impl ListingThumbnails {
    pub(super) fn new(sender: LocalSender<Msg>) -> Self {
        Self {
            interest: ThumbnailInterest::new(sender),
            cache: Rc::default(),
            inflight: None,
            batch_id: 0,
            revision: 0,
        }
    }

    pub(super) fn view(&self, px: u32) -> ThumbnailView {
        ThumbnailView {
            px,
            interest: Rc::clone(&self.interest),
            cache: Rc::clone(&self.cache),
        }
    }

    /// 清空内存里已解码的缩略图（设置里的「清空缩略图缓存」）。
    pub(super) fn clear_cache(&mut self) {
        self.cache.borrow_mut().clear();
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn reset(&mut self) {
        if let Some(batch) = &self.inflight {
            batch.stop.cancel();
        }
        // 旧视图的清理可能迟到，让它只接触旧的登记表。已缓存的本地图可跨目录复用。
        self.interest = ThumbnailInterest::new(self.interest.sender.clone());
        self.revision = self.revision.wrapping_add(1);
    }

    pub(super) fn start(
        &mut self,
        px: u32,
        shell: &ShellHost,
        disk: Option<&DiskThumbCache>,
        context: &ComponentContext<ExplorerView>,
    ) {
        self.interest.wake_queued.set(false);
        // PNG 编码包含 4 字节每像素和少量块开销。预算小于缓存上限，避免极大视口反复互相驱逐。
        let px = cabin_thumbs::normalize_px(px) as usize;
        let limit = (LIVE_BYTE_BUDGET / (px * px * 4 + 1024)).min(512);
        let wanted = self.interest.strips.borrow().wanted(limit);
        if let Some(batch) = &self.inflight {
            if !batch.task.is_rejected() {
                if !batch.keys.iter().any(|key| wanted.contains(key)) {
                    // 已进入 Shell 的调用不能撤回。等它退出并确认停止，再派下一批，
                    // 否则连续滚动会在同一条 STA 队列里堆积多次过时调用。
                    batch.stop.cancel();
                }
                return;
            }
            self.inflight = None;
        }

        let keys: Vec<_> = {
            let cache = self.cache.borrow();
            wanted.into_iter().filter(|key| cache.peek(key).is_none()).take(BATCH_SIZE).collect()
        };
        if keys.is_empty() {
            return;
        }

        self.batch_id = self.batch_id.wrapping_add(1);
        let id = self.batch_id;
        let targets = keys.clone();
        let shell = shell.clone();
        let disk = disk.cloned();
        let stop = CancelToken::new();
        let batch_stop = stop.clone();
        let task = context.spawn_background(move |cancel| {
            let items = targets.into_iter().take_while(|_| !cancel.is_cancelled() && !batch_stop.is_cancelled())
                .map(|key| {
                    let png = load_thumbnail(&shell, disk.as_ref(), &key);
                    (key, png)
                })
                .collect();
            Msg::Thumbnails { id, items }
        });
        self.inflight = Some(ThumbnailBatch { id, keys, task, stop });
    }

    pub(super) fn finish(&mut self, id: u64, items: LoadedThumbnails) {
        let Some(batch) = self.inflight.take_if(|batch| batch.id == id) else {
            return;
        };
        if batch.stop.is_cancelled() {
            return;
        }
        let mut cache = self.cache.borrow_mut();
        if items.iter().any(|(_, png)| png.is_some()) {
            self.revision = self.revision.wrapping_add(1);
        }
        for (key, png) in items {
            cache.insert(key, png);
        }
    }
}

pub(super) fn load_thumbnail(shell: &ShellHost, disk: Option<&DiskThumbCache>, key: &ThumbKey) -> Option<Arc<[u8]>> {
    let disk_key = disk.zip(key.id.as_path().zip(key.stamp));
    if let Some((cache, (path, stamp))) = disk_key {
        if let Some(png) = cache.get(path, key.px, stamp) {
            return Some(png);
        }
    }
    let image = shell.thumbnail_for(&key.id, key.px).ok().flatten()?;
    let png: Arc<[u8]> = Arc::from(encode_png(&image));
    if let Some((cache, (path, stamp))) = disk_key {
        let _ = cache.put(path, key.px, stamp, &png);
    }
    Some(png)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_cloud_content_does_not_request_a_thumbnail() {
        use cabin_core::entry::{CloudState, FileAttrs};
        let mut entry = Entry::new(
            EntryId::from(Path::new(r"C:\sync\a.jpg")),
            "a.jpg",
            Arc::new(EntryId::from(Path::new(r"C:\sync"))),
            FileAttrs::REPARSE_POINT,
        );
        entry.cloud = Some(CloudState::OnlineOnly);
        assert!(thumbnail_key(&entry, 96).is_none());
        entry.cloud = Some(CloudState::Pinned);
        assert!(thumbnail_key(&entry, 96).is_some());
        // 索引行没有 `cloud`，但属性里仍带着占位标记：不能只凭 `cloud` 去请求缩略图。
        entry.attrs = FileAttrs::RECALL_ON_DATA_ACCESS | FileAttrs::ARCHIVE;
        assert!(
            thumbnail_key(&entry, 96).is_none(),
            "云占位符不能因为 cloud 显示已就绪就去读内容"
        );
    }

    #[test]
    fn scroll_prefers_newly_realized_strips_and_forgets_recycled_strips() {
        let mut strips = RealizedStrips::default();
        let first = ThumbKey::new(EntryId::from(Path::new(r"C:\pics\1.jpg")), 96);
        let later = ThumbKey::new(EntryId::from(Path::new(r"C:\pics\1000.jpg")), 96);
        let first_lease = strips.insert(vec![first.clone()]);
        assert_eq!(strips.wanted(8), std::slice::from_ref(&first));
        strips.insert(vec![later.clone(), later.clone()]);
        assert_eq!(strips.wanted(1), std::slice::from_ref(&later));
        assert_eq!(strips.wanted(8), [later.clone(), first]);
        strips.keys.remove(&first_lease);
        assert_eq!(strips.wanted(8), std::slice::from_ref(&later));
    }
}
