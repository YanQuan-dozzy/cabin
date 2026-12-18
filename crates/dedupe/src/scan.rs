//! 三阶段扫描：大小分组 → 头尾块快速哈希 → 全文件哈希。
//!
//! 顺序与取舍：
//! - **先按大小分组**：一次 `stat` 就能排掉绝大多数文件，一个字节都不用读；
//! - **再读头尾两块**：同大小里绝大多数文件只差开头或结尾。文件不大于两块时，
//!   「头尾块」就是全部内容，直接进全文件哈希，省一次读盘；
//! - **最后全文件哈希**：按 64 KiB 流式读，内存占用与文件大小无关。
//!
//! 每一步都检查 [`CancelToken`]，并且**取消后立刻返回**——用户按下取消再看到结果，
//! 比扫描跑完但结果被丢弃更糟（后者还会占着磁盘 IO）。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::SystemTime;

use cabin_core::ports::{CancelToken, PortError, PortResult, ProgressSink};

use crate::hash::{Digest, Hasher, quick_digest};
use crate::probe::{FileIdentity, FileProbe, ProbeOutcome, ProbedFile, SkipReason, StdProbe};

/// 每处理多少个条目检查一次取消。
///
/// 一次原子读很便宜，但每个文件都读一遍在大目录里也是白花；64 个的粒度让「按取消」
/// 的最坏延迟只有几十毫秒。
const CANCEL_CHECK_INTERVAL: u64 = 64;

/// 一次扫描的选项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanOptions {
    /// 小于该大小的文件不参与分组。默认 `1`：**零字节文件不算重复**——
    /// 它们没有可回收空间，列出来只会把真正的重复挤下去。
    pub min_size: u64,
    /// 目录递归深度上限。挡住异常深的目录链；正常路径到不了这么深。
    pub max_depth: usize,
    /// 头尾块大小。文件不大于 `2 * block` 时直接全文件哈希。
    pub block: usize,
    /// 全文件哈希的读缓冲大小。
    pub buffer: usize,
    /// 并行读盘 / 哈希的工作线程数。`0` 表示按逻辑核数自动（最多 8 个）——
    /// 机械盘上线程再多也快不了，SSD 上 8 个足够吃满带宽且不会把内存抬太高。
    pub threads: usize,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            min_size: 1,
            max_depth: 64,
            block: 4096,
            buffer: 256 * 1024,
            threads: 0,
        }
    }
}

/// 实际使用的线程数：显式指定就尊重（夹到 1..=64），否则按核数自动、上限 8。
fn worker_count(options: &ScanOptions) -> usize {
    if options.threads > 0 {
        return options.threads.clamp(1, 64);
    }
    std::thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1)
        .clamp(1, 8)
}

/// 每个工作线程自己持有的读缓冲，避免逐文件分配。
struct HashScratch {
    full: Vec<u8>,
    head: Vec<u8>,
    tail: Vec<u8>,
}

impl HashScratch {
    fn new(buffer: usize, block: usize) -> Self {
        Self {
            full: vec![0u8; buffer.max(1)],
            head: vec![0u8; block.max(1)],
            tail: vec![0u8; block.max(1)],
        }
    }
}

/// 单个文件的读取结果。`Unreadable` 也带上已读字节，统计才能和串行版对得上。
enum ReadResult<V> {
    Value { value: V, bytes: u64 },
    /// 读到了内容，但读到的长度与遍历阶段记下的 `len` 不符：文件在扫描期间被改写过，
    /// 拿它下结论会得到"用旧 size 配新内容"的组，只能跳过。
    Changed { bytes: u64 },
    Unreadable { bytes: u64 },
    Cancelled,
}

impl<V> ReadResult<V> {
    fn map<W>(self, map: impl FnOnce(V) -> W) -> ReadResult<W> {
        match self {
            Self::Value { value, bytes } => ReadResult::Value {
                value: map(value),
                bytes,
            },
            Self::Changed { bytes } => ReadResult::Changed { bytes },
            Self::Unreadable { bytes } => ReadResult::Unreadable { bytes },
            Self::Cancelled => ReadResult::Cancelled,
        }
    }
}

/// 进入候选集的普通文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub len: u64,
    pub identity: Option<FileIdentity>,
    pub modified: Option<SystemTime>,
}

impl Candidate {
    fn from_probed(path: PathBuf, probed: ProbedFile) -> Self {
        Self {
            path,
            len: probed.len,
            identity: probed.identity,
            modified: probed.modified,
        }
    }

    fn as_duplicate(&self) -> DuplicateFile {
        DuplicateFile {
            path: self.path.clone(),
            len: self.len,
        }
    }
}

/// 组内的一项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateFile {
    pub path: PathBuf,
    pub len: u64,
}

/// 一组重复文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateGroup {
    /// 这一组里每个文件的大小。
    pub size: u64,
    /// 建议保留的一份：修改时间最早的（同时刻按路径字典序）。
    pub keep: DuplicateFile,
    /// 其余候选，按路径字典序。删除其中任意一份都能省下 `size` 字节。
    pub duplicates: Vec<DuplicateFile>,
}

impl DuplicateGroup {
    /// 这一组能回收多少字节。
    pub fn reclaimable(&self) -> u64 {
        self.size.saturating_mul(self.duplicates.len() as u64)
    }
}

/// 扫描统计。UI 用它说明「扫了什么、跳过了什么」。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanStats {
    /// 读到的普通文件数（含稍后因过小被排除的）。
    pub files: u64,
    /// 因为小于 `min_size` 被排除的文件（零字节默认都在这里）。
    pub skipped_small: u64,
    /// 符号链接 / 重解析点。
    pub skipped_links: u64,
    /// 云占位符（仅联机可用）。
    pub skipped_cloud: u64,
    /// 读不到属性或内容的文件 / 目录。
    pub skipped_unreadable: u64,
    /// 硬链接别名：同一份数据被扫到的第二个及以后的路径。
    pub hardlink_aliases: u64,
    /// 扫描期间被改写过的文件：实读长度与遍历阶段的 `len` 不一致。
    ///
    /// 这些文件不进任何组——用旧的 `size` 配新内容算出来的"重复"是假的。
    pub changed_during_scan: u64,
    /// 读过头尾块的文件数。
    pub quick_hashed: u64,
    /// 读过全部内容的文件数。
    pub full_hashed: u64,
    /// 实际从磁盘读到的字节数。给「这次扫描花了多少 IO」一个量级。
    pub bytes_read: u64,
}

