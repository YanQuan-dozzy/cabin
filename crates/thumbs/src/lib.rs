//! # cabin-thumbs
//!
//! 图标位图的缓存与编码：**纯逻辑**，不依赖 Shell、不依赖 `windows`。
//!
//! 分工：
//! - `cabin-shell-win::icon` 负责"拿到位图"（COM，必须在 STA 线程）；
//! - 本 crate 负责"同一个图标只拿一次、并且能直接塞给 `Image` 控件"。
//!
//! 去重的粒度是 `(IconKind, 扩展名, 像素)` 而不是路径：一个文件夹里 200 个 `.jpg`
//! 共用同一张位图，一屏 60 行最多 3–5 次 Shell 往返，而不是 60 次。

mod disk;
mod png;

pub use disk::{DiskThumbCache, ThumbStamp, TrimReport};
pub use png::{adler32, crc32, encode_png};

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use cabin_core::entry::IconKey;
use cabin_core::id::EntryId;
use cabin_core::ports::IconBitmap;

/// 默认容量。400 张 = 400 个 `(扩展名, 尺寸)` 组合，正常目录用不到一半；
/// 真到几十万文件时也只有这 400 张 PNG 常驻。
pub const DEFAULT_CAPACITY: usize = 400;

/// 图标缓存默认的字节上限。
///
/// 条数上限定不住体积：256px 图标的 PNG 单个几十 KB，400 条也能上百 MB。这里给一个
/// 宽松但在量级上兜住的值，避免"条数没超、内存先炸"。
pub const DEFAULT_BYTE_LIMIT: usize = 64 * 1024 * 1024;

/// 缓存键：图标的语义标识 + 实际取的像素边长。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CacheKey {
    pub icon: IconKey,
    /// 已经过 [`normalize_px`]。
    pub px: u32,
}

impl CacheKey {
    pub fn new(icon: IconKey, px: u32) -> Self {
        Self {
            icon,
            px: normalize_px(px),
        }
    }
}

/// 把请求的像素边长归一到 8 的倍数。
///
/// 为什么归一：`IShellItemImageFactory` 只会返回它有的尺寸（16/24/32/48/96/256…）。
/// 请求 45 和 47 拿到的是同一张 48px 位图，若按请求值做键，同一张图会被存好几份，
/// 命中率也永远上不去。
pub fn normalize_px(px: u32) -> u32 {
    const STEP: u32 = 8;
    let clamped = px.clamp(STEP, 1024);
    clamped.div_ceil(STEP) * STEP
}

/// 缓存里的一项：编码好的 PNG（直接喂 `Image`）。
///
/// 这里**有意不保留位图**：图标只用于绘制，`GetImage` 出来的 RGBA 位图是编码的副产物。
/// 曾把 `bitmap` 一起存进来，400 条 × 256px ≈ 200 MB，而 UI 还把 `CachedIcon` 按项存进
/// `LoadedIcons`，位图会跟着 Arc 一直活着。需要再加工位图的调用方自己持有。
#[derive(Clone, Debug)]
pub struct CachedIcon {
    /// PNG 字节。用 `Arc<[u8]>` 而不是 `Vec<u8>`：同一张图会分发给很多行，
    /// `EncodedImage::new` 正好吃 `Arc<[u8]>`，不必每行再拷一份。
    pub png: Arc<[u8]>,
}

impl CachedIcon {
    pub fn new(bitmap: IconBitmap) -> Self {
        Self {
            png: Arc::from(encode_png(&bitmap)),
        }
    }
}

/// 分 `(图标, 尺寸)` 的 LRU。
#[derive(Debug)]
pub struct IconCache {
    capacity: usize,
    byte_limit: usize,
    bytes: usize,
    entries: HashMap<CacheKey, CachedIcon>,
    /// 最近使用过的在尾部。
    ///
    /// 用 `VecDeque` 而不是侵入式链表：容量只有几百，一次 `position` 扫描是几百次比较，
    /// 代价低于维护链表节点所需的分配与借用拆分。
    order: VecDeque<CacheKey>,
    hits: u64,
    misses: u64,
}

