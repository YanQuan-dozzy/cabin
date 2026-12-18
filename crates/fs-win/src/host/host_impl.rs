use super::*;

impl IndexHost {
    /// 进程唯一的宿主。第一次调用时起后台线程。
    pub fn shared() -> &'static Self {
        static HOST: OnceLock<IndexHost> = OnceLock::new();
        HOST.get_or_init(|| {
            let (requests, receiver) = mpsc::channel();
            let ready = Arc::new(RwLock::new(HashSet::new()));
            let building = Arc::new(AtomicBool::new(false));
            let heartbeat = Arc::new(AtomicU64::new(0));
            let unusable = Arc::new(RwLock::new(HashSet::new()));
            let warm_cancel = Arc::new(Mutex::new(WarmGate::new()));
            let statuses = Arc::new(RwLock::new(HashMap::new()));
            let worker = Worker {
                volumes: HashMap::new(),
                ready: Arc::clone(&ready),
                building: Arc::clone(&building),
                heartbeat: Arc::clone(&heartbeat),
                unusable: Arc::clone(&unusable),
                stale_retry: HashSet::new(),
                warm_cancel: Arc::clone(&warm_cancel),
                paused_scans: HashMap::new(),
                statuses: Arc::clone(&statuses),
            };
            std::thread::Builder::new()
                .name("cabin-index".into())
                .spawn(move || worker.run(receiver))
                .expect("索引线程创建失败");
            Self {
                requests,
                ready,
                building,
                heartbeat,
                unusable,
                warm_cancel,
                statuses,
            }
        })
    }

    /// 这个卷根是否有一份可信的索引。只读一次哈希表，可以在后台线程里逐根问。
    pub fn is_ready(&self, root: &Path) -> bool {
        self.ready
            .read()
            .is_ok_and(|ready| ready.contains(&volume_key(root)))
    }

    /// 是否有索引正在后台建立。
    ///
    /// 心跳兜底：`building` 为真但扫描超过 [`BUILD_HEARTBEAT_TIMEOUT_MS`] 没有任何进展，
    /// 说明索引线程可能卡在一个不返回的系统调用里、`BuildingGuard` 永远不放。这里
    /// 强制摘掉标记并取消它手里的令牌，界面不再永久停在「正在建索引」。真卡死的线程
    /// 仍占着宿主线程，但这一轮之后可以重新排队（兜底）。
    pub fn is_building(&self) -> bool {
        if !self.building.load(Ordering::Acquire) {
            return false;
        }
        if self.building_fresh() {
            return true;
        }
        self.release_stale_building();
        false
    }

    /// `building` 置位且心跳仍在阈值内。
    pub(super) fn building_fresh(&self) -> bool {
        self.building.load(Ordering::Acquire)
            && heartbeat_fresh(
                self.heartbeat.load(Ordering::Acquire),
                now_millis(),
            )
    }

    /// 摘掉一个心跳已过期的「正在建索引」标记，并取消旧一轮的令牌与排队标记。
    ///
    /// `enqueue_warm` 在持有闸锁时自己内联做同样的事（不能在这里再锁一次）。
    pub(super) fn release_stale_building(&self) {
        self.building.store(false, Ordering::Release);
        self.heartbeat.store(0, Ordering::Release);
        if let Ok(mut gate) = self.warm_cancel.lock() {
            gate.pending = false;
            gate.token.cancel();
        }
    }

    /// 这个卷是否已被判定「建不出可用索引」（没有 USN 日志 / 非 NTFS / 读不到）。
    ///
    /// 搜索每轮都会挑出「没就绪」的根交给 [`Self::warm`]；不排除这些根就等于
    /// 每敲一个字都重排一次注定失败（还会整卷扫一遍）的补建。
    pub fn is_unusable(&self, root: &Path) -> bool {
        self.unusable
            .read()
            .is_ok_and(|unusable| unusable.contains(&volume_key(root)))
    }

    /// 取消正在后台进行的整卷补建，让紧随其后的查询不必排在它后面。
    ///
    /// [`Self::search_ready`] 发查询前会自动调用一次；UI 在 `is_building()` 分支里
    /// 改为直接遍历时也要调用，否则整卷扫描会继续占着宿主线程和同一条盘。
    pub fn cancel_warm(&self) {
        if let Ok(gate) = self.warm_cancel.lock() {
            gate.cancel();
        }
    }

    /// 这个卷的索引状态快照（只读）。
    ///
    /// 只读一次哈希表：不建索引、不问盘、不排队。设置页每帧都会问一遍，
    /// 任何带副作用的实现都会让「打开设置」变成一次整盘扫描。
    pub fn status(&self, root: &Path) -> IndexStatus {
        self.statuses
            .read()
            .ok()
            .and_then(|statuses| statuses.get(&volume_key(root)).copied())
            .unwrap_or(IndexStatus::NOT_BUILT)
    }

    /// 请求重建这些卷的索引（设置页的「重建索引」）。
    ///
    /// 返回 `false` 表示已有一轮建索引在跑：这一次不排队。宿主只有一条线程，
    /// 排进队里只会让用户在两次整卷扫描后面各等一遍，而且用户看不到任何区别。
    ///
    /// 重建与后台补建共用同一份取消令牌：新的搜索（[`Self::search_ready`] 会先
    /// `cancel_warm`）与 [`Self::cancel_rebuild`] 都能让它立刻让路。
    pub fn rebuild(&self, roots: Vec<PathBuf>) -> bool {
        self.enqueue_warm(roots, true)
    }

    /// 取消正在进行的重建。
    ///
    /// 与 [`Self::cancel_warm`] 是同一份令牌：重建和后台补建共用一条宿主线程，
    /// 取消谁都是让整卷扫描尽早让路。被取消的卷不会记成「不可用」——
    /// 主动让路不等于这块盘建不出索引。
    pub fn cancel_rebuild(&self) {
        self.cancel_warm();
    }

    /// 发起一轮搜索：已就绪的卷查索引，其余根退回遍历（`Mode::Ready` 不会现场建索引）。
    pub fn search_ready(
        &self,
        roots: Vec<PathBuf>,
        query: Query,
        options: SearchOptions,
        cancel: CancelToken,
    ) -> IndexSearch {
        // 先让后台的整卷扫描让路：宿主只有一条线程，不取消的话这一轮查询要排在
        // 它后面（用户敲下一个字时那一轮就白等）。取消与查询入队在闸锁内一步完成，
        // 不会与并发的 `enqueue_warm` 交错成「取消了旧令牌、新令牌又排进来」。
        self.request(roots, None, query, options, cancel, Mode::Ready)
    }

    /// 目录内递归搜索：在 `volume` 的索引里只返回 `root` 之下的行。
    ///
    /// `volume` 是 `root` 所在的本地盘符根（`C:\`）——索引按卷建立，查的是那块卷的索引。
    /// 索引回答不了这个目录（不在索引里、建库时被排除、索引已不可信）时，工作线程退回
    /// 遍历 `root`，语义与 [`cabin_search::search_tree`] 完全一致。
    ///
    /// 为什么回退放在工作线程里：目录范围怎么落到索引行是索引的内部形状，UI 不该知道；
    /// 回退也在同一条线程上完成，UI 收到的批次不会被「先索引后遍历」拼成重复结果。
    pub fn search_ready_in(
        &self,
        volume: PathBuf,
        root: PathBuf,
        query: Query,
        options: SearchOptions,
        cancel: CancelToken,
    ) -> IndexSearch {
        self.request(vec![volume], Some(root), query, options, cancel, Mode::Ready)
    }

    /// 发起一轮搜索：`roots` 里的每个根各建（或复用）一份索引，建不了就走遍历。
    ///
    /// **只有集成式单测用**——生产路径必须走 [`Self::search_ready`]：用户敲字时
    /// 不能等一次整盘扫描。测试需要的是「确定性地先建索引再查」，不是这条 API 本身。
    #[cfg(test)]
    pub fn start_search(
        &self,
        roots: Vec<PathBuf>,
        query: Query,
        options: SearchOptions,
        cancel: CancelToken,
    ) -> IndexSearch {
        self.request(roots, None, query, options, cancel, Mode::Build)
    }

    /// 单测版 [`Self::search_ready_in`]：先建索引再按目录范围查。
    #[cfg(test)]
    pub fn start_search_in(
        &self,
        volume: PathBuf,
        root: PathBuf,
        query: Query,
        options: SearchOptions,
        cancel: CancelToken,
    ) -> IndexSearch {
        self.request(vec![volume], Some(root), query, options, cancel, Mode::Build)
    }

    pub(super) fn request(
        &self,
        roots: Vec<PathBuf>,
        scope: Option<PathBuf>,
        query: Query,
        options: SearchOptions,
        cancel: CancelToken,
        mode: Mode,
    ) -> IndexSearch {
        let (sink, events) = mpsc::channel();
        let request = Request::Search(SearchJob {
            roots,
            scope,
            query,
            options,
            cancel,
            sink,
            mode,
        });
        // `Mode::Ready` 的查询与「取消正在跑的补建」在闸锁内原子完成。
        // 测试用的 `Mode::Build` 不取消补建（它自己就要现场建索引）。
        let outcome = if matches!(mode, Mode::Ready) {
            match self.warm_cancel.lock() {
                Ok(gate) => {
                    gate.cancel();
                    self.requests.send(request)
                }
                Err(_) => self.requests.send(request),
            }
        } else {
            self.requests.send(request)
        };
        if let Err(error) = outcome {
            // 宿主线程已经退出（只可能是 panic）：给调用方一个终止事件，
            // 否则 UI 会一直停在"正在搜索…"。
            //
            // `cancelled: true` 是这条路上唯一能表达"索引走不通"的信号。消费端必须
            // 再核一次自己的令牌：只有自己的令牌也取消了才是用户取消，否则要把这些
            // 根退回遍历重跑，不能静默返回空结果。
            let Request::Search(job) = error.0 else {
                unreachable!("只有搜索请求会等事件");
            };
            let _ = job.sink.send(Event::Done {
                stats: SearchStats {
                    cancelled: true,
                    ..SearchStats::default()
                },
                indexed: 0,
            });
        }
        IndexSearch { events }
    }

    /// 让后台把这些卷的索引建出来，供下一轮搜索使用。本轮不会用到结果。
    ///
    /// 由调用方在「这一轮已经用遍历出完结果」之后调用：建索引是整盘扫描，
    /// 和正在进行的遍历抢同一条盘只会两边都变慢。`building` 要等工作线程真正开始
    /// 补建才置位——排在队列里的请求还没开始扫盘，不该让 UI 提前退回遍历。
    pub fn warm(&self, roots: Vec<PathBuf>) {
        self.enqueue_warm(roots, false);
    }

    /// 提交一轮后台建索引。`rebuild` 为真时工作线程会先撤掉判死结论与旧索引。
    ///
    /// 返回 `false` 只有三种：没有根、正在建索引（不再排队）、宿主线程已退出。
    pub(super) fn enqueue_warm(&self, roots: Vec<PathBuf>, rebuild: bool) -> bool {
        if roots.is_empty() {
            return true;
        }
        // 取消令牌、`pending` 与入队在同一把闸锁里检查 / 修改：两次 `rebuild` 同时
        // 进来也只会排一轮；正在跑的那一轮（`building` 为真）直接拒绝，免得换掉它
        // 手持的旧令牌变成取消不到的孤儿。
        let mut gate = match self.warm_cancel.lock() {
            Ok(gate) => gate,
            Err(_) => return false,
        };
        if self.building.load(Ordering::Acquire) {
            if self.building_fresh() {
                return false;
            }
            // 心跳过期：与 `is_building` 同一套兜底，复位后照常排新一轮（已持有闸锁）。
            self.building.store(false, Ordering::Release);
            self.heartbeat.store(0, Ordering::Release);
            gate.token.cancel();
            gate.pending = false;
        }
        if gate.pending {
            return false;
        }
        gate.token = CancelToken::new();
        gate.pending = true;
        if self.requests.send(Request::Warm { roots, rebuild }).is_err() {
            gate.pending = false;
            self.building.store(false, Ordering::Release);
            return false;
        }
        true
    }
}
