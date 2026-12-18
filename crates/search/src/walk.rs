//! 目录树搜索：迭代 DFS + 分批回调。
//!
//! 这是 M3 的**降级路径**（设计文档 §7.5 明确要求的那条）：没有卷句柄权限时靠遍历，
//! 慢 2–3 个数量级但可用。USN 索引接上之后，`Searcher` 换实现即可，`Query` 与 UI 不变。
//!
//! 三条硬约束：
//! - **不跟 reparse point**：目录联接 / 符号链接会让遍历成环，`C:\Users\xxx\Application Data`
//!   这类系统链接尤其容易踩；
//! - **单目录失败不中断**：权限不足、枚举途中被删都是常态，跳过继续；
//! - **不设结果上限**：用户要的是完整结果，截断等于悄悄丢数据。可停靠的是取消令牌
//!   （改输入、退出搜索、换目录），可收敛靠跳过 reparse point——不加这两条才会失控。
//!
//! ## 为什么要并行
//!
//! 冷缓存下遍历的成本几乎全是「每个目录一次随机 IO」：实测 D 盘（机械盘）约 1.3 ms/目录，
//! 十万个目录就是两分钟。这段时间 CPU 基本空转，串行只是把延迟一个个排队。默认仍走串行
//! （行为可预期、单测确定），由调用方用 [`SearchOptions::threads`] 开到多线程。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cabin_core::entry::{Entry, FileAttrs, FileTime};
use cabin_core::id::EntryId;
use cabin_core::ports::CancelToken;

use crate::query::{Candidate, Query};

/// 每多少个条目检查一次取消。查太勤拖慢遍历，太懒则"改一个字"要等上一轮跑完。
const CANCEL_CHECK_INTERVAL: usize = 64;

/// 搜索结果的可见性和批次大小。**没有结果 / 扫描上限**（见模块文档）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    pub include_hidden: bool,
    pub include_system: bool,
    /// 只返回文件。可见目录仍参与扫描，其下的文件仍可命中。
    pub files_only: bool,
    /// 每攒够多少条命中回调一次。只影响"多久刷一次 UI"，不影响结果完整性。
    pub batch_size: usize,
    /// 并行列数。`1` 走串行 DFS；大于 1 时由多个线程共享一个目录队列。
    ///
    /// 只并行**目录枚举**（IO 等待），查询打分与批次回调仍按原顺序合成：
    /// 命中顺序不再与磁盘顺序一致，调用方本来就该按分数 / 列排序。
    pub threads: usize,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            include_hidden: false,
            include_system: false,
            files_only: false,
            batch_size: 64,
            threads: 1,
        }
    }
}

/// 一次搜索的统计。UI 用它写状态栏。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchStats {
    /// 实际读到的条目数（含不匹配的、含目录）。
    pub scanned: usize,
    /// 命中数。
    pub matched: usize,
    /// 被取消令牌打断（改输入 / 退出搜索 / 换目录）。
    pub cancelled: bool,
}

/// 一条命中：分数 + 条目。
///
/// 分数不塞进 `Entry`——那是"这次查询"的状态，不是条目的属性；
/// 混进去会让图标缓存、选择模型这些与查询无关的东西都看得见它。
pub struct Hit {
    pub score: i32,
    pub entry: Entry,
}

impl std::fmt::Debug for Hit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hit")
            .field("score", &self.score)
            .field("name", &self.entry.name)
            .finish_non_exhaustive()
    }
}

/// 在 `root` 下递归搜索。
///
/// `on_batch` 每攒够 `options.batch_size` 条命中回调一次（最后不足一批也会回调），
/// 参数是「这批命中 + 目前为止扫描过的条目数」，让 UI 边搜边显示、边更新进度；
/// 回调在**调用线程**上跑，不跨线程（多线程遍历时由主线程合成批次后再回调）。
pub fn search_tree(
    root: &Path,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    search_walk(root, true, query, options, cancel, on_batch)
}

/// 只搜索 `root` 的直接子项。命中和批次语义与 [`search_tree`] 相同。
pub fn search_folder(
    root: &Path,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    search_walk(root, false, query, options, cancel, on_batch)
}