/// 一次扫描的结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub root: PathBuf,
    /// 按可回收空间从大到小；同一大小按文件大小、再按保留项路径排序。
    pub groups: Vec<DuplicateGroup>,
    pub stats: ScanStats,
}

impl ScanReport {
    /// 全部组加起来能回收多少字节。
    pub fn reclaimable(&self) -> u64 {
        self.groups.iter().map(DuplicateGroup::reclaimable).sum()
    }

    /// 可以删掉的候选文件总数（不含每组建议保留的那份）。
    pub fn duplicate_files(&self) -> usize {
        self.groups.iter().map(|group| group.duplicates.len()).sum()
    }
}

/// 用 [`StdProbe`] 扫一个目录。Windows 上要补齐硬链接身份时用 [`scan_with_probe`]。
pub fn scan(
    root: &Path,
    options: &ScanOptions,
    cancel: &CancelToken,
    progress: &mut dyn ProgressSink,
) -> PortResult<ScanReport> {
    scan_with_probe(root, options, &StdProbe, cancel, progress)
}

/// 扫一个目录，文件属性来自调用方给的 probe。
pub fn scan_with_probe(
    root: &Path,
    options: &ScanOptions,
    probe: &dyn FileProbe,
    cancel: &CancelToken,
    progress: &mut dyn ProgressSink,
) -> PortResult<ScanReport> {
    cancel.check()?;
    let metadata = std::fs::metadata(root).map_err(|error| PortError::Io(error.to_string()))?;
    if !metadata.is_dir() {
        return Err(PortError::Io(format!("{} 不是文件夹", root.display())));
    }

    let mut stats = ScanStats::default();
    let mut candidates = Vec::new();
    collect_files(root, options, probe, cancel, progress, &mut stats, &mut candidates)?;

    let mut report = ScanReport {
        root: root.to_path_buf(),
        groups: Vec::new(),
        stats,
    };
    let threads = worker_count(options);
    let block = options.block.max(1);
    let small_limit = (block as u64).saturating_mul(2);

    // 第一阶段：同大小才可能同内容。
    let mut by_size: HashMap<u64, Vec<Candidate>> = HashMap::new();
    for candidate in candidates {
        by_size.entry(candidate.len).or_default().push(candidate);
    }
    let mut size_groups: Vec<(u64, Vec<Candidate>)> = by_size
        .into_iter()
        .filter(|(_, files)| files.len() > 1)
        .collect();
    // 大小降序：先比大文件，用户更关心它们。
    size_groups.sort_by_key(|(len, _)| std::cmp::Reverse(*len));
    // 硬链接身份只在同大小分组里按需查：遍历阶段不碰身份，
    // 否则 Windows 上每个文件都要多开一次句柄。
    for (_, files) in &mut size_groups {
        drop_hardlink_aliases(files, probe, &mut report.stats);
    }
    size_groups.retain(|(_, files)| files.len() > 1);

    // 第二阶段：头尾块。大文件在这一步就能被拆开；小块文件直接读完全文，
    // 没必要先读头尾再读一遍全文。读盘按文件并行，结果按任务下标回收，
    // 分组顺序和线程调度无关。
    let quick_total: u64 = size_groups.iter().map(|(_, files)| files.len() as u64).sum();
    let mut quick_tasks: Vec<&Candidate> = Vec::with_capacity(quick_total as usize);
    for (_, files) in &size_groups {
        quick_tasks.extend(files.iter());
    }
    let quick_outcomes = parallel_read(
        &quick_tasks,
        threads,
        options,
        cancel,
        progress,
        quick_total,
        |candidate, scratch| {
            if candidate.len <= small_limit {
                full_digest(&candidate.path, scratch, cancel, candidate.len)
                    .map(QuickStage::Full)
            } else {
                quick_fingerprint(&candidate.path, candidate.len, block, scratch)
                    .map(QuickStage::Quick)
            }
        },
    )?;
    drop(quick_tasks);

    let mut by_quick: HashMap<(u64, Digest), Vec<Candidate>> = HashMap::new();
    // 已经算过全文件哈希的（小块文件）：第三阶段不再读第二遍。
    let mut confirmed: HashMap<(u64, Digest), Vec<Candidate>> = HashMap::new();
    let mut outcomes = quick_outcomes.into_iter();
    for (_, files) in size_groups {
        for candidate in files {
            let outcome = match outcomes.next() {
                Some(outcome) => outcome,
                None => ReadResult::Unreadable { bytes: 0 },
            };
            match outcome {
                ReadResult::Value {
                    value: QuickStage::Full(digest),
                    bytes,
                } => {
                    report.stats.full_hashed += 1;
                    report.stats.bytes_read += bytes;
                    confirmed
                        .entry((candidate.len, digest))
                        .or_default()
                        .push(candidate);
                }
                ReadResult::Value {
                    value: QuickStage::Quick(digest),
                    bytes,
                } => {
                    report.stats.quick_hashed += 1;
                    report.stats.bytes_read += bytes;
                    by_quick
                        .entry((candidate.len, digest))
                        .or_default()
                        .push(candidate);
                }
                ReadResult::Changed { bytes } => {
                    report.stats.changed_during_scan += 1;
                    report.stats.bytes_read += bytes;
                }
                ReadResult::Unreadable { bytes } => {
                    report.stats.skipped_unreadable += 1;
                    report.stats.bytes_read += bytes;
                }
                ReadResult::Cancelled => return Err(PortError::Cancelled),
            }
        }
    }

    // 第三阶段：头尾相同的大文件才需要读全文。
    let mut quick_groups: Vec<Vec<Candidate>> = by_quick
        .into_iter()
        .filter(|(_, files)| files.len() > 1)
        .map(|(_, files)| files)
        .collect();
    // 固定顺序：哈希表迭代顺序不稳定，扫描结果不能跟着抖。
    quick_groups.sort_by(|left, right| {
        left.first()
            .map(|file| (&file.path, file.len))
            .cmp(&right.first().map(|file| (&file.path, file.len)))
    });
    let full_total: u64 = quick_groups.iter().map(|files| files.len() as u64).sum();
    let mut full_tasks: Vec<&Candidate> = Vec::with_capacity(full_total as usize);
    for files in &quick_groups {
        full_tasks.extend(files.iter());
    }
    let full_outcomes = parallel_read(
        &full_tasks,
        threads,
        options,
        cancel,
        progress,
        full_total,
        |candidate, scratch| full_digest(&candidate.path, scratch, cancel, candidate.len),
    )?;
    drop(full_tasks);

    let mut outcomes = full_outcomes.into_iter();
    for files in quick_groups {
        for candidate in files {
            let outcome = match outcomes.next() {
                Some(outcome) => outcome,
                None => ReadResult::Unreadable { bytes: 0 },
            };
            match outcome {
                ReadResult::Value { value: digest, bytes } => {
                    report.stats.full_hashed += 1;
                    report.stats.bytes_read += bytes;
                    confirmed
                        .entry((candidate.len, digest))
                        .or_default()
                        .push(candidate);
                }
                ReadResult::Changed { bytes } => {
                    report.stats.changed_during_scan += 1;
                    report.stats.bytes_read += bytes;
                }
                ReadResult::Unreadable { bytes } => {
                    report.stats.skipped_unreadable += 1;
                    report.stats.bytes_read += bytes;
                }
                ReadResult::Cancelled => return Err(PortError::Cancelled),
            }
        }
    }

    for (_, files) in confirmed {
        if files.len() > 1 {
            report.groups.push(build_group(files));
        }
    }
    sort_groups(&mut report.groups);
    Ok(report)
}

