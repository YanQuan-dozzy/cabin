use super::*;

/// 判断待重跑的是同一个结果集，还是用户切走前尚未发出的新查询。
pub(super) fn repeats_displayed_query(state: &SearchState) -> bool {
    let draft = state.filters.query_text(&state.draft);
    !state.active_query.is_empty() && if state.refine {
        replayable_refinement(&state.base_query, &draft).as_deref() == Some(state.active_query.as_str())
    } else {
        draft == state.active_query
    }
}

pub(super) fn search_in_background(
    roots: &[PathBuf],
    scope: SearchScope,
    query: Option<&Query>,
    options: &SearchOptions,
    cancel: &CancelToken,
    token: u64,
    publish: impl FnMut(Msg) -> bool,
) -> Msg {
    let Some(query) = query.filter(|_| !roots.is_empty()) else {
        return Msg::SearchDone {
            token,
            hits: Arc::default(),
            finish: SearchFinish::Walk(None),
        };
    };
    let mut publisher = HitPublisher::new(cancel, token, publish);
    let stats = if scope == SearchScope::CurrentFolderOnly {
        search_folder(&roots[0], query, options, cancel, &mut |batch, _| {
            publisher.push(batch);
        })
    } else {
        search_roots(roots, query, options, cancel, &mut |batch, _| {
            publisher.push(batch);
        })
    };
    publisher.finish(stats)
}

/// 全盘搜索：已就绪的本地盘走索引，其余根（网络盘、索引还没就绪的盘）走遍历，
/// 同时把没就绪的本地盘排进后台补建。
///
/// 只在「所有磁盘」范围用索引：这里的 `roots` 都是卷根，每块卷整卷查一遍；
/// 目录内递归由 [`folder_search_in_background`] 按目录前缀查同一份索引。
/// 取舍。
///
/// 索引这条路本身也可能走不通（宿主线程已退出 / 回放判索引不再可信）：那时不能当作用户
/// 取消静默返回空，必须把这些盘退回遍历重跑，否则全盘搜索会永久给出「没有结果」。
///
/// 补建不在末尾才排：全盘遍历耗时长，又会被下一次输入随时取消，排在末尾就永远轮不到；
/// 每一次全盘搜索都把没就绪的盘并入宿主任务表，宿主在查询结束后自动续建。
pub(super) fn drive_search_in_background(
    roots: &[PathBuf],
    query: Option<&Query>,
    options: &SearchOptions,
    cancel: &CancelToken,
    token: u64,
    publish: impl FnMut(Msg) -> bool,
) -> Msg {
    let Some(query) = query.filter(|_| !roots.is_empty()) else {
        return Msg::SearchDone {
            token,
            hits: Arc::default(),
            finish: SearchFinish::Walk(None),
        };
    };
    let host = IndexHost::shared();
    // 每轮只算一次：`indexable()` 要问盘类型与文件系统，分开算会让同一个根问两遍。
    let supported: Vec<bool> = roots.iter().map(|root| indexable(root)).collect();
    // 逐根选路：已就绪的盘本轮就查索引（即便另一块盘正在后台建索引——宿主会先把
    // 扫描让路给查询，查完自动续建）；没就绪的根才走遍历。
    let mut indexed = Vec::new();
    let mut walked = Vec::new();
    for (root, supported) in roots.iter().cloned().zip(supported.iter().copied()) {
        if supported && host.is_ready(&root) {
            indexed.push(root);
        } else {
            walked.push(root);
        }
    }
    // 补建在**发查询之前**就排进宿主：不能等遍历出完结果——全盘遍历又长又常被下一次
    // 输入取消，排在末尾等于永远轮不到（旧实现还会被 `cancel_warm` + 拒绝入队丢干净，
    // 界面就一直停在「所有盘：尚未建立」）。宿主的任务表会合并去重，并与扫描互不丢。
    let pending: Vec<PathBuf> = roots
        .iter()
        .zip(&supported)
        .filter(|(root, supported)| **supported && !host.is_ready(root) && !host.is_unusable(root))
        .map(|(root, _)| root.clone())
        .collect();
    let mut publisher = HitPublisher::new(cancel, token, publish);
    let mut stats = SearchStats::default();
    let index_query = (!indexed.is_empty()).then(|| {
        host.search_ready(indexed.clone(), query.clone(), options.clone(), cancel.clone())
    });
    host.warm(pending);
    if let Some(search) = index_query {
        // 命中先攒着不发布：这条路过不去时整批结果要换成遍历结果，已经贴到列表里的
        // 命中收不回来，只会留成重复项。边收边装箱成 `Arc<Entry>`，百万级索引结果
        // 不在收齐后同时占两份 `Entry`。
        let mut hits: Vec<(i32, Arc<Entry>)> = Vec::new();
        let mut done = false;
        for event in search.events {
            match event {
                IndexEvent::Batch { hits: batch, .. } => hits.extend(
                    batch
                        .into_iter()
                        .map(|hit| (hit.score, Arc::new(hit.entry))),
                ),
                IndexEvent::Done { stats: counted, .. } => {
                    stats = counted;
                    done = true;
                    break;
                }
                // 「只查已就绪的索引」不会现场建索引，这里只作兜底。
                IndexEvent::Indexing { .. } => {}
            }
        }
        if cancel.is_cancelled() {
            // 用户自己取消：保留取消语义，不能把这一轮折成「0 个结果」。
            stats.cancelled = true;
        } else if index_route_failed(done, &stats, cancel) {
            // 索引这条路过不去：丢掉可能的半截命中，这几块盘交给下面的遍历重跑。
            stats = SearchStats::default();
            walked.extend(indexed);
        } else {
            publisher.extend_scored(hits);
        }
    }
    if !walked.is_empty() && !cancel.is_cancelled() {
        let rest = search_roots(&walked, query, options, cancel, &mut |batch, _| {
            publisher.push(batch);
        });
        stats.scanned += rest.scanned;
        stats.matched += rest.matched;
        stats.cancelled |= rest.cancelled;
    }
    publisher.finish(stats)
}