fn search_walk(
    root: &Path,
    recursive: bool,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    // 只有递归遍历有并行价值：单目录一次性枚举完就结束了。
    if recursive && options.threads > 1 {
        return walk_parallel(root, query, options, cancel, on_batch);
    }
    walk_serial(root, recursive, query, options, cancel, on_batch)
}

/// 一条线程的遍历状态：折叠串复用缓冲、命中缓冲与计数。
///
/// 折叠串的复用是必要的：整盘搜索要过十万到百万个名字，每项一次 `to_lowercase()`
/// 就是同样数量的堆分配，容量稳定后这里不再分配。
struct Scanner<'a> {
    query: &'a Query,
    options: &'a SearchOptions,
    folded: String,
    /// 还没交出去的命中。攒够 `batch_size` 由 `flush` 取走。
    hits: Vec<Hit>,
    scanned: usize,
    matched: usize,
    /// 递归范围下为真：把子目录交给调用方继续展开。
    collect_dirs: bool,
}

impl<'a> Scanner<'a> {
    fn new(query: &'a Query, options: &'a SearchOptions) -> Self {
        Self {
            query,
            options,
            folded: String::new(),
            hits: Vec::with_capacity(options.batch_size),
            scanned: 0,
            matched: 0,
            collect_dirs: true,
        }
    }

    /// 扫描 `dir` 的直接子项：子目录压进 `subdirs`，命中留在 [`Self::hits`]，
    /// 攒够 `batch_size` 就把缓冲交给 `flush`（附上当前扫描计数）。
    ///
    /// 返回 `false` 表示被取消令牌打断——子目录可能只收集到一部分，调用方应停下。
    fn scan(
        &mut self,
        dir: &Path,
        subdirs: &mut Vec<PathBuf>,
        cancel: &CancelToken,
        flush: &mut dyn FnMut(&mut Vec<Hit>, usize),
    ) -> bool {
        let options = self.options;
        // 非递归范围不收集子目录：省掉每个目录一次 `PathBuf` 分配。
        let collect_dirs = self.collect_dirs;
        let Ok(items) = std::fs::read_dir(dir) else {
            // 权限不足 / 枚举途中被删：跳过这棵子树。
            return true;
        };
        // 大多数目录没有命中，等真正构造结果再共享父目录 ID。
        let mut parent = None;

        for (index, item) in items.enumerate() {
            // 按枚举项检查，隐藏项或读取失败也不能拖延取消。
            if index.is_multiple_of(CANCEL_CHECK_INTERVAL) && cancel.is_cancelled() {
                return false;
            }
            let Ok(item) = item else {
                continue;
            };
            let Ok(meta) = item.metadata() else {
                continue;
            };
            let attrs = FileAttrs(metadata_attributes(&meta));
            if !attrs.is_visible(options.include_hidden, options.include_system) {
                // 隐藏 / 系统项连同它的子树一起跳过：设置里没打开"显示"就不该被搜到。
                continue;
            }

            self.scanned += 1;

            let is_dir = attrs.contains(FileAttrs::DIRECTORY);
            if is_dir && !attrs.contains(FileAttrs::REPARSE_POINT) && collect_dirs {
                subdirs.push(item.path());
            }
            if is_dir && options.files_only {
                continue;
            }
            let Ok(name) = item.file_name().into_string() else {
                // 查询表达式使用 UTF-8。遇到无法显示的目录名时，仍可以搜索其中的文件。
                continue;
            };
            // 普通文件名多是 ASCII，按字节折叠即可，非 ASCII 仍保留原来的 Unicode 语义。
            self.folded.clear();
            if name.is_ascii() {
                self.folded.push_str(&name);
                self.folded.make_ascii_lowercase();
            } else {
                self.folded.extend(name.chars().flat_map(char::to_lowercase));
            }
            let path = self.query.needs_path().then(|| item.path());
            let path_text = path.as_deref().map(Path::to_string_lossy);
            let modified_time = || meta.modified().ok().map(FileTime::from_system_time);
            let modified = self.query.needs_modified().then(modified_time);
            // `empty:` 才读目录：目录的空判定只能现场枚举，别为普通查询多付一次 IO。
            let empty_dir = if self.query.needs_empty_dir() && is_dir {
                empty_directory(&item.path())
            } else {
                None
            };
            let candidate = Candidate {
                name: &name,
                folded_name: &self.folded,
                is_dir,
                path: path_text.as_deref(),
                // 目录没有"大小"语义（原生也不做递归合计），带 `size:` 时按未知处理。
                size: (self.query.needs_size() && !is_dir).then_some(meta.len()),
                modified: modified.flatten(),
                empty_dir,
            };
            let Some(score) = self.query.score_candidate(&candidate) else {
                continue;
            };
            let path = path.unwrap_or_else(|| item.path());
            let entry = Entry::new(
                EntryId::from_path(Arc::from(path.as_path())),
                name,
                Arc::clone(parent.get_or_insert_with(|| {
                    Arc::new(EntryId::from_path(Arc::from(dir)))
                })),
                attrs,
            )
            .with_size(if is_dir { 0 } else { meta.len() })
            .with_mtime(
                modified
                    .unwrap_or_else(modified_time)
                    .unwrap_or(FileTime::ZERO),
            )
            .with_ctime(
                meta.created()
                    .map(FileTime::from_system_time)
                    .unwrap_or(FileTime::ZERO),
            )
            // 访问日期：搜索结果的「访问日期」列与列头排序都读这个值。以前不填，
            // 全盘搜索里那一列恒为空、排序等于没有。
            .with_atime(
                meta.accessed()
                    .map(FileTime::from_system_time)
                    .unwrap_or(FileTime::ZERO),
            );
            self.matched += 1;
            self.hits.push(Hit { score, entry });
            if self.hits.len() >= options.batch_size {
                flush(&mut self.hits, self.scanned);
            }
        }
        true
    }
}

