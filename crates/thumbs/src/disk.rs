//! 缩略图的**落盘**缓存。
//!
//! 进程内的 `ThumbnailCache` 只在一次运行里有效；重启之后每个图片文件都要重新问一遍 Shell
//! （`IShellItemImageFactory::GetImage` 是 COM + 解码，单张 10–50ms）。图片目录一屏 40 张，
//! 就是一两秒的等待。这里把编码好的 PNG 存到 `%LOCALAPPDATA%\Cabin\thumbcache`，下次进同一
//! 个目录直接读文件。
//!
//! 几条取舍：
//! - **只缓存 PNG**。视图只吃 PNG 字节，位图是取图过程的副产物，没必要落盘。
//! - **键里带 mtime 与大小**。文件名相同不代表内容相同：截图工具会原地覆盖同一张 `shot.png`，
//!   不带这两个字段就会一直显示旧图。文件变了 → 键变了 → 旧条目自然变成垃圾，由 `trim` 收走。
//! - **原子写**。先写进程内唯一的 `.tmp` 再 `rename`：进程在写一半时被杀掉，下次读到的只会是
//!   完整文件；同一张图的两次并发写入各写各的临时文件，不会交错出半新半旧的 PNG。
//! - **失败一律当未命中**。缓存目录只读、磁盘满、文件被占，都不该影响浏览——最差就是退回
//!   直接问 Shell。
//! - **运行中也会回收**（`with_budget`）。不带预算时行为与以前一致（只由调用方在启动时
//!   `trim` 一次）；带上预算后每次写入累加计数，超过上限就按"最久未用"裁到目标值。
//!   裁剪与命中都记在进程内单调序号上（不拿文件 mtime 当 LRU 唯一依据）；计数是内存里的
//!   近似值，但每次回收都以磁盘实测值回填，目录被外部清空后 `used` 不会一直挂在高位。

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// 缓存条目的版本戳：文件变了，戳就变。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ThumbStamp {
    /// `FILETIME` 原值（与 `Entry::mtime` 一致）。
    pub mtime: i64,
    pub size: u64,
}

impl ThumbStamp {
    pub fn new(mtime: i64, size: u64) -> Self {
        Self { mtime, size }
    }
}

/// 残留临时文件的判定年龄。
///
/// 一次缩略图写入最多几秒，超过这个年龄的 `.tmp` 只可能是上次崩溃留下的。不能按
/// 「本进程」筛：同机的另一个 Cabin 实例也在写同一个缓存目录，删掉它正在写的临时文件
/// 会让那次 `rename` 变成 `ENOENT`。
const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);

/// 一个目录形的缩略图缓存。只负责"按路径找文件"，不持有任何位图。
#[derive(Clone, Debug)]
pub struct DiskThumbCache {
    root: PathBuf,
    /// 有预算时，写入会累加占用并在超限时回收。`None` = 只由调用方在启动时裁剪。
    budget: Option<Arc<ThumbBudget>>,
    /// 进程内的 LRU 序号：缓存文件名 → 最近一次写入 / 命中的序号。
    ///
    /// 不拿文件 mtime 当唯一依据：exFAT 的时间片是 2 秒，部分 SMB 与沙箱的 fuse 更粗，
    /// 同一批写入会拿到相同的 mtime，排序就退化成 `read_dir` 顺序——`budget_treats_a_hit_as_recent_use`
    /// 在那种文件系统上会随机删掉刚命中过的那张。序号只在本进程内可比；跨进程遗留的文件
    /// 没有序号（按 0 处理），自然排在本进程写入的那些之前。
    recency: Arc<Mutex<HashMap<String, u64>>>,
    next_recency: Arc<AtomicU64>,
    /// 临时文件名的进程内序号：同进程两个线程写同一张图时不能共用一个临时文件。
    next_temp: Arc<AtomicU64>,
}

/// 运行中的占用计数。`used` 为 [`UNMEASURED`] 表示还没扫过目录。
#[derive(Debug)]
struct ThumbBudget {
    /// 超过它就触发回收。
    limit: u64,
    /// 一次回收清到这个值（低于 `limit`，避免每写一张就再裁一次）。
    target: u64,
    used: AtomicU64,
}

/// 还没量过目录占用。
const UNMEASURED: u64 = u64::MAX;