/// 目录内递归搜索：卷索引就绪时按当前目录前缀查索引，否则走遍历。
///
/// 取舍与全盘搜索一致：
/// - 只对本地盘符卷建索引，网络盘 / UNC / 虚拟位置一律遍历；
/// - 索引没就绪、或后台正在建索引时这一轮直接遍历（宿主只有一条线程，查询会排到
///   整轮建索引后面，用户敲下一个字就白等），建索引排在本轮结果出完之后；
/// - 索引这条路走不通（宿主线程退出、索引不再可信、目录被排除在索引外）时整轮退回
///   遍历——「索引答不了」不是「没有结果」。
pub(super) fn folder_search_in_background(
    root: &Path,
    query: Option<&Query>,
    options: &SearchOptions,
    cancel: &CancelToken,
    token: u64,
    publish: impl FnMut(Msg) -> bool,
) -> Msg {
    let Some(query) = query else {
        return Msg::SearchDone {
            token,
            hits: Arc::default(),
            finish: SearchFinish::Walk(None),
        };
    };
    let host = IndexHost::shared();
    let volume_candidate = indexable_volume(root);
    let mut publisher = HitPublisher::new(cancel, token, publish);
    let Some(volume) = folder_index_volume(volume_candidate.clone(), host.is_building(), |volume| {
        host.is_ready(volume)
    }) else {
        let stats = search_tree(root, query, options, cancel, &mut |batch, _| {
            publisher.push(batch);
        });
        // 即使用户紧接着改了输入，也要把补建排上：任务会并入宿主队列，不会跟这一轮被取消的
        // 遍历一起丢掉（与全盘搜索同一条规则）。
        if let Some(volume) = volume_candidate
            .filter(|volume| !host.is_ready(volume) && !host.is_unusable(volume))
        {
            host.warm(vec![volume]);
        }
        return publisher.finish(stats);
    };
    // 命中先攒着不发布：这条路过不去时整批结果要换成遍历结果，已经贴到列表里的
    // 命中收不回来，只会留成重复项。边收边装箱，避免大结果同时占两份 `Entry`。
    let mut hits: Vec<(i32, Arc<Entry>)> = Vec::new();
    let mut stats = SearchStats::default();
    let mut done = false;
    let search = host.search_ready_in(
        volume,
        root.to_path_buf(),
        query.clone(),
        options.clone(),
        cancel.clone(),
    );
    for event in search.events {
        match event {
            IndexEvent::Batch { hits: batch, .. } => hits.extend(
                batch
                    .into_iter()
                    .map(|hit| (hit.score, Arc::new(hit.entry))),
            ),
            IndexEvent::Done { stats: counted, .. } => {
                stats = counted;
                done = true;
                break;
            }
            // 「只查已就绪的索引」不会现场建索引，这里只作兜底。
            IndexEvent::Indexing { .. } => {}
        }
    }
    if cancel.is_cancelled() {
        // 用户自己取消：保留取消语义，不能把这一轮折成「0 个结果」。
        stats.cancelled = true;
    } else if index_route_failed(done, &stats, cancel) {
        // 宿主线程不在 / 索引不再可信：这一轮退回遍历，与「索引没就绪」完全一致。
        stats = search_tree(root, query, options, cancel, &mut |batch, _| {
            publisher.push(batch);
        });
    } else {
        publisher.extend_scored(hits);
    }
    publisher.finish(stats)
}