impl Default for IconCache {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

impl IconCache {
    pub fn new(capacity: usize) -> Self {
        Self::with_byte_limit(capacity, DEFAULT_BYTE_LIMIT)
    }

    /// 同时限制条数与 PNG 总字节数，两者谁先到就在哪一侧淘汰。
    pub fn with_byte_limit(capacity: usize, byte_limit: usize) -> Self {
        Self {
            // 容量 0 会让每次插入都立刻驱逐自己，等于永远不命中；按 1 处理更符合直觉。
            capacity: capacity.max(1),
            byte_limit: byte_limit.max(1),
            bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 命中/未命中计数。用来判断"图标慢"是 Shell 慢还是缓存没打中。
    pub fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits,
            misses: self.misses,
        }
    }

    pub fn get(&mut self, key: &CacheKey) -> Option<CachedIcon> {
        match self.entries.get(key) {
            Some(cached) => {
                let cached = cached.clone();
                self.hits += 1;
                self.touch(key);
                Some(cached)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// 只看不摸：不更新 LRU、不计命中/未命中。
    ///
    /// 给"加载线程先查一次、未命中再去 Shell 取"的用法准备——真正取数时要放锁（Shell 调用
    /// 可能几十毫秒），不能像 [`Self::get_or_try_insert`] 那样把 loader 放在锁里跑。
    pub fn peek(&self, key: &CacheKey) -> Option<CachedIcon> {
        self.entries.get(key).cloned()
    }

    /// 插入并返回编码好的结果。同键重复插入按"更新"处理（位图可能随 DPI 变化）。
    pub fn insert(&mut self, key: CacheKey, bitmap: IconBitmap) -> CachedIcon {
        let cached = CachedIcon::new(bitmap);
        self.store(key, cached.clone());
        cached
    }

    /// 先查再取：`load` 只在未命中时调用。
    ///
    /// `load` 返回 `None` 表示"这个项确实没有图标"，此时**不缓存空结果**——
    /// 一次短暂的 Shell 失败不该让这个扩展名永久没图标。
    pub fn get_or_try_insert(
        &mut self,
        key: CacheKey,
        load: impl FnOnce() -> Option<IconBitmap>,
    ) -> Option<CachedIcon> {
        if let Some(cached) = self.get(&key) {
            return Some(cached);
        }
        // 上面那次 `get` 已经记过一次 miss，这里不能重复计。
        let bitmap = load()?;
        let cached = CachedIcon::new(bitmap);
        self.store(key, cached.clone());
        Some(cached)
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
        // 清空之后是一轮新的缓存，命中率不该继续背着清空前的计数。
        self.hits = 0;
        self.misses = 0;
    }

    /// 落库并维护字节账；同一个键被覆盖时先退回旧 PNG 的字节数。
    fn store(&mut self, key: CacheKey, cached: CachedIcon) {
        let length = cached.png.len();
        if let Some(previous) = self.entries.insert(key.clone(), cached) {
            self.bytes -= previous.png.len();
        }
        self.bytes += length;
        self.touch(&key);
        self.evict_overflow();
    }

    fn touch(&mut self, key: &CacheKey) {
        if let Some(position) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.clone());
    }

    fn evict_overflow(&mut self) {
        while self.entries.len() > self.capacity || self.bytes > self.byte_limit {
            // 队首就是最久未用的；entries 非空则 order 一定非空。
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(previous) = self.entries.remove(&oldest) {
                self.bytes -= previous.png.len();
            }
        }
    }
}

/// 缩略图缓存键：**按项**，不能按扩展名。
///
/// 图标是「同一扩展名共用一张」，缩略图是「一个文件一张」——用 `IconKey` 做键会让
/// 目录里 200 张照片全部显示同一张图。所以这里必须带 `EntryId`。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ThumbKey {
    pub id: EntryId,
    /// 已经过 [`normalize_px`]。
    pub px: u32,
    /// 本地文件原地覆盖后必须命中新键，负缓存也不例外。
    pub stamp: Option<ThumbStamp>,
}

impl ThumbKey {
    pub fn new(id: EntryId, px: u32) -> Self {
        Self {
            id,
            px: normalize_px(px),
            stamp: None,
        }
    }