impl ThumbBudget {
    /// 记一笔新写入，必要时回收。
    fn note(&self, cache: &DiskThumbCache, added: u64) {
        let total = match self.used.load(Ordering::Relaxed) {
            // 第一次记账：`put` 已经把文件落盘了，这次扫描本身就包含刚写的那张，
            // 不能再累加一遍 `added`。
            UNMEASURED => cache.total_bytes(),
            used => used.saturating_add(added),
        };
        self.used.store(total, Ordering::Relaxed);
        if total <= self.limit {
            return;
        }
        let report = cache.trim(self.limit, self.target);
        // 无论裁没裁，都以这次扫目录的实测值为准：目录被外部清空（或另一个实例 `clear()`）
        // 之后 `used` 必须能落下来，否则此后每次 `put` 都会再扫一遍目录。
        self.used.store(report.after, Ordering::Relaxed);
    }
}

impl DiskThumbCache {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            budget: None,
            recency: Arc::new(Mutex::new(HashMap::new())),
            next_recency: Arc::new(AtomicU64::new(0)),
            next_temp: Arc::new(AtomicU64::new(0)),
        }
    }

    /// 带预算的缓存：写入累加到 `limit` 以上时按 LRU 裁到 `target`。
    ///
    /// `limit` / `target` 与启动时那次 `trim` 用同一组值，两处语义才不会打架。
    pub fn with_budget(
        root: impl Into<PathBuf>,
        limit: u64,
        target: u64,
    ) -> Self {
        Self {
            root: root.into(),
            budget: Some(Arc::new(ThumbBudget {
                limit,
                target: target.min(limit),
                used: AtomicU64::new(UNMEASURED),
            })),
            recency: Arc::new(Mutex::new(HashMap::new())),
            next_recency: Arc::new(AtomicU64::new(0)),
            next_temp: Arc::new(AtomicU64::new(0)),
        }
    }

    /// 记一次「刚用过」。序号只在本进程内单调递增，跨进程的文件没有序号。
    fn touch(&self, file: &Path) {
        let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
            return;
        };
        let seq = self.next_recency.fetch_add(1, Ordering::Relaxed) + 1;
        if let Ok(mut recency) = self.recency.lock() {
            recency.insert(name.to_string(), seq);
        }
    }

    /// 本进程内最近一次使用的序号；没碰过的文件是 0（按"比本进程任何写入都旧"处理）。
    fn recency_of(&self, file: &Path) -> u64 {
        let Some(name) = file.file_name().and_then(|name| name.to_str()) else {
            return 0;
        };
        self.recency
            .lock()
            .ok()
            .and_then(|recency| recency.get(name).copied())
            .unwrap_or(0)
    }

    /// 写入用的临时文件：同目录 + 进程内唯一名字。
    ///
    /// 只带进程号不够——列表缩略图与详情窗格会在同进程的两条后台线程上同时写同一张图，
    /// 共用 `hash.tmp<pid>` 会让两次写入交错，最终 `rename` 出去的是半新半旧的 PNG。
    fn temp_path(&self, target: &Path) -> PathBuf {
        let seq = self.next_temp.fetch_add(1, Ordering::Relaxed);
        target.with_extension(format!("{}.{}.tmp", std::process::id(), seq))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 测试用：当前记账的占用（`None` = 没配预算，`UNMEASURED` = 还没量过）。
    #[cfg(test)]
    fn budget_used(&self) -> Option<u64> {
        self.budget
            .as_ref()
            .map(|budget| budget.used.load(Ordering::Relaxed))
    }

    /// 某一项在缓存里的文件路径。
    pub fn file_for(&self, path: &Path, px: u32, stamp: ThumbStamp) -> PathBuf {
        self.root.join(format!(
            "{:016x}.png",
            entry_hash(path, px, stamp)
        ))
    }

    /// 读回缓存的 PNG。未命中 / 文件损坏都返回 `None`。
    ///
    /// 结构损坏的缓存文件命中即删：留着只会每次进目录都再读一遍坏数据，并且把
    /// 半截图交给图像控件（那边只会静默不显示，看起来像原文件坏了）。
    pub fn get(&self, path: &Path, px: u32, stamp: ThumbStamp) -> Option<Arc<[u8]>> {
        let file = self.file_for(path, px, stamp);
        let bytes = fs::read(&file).ok()?;
        if !crate::png::validate_png(&bytes) {
            let _ = fs::remove_file(&file);
            if let Some(name) = file.file_name().and_then(|name| name.to_str()) {
                if let Ok(mut recency) = self.recency.lock() {
                    recency.remove(name);
                }
            }
            return None;
        }
        // 裁剪按「最近用过」排序，所以命中要记一笔。`mtime` 仍顺手刷新：它挡住的是
        // 跨进程（重启后序号表为空）的那一轮排序，两个依据不冲突。
        if self.budget.is_some() {
            if let Ok(handle) = fs::File::options().write(true).open(&file) {
                let _ = handle.set_modified(SystemTime::now());
            }
        }
        self.touch(&file);
        Some(Arc::from(bytes))
    }

    /// 写入一张缩略图。失败只返回错误，调用方按"缓存没写成"处理。
    pub fn put(
        &self,
        path: &Path,
        px: u32,
        stamp: ThumbStamp,
        png: &[u8],
    ) -> std::io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let target = self.file_for(path, px, stamp);
        // 同一目录下写临时文件再改名：跨卷 rename 会失败，所以临时文件必须在同一个目录里。
        let temp = self.temp_path(&target);
        {
            let mut file = fs::File::create(&temp)?;
            file.write_all(png)?;
        }
        match fs::rename(&temp, &target) {
            Ok(()) => {
                self.touch(&target);
                if let Some(budget) = &self.budget {
                    budget.note(self, png.len() as u64);
                }
                Ok(())
            }
            Err(error) => {
                let _ = fs::remove_file(&temp);
                Err(error)
            }
        }
    }

    /// 缓存目录当前占用的字节数（只算 `.png`）。
    pub fn total_bytes(&self) -> u64 {
        scan(&self.root)
            .into_iter()
            .map(|(_, size, _)| size)
            .sum()
    }

    /// 把缓存裁到 `target` 字节以内：按"最久未用"从旧到新删。
    ///
    /// 超过 `budget` 才动手，一次清到 `target`——每次都裁到刚好 `budget` 会让下一张图又开始
    /// 删文件，等于每写一张就扫一次目录。低于 `budget` 时也把实测占用填进报告：
    /// 调用方（[`ThumbBudget::note`]）靠它把内存计数拉回真实值。
    pub fn trim(&self, budget: u64, target: u64) -> TrimReport {
        let files = scan(&self.root);
        let total: u64 = files.iter().map(|(_, size, _)| size).sum();
        if total <= budget {
            return TrimReport {
                before: total,
                after: total,
                ..TrimReport::default()
            };
        }
        // 先按本进程的序号排，再退回 mtime、最后按路径：三个键都相同的两个文件谁先删
        // 都不影响正确性，但顺序必须确定，否则同一批文件每次裁剪的结果都不一样。
        let mut keyed: Vec<(u64, SystemTime, PathBuf, u64)> = files
            .into_iter()
            .map(|(path, size, modified)| (self.recency_of(&path), modified, path, size))
            .collect();
        keyed.sort_by(|left, right| {
            (left.0, left.1, &left.2).cmp(&(right.0, right.1, &right.2))
        });
        let mut report = TrimReport {
            before: total,
            ..TrimReport::default()
        };
        let mut remaining = total;
        let mut removed: HashSet<String> = HashSet::new();
        for (_, _, path, size) in keyed {
            if remaining <= target {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                remaining -= size;
                report.deleted += 1;
                report.freed += size;
                if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                    removed.insert(name.to_string());
                }
            }
        }
        // 序号表跟着删掉，别让它比缓存目录里的文件还长。
        if !removed.is_empty() {
            if let Ok(mut recency) = self.recency.lock() {
                recency.retain(|name, _| !removed.contains(name));
            }
        }
        report.after = remaining;
        report
    }

    /// 清空整个缓存（设置里的「清空缩略图缓存」用得上）。
    pub fn clear(&self) -> usize {
        let files = scan(&self.root);
        let mut removed = 0;
        for (path, _, _) in files {
            if fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
        if let Ok(mut recency) = self.recency.lock() {
            recency.clear();
        }
        // 目录已经是空的，但删除可能只成功了一部分；把计数交回「下次写入重新测量」，
        // 免得 `used` 停在清空前的值上（那会让之后每次 `put` 都扫一遍目录）。
        if let Some(budget) = &self.budget {
            budget.used.store(UNMEASURED, Ordering::Relaxed);
        }
        removed
    }
}