/// 索引这条路是不是「过不去」（而不是用户取消）。
///
/// 两种情况都不是用户的意图：
/// - 一个 `Done` 都没收到：宿主线程 panic 退出，通道直接断开；
/// - 回了 `cancelled: true` 而本轮令牌并未取消：宿主线程本来就不在
///   （`IndexHost::request` 的兜底）。
///
/// 把它们当用户取消，就是「列表清空且没有任何提示」。
pub(super) fn index_route_failed(done: bool, stats: &SearchStats, cancel: &CancelToken) -> bool {
    !done || (stats.cancelled && !cancel.is_cancelled())
}

/// 这个根能不能交给卷索引：只接受本地盘符根（`C:\`），UNC、子目录与映射网络盘一律走遍历。
///
/// 先按写法判断再问系统：对断线的 UNC 路径调 `GetVolumeInformationW` 会卡到
/// SMB 超时，而这条调用不可中断（见 `remote_search_roots` 的短预算探测）。
pub(super) fn indexable(root: &Path) -> bool {
    let text = root.to_string_lossy();
    if !is_drive_root_text(&text) {
        return false;
    }
    indexable_drive(cabin_fs_win::is_remote_root(root), || is_ntfs(root))
}

/// 这个目录所在卷的索引根（`C:\`）。不是本地盘符卷（UNC / 网络盘 / 虚拟位置）时
/// 返回 `None`——索引按卷建立，目录再深也查的是它所在那块卷。
pub(super) fn indexable_volume(root: &Path) -> Option<PathBuf> {
    let volume = cabin_fs_win::volume_root(root)?;
    indexable(&volume).then_some(volume)
}

/// 目录内递归搜索的路线：返回 `Some(volume)` 表示这一轮查卷索引。
///
/// 条件与全盘搜索一致：本地盘符卷、索引已就绪、后台没在建索引。就绪状态从参数注入：
/// `IndexHost` 是进程单例，单测没法在不建真索引的前提下摆出这些状态。
pub(super) fn folder_index_volume(
    volume: Option<PathBuf>,
    building: bool,
    ready: impl FnOnce(&Path) -> bool,
) -> Option<PathBuf> {
    let volume = volume?;
    (!building && ready(&volume)).then_some(volume)
}