/// 第二阶段的结果：大文件算出头尾指纹，小文件已经算完全文。
enum QuickStage {
    Quick(Digest),
    Full(Digest),
}

/// 并行跑一批读盘任务。
///
/// - 结果按任务下标放回固定位置，与哪个线程先完成无关；
/// - 进度只在调用线程上报，保证 `done` 单调、且不把 UI 回调散到工作线程；
/// - 取消由每个工作线程在文件间与读缓冲边界检查，返回 `Err(Cancelled)` 前会等线程收尾。
fn parallel_read<T, V, F>(
    tasks: &[&T],
    threads: usize,
    options: &ScanOptions,
    cancel: &CancelToken,
    progress: &mut dyn ProgressSink,
    total: u64,
    work: F,
) -> PortResult<Vec<ReadResult<V>>>
where
    T: Sync,
    V: Send,
    F: Fn(&T, &mut HashScratch) -> ReadResult<V> + Sync,
{
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    // 任务比线程还少时不铺开空转的线程。
    let threads = threads.min(tasks.len());
    let buffer = options.buffer.max(1);
    let block = options.block.max(1);
    let mut done = 0u64;

    if threads <= 1 {
        let mut scratch = HashScratch::new(buffer, block);
        let mut results = Vec::with_capacity(tasks.len());
        for task in tasks {
            cancel.check()?;
            match work(task, &mut scratch) {
                ReadResult::Cancelled => return Err(PortError::Cancelled),
                outcome => {
                    results.push(outcome);
                    done += 1;
                    progress.on_progress(done, total);
                }
            }
        }
        return Ok(results);
    }

    let next = AtomicUsize::new(0);
    let (sender, receiver) = mpsc::channel::<(usize, ReadResult<V>)>();
    let mut slots: Vec<Option<ReadResult<V>>> = (0..tasks.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let mut spawned = 0usize;
        for _ in 0..threads {
            let sender = sender.clone();
            let next = &next;
            let work = &work;
            let spawn = std::thread::Builder::new()
                .name("cabin-dedupe-hash".to_string())
                .spawn_scoped(scope, move || {
                    let mut scratch = HashScratch::new(buffer, block);
                    loop {
                        if cancel.is_cancelled() {
                            break;
                        }
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(task) = tasks.get(index) else {
                            break;
                        };
                        match work(task, &mut scratch) {
                            ReadResult::Cancelled => break,
                            outcome => {
                                if sender.send((index, outcome)).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                });
            if spawn.is_ok() {
                spawned += 1;
            } else {
                break;
            }
        }
        // 丢掉主线程手里的 sender，工作线程全部退出后 receiver 才会断开。
        drop(sender);

        if spawned == 0 {
            // 线程起不来（资源耗尽等）就退回调用线程，结果一致，只是慢。
            let mut scratch = HashScratch::new(buffer, block);
            for (index, task) in tasks.iter().enumerate() {
                if cancel.is_cancelled() {
                    break;
                }
                match work(task, &mut scratch) {
                    ReadResult::Cancelled => break,
                    outcome => {
                        slots[index] = Some(outcome);
                        done += 1;
                        progress.on_progress(done, total);
                    }
                }
            }
            return;
        }

        for _ in 0..tasks.len() {
            match receiver.recv() {
                Ok((index, outcome)) => {
                    slots[index] = Some(outcome);
                    done += 1;
                    progress.on_progress(done, total);
                }
                Err(_) => break,
            }
        }
    });
    cancel.check()?;
    let mut results = Vec::with_capacity(tasks.len());
    for slot in slots {
        match slot {
            Some(outcome) => results.push(outcome),
            None => return Err(PortError::Io("扫描线程提前结束".to_string())),
        }
    }
    Ok(results)
}

/// 遍历目录，把候选文件收进 `out`。
#[allow(clippy::too_many_arguments)]
fn collect_files(
    root: &Path,
    options: &ScanOptions,
    probe: &dyn FileProbe,
    cancel: &CancelToken,
    progress: &mut dyn ProgressSink,
    stats: &mut ScanStats,
    out: &mut Vec<Candidate>,
) -> PortResult<()> {
    if worker_count(options) > 1 {
        return collect_files_parallel(root, options, probe, cancel, progress, stats, out);
    }
    collect_files_serial(root, options, probe, cancel, progress, stats, out)
}

/// 单线程遍历：逐目录深度优先，一个目录读完再读下一个。取消在目录边界与每 64 项检查。
fn collect_files_serial(
    root: &Path,
    options: &ScanOptions,
    probe: &dyn FileProbe,
    cancel: &CancelToken,
    progress: &mut dyn ProgressSink,
    stats: &mut ScanStats,
    out: &mut Vec<Candidate>,
) -> PortResult<()> {
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0u64;
    while let Some((dir, depth)) = stack.pop() {
        cancel.check()?;
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => {
                // 权限不足 / 扫描途中被删：跳过这一层，继续其余目录。
                stats.skipped_unreadable += 1;
                continue;
            }
        };
        for entry in entries {
            visited += 1;
            if visited.is_multiple_of(CANCEL_CHECK_INTERVAL) {
                cancel.check()?;
                // 目录遍历阶段总数未知：`total = 0` 表示「还在数」。
                progress.on_progress(stats.files, 0);
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    stats.skipped_unreadable += 1;
                    continue;
                }
            };
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(_) => {
                    stats.skipped_unreadable += 1;
                    continue;
                }
            };
            if file_type.is_symlink() {
                stats.skipped_links += 1;
                continue;
            }
            if file_type.is_dir() {
                if depth < options.max_depth {
                    stack.push((entry.path(), depth + 1));
                }
                continue;
            }
            let path = entry.path();
            // 目录项的元数据：Windows 上直接复用 `FindFirstFile` 的结果，省掉按路径再 stat 一次。
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(_) => {
                    stats.skipped_unreadable += 1;
                    continue;
                }
            };
            match probe.probe_entry(&path, &meta) {
                ProbeOutcome::Skipped(reason) => match reason {
                    SkipReason::Symlink => stats.skipped_links += 1,
                    SkipReason::CloudPlaceholder => stats.skipped_cloud += 1,
                    SkipReason::NotRegular => {}
                    SkipReason::Unreadable => stats.skipped_unreadable += 1,
                },
                ProbeOutcome::File(probed) => {
                    stats.files += 1;
                    if probed.len < options.min_size {
                        stats.skipped_small += 1;
                        continue;
                    }
                    out.push(Candidate::from_probed(path, probed));
                }
            }
        }
    }
    progress.on_progress(stats.files, 0);
    cancel.check()
}