/// 串行遍历：显式栈深度优先，顺序与磁盘顺序一致。
fn walk_serial(
    root: &Path,
    recursive: bool,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    // 显式栈：目录层级可能很深，递归会吃线程栈。深度优先，顺序与磁盘顺序一致。
    // 不记深度：反正不跟 reparse point，环走不出来；目录链再深也只是栈上多几项。
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut scanner = Scanner::new(query, options);
    scanner.collect_dirs = recursive;
    let mut cancelled = false;

    while let Some(dir) = stack.pop() {
        if cancel.is_cancelled() {
            cancelled = true;
            break;
        }
        if !scanner.scan(&dir, &mut stack, cancel, &mut |hits, scanned| {
            on_batch(std::mem::take(hits), scanned);
            hits.reserve(options.batch_size);
        }) {
            cancelled = true;
            break;
        }
    }

    if !scanner.hits.is_empty() {
        on_batch(std::mem::take(&mut scanner.hits), scanner.scanned);
    }
    SearchStats {
        scanned: scanner.scanned,
        matched: scanner.matched,
        cancelled,
    }
}

/// 多线程遍历：所有线程共享一个待扫目录队列，命中通过通道交回本线程合成批次。
///
/// 终止条件与 `jwalk` 那类实现一致：队列空且没有线程正在枚举目录。取消令牌在这里
/// 是「尽快停」而不是「立刻停」——已经排在队列里的目录不再展开，正在枚举的那一个
/// 会走完当前页。
fn walk_parallel(
    root: &Path,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Condvar, Mutex};

    struct Work {
        queue: Mutex<Vec<PathBuf>>,
        wake: Condvar,
        /// 正在枚举目录的线程数。为 0 且队列为空时，整轮遍历结束。
        busy: AtomicUsize,
        /// 已扫描条目数。计数走共享原子量而不是消息：进度必须单调，
        /// 而且「这个目录一条都没命中」时也不该为它发一条空消息。
        scanned: AtomicUsize,
        stop: AtomicBool,
    }

    let work = Work {
        queue: Mutex::new(vec![root.to_path_buf()]),
        wake: Condvar::new(),
        busy: AtomicUsize::new(0),
        scanned: AtomicUsize::new(0),
        stop: AtomicBool::new(false),
    };

    std::thread::scope(|scope| {
        // 通道建在线程作用域里：线程退出后最后一个 `Sender` 随之丢弃，
        // 主线程的 `recv` 才会拿到 `Disconnected` 结束本轮。
        let (sender, deliveries) = std::sync::mpsc::channel::<Vec<Hit>>();
        // `threads` 是公开字段，外部传个很大的数不能真的去 spawn 那么多线程；
        // 32 已经远超磁盘 / CPU 的并行收益（与 dedupe 的上限同量级）。
        for _ in 0..options.threads.clamp(1, 32) {
            let work = &work;
            let sender = sender.clone();
            scope.spawn(move || {
                let mut scanner = Scanner::new(query, options);
                let mut children: Vec<PathBuf> = Vec::new();
                // 已经计入共享计数器的条目数：扫描计数按目录增量上报。
                let mut reported = 0usize;
                loop {
                    let dir = {
                        let mut queue = work.queue.lock().expect("目录队列");
                        loop {
                            if work.stop.load(Ordering::Acquire) || cancel.is_cancelled() {
                                work.stop.store(true, Ordering::Release);
                                work.wake.notify_all();
                                return;
                            }
                            if let Some(dir) = queue.pop() {
                                work.busy.fetch_add(1, Ordering::Release);
                                break dir;
                            }
                            if work.busy.load(Ordering::Acquire) == 0 {
                                // 队列空且没人正在枚举：不会再有新目录了。
                                work.wake.notify_all();
                                return;
                            }
                            queue = work.wake.wait(queue).expect("目录队列");
                        }
                    };

                    children.clear();
                    let completed = scanner.scan(&dir, &mut children, cancel, &mut |hits, _| {
                        let _ = sender.send(std::mem::take(hits));
                        hits.reserve(options.batch_size);
                    });
                    if !completed {
                        work.stop.store(true, Ordering::Release);
                    }
                    // 目录扫完就把零星命中送走：否则稀疏命中要等到线程退出才显示。
                    if !scanner.hits.is_empty() {
                        let _ = sender.send(std::mem::take(&mut scanner.hits));
                    }
                    let delta = scanner.scanned - reported;
                    if delta > 0 {
                        reported = scanner.scanned;
                        work.scanned.fetch_add(delta, Ordering::Relaxed);
                    }
                    if !children.is_empty() {
                        let mut queue = work.queue.lock().expect("目录队列");
                        queue.append(&mut children);
                        work.wake.notify_all();
                    }

                    let queue = work.queue.lock().expect("目录队列");
                    work.busy.fetch_sub(1, Ordering::Release);
                    if work.busy.load(Ordering::Acquire) == 0 && queue.is_empty() {
                        // 自己是最后一个持有工作的人：叫醒在空队列上等待的同伴。
                        work.wake.notify_all();
                    }
                }
            });
        }
        drop(sender);

        // 主线程只做合成：这里才是调用方的 `on_batch`，契约不变。
        let mut batch: Vec<Hit> = Vec::with_capacity(options.batch_size);
        let mut matched = 0usize;
        let mut cancelled = false;
        loop {
            // 取消在这里先看一眼：线程可能已经全部退出（`Disconnected`），
            // 只靠超时分支会漏掉「还没开跑就被取消」这一轮。
            if cancel.is_cancelled() && !cancelled {
                cancelled = true;
                work.stop.store(true, Ordering::Release);
                work.wake.notify_all();
            }
            match deliveries.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(hits) => {
                    matched += hits.len();
                    batch.extend(hits);
                    if batch.len() >= options.batch_size && !cancelled {
                        let scanned = work.scanned.load(Ordering::Relaxed);
                        on_batch(std::mem::take(&mut batch), scanned);
                        batch = Vec::with_capacity(options.batch_size);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let scanned = work.scanned.load(Ordering::Relaxed);
        if !batch.is_empty() {
            // 与串行路径一致：取消之后收到的命中照样交出去，是否采用由调用方按令牌决定。
            on_batch(batch, scanned);
        }
        SearchStats {
            scanned,
            matched,
            cancelled,
        }
    })
}

/// 单个条目在给定查询下的分数。与遍历 / 索引走**同一套** `Query` 语义。
///
/// 「在结果中再搜索」用它过滤已有的命中：UI 手里是 `Arc<Entry>`（`Entry` 不能克隆），
/// 不能重新构造 `Hit`，所以把打分单独抽出来。
pub fn score_entry(query: &Query, entry: &Entry) -> Option<i32> {
    let name = entry.name();
    let folded = name.to_lowercase();
    let path_text = query.needs_path().then(|| {
        entry
            .parent
            .as_path()
            .map(|parent| parent.join(name).to_string_lossy().into_owned())
            .unwrap_or_else(|| name.to_string())
    });
    // 与遍历路径一致：只有 `empty:` 而且要判目录时才读目录。
    let empty_dir = if query.needs_empty_dir() && entry.is_dir {
        entry
            .parent
            .as_path()
            .and_then(|parent| empty_directory(&parent.join(name)))
    } else {
        None
    };
    let candidate = Candidate {
        name,
        folded_name: &folded,
        is_dir: entry.is_dir,
        path: path_text.as_deref(),
        // 目录没有"大小"语义，与遍历路径保持一致。
        size: (!entry.is_dir).then_some(entry.size),
        // `FileTime::ZERO` 表示"没拿到时间"（虚拟位置 / 索引缺列），不能当成 1601 年。
        modified: (entry.mtime != FileTime::ZERO).then_some(entry.mtime),
        empty_dir,
    };
    query.score_candidate(&candidate)
}

/// 目录里是否一个条目都没有。读不了返回 `None`：`empty:` 只在能确定时才命中。
fn empty_directory(path: &Path) -> Option<bool> {
    let mut entries = std::fs::read_dir(path).ok()?;
    Some(entries.next().is_none())
}

/// 在已有命中里再过滤一遍（「在结果中再搜索」）。
///
/// 用同一个 [`Query`] 打分，语义与整轮搜索一致；**不重新扫盘**，所以很快。
/// 返回的 `Hit` 分数是新查询算出来的，顺序保持传入顺序——要不要按分数重排由调用方决定
/// （UI 在"相关性"模式下会排，用户点过列头则保持列顺序）。
pub fn refine_hits(query: &Query, hits: Vec<Hit>) -> Vec<Hit> {
    let mut refined = Vec::with_capacity(hits.len());
    for mut hit in hits {
        if let Some(score) = score_entry(query, &hit.entry) {
            hit.score = score;
            refined.push(hit);
        }
    }
    refined
}

/// 在多个根目录下搜索（「全盘」= 所有本地盘根）。
///
/// 统计是**跨根累加**的：用户关心的是"这次搜索一共扫了多少、命中多少"，不是每个盘各一份。
/// 取消在根与根之间也会检查：一个盘搜完、下一个盘还没开始时就该停。
pub fn search_roots(
    roots: &[PathBuf],
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    let mut total = SearchStats::default();
    for root in roots {
        if cancel.is_cancelled() {
            total.cancelled = true;
            break;
        }
        let base = total.scanned;
        let stats = search_tree(root, query, options, cancel, &mut |hits, scanned| {
            on_batch(hits, base + scanned);
        });
        total.scanned += stats.scanned;
        total.matched += stats.matched;
        if stats.cancelled {
            total.cancelled = true;
            break;
        }
    }
    total
}

#[cfg(windows)]
fn metadata_attributes(meta: &std::fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes()
}

#[cfg(not(windows))]
fn metadata_attributes(meta: &std::fs::Metadata) -> u32 {
    if meta.is_dir() {
        FileAttrs::DIRECTORY.0
    } else if meta.file_type().is_symlink() {
        FileAttrs::REPARSE_POINT.0
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    /// 建一棵临时树：`a.txt` / `b.md` / `sub/c.txt` / `sub/deep/d.txt`。
    fn fixture(tag: &str) -> PathBuf {
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cabin-search-{tag}-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub").join("deep")).expect("建临时目录");
        std::fs::write(root.join("a.txt"), b"a").expect("写文件");
        std::fs::write(root.join("b.md"), b"b").expect("写文件");
        std::fs::write(root.join("sub").join("c.txt"), b"c").expect("写文件");
        std::fs::write(root.join("sub").join("deep").join("d.txt"), b"d").expect("写文件");
        root
    }

    fn names(hits: &[Hit]) -> Vec<String> {
        let mut names: Vec<String> = hits.iter().map(|hit| hit.entry.name.to_string()).collect();
        names.sort();
        names
    }

    fn run(root: &Path, query: &str, options: SearchOptions) -> (Vec<Hit>, SearchStats) {
        let query = Query::parse(query).expect("有效查询");
        let mut hits = Vec::new();
        let info = search_tree(root, &query, &options, &CancelToken::new(), &mut |batch, _| {
            hits.extend(batch);
        });
        (hits, info)
    }

    fn with_threads(threads: usize) -> SearchOptions {
        SearchOptions {
            threads,
            ..SearchOptions::default()
        }
    }

    /// 命中要带访问时间：搜索结果的「访问日期」列与按访问日期排序都读它。
    ///
    /// 断言与同一路径的 `metadata().accessed()` 一致，而不是「非零」——`noatime` 挂载卷、
    /// 或 Windows 关闭最后访问时间更新的机器上该值可能为零，非零断言会假失败。
    #[test]
    fn hits_carry_the_access_time_from_metadata() {
        let root = fixture("atime");
        let (hits, _) = run(&root, "txt", SearchOptions::default());
        assert!(!hits.is_empty());
        for hit in &hits {
            let path = hit.entry.id.as_path().expect("遍历命中总带本地路径");
            let expected = std::fs::metadata(path)
                .ok()
                .and_then(|meta| meta.accessed().ok())
                .map(FileTime::from_system_time)
                .unwrap_or(FileTime::ZERO);
            assert_eq!(
                hit.entry.atime, expected,
                "命中的访问时间应与目录项元数据一致：搜索结果的访问日期列读的就是这个值"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `empty:` 走真实遍历：空文件看大小，空目录现场读目录。
    #[test]
    fn empty_filter_matches_empty_files_and_directories() {
        let root = fixture("empty");
        std::fs::write(root.join("zero.txt"), b"").expect("写空文件");
        std::fs::create_dir_all(root.join("blank")).expect("建空目录");

        let (hits, _) = run(&root, "empty:", SearchOptions::default());
        assert_eq!(names(&hits), vec!["blank", "zero.txt"]);

        let (hits, _) = run(&root, "!empty:", SearchOptions::default());
        assert!(
            hits.iter().all(|hit| {
                let name = hit.entry.name.as_ref();
                name != "blank" && name != "zero.txt"
            }),
            "!empty: 应当排除空文件与空目录"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 多线程只允许改变命中的到达顺序，不能改变结果集与统计。
    #[test]
    fn parallel_walk_matches_the_serial_walk() {
        let root = fixture("parallel");
        for level in 0..8 {
            let dir = root.join("sub").join(format!("level{level}"));
            std::fs::create_dir_all(&dir).expect("建目录");
            for index in 0..12 {
                std::fs::write(dir.join(format!("note{index}.md")), b"x").expect("写文件");
            }
        }

        let (serial, serial_stats) = run(&root, "md", with_threads(1));
        let (parallel, parallel_stats) = run(&root, "md", with_threads(4));

        assert_eq!(names(&serial), names(&parallel), "两条路径的结果集必须一致");
        assert_eq!(serial_stats.scanned, parallel_stats.scanned);
        assert_eq!(serial_stats.matched, parallel_stats.matched);
        assert!(!parallel_stats.cancelled);
        assert_eq!(parallel.len(), 97, "8 个目录 × 12 个文件，加上 fixture 里的 b.md");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `threads` 是调用方可控的公开字段，过大时夹到上限而不是真开那么多线程。
    #[test]
    fn parallel_walk_caps_absurd_thread_counts() {
        let root = fixture("parallel-cap");
        let query = Query::parse("md").expect("有效查询");
        let mut hits = Vec::new();
        let stats = search_tree(
            &root,
            &query,
            &with_threads(usize::MAX),
            &CancelToken::new(),
            &mut |batch, _| hits.extend(batch),
        );
        assert!(!stats.cancelled);
        assert!(!hits.is_empty(), "夹到上限后仍应正常完成搜索");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parallel_walk_reports_cancellation_before_it_starts() {
        let root = fixture("parallel-cancel");
        let query = Query::parse("txt").expect("有效查询");
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut hits = Vec::new();
        let stats = search_tree(&root, &query, &with_threads(4), &cancel, &mut |batch, _| {
            hits.extend(batch);
        });
        assert!(stats.cancelled, "开跑前就取消必须如实回报");
        assert_eq!(stats.matched, 0);
        assert!(hits.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 并行模式下批次仍按 `batch_size` 合成，且不会丢命中。
    #[test]
    fn parallel_batches_are_coalesced_on_the_calling_thread() {
        let root = fixture("parallel-batch");
        for index in 0..40 {
            std::fs::write(root.join(format!("p{index:02}.md")), b"x").expect("写文件");
        }
        let query = Query::parse("md").expect("有效查询");
        let options = SearchOptions {
            threads: 3,
            batch_size: 4,
            ..SearchOptions::default()
        };
        let mut total = 0;
        let mut scanned = 0;
        let stats = search_tree(&root, &query, &options, &CancelToken::new(), &mut |batch, at| {
            assert!(!batch.is_empty(), "空批次浪费一次 UI 刷新");
            assert!(at >= scanned, "扫描计数必须单调");
            scanned = at;
            total += batch.len();
        });
        assert_eq!(total, stats.matched);
        assert_eq!(stats.matched, 41, "40 个 + fixture 的 b.md");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_matches_in_nested_directories() {
        let root = fixture("nested");
        let (hits, stats) = run(&root, "txt", SearchOptions::default());

        assert_eq!(names(&hits), vec!["a.txt", "c.txt", "d.txt"]);
        assert_eq!(stats.matched, 3);
        assert!(!stats.cancelled);
        // 根目录的 2 个文件 + sub + sub 下 1 个 + deep + deep 下 1 个
        assert_eq!(stats.scanned, 6, "扫描数应含目录与不匹配项");

        for hit in &hits {
            let path = hit.entry.id.as_path().expect("搜索结果都是本地路径");
            assert!(path.starts_with(&root), "{path:?} 不在根目录下");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wildcard_query_matches_the_whole_name() {
        let root = fixture("wildcard");
        let (hits, _) = run(&root, "*.md", SearchOptions::default());
        assert_eq!(names(&hits), vec!["b.md"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn batches_are_streamed() {
        let root = fixture("batch");
        let query = Query::parse("txt").expect("有效查询");
        let options = SearchOptions {
            batch_size: 1,
            ..SearchOptions::default()
        };
        let mut batches = 0usize;
        let mut hits = Vec::new();
        search_tree(&root, &query, &options, &CancelToken::new(), &mut |batch, _| {
            batches += 1;
            hits.extend(batch);
        });
        assert_eq!(batches, 3, "batch_size=1 时应当分三批回调");
        assert_eq!(hits.len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn every_match_is_returned_without_a_cap() {
        // 600 个文件全部命中：搜索不设结果上限（这里曾经在 500 条处截断）。
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cabin-search-uncapped-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("建临时目录");
        for index in 0..600 {
            std::fs::write(root.join(format!("f{index:03}.txt")), b"x").expect("写文件");
        }

        let (hits, stats) = run(&root, "txt", SearchOptions::default());
        assert_eq!(hits.len(), 600, "所有命中都要回来");
        assert_eq!(stats.matched, 600);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deep_directory_chains_are_searched_to_the_bottom() {
        // 40 层嵌套（超过曾经的 32 层深度上限）也要一路搜到最底下。
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cabin-search-deep-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut leaf = root.clone();
        for level in 0..40 {
            leaf = leaf.join(format!("l{level}"));
        }
        std::fs::create_dir_all(&leaf).expect("建深层目录");
        std::fs::write(leaf.join("bottom.txt"), b"x").expect("写文件");

        let (hits, _) = run(&root, "bottom", SearchOptions::default());
        assert_eq!(names(&hits), vec!["bottom.txt"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn multi_root_search_aggregates_stats_and_hits() {
        let first = fixture("roots-a");
        let second = fixture("roots-b");
        let query = Query::parse("txt").expect("有效查询");
        let mut hits = Vec::new();
        let stats = search_roots(
            &[first.clone(), second.clone()],
            &query,
            &SearchOptions::default(),
            &CancelToken::new(),
            &mut |batch, _| hits.extend(batch),
        );
        assert_eq!(stats.matched, 6, "两棵树的命中要合并统计");
        assert_eq!(hits.len(), 6);
        assert_eq!(stats.scanned, 12, "扫描数同样是跨根累加");
        assert!(!stats.cancelled);
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn multi_root_search_checks_cancellation_between_roots() {
        let first = fixture("roots-cancel-a");
        let second = fixture("roots-cancel-b");
        let query = Query::parse("txt").expect("有效查询");
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut hits = Vec::new();
        let stats = search_roots(
            &[first.clone(), second.clone()],
            &query,
            &SearchOptions::default(),
            &cancel,
            &mut |batch, _| hits.extend(batch),
        );
        assert!(stats.cancelled);
        assert_eq!(stats.matched, 0);
        assert!(hits.is_empty());
        let _ = std::fs::remove_dir_all(&first);
        let _ = std::fs::remove_dir_all(&second);
    }

    #[test]
    fn cancelling_before_the_walk_yields_nothing() {
        let root = fixture("cancel");
        let query = Query::parse("txt").expect("有效查询");
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut hits = Vec::new();
        let stats = search_tree(
            &root,
            &query,
            &SearchOptions::default(),
            &cancel,
            &mut |batch, _| hits.extend(batch),
        );
        assert!(stats.cancelled);
        assert_eq!(stats.matched, 0);
        assert!(hits.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn directories_are_results_but_the_root_is_not() {
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "cabin-search-root-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("txt-docs")).expect("建临时目录");

        let (hits, _) = run(&root, "txt", SearchOptions::default());
        assert_eq!(names(&hits), vec!["txt-docs"], "目录本身可以命中");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn files_only_still_finds_files_inside_matching_directories() {
        let root = fixture("files-only");
        let nested = root.join("sub").join("md-notes");
        std::fs::create_dir(&nested).expect("建名称能命中的子目录");
        std::fs::write(nested.join("Setup.MD"), b"setup").expect("写文件");
        let options = SearchOptions {
            files_only: true,
            ..SearchOptions::default()
        };

        let (hits, stats) = run(&root, "md", options);

        assert_eq!(names(&hits), vec!["Setup.MD", "b.md"]);
        assert_eq!(stats.scanned, 8, "目录仍然计入扫描项");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn folder_scope_searches_direct_children_only() {
        let root = fixture("direct-children");
        std::fs::write(root.join("sub").join("nested.md"), b"nested").expect("写文件");
        let query = Query::parse("md").expect("有效查询");
        let options = SearchOptions {
            files_only: true,
            ..SearchOptions::default()
        };
        let mut hits = Vec::new();
        let stats = search_folder(&root, &query, &options, &CancelToken::new(), &mut |batch, _| {
            hits.extend(batch);
        });

        assert_eq!(names(&hits), vec!["b.md"]);
        assert_eq!(stats.matched, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 「在结果中再搜索」：同一个查询语义，作用在已有的命中上，不重新扫盘。
    #[test]
    fn refine_narrows_existing_hits() {
        let root = fixture("refine");
        let (hits, _) = run(&root, "txt", SearchOptions::default());
        assert_eq!(hits.len(), 3, "a.txt / c.txt / d.txt");

        // 只按名字收窄。
        let narrowed = refine_hits(&Query::parse("d").expect("有效查询"), hits);
        assert_eq!(names(&narrowed), vec!["d.txt"]);

        // `path:` 用的路径串由父目录 + 名称现拼，搜索层不需要重新枚举。
        let (hits, _) = run(&root, "txt", SearchOptions::default());
        let narrowed = refine_hits(&Query::parse("path:sub").expect("有效查询"), hits);
        assert_eq!(names(&narrowed), vec!["c.txt", "d.txt"]);

        // 没有命中就返回空，不是"忽略条件"。
        let (hits, _) = run(&root, "txt", SearchOptions::default());
        let narrowed = refine_hits(&Query::parse("ext:pdf").expect("有效查询"), hits);
        assert!(narrowed.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