/// 盘符根写法：`C:` / `C:\` / `C:/`。纯字符串判断，任何机器上都能测。
pub(super) fn is_drive_root_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes
            .iter()
            .skip(2)
            .all(|byte| matches!(byte, b'\\' | b'/'))
}

/// `Z:\` 这类映射网络盘：盘符写法与本地盘无从区分，整卷建索引会真的走一遍网络，
/// 而且没有可回放的 USN 日志。`is_ntfs` 留成闭包，远程盘直接短路——
/// 对断线的远程盘调 `GetVolumeInformationW` 会卡到 SMB 超时。
pub(super) fn indexable_drive(remote: bool, is_ntfs: impl FnOnce() -> bool) -> bool {
    !remote && is_ntfs()
}

/// 中间快照相对上次发布至少要新增多少条命中。
///
/// 发布一次就要把累计命中归并一遍、再让 UI 重建虚拟键映射（O(总数)）。小结果集里
/// 用 1/16 的小步长让条数跟得上进度；但十万级以上的超大结果集（全盘搜常见短词）还
/// 按 1/16 推，会把后台线程与 UI 线程同时压满（持续卡顿、界面假死甚至被系统回收内存）。
/// 结果越大步长越大：整个搜索的发布 + 归并总成本从约 17 倍终态降到约 2 倍终态，
/// 列表仍在增长，结束时一定有完整快照。
pub(in crate::explorer) fn minimum_publish_growth(previous: usize) -> usize {
    if previous >= 250_000 {
        (previous / 2).max(4_096)
    } else if previous >= 40_000 {
        (previous / 4).max(1_024)
    } else if previous >= 2_000 {
        (previous / 16).max(256)
    } else {
        1
    }
}

/// 把命中攒成快照并按节拍发布。遍历与「索引 + 遍历」两条路共用，
/// 保证发布节拍、取消语义与最终快照的构造方式完全一致。
pub(super) struct HitPublisher<'a, P: FnMut(Msg) -> bool> {
    hits: Vec<(i32, Arc<Entry>)>,
    /// `hits` 里已经按最终顺序排好的前缀长度。新命中只追加在后面，
    /// 发布时只排这一段再归并，不把整份结果重排一遍。
    sorted: usize,
    last_publish: Instant,
    published: SearchEntries,
    queued: Arc<AtomicBool>,
    cancel: &'a CancelToken,
    token: u64,
    publish: P,
}

impl<'a, P: FnMut(Msg) -> bool> HitPublisher<'a, P> {
    pub(super) fn new(cancel: &'a CancelToken, token: u64, publish: P) -> Self {
        Self {
            hits: Vec::new(),
            sorted: 0,
            last_publish: Instant::now(),
            published: Arc::default(),
            queued: Arc::new(AtomicBool::new(false)),
            cancel,
            token,
            publish,
        }
    }

    /// 只把命中并入累计结果，不触发中间快照。
    ///
    /// 索引查询先把整批事件收齐再交战（中途失败要整批换成遍历结果）；收齐后立刻
    /// 就会走 `finish`，这时再发一条 `SearchBatch` 只会让 UI 把同一份百万级列表
    /// 完整渲染两遍。遍历路径仍走 `push` 按节拍发中间快照。
    pub(super) fn extend(&mut self, batch: Vec<Hit>) {
        self.extend_scored(
            batch
                .into_iter()
                .map(|hit| (hit.score, Arc::new(hit.entry)))
                .collect(),
        );
    }

    /// 收已经装箱的命中（索引路线边收边装箱）。
    ///
    /// 索引查询先把整批事件收齐再交战（中途失败要整批换成遍历结果）。先攒
    /// `Vec<Hit>`（每个 `Entry` 内联 ~400 字节）再整体 `Arc::new` 会让百万级结果在
    /// 转换瞬间同时占两份；按批装箱后只留 `(分数, Arc)`，峰值直接减半。
    pub(super) fn extend_scored(&mut self, batch: Vec<(i32, Arc<Entry>)>) {
        self.hits.extend(batch);
    }