/// 一次裁剪的结果，日志与测试用。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrimReport {
    pub before: u64,
    pub after: u64,
    pub freed: u64,
    pub deleted: usize,
}

/// 键的哈希：路径（忽略大小写）+ 像素 + 版本戳。
///
/// 用自己的 FNV-1a 而不是 `DefaultHasher`：标准库不保证跨版本稳定，升级 Rust 后整盘缓存
/// 会全部变成未命中（不算错，但几千张图的目录又要重取一遍）。
fn entry_hash(path: &Path, px: u32, stamp: ThumbStamp) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(path.to_string_lossy().to_lowercase().as_bytes());
    feed(&px.to_le_bytes());
    feed(&stamp.mtime.to_le_bytes());
    feed(&stamp.size.to_le_bytes());
    hash
}

/// 列出缓存目录里的 `.png`（顺带清理上次崩溃留下的、已经放凉的 `.tmp`）。
fn scan(root: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let Ok(read_dir) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut stale = HashSet::new();
    let mut files = Vec::new();
    for item in read_dir.flatten() {
        let path = item.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(meta) = item.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if name.ends_with(".png") {
            files.push((
                path,
                meta.len(),
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            ));
        } else if name.contains(".tmp") {
            // 只删「放凉」的临时文件：正在被写入的临时文件可能属于本进程的另一条线程，
            // 也可能属于同机另一个 Cabin 实例，删掉它会让那次 `rename` 直接失败。
            let cooled = meta
                .modified()
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > STALE_TEMP_AGE);
            if cooled {
                stale.insert(path);
            }
        }
    }
    // 临时文件是上次写到一半的残留，留着只会占空间。
    for path in stale {
        let _ = fs::remove_file(path);
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个测试用独立目录：并行跑测试时不能互相看见对方的缓存。
    fn temp_cache(tag: &str) -> (DiskThumbCache, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "cabin-thumb-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        (DiskThumbCache::new(&root), root)
    }

    /// 结构合法的 1x1 PNG（`encode_png` 真编出来的），再在 IEND 前插一个 tEXt 块
    /// 把体积撑到 `body` 字节左右。
    ///
    /// 以前夹具是「签名 + 重复字节」，只够喂给旧的长度检查；现在缓存读回会校验块结构、
    /// CRC 与 IEND 收尾，假 PNG 会被（正确地）当成损坏文件删掉。
    fn png_with(body: usize, fill: u8) -> Vec<u8> {
        let base = crate::png::encode_png(&cabin_core::ports::IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![0, 0, 0, 255],
        });
        let iend_at = base.len() - 12;
        let mut out = base[..iend_at].to_vec();
        let mut data = Vec::with_capacity(body.max(1) + 2);
        data.extend_from_slice(b"c\0");
        data.resize(body.max(1) + 2, fill);
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let crc_start = out.len();
        out.extend_from_slice(b"tEXt");
        out.extend_from_slice(&data);
        let crc = crate::png::crc32(&out[crc_start..]);
        out.extend_from_slice(&crc.to_be_bytes());
        out.extend_from_slice(&base[iend_at..]);
        out
    }

    fn png(size: usize) -> Vec<u8> {
        png_with(size, b'x')
    }

    #[test]
    fn put_then_get_round_trips() {
        let (cache, root) = temp_cache("roundtrip");
        let path = Path::new(r"C:\Pictures\a.jpg");
        let stamp = ThumbStamp::new(133_000_000_000_000_000, 1024);
        assert!(cache.get(path, 96, stamp).is_none());

        let bytes = png(64);
        cache.put(path, 96, stamp, &bytes).unwrap();
        assert_eq!(cache.get(path, 96, stamp).as_deref(), Some(bytes.as_slice()));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn stamp_change_misses_the_old_entry() {
        let (cache, root) = temp_cache("stamp");
        let path = Path::new(r"C:\Pictures\a.jpg");
        let old = ThumbStamp::new(1, 1024);
        let new = ThumbStamp::new(2, 1024);
        cache.put(path, 96, old, &png(16)).unwrap();
        assert!(cache.get(path, 96, new).is_none(), "内容变了不能再命中旧图");
        // 大小变化同样算新条目（有些编辑器保留 mtime 但改大小）。
        assert!(cache.get(path, 96, ThumbStamp::new(1, 2048)).is_none());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn path_case_and_pixel_size_shape_the_key() {
        let (cache, root) = temp_cache("key");
        assert_eq!(
            cache.file_for(Path::new(r"C:\A\B.jpg"), 96, ThumbStamp::new(1, 2)),
            cache.file_for(Path::new(r"c:\a\b.JPG"), 96, ThumbStamp::new(1, 2)),
            "Windows 上大小写不同是同一个文件"
        );
        assert_ne!(
            cache.file_for(Path::new(r"C:\a.jpg"), 96, ThumbStamp::new(1, 2)),
            cache.file_for(Path::new(r"C:\a.jpg"), 48, ThumbStamp::new(1, 2)),
            "不同尺寸是两张图"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn truncated_file_is_treated_as_missing() {
        let (cache, root) = temp_cache("truncated");
        let path = Path::new(r"C:\a.jpg");
        let stamp = ThumbStamp::new(1, 1);
        fs::create_dir_all(&root).unwrap();
        fs::write(cache.file_for(path, 96, stamp), b"\x89PNG").unwrap();
        assert!(cache.get(path, 96, stamp).is_none());
        let _ = fs::remove_dir_all(root);
    }

    /// 结构损坏的缓存命中即删；下次写入仍能正常命中（没有把键永久拉黑）。
    #[test]
    fn corrupt_png_is_evicted_on_hit_and_refetched() {
        let (cache, root) = temp_cache("corrupt");
        let path = Path::new(r"C://a.jpg");
        let stamp = ThumbStamp::new(1, 1);
        fs::create_dir_all(&root).unwrap();
        let file = cache.file_for(path, 96, stamp);

        let good = png(64);
        let mut bad_crc = good.clone();
        let crc_at = bad_crc.len() - 13;
        bad_crc[crc_at] ^= 0x55;
        for damaged in [
            b"\x89PNG".to_vec(),
            good[..good.len() - 3].to_vec(),
            bad_crc,
            [good.as_slice(), &[0u8]].concat(),
        ] {
            fs::write(&file, &damaged).unwrap();
            assert!(cache.get(path, 96, stamp).is_none(), "坏文件不能当命中");
            assert!(!file.exists(), "坏缓存要在命中时删掉，不能每次再读一遍");
        }

        cache.put(path, 96, stamp, &good).unwrap();
        assert_eq!(cache.get(path, 96, stamp).as_deref(), Some(good.as_slice()));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn trim_deletes_oldest_first_until_under_target() {
        let (cache, root) = temp_cache("trim");
        let now = std::time::SystemTime::now();
        let stamp = ThumbStamp::new(1, 1);
        // 三张 1 KB 的图，修改时间依次变新。
        for (index, name) in ["old.png", "mid.png", "new.png"].iter().enumerate() {
            let path = Path::new(name);
            let bytes = png(1024);
            cache.put(path, 96, stamp, &bytes).unwrap();
            let file = fs::File::options()
                .write(true)
                .open(cache.file_for(path, 96, stamp))
                .unwrap();
            file.set_modified(now - std::time::Duration::from_secs(60 - index as u64 * 10))
                .unwrap();
        }
        let entry = png(1024).len() as u64;
        assert!(cache.total_bytes() >= 3 * entry);

        // 三张等大图：预算差 1 字节到上限，裁到两张大小。
        // 只删最旧的那一张就够，另外两张必须原地不动。
        let report = cache.trim(entry * 3 - 1, entry * 2);
        assert_eq!(report.deleted, 1, "只有最旧的一张该被删");
        assert!(cache.total_bytes() <= entry * 2);
        assert!(cache.get(Path::new("new.png"), 96, stamp).is_some(), "最新的要留下");
        assert!(cache.get(Path::new("mid.png"), 96, stamp).is_some(), "次新的也留下");
        assert!(cache.get(Path::new("old.png"), 96, stamp).is_none());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn trim_below_budget_reports_actual_usage_without_deleting() {
        let (cache, root) = temp_cache("nobudget");
        cache.put(Path::new("a.png"), 96, ThumbStamp::new(1, 1), &png(8)).unwrap();
        let total = cache.total_bytes();
        let report = cache.trim(1024 * 1024, 512 * 1024);
        assert_eq!(report.deleted, 0);
        assert_eq!(
            (report.before, report.after),
            (total, total),
            "没超预算也要把磁盘实测值带回去，内存计数才落得下来"
        );
        assert_eq!(cache.total_bytes(), total);
        let _ = fs::remove_dir_all(root);
    }

    /// 夹具写出的这张图总共多少字节（头、块与校验都算进去）。
    fn entry_bytes(body: usize) -> u64 {
        png(body).len() as u64
    }

    #[test]
    fn budget_reclaims_while_the_app_runs() {
        let (_, root) = temp_cache("budget");
        let entry = entry_bytes(1024);
        // 上限 = 3 张，一次裁到 1 张。
        let cache = DiskThumbCache::with_budget(&root, entry * 3, entry);
        let stamp = ThumbStamp::new(1, 1);
        for name in ["a", "b", "c", "d", "e"] {
            cache.put(Path::new(name), 96, stamp, &png(1024)).unwrap();
        }
        let total = cache.total_bytes();
        assert!(
            total <= entry * 3,
            "写超上限后必须立刻回收，实际 {total}"
        );
        assert!(
            cache.get(Path::new("e"), 96, stamp).is_some(),
            "刚写的那张不能被回收"
        );
        assert!(
            cache.get(Path::new("a"), 96, stamp).is_none(),
            "最旧的先被收走"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn budget_treats_a_hit_as_recent_use() {
        let (_, root) = temp_cache("budget-lru");
        let entry = entry_bytes(1024);
        // 上限 = 3 张，一次裁到 2 张。
        let cache = DiskThumbCache::with_budget(&root, entry * 3 + 1, entry * 2);
        let stamp = ThumbStamp::new(1, 1);
        for name in ["a", "b", "c"] {
            cache.put(Path::new(name), 96, stamp, &png(1024)).unwrap();
        }
        // 把三张图的 mtime 都压到同一时刻：exFAT / SMB / 沙箱的 fuse 上这本来就是常态，
        // 排序若退回 mtime + read_dir 顺序，下面就可能删掉刚命中过的 a。
        let same = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        for name in ["a", "b", "c"] {
            let file = fs::File::options()
                .write(true)
                .open(cache.file_for(Path::new(name), 96, stamp))
                .unwrap();
            file.set_modified(same).unwrap();
        }
        // 读一次 a：它变成"最近用过"，不该再被当成最旧的。
        assert!(cache.get(Path::new("a"), 96, stamp).is_some());
        cache.put(Path::new("d"), 96, stamp, &png(1024)).unwrap();

        assert!(cache.get(Path::new("a"), 96, stamp).is_some(), "命中过的要留下");
        assert!(cache.get(Path::new("b"), 96, stamp).is_none(), "最旧的先走");
        let _ = fs::remove_dir_all(root);
    }

    /// 跨进程遗留的文件没有序号，只能按 mtime 排；并列时按路径，顺序仍然确定。
    #[test]
    fn trim_falls_back_to_mtime_for_files_from_a_previous_run() {
        let (cache, root) = temp_cache("trim-cross-process");
        fs::create_dir_all(&root).unwrap();
        let now = std::time::SystemTime::now();
        for (index, name) in ["z-old.png", "a-mid.png", "m-new.png"].iter().enumerate() {
            let file = root.join(name);
            fs::write(&file, png(64)).unwrap();
            fs::File::options()
                .write(true)
                .open(&file)
                .unwrap()
                .set_modified(now - std::time::Duration::from_secs(600 - index as u64 * 60))
                .unwrap();
        }
        // 三张同大：预算差 1 字节到上限，裁到两张大小 → 只删最旧的一张。
        let entry = png(64).len() as u64;
        let report = cache.trim(entry * 3 - 1, entry * 2);
        assert_eq!(report.deleted, 1);
        assert!(!root.join("z-old.png").exists(), "最旧的先走");
        assert!(root.join("a-mid.png").exists());
        assert!(root.join("m-new.png").exists());
        let _ = fs::remove_dir_all(root);
    }

    /// 目录被外部清空（手工删、清理工具、另一个实例 `clear()`）后，记账必须跟着落下来。
    #[test]
    fn budget_recovers_after_the_directory_is_cleared_externally() {
        let (_, root) = temp_cache("budget-external-clear");
        let entry = entry_bytes(1024);
        let cache = DiskThumbCache::with_budget(&root, entry * 4, entry * 2);
        let stamp = ThumbStamp::new(1, 1);
        for name in ["a", "b", "c", "d"] {
            cache.put(Path::new(name), 96, stamp, &png(1024)).unwrap();
        }
        assert_eq!(cache.budget_used(), Some(entry * 4), "四张正好压在上限");

        fs::remove_dir_all(&root).unwrap();
        cache.put(Path::new("e"), 96, stamp, &png(1024)).unwrap();
        assert_eq!(
            cache.budget_used(),
            Some(entry),
            "裁剪时扫到的实际占用只有刚写的那张，记账要回填实测值而不是停在高位"
        );

        // 记账落下来之后，下一次写入只按新增累加，不会因为旧高值再触发一次扫描。
        cache.put(Path::new("f"), 96, stamp, &png(1024)).unwrap();
        assert_eq!(cache.budget_used(), Some(entry * 2));
        assert_eq!(cache.total_bytes(), entry * 2);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn clear_resets_the_budget_ledger() {
        let (_, root) = temp_cache("budget-clear");
        let entry = entry_bytes(1024);
        let cache = DiskThumbCache::with_budget(&root, entry * 4, entry * 2);
        let stamp = ThumbStamp::new(1, 1);
        for name in ["a", "b", "c"] {
            cache.put(Path::new(name), 96, stamp, &png(1024)).unwrap();
        }
        assert_eq!(cache.budget_used(), Some(entry * 3));

        assert_eq!(cache.clear(), 3);
        assert_eq!(cache.budget_used(), Some(UNMEASURED));

        cache.put(Path::new("d"), 96, stamp, &png(1024)).unwrap();
        assert_eq!(cache.budget_used(), Some(entry), "重新测量后只剩刚写的那张");
        let _ = fs::remove_dir_all(root);
    }

    /// 同一张图被两条线程同时写：各写各的临时文件，落盘的必须是某一份完整 PNG。
    #[test]
    fn concurrent_puts_of_the_same_key_never_interleave() {
        let (cache, root) = temp_cache("concurrent-put");
        let cache = Arc::new(cache);
        let stamp = ThumbStamp::new(1, 1);
        let mut payloads = Vec::new();
        for seed in 0u8..8 {
            payloads.push(png_with(4096, seed));
        }
        let threads: Vec<_> = payloads
            .iter()
            .cloned()
            .map(|bytes| {
                let cache = Arc::clone(&cache);
                std::thread::spawn(move || {
                    cache.put(Path::new(r"C:\Pictures\a.jpg"), 256, stamp, &bytes).unwrap();
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }

        let got = cache.get(Path::new(r"C:\Pictures\a.jpg"), 256, stamp).unwrap();
        assert!(
            payloads.iter().any(|bytes| bytes.as_slice() == &got[..]),
            "落盘的必须是某一次完整写入，不能是两次写入的交错"
        );
        assert_eq!(
            cache.total_bytes(),
            png_with(4096, 0).len() as u64,
            "同一个键只该留下一张图"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn only_cooled_temp_files_are_swept() {
        let (cache, root) = temp_cache("temp-sweep");
        fs::create_dir_all(&root).unwrap();
        let keep = png(32);
        fs::write(root.join("keep.png"), &keep).unwrap();
        let fresh = root.join(format!("fresh.{}.0.tmp", std::process::id()));
        fs::write(&fresh, b"half written").unwrap();
        let cooled = root.join(format!("cooled.{}.1.tmp", std::process::id()));
        fs::write(&cooled, b"crash leftover").unwrap();
        fs::File::options()
            .write(true)
            .open(&cooled)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - STALE_TEMP_AGE * 2)
            .unwrap();

        // `total_bytes` 会走一遍 `scan`，顺带做清理。
        assert_eq!(cache.total_bytes(), keep.len() as u64);
        assert!(!cooled.exists(), "放凉的临时文件该被收走");
        assert!(fresh.exists(), "刚写的临时文件可能还在被别人 rename，不能删");
        assert!(root.join("keep.png").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn cache_without_budget_never_trims_on_its_own() {
        let (cache, root) = temp_cache("no-auto-trim");
        let entry = entry_bytes(1024);
        for name in ["a", "b", "c"] {
            cache.put(Path::new(name), 96, ThumbStamp::new(1, 1), &png(1024)).unwrap();
        }
        assert!(
            cache.total_bytes() >= entry * 3,
            "没配预算就该保持原样，等调用方自己裁"
        );
        let _ = fs::remove_dir_all(root);
    }
}