    pub fn with_stamp(mut self, stamp: Option<ThumbStamp>) -> Self {
        self.stamp = stamp;
        self
    }
}

/// 分 `(项, 尺寸)` 的 LRU，带**负缓存**。
///
/// 负缓存是这个缓存存在的前提：一个满是 `.txt` 的目录里，每一张缩略图请求都必然失败，
/// 不记住"这个文件没有缩略图"，每次进目录都要重新问一遍 Shell。
#[derive(Debug)]
pub struct ThumbnailCache {
    capacity: usize,
    byte_limit: usize,
    bytes: usize,
    /// `None` = 已确认没有缩略图。
    entries: HashMap<ThumbKey, Option<Arc<[u8]>>>,
    order: VecDeque<ThumbKey>,
    hits: u64,
    misses: u64,
}

impl Default for ThumbnailCache {
    fn default() -> Self {
        // 一屏最多百来项，留几倍余量；缩略图比图标大，不能像图标缓存那样开 400。
        Self::new(800)
    }
}

impl ThumbnailCache {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            byte_limit: 64 * 1024 * 1024,
            bytes: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 外层 `Some` = 缓存里有这个键（内层 `None` 是负缓存）。
    pub fn peek(&self, key: &ThumbKey) -> Option<Option<Arc<[u8]>>> {
        self.entries.get(key).cloned()
    }

    pub fn get(&mut self, key: &ThumbKey) -> Option<Option<Arc<[u8]>>> {
        match self.entries.get(key).cloned() {
            Some(cached) => {
                self.hits += 1;
                self.touch(key);
                Some(cached)
            }
            None => {
                self.misses += 1;
                None
            }
        }
    }

    /// 缩略图只供视图绘制，内存中仅保留 PNG，避免同时累积解码后的大位图。
    pub fn insert(&mut self, key: ThumbKey, value: Option<Arc<[u8]>>) {
        let value = value.filter(|png| png.len() <= self.byte_limit);
        let length = value.as_ref().map_or(0, |png| png.len());
        if let Some(Some(previous)) = self.entries.insert(key.clone(), value) {
            self.bytes -= previous.len();
        }
        self.bytes += length;
        self.touch(&key);
        self.evict_overflow();
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
        self.hits = 0;
        self.misses = 0;
    }

    fn touch(&mut self, key: &ThumbKey) {
        if let Some(position) = self.order.iter().position(|existing| existing == key) {
            self.order.remove(position);
        }
        self.order.push_back(key.clone());
    }