    pub(super) fn push(&mut self, batch: Vec<Hit>) {
        self.extend(batch);
        let previous = self.published.len();
        // 列表渲染现在已经比旧实现便宜（虚拟键映射更快、发布不再整表排序），
        // 上千项后改为每次至少增长 1/16（至少 256 条）就推一版，让显示数量跟得上
        // 搜索进度；旧阈值 25% 会让十万条结果整轮只刷新十几次，列表长时间停在旧数字。
        let minimum_growth = minimum_publish_growth(previous);
        if !self.cancel.is_cancelled()
            && self.last_publish.elapsed() >= SEARCH_PUBLISH_INTERVAL
            && self.hits.len() - previous >= minimum_growth
            // UI 还在处理上一份快照时继续积累命中，免得队列攒下多次整表重排。
            && !self.queued.swap(true, Ordering::Relaxed)
        {
            self.ensure_sorted();
            self.published = self.snapshot();
            self.last_publish = Instant::now();
            if !(self.publish)(Msg::SearchBatch {
                token: self.token,
                hits: Arc::clone(&self.published),
                queued: Arc::clone(&self.queued),
            }) {
                self.queued.store(false, Ordering::Relaxed);
            }
        }
    }

    pub(super) fn ensure_sorted(&mut self) {
        sort_appended_search_hits(&mut self.hits, &mut self.sorted);
    }

    /// 从排好序的 `hits` 生成不可变快照：UI 只读已发布的 `Arc`，后续批次继续追加。
    pub(super) fn snapshot(&self) -> SearchEntries {
        Arc::new(self.hits.iter().map(|(_, entry)| Arc::clone(entry)).collect())
    }

    pub(super) fn finish(mut self, stats: SearchStats) -> Msg {
        let hits = if stats.cancelled {
            Arc::default()
        } else if self.hits.len() == self.published.len() {
            self.published
        } else {
            self.ensure_sorted();
            self.snapshot()
        };
        Msg::SearchDone {
            token: self.token,
            hits,
            finish: SearchFinish::Walk(Some(stats)),
        }
    }
}

/// 设置里的档位 + 本次搜索范围 → fs-win 的本地扫描预算（SRCH-5）。
///
/// 抽成纯函数是因为「范围 × 档位」有六种组合，写死在调用点就只能靠人工确认；
/// 这里可以单测，也保证全盘范围永远拿的是抽样档（见 `ScanBudgetLevel::all_drives`）。
pub(in crate::explorer) fn scan_budget(
    scope: SearchScope,
    level: cabin_core::ScanBudgetLevel,
) -> cabin_fs_win::LocalScanBudget {
    let budget = match scope {
        SearchScope::AllDrives => level.all_drives(),
        SearchScope::CurrentFolder | SearchScope::CurrentFolderOnly => level.folder(),
    };
    cabin_fs_win::LocalScanBudget {
        files: budget.files,
        bytes: budget.bytes,
        time: budget.time,
    }
}

