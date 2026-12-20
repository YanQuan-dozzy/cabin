//! 索引宿主：一条后台线程持有整卷索引，UI 只发查询、收批次。
//!
//! 为什么要有宿主线程：
//! - FSCTL / MFT 枚举不能落在 UI 线程上（一次全盘建索引可能几秒到几十秒）；
//! - 索引要跨搜索复用，不能每敲一个字就重建；
//! - 多窗口共用一份索引，避免每个窗口各扫一遍磁盘。
//!
//! 建索引的优先级：
//! 1. **提权**时先试磁盘快照（`%LOCALAPPDATA%\Cabin\index\`），校验卷序列号与 USN 日志 id，
//!    再用 `FSCTL_READ_USN_JOURNAL` 从上次游标回放，增量补齐；
//! 2. 提权时用 MFT 全量重建（最快，且能拿到全部名字）；
//! 3. 普通权限用目录扫描（[`crate::volume::build_from_scan`]），不需要提权但慢一些。
//!
//! 都用不了（非 NTFS / 卷不可读）时，这个根退回 `cabin-search` 的目录遍历。
//!
//! 两个入口：
//! - [`IndexHost::search_ready`]：只查内存里已经可信的索引，没有就这一轮走遍历；
//! - [`IndexHost::warm`]：后台补建，供下一轮使用。
//!
//! 搜索框只用这两个：输入时不能等整盘扫描，先出结果，再把索引补齐。
//! 「先建再查」那条路（`Mode::Build`）只留给单测：生产路径要是也走它，
//! 用户敲第一个字就会卡在一次整卷扫描上。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Instant, SystemTime};

use cabin_core::ports::CancelToken;
use cabin_core::search_index::{IndexProblem, IndexStatus, VolumeIndexState};
use cabin_search::{search_index, search_index_in, search_tree, Hit, Query, SearchOptions, SearchStats};

use crate::index::VolumeIndex;
use crate::usn;
use crate::volume::{build_from_mft, PendingScan};

/// 全盘搜索的进度节拍：每索引这么多行才回一条，避免每个目录都发一次消息。
const PROGRESS_ROWS: usize = 20_000;

/// 建索引心跳超时：`building` 为真但这么久没有任何扫描进展，就认为索引线程卡住了。
///
/// 目录扫描每个目录、MFT 枚举每页、USN 回放每页都会刷新心跳，正常的整卷扫描不会
/// 出现这么长的空窗。3 分钟是保守值：宁可晚一点摘掉「正在建索引」，也不误伤
/// 真正在慢慢扫的盘（具体判据还要实机采样，先给一个不会误触的下限）。
const BUILD_HEARTBEAT_TIMEOUT_MS: u64 = 3 * 60 * 1000;

/// 相对进程启动的单调毫秒数，只用来比较心跳的新旧。从 1 起算，`0` 留给「没有心跳」。
fn now_millis() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// 心跳是否还在阈值内（有记录且 `now - beat < 超时`）。
fn heartbeat_fresh(beat_ms: u64, now_ms: u64) -> bool {
    beat_ms != 0 && now_ms.saturating_sub(beat_ms) < BUILD_HEARTBEAT_TIMEOUT_MS
}

/// 后台补建索引的内存预算。列存约占「行数 × 100 字节」，多盘一起建很容易吃掉半个 G；
/// 超出预算的卷只用遍历，等用户下次全盘搜索时再试。
const WARM_HEAP_BUDGET: usize = 512 * 1024 * 1024;

/// 一次索引搜索的事件流。
pub struct IndexSearch {
    pub events: Receiver<Event>,
}

impl std::fmt::Debug for IndexSearch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IndexSearch")
            .finish_non_exhaustive()
    }
}

/// 后台线程回给 UI 的事件。
#[derive(Debug)]
pub enum Event {
    /// 正在建索引。`indexed` 是已经追加的行数（0 表示刚开始）。
    Indexing { root: PathBuf, indexed: usize },
    /// 一批命中。`scanned` 是跨根累计的扫描行数。
    Batch { hits: Vec<Hit>, scanned: usize },
    /// 本轮结束。
    Done {
        stats: SearchStats,
        /// 命中的卷数（走索引的根）。
        indexed: usize,
    },
}

/// 一轮搜索要不要顺手把索引建出来。
///
/// `Build` 是「先建再查」：首轮可能等整卷扫描，语义最完整（单测与旧调用方用）。
/// `Ready` 是「只查内存里已经可信的索引」：查不了就这一轮退回遍历，把建索引留给
/// [`IndexHost::warm`]。搜索框用 `Ready`——用户敲字时不能等一次整盘扫描。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// 先建再查。只给单测用：生产路径不允许在用户输入时等整卷扫描。
    #[cfg(test)]
    Build,
    Ready,
}