    fn evict_overflow(&mut self) {
        while self.entries.len() > self.capacity || self.bytes > self.byte_limit {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(Some(previous)) = self.entries.remove(&oldest) {
                self.bytes -= previous.len();
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
}

impl CacheStats {
    /// 命中率。一次都没查过时返回 `None`，免得把"还没查"显示成 0%。
    pub fn hit_rate(self) -> Option<f64> {
        let total = self.hits + self.misses;
        if total > 0 {
            Some(self.hits as f64 / total as f64)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bitmap(px: u32) -> IconBitmap {
        IconBitmap {
            width: px,
            height: px,
            pixels: vec![0x40; px as usize * px as usize * 4],
        }
    }

    fn key(ext: &str, px: u32) -> CacheKey {
        CacheKey::new(IconKey::file(&format!("a.{ext}")), px)
    }

    #[test]
    fn px_is_normalized_to_multiple_of_eight() {
        assert_eq!(normalize_px(16), 16);
        assert_eq!(normalize_px(45), 48);
        assert_eq!(normalize_px(47), 48);
        assert_eq!(normalize_px(17), 24);
        // 下限 8、上限 1024：0 会让 Shell 返回 1×1，超大值让缓存变成内存炸弹。
        assert_eq!(normalize_px(0), 8);
        assert_eq!(normalize_px(99_999), 1024);
    }

    #[test]
    fn same_extension_shares_one_entry() {
        let mut cache = IconCache::new(8);
        cache.insert(key("jpg", 32), bitmap(32));
        assert!(cache.get(&key("jpg", 32)).is_some());
        assert_eq!(cache.len(), 1);
        // 不同扩展名是不同图标，不能互相命中
        assert!(cache.get(&key("png", 32)).is_none());
    }

    #[test]
    fn least_recently_used_is_evicted() {
        let mut cache = IconCache::new(2);
        cache.insert(key("a", 16), bitmap(16));
        cache.insert(key("b", 16), bitmap(16));
        // 摸一下 a，让 b 变成最久未用
        assert!(cache.get(&key("a", 16)).is_some());
        cache.insert(key("c", 16), bitmap(16));

        assert_eq!(cache.len(), 2);
        assert!(cache.get(&key("b", 16)).is_none(), "b 应当被驱逐");
        assert!(cache.get(&key("a", 16)).is_some());
        assert!(cache.get(&key("c", 16)).is_some());
    }

    #[test]
    fn stats_separate_hits_from_misses() {
        let mut cache = IconCache::new(4);
        assert_eq!(cache.stats().hit_rate(), None);
        cache.insert(key("txt", 16), bitmap(16));
        cache.get(&key("txt", 16));
        cache.get(&key("md", 16));
        let stats = cache.stats();
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 1);
        assert_eq!(stats.hit_rate(), Some(0.5));
    }

    #[test]
    fn failed_load_is_not_cached() {
        let mut cache = IconCache::new(4);
        assert!(
            cache
                .get_or_try_insert(key("x", 16), || None)
                .is_none()
        );
        assert_eq!(cache.len(), 0);
        // 第二次还能再试：短暂的 Shell 失败不该变成永久没图标
        assert!(
            cache
                .get_or_try_insert(key("x", 16), || Some(bitmap(16)))
                .is_some()
        );
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn cached_png_matches_bitmap_size() {
        let mut cache = IconCache::new(4);
        let cached = cache.insert(key("png", 16), bitmap(16));
        // 只校验签名与 IHDR 里的尺寸；像素内容由 png 模块的测试负责。
        assert_eq!(&cached.png[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&cached.png[16..20], &16u32.to_be_bytes());
        assert_eq!(&cached.png[20..24], &16u32.to_be_bytes());
        assert!(cached.png.len() > 16 * 16 * 4);
    }

    #[test]
    fn byte_limit_evicts_before_the_slot_limit() {
        let one = CachedIcon::new(bitmap(16)).png.len();
        let mut cache = IconCache::with_byte_limit(8, one * 2 + one / 2);
        for ext in ["a", "b", "c"] {
            cache.insert(key(ext, 16), bitmap(16));
        }
        assert_eq!(cache.len(), 2, "字节上限先到，条数上限还没到");
        assert!(cache.get(&key("a", 16)).is_none(), "最旧的先走");
        assert!(cache.get(&key("c", 16)).is_some());
    }

    #[test]
    fn peek_does_not_touch_stats() {
        let mut cache = IconCache::new(4);
        cache.insert(key("peek", 16), bitmap(16));
        assert!(cache.peek(&key("peek", 16)).is_some());
        assert!(cache.peek(&key("other", 16)).is_none());
        let stats = cache.stats();
        assert_eq!((stats.hits, stats.misses), (0, 0), "peek 不该计命中");
    }

    #[test]
    fn clear_drops_everything() {
        let mut cache = IconCache::new(4);
        cache.insert(key("a", 16), bitmap(16));
        cache.clear();
        assert!(cache.is_empty());
        assert!(cache.get(&key("a", 16)).is_none());
    }

    /// 清空缓存同时清零命中计数：切主题换掉整份缓存后，命中率要重新从这一轮算。
    #[test]
    fn clear_resets_hit_counters_for_both_caches() {
        let mut icons = IconCache::new(4);
        icons.insert(key("stats", 16), bitmap(16));
        icons.get(&key("stats", 16));
        icons.get(&key("missing", 16));
        icons.clear();
        assert_eq!((icons.stats().hits, icons.stats().misses), (0, 0));
        assert_eq!(icons.stats().hit_rate(), None);

        let mut thumbs = ThumbnailCache::new(4);
        let id = item("C:/a/x.jpg");
        thumbs.insert(ThumbKey::new(id.clone(), 96), Some(Arc::from([1u8; 4])));
        thumbs.get(&ThumbKey::new(id.clone(), 96));
        thumbs.get(&ThumbKey::new(item("C:/a/y.jpg"), 96));
        assert_eq!((thumbs.hits, thumbs.misses), (1, 1));
        thumbs.clear();
        assert_eq!((thumbs.hits, thumbs.misses), (0, 0));
        assert!(thumbs.is_empty());
    }

    fn item(path: &str) -> EntryId {
        EntryId::from_path(std::path::Path::new(path))
    }

    #[test]
    fn thumbnails_are_per_file_not_per_extension() {
        // 同一扩展名的两张照片必须各自缓存——这正是图标缓存不能复用的原因。
        let mut cache = ThumbnailCache::new(8);
        cache.insert(ThumbKey::new(item("C:/a/x.jpg"), 96), Some(Arc::from(encode_png(&bitmap(96)))));
        cache.insert(ThumbKey::new(item("C:/a/y.jpg"), 96), Some(Arc::from(encode_png(&bitmap(96)))));
        assert_eq!(cache.len(), 2);
        assert!(cache.peek(&ThumbKey::new(item("C:/a/x.jpg"), 96)).is_some());
        assert!(cache.peek(&ThumbKey::new(item("C:/a/z.jpg"), 96)).is_none());
    }

    #[test]
    fn missing_thumbnail_is_negatively_cached() {
        let mut cache = ThumbnailCache::new(4);
        let key = ThumbKey::new(item("C:/a/readme.txt"), 96);
        cache.insert(key.clone(), None);
        // 外层 Some（有记录）内层 None（确认没有缩略图）
        assert!(matches!(cache.peek(&key), Some(None)));
        assert_eq!(cache.len(), 1, "负缓存也要占容量，否则每次进目录都会重问 Shell");
    }

    #[test]
    fn thumbnail_px_is_normalized() {
        assert_eq!(
            ThumbKey::new(item("C:/a/x.png"), 45).px,
            48,
            "45 和 47 应当命中同一张 48px 缩略图"
        );
        assert_eq!(ThumbKey::new(item("C:/a/x.png"), 47).px, 48);
    }

    #[test]
    fn thumbnail_lru_evicts_with_negative_entries() {
        let mut cache = ThumbnailCache::new(2);
        cache.insert(ThumbKey::new(item("C:/a/1"), 16), Some(Arc::from(encode_png(&bitmap(16)))));
        cache.insert(ThumbKey::new(item("C:/a/2"), 16), None);
        // 摸一下 1，让 2 变成最久未用
        assert!(cache.get(&ThumbKey::new(item("C:/a/1"), 16)).is_some());
        cache.insert(ThumbKey::new(item("C:/a/3"), 16), None);

        assert_eq!(cache.len(), 2);
        assert!(cache.peek(&ThumbKey::new(item("C:/a/2"), 16)).is_none());
        assert!(cache.peek(&ThumbKey::new(item("C:/a/1"), 16)).is_some());
        assert!(cache.peek(&ThumbKey::new(item("C:/a/3"), 16)).is_some());
    }

    #[test]
    fn thumbnail_cache_versions_files_and_stays_within_the_byte_budget() {
        let mut cache = ThumbnailCache { byte_limit: 8, ..ThumbnailCache::new(4) };
        let original = ThumbKey::new(item("C:/a/1"), 16).with_stamp(Some(ThumbStamp::new(10, 4)));
        let updated = ThumbKey::new(item("C:/a/1"), 16).with_stamp(Some(ThumbStamp::new(11, 4)));
        cache.insert(original.clone(), None);
        assert!(cache.peek(&updated).is_none());

        cache.insert(original.clone(), Some(Arc::from([1; 5])));
        cache.insert(updated.clone(), Some(Arc::from([2; 5])));
        assert!(cache.peek(&original).is_none());
        assert_eq!(cache.peek(&updated).flatten().as_deref(), Some(&[2; 5][..]));
    }
}