// 参数多是因为这几项各自在别的线程里没有可读的读取点：Shell 宿主、根目录、范围、
// 词、筛选、显示选项、预算档位、取消令牌，全都要在发起这一轮时定下来。
#[allow(clippy::too_many_arguments)]
pub(super) fn content_in_background(
    shell: &ShellHost,
    roots: &[PathBuf],
    scope: SearchScope,
    phrase: String,
    filter: Option<&Query>,
    options: &SearchOptions,
    scan_level: cabin_core::ScanBudgetLevel,
    cancel: &CancelToken,
) -> Result<(SearchEntries, Option<ContentScanReport>), PortError> {
    let recursive = scope != SearchScope::CurrentFolderOnly;
    let (paths, index_unavailable) = match shell.search_file_contents(
        roots.to_vec(),
        recursive,
        phrase.clone(),
        cancel.clone(),
    ) {
        Ok(paths) => (paths, false),
        Err(PortError::Cancelled) => return Err(PortError::Cancelled),
        // Windows Search 停用 / 索引损坏时查询会失败。这时别把「索引不可用」
        // 当成「没有结果」，交给下面的本地扫描；同时告诉用户为什么变慢。
        Err(error) => {
            tracing::warn!(%error, "系统索引正文查询失败，改用本地正文扫描");
            (Vec::new(), true)
        }
    };
    // 空路径表不必构造条目：`content_search_entries` 会为每个路径读一次元数据，
    // 索引什么都没命中时这一趟纯属白跑（全盘范围下尤其明显）。
    let mut hits = if paths.is_empty() {
        Vec::new()
    } else {
        cabin_fs_win::content_search_entries(paths, roots, recursive, filter, options, cancel)?
    };
    if hits.is_empty() && !cancel.is_cancelled() {
        // 系统只索引配置过的位置：工程目录、临时目录里的 `CONTAINS` 会成功返回 0 行，
        // 用户看到的就是「内容搜索没有结果」。索引没有可用命中时按同一 scope / 筛选 /
        // 取消语义本地扫一遍（编码、二进制、大小上限见 `search_contents_locally`）。
        //
        // 预算按范围分开：全盘范围下一遍遍历就可能落在整卷上，只给一次抽样的量。
        // 档位来自设置（SRCH-5），只在索引没有可用命中时的这次回退里读取——
        // 所以改完设置不必重启，下一次搜索就用新值。
        let budget = scan_budget(scope, scan_level);
        let scan = cabin_fs_win::search_contents_locally(
            roots, recursive, &phrase, filter, options, budget, cancel,
        )?;
        let report = ContentScanReport {
            scanned: scan.scanned,
            truncated: scan.truncated,
            index_unavailable,
            index_covered: false,
        };
        hits = cabin_fs_win::content_search_entries(scan.paths, roots, recursive, filter, options, cancel)?;
        return Ok((Arc::new(hits.into_iter().map(Arc::new).collect()), Some(report)));
    }
    let hits: SearchEntries = Arc::new(hits.into_iter().map(Arc::new).collect());
    if hits.is_empty() {
        return Ok((hits, None));
    }
    // 索引给了命中就不做本地回退（回退条件仍是 `hits.is_empty()`）。但 Windows Search
    // 只查它收录过的位置，这份结果并不覆盖整盘：把范围限制带到状态栏，免得用户把
    // 「没找到」当成「确实没有」。
    let report = ContentScanReport {
        scanned: 0,
        truncated: false,
        index_unavailable,
        index_covered: true,
    };
    Ok((hits, Some(report)))
}

pub(super) fn sorted_entries(mut hits: Vec<(i32, Arc<Entry>)>) -> SearchEntries {
    sort_search_hits(&mut hits);
    Arc::new(hits.into_iter().map(|(_, entry)| entry).collect())
}

/// 搜索结果的先后顺序：分数降序，同分忽略大小写按名字升序。
pub(super) fn search_hit_order(
    left: &(i32, Arc<Entry>),
    right: &(i32, Arc<Entry>),
) -> std::cmp::Ordering {
    right
        .0
        .cmp(&left.0)
        .then_with(|| folded_name_cmp(&left.1.name, &right.1.name))
}