/// 一轮搜索要的全部输入：根、目录范围、查询、预算、取消令牌、事件出口与模式。
///
/// 收成一个结构体，[`Worker::serve`] 就只需要一个参数：这些字段本来就是同一件事的
/// 七个面，摊在签名里既难读，也会一路顶着 clippy 的参数上限。
struct SearchJob {
    roots: Vec<PathBuf>,
    /// 目录范围：只返回这个目录下的行。`None` 表示整卷。
    ///
    /// 索引回答不了这个范围（目录不在索引里 / 位于被排除的目录下）时，工作线程
    /// 自己退回遍历这个目录——两条路都在同一条线程上，UI 不会看到半截拼接。
    scope: Option<PathBuf>,
    query: Query,
    options: SearchOptions,
    cancel: CancelToken,
    sink: Sender<Event>,
    mode: Mode,
}

enum Request {
    Search(SearchJob),
    /// 唤醒后台补建索引：不查、不回事件。
    ///
    /// 具体建哪些卷、要不要先撤掉旧结论，都在 [`WarmGate`] 的任务表里；请求本身
    /// 只负责把工作线程叫起来。这样「正在建时又来了新的补建 / 重建」不会丢。
    Warm,
}

/// 一条后台补建任务：卷根，以及是否由用户明确要求重建（先撤掉判死结论与旧索引）。
#[derive(Clone, Debug, PartialEq, Eq)]
struct WarmTask {
    root: PathBuf,
    rebuild: bool,
}

/// 后台补建的一把闸：取消令牌、状态标记与待建任务放在同一个锁里。
///
/// - `token`：取消本轮扫描。搜索发查询前会取消它让补建**让路**（`yield`），
///   扫描进度留在 `PendingScan`，搜索结束后自动续建；用户点「取消重建」取消后不再自动续建。
/// - `queued`：通道里已经排了一条 [`Request::Warm`]，避免重复唤醒。
/// - `pending`：还有补建工作（排队 / 正在跑 / 被让路待续建）。UI 用它续接状态刷新。
/// - `halted`：用户明确取消过（取消重建 / 旧接口 `cancel_warm`），不自动续建，
///   等下一次 `warm` / `rebuild` 再恢复。
/// - `tasks`：还没处理完的卷。被让路或新请求打断时当前卷放回队首，不会像旧实现
///   那样随 `break` 一起丢掉——这正是「所有磁盘搜完索引还是尚未建立」的根因。
#[derive(Clone)]
struct WarmGate {
    token: CancelToken,
    queued: bool,
    pending: bool,
    halted: bool,
    tasks: Vec<WarmTask>,
}

impl WarmGate {
    pub(super) fn new() -> Self {
        Self {
            token: CancelToken::new(),
            queued: false,
            pending: false,
            halted: false,
            tasks: Vec::new(),
        }
    }

    /// 让当前扫描让路（搜索要发查询）。不改变 `pending` / `tasks`，搜索完自动续建。
    pub(super) fn cancel(&self) {
        self.token.cancel();
    }

    #[cfg(test)]
    pub(super) fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// 加一条任务；同一块卷已经在表里时只升级「是否重建」，不重复排。
    pub(super) fn push_task(&mut self, root: PathBuf, rebuild: bool) {
        let key = volume_key(&root);
        if let Some(task) = self
            .tasks
            .iter_mut()
            .find(|task| volume_key(&task.root) == key)
        {
            task.rebuild |= rebuild;
        } else {
            self.tasks.push(WarmTask { root, rebuild });
        }
    }

    pub(super) fn take_task(&mut self) -> Option<WarmTask> {
        (!self.tasks.is_empty()).then(|| self.tasks.remove(0))
    }

    /// 把没做完的任务放回队首（同卷已在表里则不重复插）。
    pub(super) fn requeue_front(&mut self, root: PathBuf) {
        let key = volume_key(&root);
        if !self.tasks.iter().any(|task| volume_key(&task.root) == key) {
            self.tasks.insert(0, WarmTask { root, rebuild: false });
        }
    }
}

/// 索引宿主的句柄。`Sender` 是 `Sync`，可以在多个窗口之间共享。
pub struct IndexHost {
    requests: Sender<Request>,
    /// 已就绪的卷根（工作线程写，UI 只读）。键见 [`volume_key`]。
    ready: Arc<RwLock<HashSet<String>>>,
    /// 有索引正在后台建立。查询仍可照发：宿主会先让扫描让路、查完自动续建；
    /// 这个标记用于状态展示、拒绝叠第二轮重建与心跳兜底。
    building: Arc<AtomicBool>,
    /// 最近一次扫描进展的时间（`now_millis`）。`building` 为真但心跳过期时按卡死处理。
    heartbeat: Arc<AtomicU64>,
    /// 本次会话已判定「建不出可用索引」的卷（工作线程写，UI 只读）。
    /// 搜索每轮都要挑出该补建的根，不排除它们就会一轮一轮地重复排同一块盘。
    unusable: Arc<RwLock<HashSet<String>>>,
    /// 后台补建的取消令牌与排队标记（见 [`WarmGate`]）。
    warm_cancel: Arc<Mutex<WarmGate>>,
    /// 每块卷的索引状态（工作线程写，UI 只读）。给设置页与搜索选项展示用；
    /// 键见 [`volume_key`]，与 `ready` / `unusable` 同一套归一化。
    ///
    /// 单独存一份而不复用 `ready` / `unusable`：那两个集合只够回答「能不能查」，
    /// 说明不了「为什么不能」与「最近一次建立是什么时候」。
    statuses: Arc<RwLock<HashMap<String, IndexStatus>>>,
}