/// 并行遍历：工作线程共享待展开的目录栈，谁空谁领下一个目录，元数据与跳过统计
/// 攒成批次经通道交回调用线程合并。
///
/// 只并行目录枚举（每层一次随机 IO）；候选收集与统计汇总仍在调用线程，进度回调沿用
/// 「只在调用线程上报、`done` 单调」的契约。单个目录内部与串行路径同规则：不跟符号链接、
/// 跳过不可读条目、深度受 `max_depth` 限制、每 64 个条目检查取消。
fn collect_files_parallel(
    root: &Path,
    options: &ScanOptions,
    probe: &dyn FileProbe,
    cancel: &CancelToken,
    progress: &mut dyn ProgressSink,
    stats: &mut ScanStats,
    out: &mut Vec<Candidate>,
) -> PortResult<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::sync::mpsc;

    struct Queue {
        dirs: Vec<(PathBuf, usize)>,
        /// 正在枚举目录的线程数；栈空且为 0 才表示整棵树扫完了。
        active: usize,
    }

    /// 一个工作线程攒下的一批：候选与计数一起回传，调用线程按到达顺序累加。
    /// 统计是求和量，先后顺序不影响结果；候选最终会按内容分组并排序。
    #[derive(Default)]
    struct WalkBatch {
        visited: u64,
        files: u64,
        skipped_small: u64,
        skipped_links: u64,
        skipped_cloud: u64,
        skipped_unreadable: u64,
        candidates: Vec<Candidate>,
    }

    // 先查一次取消：令牌已取消时不开线程、不回进度。
    cancel.check()?;
    let workers = worker_count(options);
    let queue = Mutex::new(Queue {
        dirs: vec![(root.to_path_buf(), 0)],
        active: 0,
    });
    let ready = Condvar::new();
    let stop = AtomicBool::new(false);
    let (sender, receiver) = mpsc::channel::<WalkBatch>();

    std::thread::scope(|scope| -> PortResult<()> {
        for _ in 0..workers {
            let sender = sender.clone();
            let queue = &queue;
            let ready = &ready;
            let stop = &stop;
            scope.spawn(move || {
                let mut pending = WalkBatch::default();
                let mut children: Vec<(PathBuf, usize)> = Vec::new();
                loop {
                    if stop.load(Ordering::Acquire) || cancel.is_cancelled() {
                        break;
                    }
                    let claim = {
                        let mut guard = queue.lock().unwrap_or_else(|error| error.into_inner());
                        loop {
                            if stop.load(Ordering::Acquire) || cancel.is_cancelled() {
                                break None;
                            }
                            if let Some(dir) = guard.dirs.pop() {
                                guard.active += 1;
                                break Some(dir);
                            }
                            if guard.active == 0 {
                                ready.notify_all();
                                break None;
                            }
                            guard = ready.wait(guard).unwrap_or_else(|error| error.into_inner());
                        }
                    };
                    let Some((dir, depth)) = claim else { break };
                    children.clear();
                    let mut aborted = false;
                    match std::fs::read_dir(&dir) {
                        Ok(entries) => {
                            for entry in entries {
                                pending.visited += 1;
                                if pending.visited.is_multiple_of(CANCEL_CHECK_INTERVAL) {
                                    if cancel.is_cancelled() {
                                        aborted = true;
                                        break;
                                    }
                                    // 大目录也要边扫边把批次交回去：调用线程据此上报进度，
                                    // 也避免一个工作线程把整棵大目录攒在内存里。
                                    if pending.visited.is_multiple_of(1024)
                                        && sender.send(std::mem::take(&mut pending)).is_err()
                                    {
                                        aborted = true;
                                        break;
                                    }
                                }
                                let entry = match entry {
                                    Ok(entry) => entry,
                                    Err(_) => {
                                        pending.skipped_unreadable += 1;
                                        continue;
                                    }
                                };
                                let file_type = match entry.file_type() {
                                    Ok(file_type) => file_type,
                                    Err(_) => {
                                        pending.skipped_unreadable += 1;
                                        continue;
                                    }
                                };
                                if file_type.is_symlink() {
                                    pending.skipped_links += 1;
                                    continue;
                                }
                                if file_type.is_dir() {
                                    if depth < options.max_depth {
                                        children.push((entry.path(), depth + 1));
                                    }
                                    continue;
                                }
                                let path = entry.path();
                                let meta = match entry.metadata() {
                                    Ok(meta) => meta,
                                    Err(_) => {
                                        pending.skipped_unreadable += 1;
                                        continue;
                                    }
                                };
                                match probe.probe_entry(&path, &meta) {
                                    ProbeOutcome::Skipped(reason) => match reason {
                                        SkipReason::Symlink => pending.skipped_links += 1,
                                        SkipReason::CloudPlaceholder => pending.skipped_cloud += 1,
                                        SkipReason::NotRegular => {}
                                        SkipReason::Unreadable => pending.skipped_unreadable += 1,
                                    },
                                    ProbeOutcome::File(probed) => {
                                        pending.files += 1;
                                        if probed.len < options.min_size {
                                            pending.skipped_small += 1;
                                            continue;
                                        }
                                        pending
                                            .candidates
                                            .push(Candidate::from_probed(path, probed));
                                    }
                                }
                            }
                        }
                        Err(_) => {
                            // 权限不足 / 扫描途中被删：跳过这一层，与串行路径一致。
                            pending.skipped_unreadable += 1;
                        }
                    }
                    if !aborted && cancel.is_cancelled() {
                        aborted = true;
                    }
                    if !aborted
                        && (pending.visited > 0 || pending.skipped_unreadable > 0)
                        && sender.send(std::mem::take(&mut pending)).is_err()
                    {
                        aborted = true;
                    }
                    {
                        let mut guard = queue.lock().unwrap_or_else(|error| error.into_inner());
                        // 先把子目录交回去再减 active；否则等待者会先看到「栈空 + active 归零」。
                        if !aborted {
                            guard.dirs.append(&mut children);
                        }
                        guard.active -= 1;
                        if aborted {
                            stop.store(true, Ordering::Release);
                        }
                        ready.notify_all();
                    }
                    if aborted {
                        break;
                    }
                }
            });
        }
        // 调用方这一份发端丢掉，工作线程全部退出后接收循环自然结束。
        drop(sender);

        let mut result: PortResult<()> = Ok(());
        for batch in receiver {
            stats.files += batch.files;
            stats.skipped_small += batch.skipped_small;
            stats.skipped_links += batch.skipped_links;
            stats.skipped_cloud += batch.skipped_cloud;
            stats.skipped_unreadable += batch.skipped_unreadable;
            out.extend(batch.candidates);
            if batch.visited > 0 && !cancel.is_cancelled() {
                progress.on_progress(stats.files, 0);
            }
        }
        if cancel.is_cancelled() {
            result = Err(PortError::Cancelled);
        } else if let Err(error) = cancel.check() {
            result = Err(error);
        } else {
            progress.on_progress(stats.files, 0);
        }
        result
    })
}