/// 分数降序，同分按名字。
///
/// 名字比较**不做 `to_lowercase()`**：旧写法给每条命中分配一个折叠串，几万条结果
/// 每发布一次就是几万次堆分配（发布节拍是 200 ms，等于持续给分配器施压）。
/// 这里用惰性小写迭代器逐字符比较，比较次数是 O(n log n) 但一次分配都没有。
/// 搜索标签的标题，与地址栏同一句话：「查询 - “目录”中的搜索结果」。
///
/// 原生 Win11 的搜索标签保留被搜索目录的名字；只写查询会让并排的搜索标签分不清
/// 各自搜的是哪里。`fallback` 是标签原来的文件夹名，拿不到起点路径时用它。
pub(in crate::explorer) fn search_tab_title(
    query: &str,
    scope: SearchScope,
    root: Option<&Path>,
    fallback: &str,
) -> String {
    let query = query.trim();
    let location = if scope == SearchScope::AllDrives {
        scope.label().to_string()
    } else {
        root.and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| fallback.to_string())
    };
    if query.is_empty() {
        tr_args("“{location}”中的搜索结果", &[("location", &location)])
    } else {
        tr_args(
            "{query} - “{location}”中的搜索结果",
            &[("query", query), ("location", &location)],
        )
    }
}

pub(in crate::explorer) fn sort_search_hits(hits: &mut [(i32, Arc<Entry>)]) {
    hits.sort_unstable_by(search_hit_order);
}

/// 把后追加的命中排好并与已排序前缀归并；`sorted` 记录已排好的前缀长度。
///
/// 发布快照每 200 ms 就做一次，全量重排是 O(总命中 × log 总命中)，结果越多越像
/// 持续给 CPU 上刑；这里只对新到的一批排序，再线性归并进已排好的前缀。
/// 满了之后每次发布的成本是 O(总数) 的搬移，而不是再排一遍。
pub(in crate::explorer) fn sort_appended_search_hits(
    hits: &mut Vec<(i32, Arc<Entry>)>,
    sorted: &mut usize,
) {
    let sorted_len = (*sorted).min(hits.len());
    if sorted_len == hits.len() {
        return;
    }
    if sorted_len == 0 {
        sort_search_hits(hits);
        *sorted = hits.len();
        return;
    }
    let mut prefix = std::mem::take(hits);
    let mut tail = prefix.split_off(sorted_len);
    sort_search_hits(&mut tail);
    hits.reserve(prefix.len() + tail.len());
    let mut left = prefix.into_iter().peekable();
    let mut right = tail.into_iter().peekable();
    loop {
        match (left.peek(), right.peek()) {
            (Some(left_item), Some(right_item)) => {
                // 相等时先取已在前面的项，保持已发布项的先后不跳。
                if search_hit_order(right_item, left_item).is_lt() {
                    hits.extend(right.next());
                } else {
                    hits.extend(left.next());
                }
            }
            (Some(_), None) => {
                hits.extend(left.by_ref());
                break;
            }
            (None, Some(_)) => {
                hits.extend(right.by_ref());
                break;
            }
            (None, None) => break,
        }
    }
    *sorted = hits.len();
}

/// 大小写不敏感的名字比较，不分配折叠串。
///
/// 绝大多数文件名是纯 ASCII：直接按字节折叠比较，省掉逐字符 `char::to_lowercase()`
/// （它的 Unicode 分支在每次比较里都要走一遍）。含非 ASCII 时仍走原来的 Unicode
/// 折叠，顺序与旧实现一致。
pub(super) fn folded_name_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    if left.is_ascii() && right.is_ascii() {
        return left
            .bytes()
            .map(|byte| byte.to_ascii_lowercase())
            .cmp(right.bytes().map(|byte| byte.to_ascii_lowercase()));
    }
    left.chars()
        .flat_map(char::to_lowercase)
        .cmp(right.chars().flat_map(char::to_lowercase))
}

/// 遍历搜索的并行目录数。
///
/// 上限 4：机械盘上更多的随机读只会互相拖慢（实测 8 线程比 4 线程没有额外收益），
/// 4 条线程已经够把 SSD 的队列深度用起来。核数不够就按核数。
pub(super) fn search_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |threads| threads.get().min(4))
}