impl std::fmt::Debug for IndexHost {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("IndexHost").finish_non_exhaustive()
    }
}


mod host_impl;
mod journal;
mod worker;

use journal::*;
use worker::*;

/// 卷根的归一化键：`C:\` / `c:/` 是同一块卷。
fn volume_key(root: &Path) -> String {
    root.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}
/// 当前进程是否以管理员身份运行。
///
/// MFT 全量枚举要卷句柄 `GENERIC_READ`；用令牌的 `TokenElevation` 判断，
/// 不用 `IsUserAnAdmin`（那个已废弃，且对 UAC 虚拟化的判断更绕）。
pub fn is_elevated() -> bool {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token = windows::Win32::Foundation::HANDLE::default();
    // SAFETY: 伪句柄属于当前进程；`token` 是本栈帧内的可写输出。
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
        return false;
    }
    let mut elevation = TOKEN_ELEVATION::default();
    let mut length = 0u32;
    // SAFETY: `elevation` 是 TOKEN_ELEVATION，长度按它的 `size_of` 传入；
    // 返回长度写进本栈帧的 `length`。
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elevation as *mut _ as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut length,
        )
    };
    // SAFETY: token 由 OpenProcessToken 打开，只关闭一次。
    let _ = unsafe { CloseHandle(token) };
    result.is_ok() && elevation.TokenIsElevated != 0
}
/// 供测试复用：把一组事件收集成 `(命中名, 统计, 索引卷数)`。
#[cfg(test)]
fn collect(search: IndexSearch) -> (Vec<String>, SearchStats, usize) {
    let mut names = Vec::new();
    for event in search.events {
        match event {
            Event::Batch { hits, .. } => {
                names.extend(hits.into_iter().map(|hit| hit.entry.name.to_string()));
            }
            Event::Done { stats, indexed } => return (names, stats, indexed),
            Event::Indexing { .. } => {}
        }
    }
    (names, SearchStats::default(), 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::volume::build_from_scan;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn heartbeat_freshness_has_a_hard_cutoff() {
        assert!(!heartbeat_fresh(0, 0), "0 表示从未写过心跳，必须算过期");
        assert!(heartbeat_fresh(1_000, 1_000));
        assert!(heartbeat_fresh(1_000, 1_000 + BUILD_HEARTBEAT_TIMEOUT_MS - 1));
        assert!(!heartbeat_fresh(1_000, 1_000 + BUILD_HEARTBEAT_TIMEOUT_MS));
        // 时钟不前进（或回拨）时不能误判过期。
        assert!(heartbeat_fresh(5_000, 4_000));
    }

    #[test]
    fn stale_building_heartbeat_is_released_and_reported_not_building() {
        let (requests, _receiver) = mpsc::channel();
        let building = Arc::new(AtomicBool::new(true));
        let heartbeat = Arc::new(AtomicU64::new(0));
        let gate = Arc::new(Mutex::new(WarmGate::new()));
        if let Ok(mut gate) = gate.lock() {
            gate.pending = true;
        }
        let host = IndexHost {
            requests,
            ready: Arc::new(RwLock::new(HashSet::new())),
            building: Arc::clone(&building),
            heartbeat: Arc::clone(&heartbeat),
            unusable: Arc::new(RwLock::new(HashSet::new())),
            warm_cancel: Arc::clone(&gate),
            statuses: Arc::new(RwLock::new(HashMap::new())),
        };
        // 心跳停在 0（远超过阈值）：按卡死处理，标记被复位、旧令牌被取消。
        assert!(!host.is_building());
        assert!(!building.load(Ordering::Acquire));
        let locked = gate.lock().expect("闸锁");
        assert!(!locked.pending);
        assert!(locked.is_cancelled());
        drop(locked);

        // 心跳新鲜时照常报告「正在建索引」。
        heartbeat.store(now_millis(), Ordering::Release);
        building.store(true, Ordering::Release);
        assert!(host.is_building());
        assert!(building.load(Ordering::Acquire));
    }

    fn fixture(tag: &str) -> PathBuf {
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("cabin-host-{tag}-{}-{unique}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).expect("建临时目录");
        std::fs::write(root.join("alpha.txt"), b"a").expect("写文件");
        std::fs::write(root.join("sub").join("beta.txt"), b"b").expect("写文件");
        std::fs::write(root.join("sub").join("gamma.md"), b"c").expect("写文件");
        root
    }

    #[test]
    fn shared_host_searches_a_directory_end_to_end() {
        let root = fixture("e2e");
        let query = Query::parse("txt").expect("有效查询");
        let search = IndexHost::shared().start_search(
            vec![root.clone()],
            query,
            SearchOptions::default(),
            CancelToken::new(),
        );
        let (mut names, stats, indexed) = collect(search);
        names.sort();
        assert_eq!(names, vec!["alpha.txt", "beta.txt"]);
        assert_eq!(stats.matched, 2);
        assert_eq!(indexed, 1, "临时目录应能建出索引（提权与否都走同一条出口）");
        assert!(!stats.cancelled);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 目录内递归搜索：只回该目录下的命中，根下的同名项不能混进来。
    #[test]
    fn shared_host_scopes_a_directory_search_to_the_folder() {
        let root = fixture("scoped");
        std::fs::write(root.join("sub").join("alpha-sub.txt"), b"x").expect("写文件");
        let query = Query::parse("txt").expect("有效查询");
        let (mut names, stats, indexed) = collect(IndexHost::shared().start_search_in(
            root.clone(),
            root.join("sub"),
            query,
            SearchOptions::default(),
            CancelToken::new(),
        ));
        names.sort();
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(names, vec!["alpha-sub.txt", "beta.txt"]);
        assert_eq!(stats.matched, 2);
        assert_eq!(stats.scanned, 3, "只数 sub 下的项：alpha-sub.txt / beta.txt / gamma.md");
        assert_eq!(indexed, 1, "这一轮走的是索引");
    }

    /// 索引建库时排除了 target / node_modules：范围落在这种目录上要退回遍历，
    /// 否则用户在 node_modules 里搜索会得到空结果。
    #[test]
    fn a_scope_the_index_excludes_falls_back_to_the_walk() {
        let root = fixture("scoped-excluded");
        std::fs::create_dir_all(root.join("target")).expect("建目录");
        std::fs::write(root.join("target").join("inside.txt"), b"x").expect("写文件");
        let query = Query::parse("inside").expect("有效查询");
        let (names, stats, indexed) = collect(IndexHost::shared().start_search_in(
            root.clone(),
            root.join("target"),
            query,
            SearchOptions::default(),
            CancelToken::new(),
        ));
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(names, vec!["inside.txt"], "退回遍历仍要给出结果");
        assert_eq!(stats.matched, 1);
        assert_eq!(indexed, 0, "走的是遍历，不算索引命中");
    }

    #[test]
    fn shared_host_rebuilds_when_a_directory_at_the_same_path_is_replaced() {
        let root = fixture("replaced");
        let previous_root = root.with_extension("previous");
        let query = Query::parse("txt").expect("有效查询");
        let lookup = || {
            collect(IndexHost::shared().start_search(
                vec![root.clone()],
                query.clone(),
                SearchOptions::default(),
                CancelToken::new(),
            ))
        };

        let (mut before, _, indexed) = lookup();
        before.sort();
        assert_eq!(before, ["alpha.txt", "beta.txt"]);
        assert_eq!(indexed, 1);

        // 旧目录保留在另一处，使 NTFS 不会复用它的文件引用号。
        std::fs::rename(&root, &previous_root).expect("移走旧目录");
        std::fs::create_dir(&root).expect("创建同名目录");
        std::fs::write(root.join("replacement.txt"), b"new").expect("写入新目录");

        let (after, stats, indexed) = lookup();
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&previous_root);
        assert_eq!(after, ["replacement.txt"]);
        assert_eq!(stats.matched, 1);
        assert_eq!(indexed, 1);
    }

    #[test]
    fn cancelled_scan_does_not_publish_the_last_completed_directory() {
        let root = fixture("cancel-last");
        let cancel = CancelToken::new();
        let caller = cancel.clone();
        let outcome = build_from_scan(&root.join("sub"), &cancel, &mut |_| caller.cancel());
        let _ = std::fs::remove_dir_all(&root);
        let error = outcome.expect_err("最后一个目录读完时取消，仍应放弃整轮构建");
        assert!(error.to_string().contains("取消"));
    }

    #[test]
    fn readiness_keys_ignore_case_and_trailing_separators() {
        // UI 用它判断"这个卷的索引还在不在"，大小写或尾斜杠不同必须算同一块卷，
        // 否则会出现"刚建好却永远查不到"。
        assert_eq!(volume_key(Path::new(r"C:\")), volume_key(Path::new("c:/")));
        assert_eq!(volume_key(Path::new(r"C:\")), volume_key(Path::new("C:")));
        assert_ne!(volume_key(Path::new(r"C:\")), volume_key(Path::new(r"D:\")));
        assert_ne!(
            volume_key(Path::new(r"C:\")),
            volume_key(Path::new(r"\\server\share"))
        );
    }

    /// `warm` 与 `request` 共用同一份取消令牌：取消它必须真的打断正在跑的扫描。
    #[test]
    fn cancel_warm_cancels_the_shared_token() {
        let (requests, _receiver) = mpsc::channel();
        let host = IndexHost {
            requests,
            ready: Arc::new(RwLock::new(HashSet::new())),
            building: Arc::new(AtomicBool::new(false)),
            heartbeat: Arc::new(AtomicU64::new(0)),
            unusable: Arc::new(RwLock::new(HashSet::new())),
            warm_cancel: Arc::new(Mutex::new(WarmGate::new())),
            statuses: Arc::new(RwLock::new(HashMap::new())),
        };

        assert!(!host.warm_cancel.lock().expect("令牌锁").is_cancelled());
        host.cancel_warm();
        assert!(
            host.warm_cancel.lock().expect("令牌锁").is_cancelled(),
            "cancel_warm 必须取消 warm 正在用的那份令牌"
        );
    }

    /// 正在建索引时再调 `warm` 不能换掉当前令牌，否则正在跑的那一轮会失去取消能力。
    #[test]
    fn warm_keeps_the_running_cancellation_token() {
        let (requests, receiver) = mpsc::channel();
        let host = IndexHost {
            requests,
            ready: Arc::new(RwLock::new(HashSet::new())),
            building: Arc::new(AtomicBool::new(true)),
            // 心跳新鲜才算「正在建索引」；过期会被心跳兜底复位。
            heartbeat: Arc::new(AtomicU64::new(now_millis())),
            unusable: Arc::new(RwLock::new(HashSet::new())),
            warm_cancel: Arc::new(Mutex::new(WarmGate::new())),
            statuses: Arc::new(RwLock::new(HashMap::new())),
        };
        let running = host.warm_cancel.lock().expect("令牌锁").clone();
        running.cancel();

        host.warm(vec![PathBuf::from(r"C:\")]);

        assert!(
            host.warm_cancel.lock().expect("令牌锁").is_cancelled(),
            "正在建索引时不能换掉取消令牌"
        );
        assert!(receiver.try_recv().is_err(), "正在建索引时不该再排一轮");
    }

    #[test]
    fn snapshot_paths_are_per_volume_and_serial() {
        let path = snapshot_path(Path::new(r"c:\"), 0x1A2B).expect("本地盘");
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "C-00001A2B.idx"
        );
        assert!(path.parent().unwrap().ends_with("index"));
        assert!(snapshot_path(Path::new(r"\\server\share"), 1).is_none());
        assert!(snapshot_path(Path::new(r"C:\folder"), 1).is_none());
        assert!(snapshot_path(Path::new("C:"), 1).is_none());
    }

    #[test]
    fn snapshot_names_round_trip_and_reject_foreign_files() {
        assert_eq!(parse_snapshot_name("C-00001A2B.idx"), Some(('C', 0x1A2B)));
        assert_eq!(parse_snapshot_name("d-0000000A.idx"), Some(('D', 10)));
        assert_eq!(parse_snapshot_name("readme.txt"), None);
        assert_eq!(parse_snapshot_name("C-1A2B.idx"), None, "序列号必须是 8 位");
        assert_eq!(parse_snapshot_name("CC-00001A2B.idx"), None);
        assert_eq!(parse_snapshot_name("C-00001A2B.idx.tmp"), None);
    }

    #[test]
    fn pruning_keeps_current_volumes_and_removes_stale_ones() {
        let dir = std::env::temp_dir().join(format!(
            "cabin-index-prune-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("建临时目录");
        for name in ["C-00001A2B.idx", "C-00009999.idx", "E-00000001.idx", "notes.txt"] {
            std::fs::write(dir.join(name), b"x").expect("写文件");
        }

        // 只有 C 盘在，且序列号是 1A2B：C 的旧序列号与被拔掉的 E 盘都要清掉。
        let removed = prune_in(&dir, &[('C', 0x1A2B)]);
        assert_eq!(removed, 2);
        assert!(dir.join("C-00001A2B.idx").exists());
        assert!(!dir.join("C-00009999.idx").exists());
        assert!(!dir.join("E-00000001.idx").exists());
        assert!(dir.join("notes.txt").exists(), "不是本程序的文件不能动");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn elevation_probe_does_not_panic() {
        // 结果取决于测试进程是否提权，这里只要求它能安全返回。
        let _ = is_elevated();
    }

    fn test_worker() -> Worker {
        Worker {
            volumes: HashMap::new(),
            ready: Arc::new(RwLock::new(HashSet::new())),
            building: Arc::new(AtomicBool::new(false)),
            heartbeat: Arc::new(AtomicU64::new(0)),
            unusable: Arc::new(RwLock::new(HashSet::new())),
            stale_retry: HashSet::new(),
            warm_cancel: Arc::new(Mutex::new(WarmGate::new())),
            paused_scans: HashMap::new(),
            statuses: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 与 `IndexHost::is_ready` 读的是同一份集合。
    fn ready_flag(worker: &Worker, root: &Path) -> bool {
        worker
            .ready
            .read()
            .is_ok_and(|ready| ready.contains(&volume_key(root)))
    }

    #[test]
    fn forgetting_a_volume_clears_the_ready_flag() {
        let mut worker = test_worker();
        let root = PathBuf::from(r"C:\");
        worker.mark_ready(&root);
        assert!(ready_flag(&worker, &root));

        worker.forget(&root);
        assert!(!ready_flag(&worker, &root), "丢掉索引后不能再报「已就绪」");
    }

    #[test]
    fn refresh_drops_a_volume_without_a_journal_and_marks_it_unusable() {
        let root = fixture("refresh-no-journal");
        let mut worker = test_worker();
        let mut volume =
            build_from_scan(&root, &CancelToken::new(), &mut |_| {}).expect("临时目录应能扫描");
        // 模拟非 NTFS / 读不到日志的卷：`refresh` 回放不了，只能判它过期。
        volume.has_journal = false;
        worker.volumes.insert(volume_key(&root), volume);
        worker.mark_ready(&root);

        let fresh = worker.refresh(&root, &CancelToken::new());
        let _ = std::fs::remove_dir_all(&root);

        assert!(!fresh, "没有可回放日志的索引不能当作可信结果");
        assert!(!worker.volumes.contains_key(&volume_key(&root)), "过期索引必须丢掉");
        assert!(!ready_flag(&worker, &root));
        assert!(worker.is_unusable(&root), "这一轮会话不该再尝试重建");
    }

    /// 日志重建 / 游标过期只给一次重建机会：第一次交给 `warm`，连续第二次才判死。
    #[test]
    fn a_stale_index_gets_one_rebuild_chance() {
        let mut worker = test_worker();
        let root = PathBuf::from(r"C:\");

        assert!(!worker.drop_stale(&root, IndexProblem::Stale, true));
        assert!(
            !worker.is_unusable(&root),
            "第一次过期应留给 warm 重建，不能直接判死"
        );

        assert!(!worker.drop_stale(&root, IndexProblem::Stale, true));
        assert!(worker.is_unusable(&root), "连续第二次仍过期才判死");

        // 没有可回放日志的卷重扫也换不来增量能力，第一次就判死。
        assert!(!worker.drop_stale(&root, IndexProblem::NoJournal, false));
        assert!(worker.is_unusable(&root));
    }

    #[test]
    fn warm_skips_volumes_that_are_ready_or_unusable() {
        let root = fixture("warm-skips");
        let mut worker = test_worker();
        assert!(!worker.warm_skips(&root));

        worker.mark_unusable(&root, IndexProblem::NoJournal);
        assert!(worker.warm_skips(&root), "已判死的卷不该每轮搜索都重扫一遍");

        let other = fixture("warm-ready");
        let volume =
            build_from_scan(&other, &CancelToken::new(), &mut |_| {}).expect("临时目录应能扫描");
        worker.volumes.insert(volume_key(&other), volume);
        assert!(worker.warm_skips(&other), "已经在内存里的索引不需要补建");

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&other);
    }

    #[test]
    fn warm_does_not_scan_a_volume_already_judged_unusable() {
        let root = fixture("warm-unusable");
        let (requests, receiver) = mpsc::channel();
        let mut worker = test_worker();
        worker.mark_unusable(&root, IndexProblem::NoJournal);
        assert!(!worker.building.load(Ordering::Acquire));
        if let Ok(mut gate) = worker.warm_cancel.lock() {
            gate.push_task(root.clone(), false);
        }

        worker.warm(&receiver, &mut None);

        assert!(
            !worker.volumes.contains_key(&volume_key(&root)),
            "判死的卷不该被重新建索引"
        );
        assert!(!worker.building.load(Ordering::Acquire), "building 必须被 guard 复位");
        drop(requests);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_cancelled_warm_steps_aside_without_blacklisting_the_volume() {
        let root = fixture("warm-cancelled");
        let (requests, receiver) = mpsc::channel();
        let mut worker = test_worker();
        // `search_ready` 在发查询前取消的就是这一份令牌。
        if let Ok(token) = worker.warm_cancel.lock() {
            token.cancel();
        }
        if let Ok(mut gate) = worker.warm_cancel.lock() {
            gate.push_task(root.clone(), false);
        }

        worker.warm(&receiver, &mut None);

        assert!(worker.volumes.is_empty(), "取消后不该继续建索引");
        assert!(!worker.is_unusable(&root), "主动让路不等于「这卷建不出索引」");
        assert!(!worker.building.load(Ordering::Acquire));
        // 被搜索让路不是丢任务：根留在队首，待搜索结束后自动续建。
        let gate = worker.warm_cancel.lock().expect("闸锁");
        assert!(gate.tasks.iter().any(|task| task.root == root), "让路后任务必须留着待续建");
        assert!(gate.pending, "让路后必须保留待续建标记");
        drop(gate);
        drop(requests);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 被让路的补建在宿主空闲时应能自动续建；用户取消、已排队或有任务在跑时不能抢。
    #[test]
    fn a_yielded_build_is_resumed_only_when_idle_and_not_halted() {
        let worker = test_worker();
        let root = PathBuf::from(r"C:\");
        {
            let mut gate = worker.warm_cancel.lock().expect("闸锁");
            gate.token.cancel();
            gate.push_task(root.clone(), false);
            gate.pending = true;
        }
        assert!(worker.resume_warm(), "让路后的任务在空闲时要能续建");
        assert!(
            !worker.warm_cancel.lock().expect("闸锁").is_cancelled(),
            "续建要换一份未取消的令牌"
        );

        {
            let mut gate = worker.warm_cancel.lock().expect("闸锁");
            gate.token.cancel();
            gate.pending = true;
            gate.halted = true;
        }
        assert!(!worker.resume_warm(), "用户取消过就不能自动续建");

        {
            let mut gate = worker.warm_cancel.lock().expect("闸锁");
            gate.halted = false;
            gate.queued = true;
        }
        assert!(!worker.resume_warm(), "通道里已排了唤醒请求时不要重复起一轮");

        {
            let mut gate = worker.warm_cancel.lock().expect("闸锁");
            gate.queued = false;
            gate.pending = false;
        }
        assert!(!worker.resume_warm(), "没有待办时不能空转");
    }

    /// 读共享状态表的辅助：与 UI 走 `IndexHost::status` 读的是同一份。
    fn status_of(worker: &Worker, root: &Path) -> IndexStatus {
        worker
            .statuses
            .read()
            .expect("状态表")
            .get(&volume_key(root))
            .copied()
            .unwrap_or(IndexStatus::NOT_BUILT)
    }

    #[test]
    fn a_finished_build_records_the_time_and_the_ready_state() {
        let mut worker = test_worker();
        let root = PathBuf::from(r"C:\");
        assert_eq!(status_of(&worker, &root), IndexStatus::NOT_BUILT);

        worker.mark_ready(&root);
        let ready = status_of(&worker, &root);
        assert_eq!(ready.state, VolumeIndexState::Ready);
        assert!(ready.built_at.is_some(), "建好之后要能报出时间");

        // 丢掉索引只是退回「尚未建立」，建立时间要留着（设置页仍能说明上次是什么时候建的）。
        worker.forget(&root);
        let forgotten = status_of(&worker, &root);
        assert_eq!(forgotten.state, VolumeIndexState::NotBuilt);
        assert_eq!(forgotten.built_at, ready.built_at);
    }

    #[test]
    fn an_unusable_volume_reports_why() {
        let worker = test_worker();
        let root = PathBuf::from(r"C:\");
        worker.mark_unusable(&root, IndexProblem::NoJournal);
        assert_eq!(
            status_of(&worker, &root).state,
            VolumeIndexState::Unavailable(IndexProblem::NoJournal),
            "界面要能说出「为什么不可用」"
        );
    }

    /// 用户点「重建索引」：判死结论、一次性重建机会与旧索引都要先撤掉，
    /// 否则 `warm_skips` 会直接跳过这块盘，界面上看就是「点了没反应」。
    #[test]
    fn a_forced_rebuild_clears_the_old_verdict() {
        let mut worker = test_worker();
        let root = PathBuf::from(r"C:\");
        worker.mark_unusable(&root, IndexProblem::Stale);
        worker.stale_retry.insert(volume_key(&root));

        worker.reset_verdict(&root);

        assert!(!worker.is_unusable(&root), "重建要先撤掉判死结论");
        assert!(!worker.stale_retry.contains(&volume_key(&root)));
        assert_eq!(status_of(&worker, &root).state, VolumeIndexState::NotBuilt);
    }

    fn test_host(building: bool) -> (IndexHost, Receiver<Request>) {
        let (requests, receiver) = mpsc::channel();
        let host = IndexHost {
            requests,
            ready: Arc::new(RwLock::new(HashSet::new())),
            building: Arc::new(AtomicBool::new(building)),
            // 模拟「正在建索引」时心跳必须是新鲜的，否则会被心跳兜底复位。
            heartbeat: Arc::new(AtomicU64::new(if building { now_millis() } else { 0 })),
            unusable: Arc::new(RwLock::new(HashSet::new())),
            warm_cancel: Arc::new(Mutex::new(WarmGate::new())),
            statuses: Arc::new(RwLock::new(HashMap::new())),
        };
        (host, receiver)
    }

    #[test]
    fn rebuild_queues_one_forced_warm_request() {
        let (host, receiver) = test_host(false);
        assert!(host.rebuild(vec![PathBuf::from(r"C:\")]));
        assert!(matches!(receiver.try_recv(), Ok(Request::Warm)), "应当排进一轮重建");
        let gate = host.warm_cancel.lock().expect("令牌锁");
        assert_eq!(
            gate.tasks,
            vec![WarmTask {
                root: PathBuf::from(r"C:\"),
                rebuild: true,
            }],
            "这一轮必须带「重建」标记"
        );
    }

    /// 正在建索引时再调 `warm`（不是重建）：任务并入队列等正在跑的那一轮接着建，
    /// 不另排请求、不换掉它手里的令牌。
    #[test]
    fn warm_while_building_merges_into_the_running_build() {
        let (host, receiver) = test_host(true);
        assert!(host.has_pending_work(), "正在建索引也算有补建工作");

        host.warm(vec![
            PathBuf::from(r"D:\"),
            PathBuf::from(r"E:\"),
        ]);

        assert!(receiver.try_recv().is_err(), "正在建索引时不该再排一轮请求");
        let gate = host.warm_cancel.lock().expect("令牌锁");
        assert!(gate.pending, "并入的任务要留下待办标记");
        assert_eq!(gate.tasks.len(), 2, "新卷要进任务表");
        assert!(gate.tasks.iter().all(|task| !task.rebuild));
    }

    /// 同一块卷反复 `warm` 只保留一条任务；大小写 / 尾斜杠不同的写法算同一块卷。
    #[test]
    fn warming_the_same_volume_twice_keeps_one_task() {
        let (host, _receiver) = test_host(false);
        host.warm(vec![PathBuf::from(r"C:\")]);
        host.warm(vec![PathBuf::from("c:/")]);
        let gate = host.warm_cancel.lock().expect("令牌锁");
        assert_eq!(gate.tasks.len(), 1, "同一块卷不能重复排队");
        assert_eq!(gate.tasks[0].root, PathBuf::from(r"C:\"));
    }

    /// 用户取消后不自动续建：标记 halted 且收掉 pending，状态从「建立中」退回「尚未建立」。
    #[test]
    fn cancelling_a_rebuild_halts_auto_resume() {
        let (host, _receiver) = test_host(false);
        if let Ok(mut gate) = host.warm_cancel.lock() {
            gate.push_task(PathBuf::from(r"C:\"), true);
            gate.pending = true;
        }
        if let Ok(mut statuses) = host.statuses.write() {
            statuses.insert(
                volume_key(Path::new(r"C:\")),
                IndexStatus {
                    state: VolumeIndexState::Building,
                    built_at: None,
                },
            );
        }

        host.cancel_rebuild();

        let gate = host.warm_cancel.lock().expect("令牌锁");
        assert!(gate.halted && !gate.pending, "取消后不该自动续建");
        assert!(gate.tasks.iter().all(|task| !task.rebuild), "剩余的强制重建要降级成普通补建");
        drop(gate);
        assert!(!host.has_pending_work());
        assert_eq!(
            host.status(Path::new(r"C:\")).state,
            VolumeIndexState::NotBuilt,
            "被取消的卷不能永远停在「建立中」"
        );
    }

    /// 正在建索引时再点「重建索引」不排队：两次整卷扫描叠在一起只会让用户等两遍。
    #[test]
    fn rebuild_is_refused_while_another_build_runs() {
        let (host, receiver) = test_host(true);
        assert!(!host.rebuild(vec![PathBuf::from(r"C:\")]));
        assert!(receiver.try_recv().is_err(), "正在建索引时不该再排一轮");
    }

    /// 取消重建走的是补建那份令牌：`cancel_rebuild` 必须真的把它取消掉。
    #[test]
    fn cancel_rebuild_cancels_the_running_build() {
        let (host, _receiver) = test_host(false);
        assert!(!host.warm_cancel.lock().expect("令牌锁").is_cancelled());
        host.cancel_rebuild();
        assert!(host.warm_cancel.lock().expect("令牌锁").is_cancelled());
    }

    /// 没建过的卷读出来是「尚未建立」，不能是「就绪」或「不可用」。
    #[test]
    fn an_unknown_volume_reads_as_not_built() {
        let (host, _receiver) = test_host(false);
        assert_eq!(host.status(Path::new(r"Q:\")), IndexStatus::NOT_BUILT);
    }
}