/// 去掉同大小的硬链接别名：同一份数据挂多个名字，删掉一个不省空间。
///
/// 只按身份去重、不看内容：身份相同必然是同一份数据。身份未知（`None`）时先向 probe
/// 按需补查；补不到就保守地当成不同文件——宁可多报一组，也不能把真正可回收的空间吞掉。
fn drop_hardlink_aliases(
    files: &mut Vec<Candidate>,
    probe: &dyn FileProbe,
    stats: &mut ScanStats,
) {
    for file in files.iter_mut() {
        if file.identity.is_none() {
            file.identity = probe.identity(&file.path);
        }
    }
    let mut seen: std::collections::HashSet<FileIdentity> = std::collections::HashSet::new();
    files.retain(|file| match file.identity {
        Some(identity) => {
            let fresh = seen.insert(identity);
            if !fresh {
                stats.hardlink_aliases += 1;
            }
            fresh
        }
        None => true,
    });
}

/// 读头尾两块算快速指纹。缓冲由调用方复用（每个工作线程一份）。
fn quick_fingerprint(
    path: &Path,
    len: u64,
    block: usize,
    scratch: &mut HashScratch,
) -> ReadResult<Digest> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return ReadResult::Unreadable { bytes: 0 },
    };
    let head_read = match read_upto(&mut file, &mut scratch.head[..block]) {
        Ok(read) => read,
        Err(_) => return ReadResult::Unreadable { bytes: 0 },
    };
    let tail_start = len.saturating_sub(block as u64);
    if file.seek(SeekFrom::Start(tail_start)).is_err() {
        return ReadResult::Unreadable { bytes: 0 };
    }
    let tail_read = match read_upto(&mut file, &mut scratch.tail[..block]) {
        Ok(read) => read,
        Err(_) => return ReadResult::Unreadable { bytes: 0 },
    };
    let bytes = (head_read + tail_read) as u64;
    // 文件在扫描期间被截短：头尾块不完整，不能拿它下结论。
    if head_read != block || tail_read != block {
        return ReadResult::Unreadable { bytes };
    }
    ReadResult::Value {
        value: quick_digest(len, &scratch.head[..block], &scratch.tail[..block]),
        bytes,
    }
}

/// 读全文算指纹。内存占用只有 `scratch.full` 那么大。
///
/// `expected` 是遍历阶段 `stat` 到的大小。读完必须核对：扫描几分钟，文件可能中途被
/// 改写 / 截断，此时「旧 size + 新内容」的键会把两个其实不完全相同的文件并成一组。
fn full_digest(
    path: &Path,
    scratch: &mut HashScratch,
    cancel: &CancelToken,
    expected: u64,
) -> ReadResult<Digest> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return ReadResult::Unreadable { bytes: 0 },
    };
    let mut hasher = Hasher::new(0);
    let mut bytes = 0u64;
    loop {
        if cancel.is_cancelled() {
            return ReadResult::Cancelled;
        }
        let read = match file.read(&mut scratch.full) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => return ReadResult::Unreadable { bytes },
        };
        hasher.update(&scratch.full[..read]);
        bytes += read as u64;
    }
    if bytes != expected {
        return ReadResult::Changed { bytes };
    }
    ReadResult::Value {
        value: hasher.finish(),
        bytes,
    }
}

/// 读满缓冲区或读到文件尾，返回实际读到的字节数。
fn read_upto(file: &mut File, buffer: &mut [u8]) -> std::io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    Ok(filled)
}

/// 组内排序：建议保留最旧的一份，候选按路径。
fn build_group(mut files: Vec<Candidate>) -> DuplicateGroup {
    files.sort_by(|left, right| {
        // `None`（读不到修改时间）排在最后：有时间的才谈得上「最旧」。
        (left.modified.is_none(), left.modified, &left.path).cmp(&(
            right.modified.is_none(),
            right.modified,
            &right.path,
        ))
    });
    let keep = files.remove(0);
    let mut duplicates: Vec<DuplicateFile> = files.iter().map(Candidate::as_duplicate).collect();
    duplicates.sort_by(|left, right| left.path.cmp(&right.path));
    DuplicateGroup {
        size: keep.len,
        keep: keep.as_duplicate(),
        duplicates,
    }
}