/// 搜索结束时的状态栏文案。
///
/// 带上"已扫描 N 项"：遍历式搜索没有索引，用户看不到进度，至少要能判断
/// "这么快就搜完"是真搜完了还是这个目录本来就小。
pub(in crate::explorer) fn search_summary(
    query: &str,
    matched: usize,
    stats: SearchStats,
    scope: SearchScope,
) -> String {
    // 「所有磁盘」要说出来：同样一句话，搜一个文件夹和搜整机是完全不同的代价。
    let suffix = match scope {
        SearchScope::CurrentFolder => String::new(),
        SearchScope::CurrentFolderOnly => tr("，范围：仅当前文件夹").to_string(),
        SearchScope::AllDrives => tr("，范围：所有磁盘").to_string(),
    };
    if matched == 0 {
        tr_args(
            "没有找到与「{query}」匹配的项目（已扫描 {scanned} 项{suffix}）",
            &[
                ("query", query),
                ("scanned", &stats.scanned.to_string()),
                ("suffix", &suffix),
            ],
        )
    } else {
        tr_args(
            "「{query}」：{matched} 个项目（已扫描 {scanned} 项{suffix}）",
            &[
                ("query", query),
                ("matched", &matched.to_string()),
                ("scanned", &stats.scanned.to_string()),
                ("suffix", &suffix),
            ],
        )
    }
}

/// 正文搜索的状态栏文案。
///
/// 本地回退扫描受预算限制：被截断时必须说明"只扫了前 N 项"，否则用户会把
/// "没找到"当成"确实没有"。索引命中时 `scan.index_covered` 为真，说明结果只覆盖
/// 索引收录的位置。
pub(in crate::explorer) fn content_search_summary(
    matched: usize,
    scope: SearchScope,
    scan: Option<ContentScanReport>,
) -> String {
    let count = matched.to_string();
    let scope_label = scope.label();
    let Some(scan) = scan else {
        return tr_args(
            "文件内容搜索找到 {count} 个项目 · {scope}",
            &[("count", &count), ("scope", scope_label)],
        );
    };
    let scanned = scan.scanned.to_string();
    // 两件事都要说清：索引不可用解释「为什么走本地扫描」，预算截断提醒「结果可能不全」。
    let detail = match (scan.index_unavailable, scan.truncated) {
        (true, true) => tr_args(
            "系统索引不可用，已扫描前 {scanned} 项，结果可能不完整",
            &[("scanned", &scanned)],
        ),
        (true, false) => {
            tr_args("系统索引不可用，已改用本地扫描 {scanned} 项", &[("scanned", &scanned)])
        }
        (false, true) => tr_args(
            "已扫描前 {scanned} 项，结果可能不完整",
            &[("scanned", &scanned)],
        ),
        // 索引有命中时不做本地回退：结果只覆盖索引收录的位置，必须让用户看到范围限制。
        (false, false) if scan.index_covered => {
            tr("结果仅覆盖系统索引收录的位置").to_string()
        }
        (false, false) => String::new(),
    };
    if detail.is_empty() {
        return tr_args(
            "文件内容搜索找到 {count} 个项目 · {scope}",
            &[("count", &count), ("scope", scope_label)],
        );
    }
    tr_args(
        "文件内容搜索找到 {count} 个项目 · {scope}（{detail}）",
        &[("count", &count), ("scope", scope_label), ("detail", &detail)],
    )
}

/// 全盘搜索的根：本地盘根 + 能列出来的映射网络盘。
///
/// 网络盘的遍历会真的走网络，所以这段只在搜索的后台线程里跑（`run_search` 的
/// `spawn_background` 内）；断线的映射盘由 `remote_search_roots` 的短预算探测跳过，
/// 不让 SMB 超时拖住整轮搜索。空光驱、RAM 盘等仍由 `DriveInfo::is_search_scope` 排除，
/// 不要在这里另写一份判断。
pub(in crate::explorer) fn local_search_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = drives()
        .into_iter()
        .filter(|drive| drive.is_search_scope())
        .map(|drive| drive.path)
        .collect();
    roots.extend(cabin_fs_win::remote_search_roots());
    roots
}