/// 组顺序：可回收空间从大到小，然后文件大小、保留项路径。
///
/// 要求确定：同一批文件重复扫描必须得到同一个顺序，否则用户每次点开看到的组序都在变。
fn sort_groups(groups: &mut [DuplicateGroup]) {
    groups.sort_by(|left, right| {
        right
            .reclaimable()
            .cmp(&left.reclaimable())
            .then_with(|| right.size.cmp(&left.size))
            .then_with(|| left.keep.path.cmp(&right.keep.path))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::WithIdentity;
    use crate::testutil::{cleanup, temp_root};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    fn write(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("建子目录");
        }
        std::fs::write(&path, bytes).expect("写文件");
        path
    }

    /// 内容可预测但互不相同的字节；`seed` 不同则内容不同。
    fn payload(len: usize, seed: u8) -> Vec<u8> {
        (0..len).map(|index| (index as u8).wrapping_mul(31).wrapping_add(seed)).collect()
    }

    #[derive(Default)]
    struct RecordingSink {
        calls: Vec<(u64, u64)>,
    }

    impl ProgressSink for RecordingSink {
        fn on_progress(&mut self, done: u64, total: u64) {
            self.calls.push((done, total));
        }

        fn on_item_done(&mut self, _item: &cabin_core::id::EntryId) {}
    }

    fn run(root: &Path, options: &ScanOptions) -> (ScanReport, RecordingSink) {
        let mut sink = RecordingSink::default();
        let report = scan(root, options, &CancelToken::new(), &mut sink).expect("扫描应当成功");
        (report, sink)
    }

    /// 同大小不同内容必须区分开，完全相同的才成组。
    #[test]
    fn same_size_different_content_is_not_a_duplicate() {
        let root = temp_root("same-size");
        let first = write(&root, "a.bin", &payload(400, 1));
        let second = write(&root, "b.bin", &payload(400, 1));
        // 大小一样，但中间那段不同：头尾块相同，必须靠全文件哈希拆开。
        let mut middle_differs = payload(400, 1);
        middle_differs[200] ^= 0xFF;
        let third = write(&root, "c.bin", &middle_differs);
        // 开头就不同：头尾块阶段就该被拆出去，不必读全文。
        let mut head_differs = payload(400, 1);
        head_differs[0] ^= 0xFF;
        let fourth = write(&root, "d.bin", &head_differs);

        // 小块阈值：400 > 2 * 16，所以先走头尾块，再走全文件。
        let options = ScanOptions {
            block: 16,
            buffer: 64,
            ..ScanOptions::default()
        };
        let (report, _) = run(&root, &options);
        assert_eq!(report.groups.len(), 1, "只有 a/b 是一组：{:?}", report.groups);
        let group = &report.groups[0];
        assert_eq!(group.size, 400);
        assert_eq!(group.keep.path, first, "同时刻按路径，a 在前");
        assert_eq!(
            group.duplicates.iter().map(|file| &file.path).collect::<Vec<_>>(),
            vec![&second]
        );
        assert_eq!(group.reclaimable(), 400);
        assert!(
            !report
                .groups
                .iter()
                .any(|group| group.keep.path == third
                    || group.keep.path == fourth
                    || group.duplicates.iter().any(|file| file.path == third || file.path == fourth)),
            "同大小不同内容的文件不能进任何一组"
        );
        assert_eq!(report.stats.files, 4);
        assert_eq!(report.stats.quick_hashed, 4, "四个文件都要先算头尾块");
        assert_eq!(
            report.stats.full_hashed, 3,
            "a/b/c 头尾相同，都要读全文；d 在头尾阶段就被拆开"
        );
        cleanup(&root);
    }

    /// 零字节文件没有可回收空间，不参与分组，但要看得出「跳过了」。
    #[test]
    fn zero_byte_files_are_not_reported_as_duplicates() {
        let root = temp_root("zero-byte");
        write(&root, "empty-a.txt", b"");
        write(&root, "empty-b.txt", b"");
        write(&root, "one-byte.txt", b"x");

        let (report, _) = run(&root, &ScanOptions::default());
        assert!(report.groups.is_empty(), "空文件不该成组：{:?}", report.groups);
        assert_eq!(report.stats.skipped_small, 2);
        assert_eq!(report.reclaimable(), 0);
        cleanup(&root);
    }

    /// 组间、组内的顺序都要稳定，建议保留项按「最旧优先」。
    #[test]
    fn duplicate_order_and_keep_choice_are_stable() {
        let root = temp_root("order");
        // 两组：大字（3 份 300 字节 → 可回收 600）与小字（2 份 100 字节 → 可回收 100）。
        write(&root, "big/keep.bin", &payload(300, 7));
        write(&root, "big/old-copy.bin", &payload(300, 7));
        write(&root, "big/new-copy.bin", &payload(300, 7));
        write(&root, "small/a.bin", &payload(100, 3));
        write(&root, "small/b.bin", &payload(100, 3));

        // 用 probe 注入确定的修改时间：keep 必须是「最旧」的那份，而不是路径最小的。
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let probe = WithIdentity::new(StdProbe, |_: &Path| None);
        struct Timed {
            inner: WithIdentity<StdProbe>,
            base: SystemTime,
        }
        impl FileProbe for Timed {
            fn probe(&self, path: &Path) -> ProbeOutcome {
                match self.inner.probe(path) {
                    ProbeOutcome::File(mut file) => {
                        // 文件名里带 old 的最旧，new 的最新。
                        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
                        let age = if name.contains("new") {
                            30
                        } else if name.contains("old") {
                            10
                        } else if name == "keep.bin" {
                            20
                        } else if name == "b.bin" {
                            5
                        } else {
                            20
                        };
                        file.modified = Some(self.base + Duration::from_secs(age));
                        ProbeOutcome::File(file)
                    }
                    other => other,
                }
            }
        }
        let probe = Timed { inner: probe, base };

        let mut sink = RecordingSink::default();
        let options = ScanOptions {
            block: 16,
            buffer: 64,
            ..ScanOptions::default()
        };
        let report = scan_with_probe(&root, &options, &probe, &CancelToken::new(), &mut sink)
            .expect("扫描应当成功");

        assert_eq!(report.groups.len(), 2);
        let big = &report.groups[0];
        assert_eq!(big.size, 300, "可回收空间大的组排前面");
        assert_eq!(
            big.keep.path,
            root.join("big").join("old-copy.bin"),
            "建议保留的是修改时间最早的那份"
        );
        assert_eq!(
            big.duplicates
                .iter()
                .map(|file| file.path.file_name().unwrap().to_string_lossy().to_string())
                .collect::<Vec<_>>(),
            vec!["keep.bin".to_string(), "new-copy.bin".to_string()],
            "候选按路径排序"
        );
        // 小文件的修改时间更早，但可回收空间更小，排在后面。
        assert_eq!(report.groups[1].size, 100);
        assert_eq!(report.groups[1].keep.path, root.join("small").join("b.bin"));
        assert_eq!(report.reclaimable(), 600 + 100);
        assert_eq!(report.duplicate_files(), 3);

        // 再跑一遍必须一模一样。
        let again = scan_with_probe(&root, &options, &probe, &CancelToken::new(), &mut sink)
            .expect("扫描应当成功");
        assert_eq!(again, report);
        cleanup(&root);
    }

    /// 取消之后不再继续：一个字节都不读。
    #[test]
    fn cancelled_before_the_scan_does_no_work() {
        let root = temp_root("cancel-early");
        write(&root, "a.bin", &payload(64, 1));
        write(&root, "b.bin", &payload(64, 1));
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut sink = RecordingSink::default();
        let result = scan(&root, &ScanOptions::default(), &cancel, &mut sink);
        assert_eq!(result.unwrap_err(), PortError::Cancelled);
        assert!(sink.calls.is_empty(), "取消之后不该再上报进度");
        cleanup(&root);
    }

    /// 扫描途中取消：probe 触发取消后立刻停下，不再读文件内容。
    #[test]
    fn cancel_midway_stops_the_scan() {
        struct CancelAfter {
            token: CancelToken,
            left: AtomicU64,
        }
        impl FileProbe for CancelAfter {
            fn probe(&self, path: &Path) -> ProbeOutcome {
                let outcome = StdProbe.probe(path);
                if self.left.fetch_sub(1, Ordering::Relaxed) == 1 {
                    self.token.cancel();
                }
                outcome
            }
        }

        let root = temp_root("cancel-midway");
        for index in 0..8 {
            write(&root, &format!("f{index}.bin"), &payload(400, index as u8));
        }
        let token = CancelToken::new();
        let probe = CancelAfter {
            token: token.clone(),
            left: AtomicU64::new(3),
        };
        let mut sink = RecordingSink::default();
        let result = scan_with_probe(&root, &ScanOptions::default(), &probe, &token, &mut sink);
        assert_eq!(result.unwrap_err(), PortError::Cancelled);
        assert!(
            sink.calls.iter().all(|(_, total)| *total == 0),
            "取消发生在遍历阶段，不该进到读文件的阶段：{:?}",
            sink.calls
        );
        cleanup(&root);
    }

    /// 硬链接是同一份数据挂两个名字：不能当成一组可回收空间。
    #[cfg(unix)]
    #[test]
    fn hardlinks_are_counted_once() {
        let root = temp_root("hardlink");
        let original = write(&root, "original.bin", &payload(500, 9));
        let alias = root.join("alias.bin");
        std::fs::hard_link(&original, &alias).expect("建硬链接");
        let copy = write(&root, "copy.bin", &payload(500, 9));

        let (report, _) = run(&root, &ScanOptions::default());
        assert_eq!(report.stats.hardlink_aliases, 1, "第二条硬链接要算别名");
        assert_eq!(report.groups.len(), 1);
        let group = &report.groups[0];
        let files = std::iter::once(&group.keep)
            .chain(group.duplicates.iter())
            .map(|file| file.path.clone())
            .collect::<Vec<_>>();
        assert_eq!(files.len(), 2, "硬链接只留一条路径：{files:?}");
        assert!(files.contains(&copy), "真实副本必须在组里");
        assert!(
            files.contains(&original) || files.contains(&alias),
            "硬链接的两个名字只应出现一个：{files:?}"
        );
        cleanup(&root);
    }

    /// 平台层注入身份时，硬链接同样只算一次（Windows 走这条）。
    #[test]
    fn injected_identity_drops_hardlink_aliases() {
        struct SharedIdentity;
        impl FileProbe for SharedIdentity {
            fn probe(&self, path: &Path) -> ProbeOutcome {
                match StdProbe.probe(path) {
                    ProbeOutcome::File(mut file) => {
                        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
                        if name == "a.bin" || name == "b.bin" {
                            file.identity = Some(FileIdentity {
                                volume: 1,
                                index: 99,
                            });
                        }
                        ProbeOutcome::File(file)
                    }
                    other => other,
                }
            }
        }
        let root = temp_root("injected-identity");
        write(&root, "a.bin", &payload(200, 3));
        write(&root, "b.bin", &payload(200, 3));
        write(&root, "c.bin", &payload(200, 3));

        let mut sink = RecordingSink::default();
        let report = scan_with_probe(
            &root,
            &ScanOptions::default(),
            &SharedIdentity,
            &CancelToken::new(),
            &mut sink,
        )
        .expect("扫描应当成功");
        assert_eq!(report.stats.hardlink_aliases, 1);
        assert_eq!(report.groups.len(), 1);
        let shown = 1 + report.groups[0].duplicates.len();
        assert_eq!(shown, 2, "a/b 是同一份数据，只留一个");
        cleanup(&root);
    }

    /// 云占位符与不可读文件要跳过并计数，不能因为读不动就让整次扫描失败。
    #[test]
    fn cloud_and_unreadable_files_are_skipped_with_counts() {
        struct Mixed;
        impl FileProbe for Mixed {
            fn probe(&self, path: &Path) -> ProbeOutcome {
                match path.file_name().and_then(|name| name.to_str()) {
                    Some("cloud.bin") => ProbeOutcome::Skipped(SkipReason::CloudPlaceholder),
                    Some("broken.bin") => ProbeOutcome::Skipped(SkipReason::Unreadable),
                    _ => StdProbe.probe(path),
                }
            }
        }
        let root = temp_root("skip");
        write(&root, "cloud.bin", &payload(100, 1));
        write(&root, "broken.bin", &payload(100, 1));
        write(&root, "a.bin", &payload(100, 2));
        write(&root, "b.bin", &payload(100, 2));

        let mut sink = RecordingSink::default();
        let report = scan_with_probe(
            &root,
            &ScanOptions::default(),
            &Mixed,
            &CancelToken::new(),
            &mut sink,
        )
        .expect("跳过不是失败");
        assert_eq!(report.stats.skipped_cloud, 1);
        assert_eq!(report.stats.skipped_unreadable, 1);
        assert_eq!(report.stats.files, 2);
        assert_eq!(report.groups.len(), 1);
        cleanup(&root);
    }

    /// 扫描期间被改写 / 截短的文件不能按遍历阶段的旧 `len` 成组。
    #[test]
    fn files_that_changed_during_the_scan_are_skipped_and_counted() {
        /// 报出来的大小比实际大 10 字节，模拟「stat 之后文件被改短」。
        struct StaleLen;
        impl FileProbe for StaleLen {
            fn probe(&self, path: &Path) -> ProbeOutcome {
                match StdProbe.probe(path) {
                    ProbeOutcome::File(mut file) => {
                        file.len += 10;
                        ProbeOutcome::File(file)
                    }
                    other => other,
                }
            }
        }
        let root = temp_root("changed-during-scan");
        write(&root, "a.bin", &payload(200, 1));
        write(&root, "b.bin", &payload(200, 1));

        let mut sink = RecordingSink::default();
        let report = scan_with_probe(
            &root,
            &ScanOptions::default(),
            &StaleLen,
            &CancelToken::new(),
            &mut sink,
        )
        .expect("扫描应当成功");
        assert!(report.groups.is_empty(), "长度对不上就不能下结论：{:?}", report.groups);
        assert_eq!(report.stats.changed_during_scan, 2);
        assert_eq!(report.stats.full_hashed, 0, "对不上长度的不能算成算过全文");
        cleanup(&root);
    }

    /// 进度：读文件阶段要有确定的 `done / total`，且 `done` 单调。
    #[test]
    fn progress_reports_stage_totals() {
        let root = temp_root("progress");
        write(&root, "a.bin", &payload(300, 1));
        write(&root, "b.bin", &payload(300, 1));
        write(&root, "c.bin", &payload(300, 1));

        let options = ScanOptions {
            block: 16,
            buffer: 64,
            ..ScanOptions::default()
        };
        let (_, sink) = run(&root, &options);
        let staged: Vec<(u64, u64)> = sink
            .calls
            .iter()
            .copied()
            .filter(|(_, total)| *total > 0)
            .collect();
        assert!(!staged.is_empty(), "至少要有一次带总数的进度：{:?}", sink.calls);
        // 阶段之间 `done` 会从头计（头尾块一批、全文件一批），所以只在同一个 `total`
        // 之内要求单调；`done` 变小表示换阶段。
        let mut last_total = 0;
        let mut last_done = 0;
        for (done, total) in staged {
            assert!(done <= total, "进度不能超过总数：{done} / {total}");
            if total != last_total || done < last_done {
                last_total = total;
                last_done = 0;
            }
            assert!(done >= last_done, "同一阶段内进度必须单调：{done} 在 {last_done} 之后");
            last_done = done;
        }
    }

    /// 根不是目录时给出可读的错误，而不是 panic。
    #[test]
    fn root_that_is_not_a_folder_is_an_error() {
        let root = temp_root("not-a-folder");
        let file = write(&root, "file.txt", b"x");
        let mut sink = RecordingSink::default();
        let error = scan(&file, &ScanOptions::default(), &CancelToken::new(), &mut sink)
            .unwrap_err();
        assert!(matches!(error, PortError::Io(_)), "{error:?}");
        cleanup(&root);
    }

    /// 单线程与多线程扫描必须给出同一份报告（分组、顺序、统计都不变）。
    #[test]
    fn parallel_and_single_thread_scans_agree() {
        let root = temp_root("threads");
        // 大文件：头尾相同、中间不同，必须走完三个阶段；同内容的那份成组。
        let base = payload(20_000, 5);
        write(&root, "a/one.bin", &base);
        write(&root, "b/one-copy.bin", &base);
        let mut middle = base.clone();
        middle[10_000] ^= 0x55;
        write(&root, "c/middle.bin", &middle);
        // 小文件：不大于两块，直接全文哈希。
        write(&root, "small/a.bin", &payload(300, 2));
        write(&root, "small/b.bin", &payload(300, 2));
        write(&root, "small/c.bin", &payload(300, 9));

        let single = ScanOptions {
            block: 256,
            buffer: 512,
            threads: 1,
            ..ScanOptions::default()
        };
        let many = ScanOptions {
            block: 256,
            buffer: 512,
            threads: 4,
            ..ScanOptions::default()
        };
        let (left, _) = run(&root, &single);
        let (right, _) = run(&root, &many);
        assert_eq!(left.groups, right.groups);
        assert_eq!(left.stats, right.stats);
        cleanup(&root);
    }

    /// 硬链接身份只对同大小分组按需补，不给大小唯一的文件开句柄。
    #[test]
    fn identity_lookup_is_limited_to_same_size_groups() {
        struct LazyProbe {
            lookups: AtomicU64,
        }
        impl FileProbe for LazyProbe {
            fn probe(&self, path: &Path) -> ProbeOutcome {
                match StdProbe.probe(path) {
                    ProbeOutcome::File(mut file) => {
                        file.identity = None;
                        ProbeOutcome::File(file)
                    }
                    other => other,
                }
            }
            fn identity(&self, path: &Path) -> Option<FileIdentity> {
                self.lookups.fetch_add(1, Ordering::Relaxed);
                let index = if path.file_name().and_then(|name| name.to_str()) == Some("a.bin")
                {
                    1
                } else {
                    2
                };
                Some(FileIdentity {
                    volume: 1,
                    index,
                })
            }
        }
        let root = temp_root("lazy-identity");
        write(&root, "unique.bin", &payload(11, 1));
        write(&root, "unique2.bin", &payload(22, 2));
        write(&root, "a.bin", &payload(33, 3));
        write(&root, "b.bin", &payload(33, 3));

        let probe = LazyProbe {
            lookups: AtomicU64::new(0),
        };
        let mut sink = RecordingSink::default();
        let report = scan_with_probe(
            &root,
            &ScanOptions::default(),
            &probe,
            &CancelToken::new(),
            &mut sink,
        )
        .expect("扫描应当成功");
        assert_eq!(
            probe.lookups.load(Ordering::Relaxed),
            2,
            "只有同大小的 a/b 需要查身份"
        );
        assert_eq!(report.groups.len(), 1);
        assert_eq!(1 + report.groups[0].duplicates.len(), 2);
        cleanup(&root);
    }
}
