use super::*;

/// 后台线程的状态：本进程已经建好的卷索引。
///
/// 每次复用前确认根目录身份。卷仍在时由 USN 回放补足变化；
/// 没有可用日志的卷在新进程中重新扫描。
pub(super) struct Worker {
    /// 卷索引，键是 [`volume_key`]（大小写与尾斜杠已归一）。
    /// 被取消的目录扫描进度：下次补建同一块卷时接着扫，不再从零重扫整卷。
    pub(super) paused_scans: HashMap<String, PendingScan>,
    ///
    /// 键必须和 `ready` / `unusable` 用同一套归一化：`C:\` 与 `c:/` 是同一块卷，
    /// 用原始 `PathBuf` 当键会让这两个写法各建一份索引、各自占一份内存。
    pub(super) volumes: HashMap<String, VolumeIndex>,
    pub(super) ready: Arc<RwLock<HashSet<String>>>,
    pub(super) building: Arc<AtomicBool>,
    /// 最近一次扫描进展的时间，与 `IndexHost::heartbeat` 同一份。
    pub(super) heartbeat: Arc<AtomicU64>,
    /// 本次会话不再尝试建索引的卷：没有 USN 日志的卷（非 NTFS / 读不到日志）建好也
    /// 刷不新，回放又说明索引已经不可信。记下来免得每一轮搜索都整卷重建一次。
    pub(super) unusable: Arc<RwLock<HashSet<String>>>,
    /// 已经给过一次重建机会的过期卷。日志被重建 / 游标过期时整卷重扫有机会修好，
    /// 但只给一次：第二次仍然过期就判死，避免每轮搜索都扫一遍整卷。
    pub(super) stale_retry: HashSet<String>,
    /// 补建索引的取消令牌与排队标记，见 [`WarmGate`]。
    pub(super) warm_cancel: Arc<Mutex<WarmGate>>,
    /// 每块卷的索引状态，见 [`IndexHost::status`]。
    pub(super) statuses: Arc<RwLock<HashMap<String, IndexStatus>>>,
}

/// `building` 的进出哨兵：工作线程真正开始补建时置位，离开 `warm` 时复位。
///
/// 用 drop guard 而不是在函数末尾手写复位：`warm` 里会跑整卷扫描，一旦 panic，
/// 手写的复位就被跳过，之后每一轮搜索都会以为「正在建索引」而永久退回遍历。
pub(super) struct BuildingGuard {
    pub(super) building: Arc<AtomicBool>,
    pub(super) heartbeat: Arc<AtomicU64>,
}

impl BuildingGuard {
    pub(super) fn new(building: Arc<AtomicBool>, heartbeat: Arc<AtomicU64>) -> Self {
        // 先写心跳再置位：`is_building` 先读 `building`（Acquire），看到 true 时
        // 心跳必须已经是新的，否则会把它当成过期标记当场复位。
        heartbeat.store(now_millis(), Ordering::Release);
        building.store(true, Ordering::Release);
        Self { building, heartbeat }
    }
}

impl Drop for BuildingGuard {
    fn drop(&mut self) {
        self.heartbeat.store(0, Ordering::Release);
        self.building.store(false, Ordering::Release);
    }
}

impl Worker {
    pub(super) fn run(mut self, requests: Receiver<Request>) {
        // 换盘 / 换序列号 / 拔掉的 U 盘会留下永远读不到的快照。启动时清一次就够了：
        // 放在后台线程上做，不和第一次搜索抢时间。
        prune_snapshots();
        let mut deferred = None;
        loop {
            let request = match deferred.take() {
                Some(request) => request,
                None => match requests.try_recv() {
                    Ok(request) => request,
                    Err(mpsc::TryRecvError::Empty) => {
                        // 被搜索让路的补建在这里续上：先把通道里排队的搜索全处理完
                        // （上面 try_recv 已取空），空闲时再给任务换一份新令牌继续扫。
                        if self.resume_warm() {
                            self.warm(&requests, &mut deferred);
                            continue;
                        }
                        match requests.recv() {
                            Ok(request) => request,
                            Err(_) => break,
                        }
                    }
                    Err(mpsc::TryRecvError::Disconnected) => break,
                },
            };
            match request {
                Request::Search(job) => self.serve(job),
                Request::Warm => self.warm(&requests, &mut deferred),
            }
        }
    }

    /// 有没有被搜索让路、等空闲续建的补建任务。有就换一份未取消的令牌并准备好。
    pub(super) fn resume_warm(&self) -> bool {
        let Ok(mut gate) = self.warm_cancel.lock() else {
            return false;
        };
        if gate.halted || gate.queued || !gate.pending || gate.tasks.is_empty() {
            return false;
        }
        gate.token = CancelToken::new();
        true
    }

    pub(super) fn serve(&mut self, job: SearchJob) {
        let SearchJob {
            roots,
            scope,
            query,
            options,
            cancel,
            sink,
            mode,
        } = job;
        let mut total = SearchStats::default();
        let mut indexed = 0usize;

        for root in &roots {
            if cancel.is_cancelled() {
                total.cancelled = true;
                break;
            }
            let base = total.scanned;
            let mut emit = |hits: Vec<Hit>, scanned: usize| {
                let _ = sink.send(Event::Batch {
                    hits,
                    scanned: base + scanned,
                });
            };
            // 目录范围：索引答不了时退回遍历这个目录，而不是退回整卷。
            let walk_root = scope.as_deref().unwrap_or(root.as_path());
            let prepared = match mode {
                #[cfg(test)]
                Mode::Build => self.prepare(root, &cancel, &sink),
                // 只查已经可信的索引：回放说明它不可信就去掉，这一轮交给遍历。
                Mode::Ready => self.refresh(root, &cancel),
            };
            if cancel.is_cancelled() {
                total.cancelled = true;
                break;
            }
            let stats = if prepared {
                let volume = self
                    .volumes
                    .get(&volume_key(root))
                    .expect("准备阶段已插入");
                let scoped = match scope.as_deref() {
                    Some(dir) => {
                        search_index_in(volume, dir, &query, &options, &cancel, &mut emit)
                    }
                    None => Some(search_index(volume, &query, &options, &cancel, &mut emit)),
                };
                match scoped {
                    // 索引回答不了这个目录（被排除 / 已失效）：这一轮退回遍历，
                    // 与「索引没就绪」完全一致，不能静默给出 0 个结果。
                    None => search_tree(walk_root, &query, &options, &cancel, &mut emit),
                    Some(stats) => {
                        indexed += 1;
                        stats
                    }
                }
            } else {
                // 非 NTFS / 没有读权限：退回目录遍历。语义与单目录搜索完全一致。
                search_tree(walk_root, &query, &options, &cancel, &mut emit)
            };
            total.scanned += stats.scanned;
            total.matched += stats.matched;
            if stats.cancelled {
                total.cancelled = true;
                break;
            }
        }

        let _ = sink.send(Event::Done {
            stats: total,
            indexed,
        });
    }

    /// 这卷能不能做 USN 增量：只打开卷并 `QUERY` 日志，不做任何枚举。
    ///
    /// 早于 [`Self::prepare`] 问这一句，是为了避免"整卷扫描完才发现没有日志"：
    /// 没有日志的索引建好就开始过期，扫出来的东西照样要丢。
    pub(super) fn journal_available(root: &Path) -> bool {
        let Ok(mut volume) = usn::Volume::open_changes(root) else {
            return false;
        };
        // 只查，不创建、不扩大日志（见 `usn::Volume::journal`）。
        volume.journal(&CancelToken::new()).is_ok()
    }

    /// 后台补建索引。任务从共享的 [`WarmGate`] 任务表里取：正在建时新排进来的卷会
    /// 在卷与卷之间接着做；被搜索让路或用户取消时当前卷放回队首，不会丢。
    ///
    /// 用户点「重建索引」的任务带 `rebuild` 标记：先撤掉判死结论、一次性重建机会与
    /// 内存里的旧索引，再无条件整卷扫一遍。
    pub(super) fn warm(&mut self, requests: &Receiver<Request>, deferred: &mut Option<Request>) {
        let _building =
            BuildingGuard::new(Arc::clone(&self.building), Arc::clone(&self.heartbeat));
        // 进度事件没人看：接收端一丢，`send` 就静默失败。
        let (sink, _) = mpsc::channel();
        // 用闸里的共享令牌：搜索发查询时只取消令牌让路，进度留在 `paused_scans`，
        // 搜索结束后 `run` 会换一份新令牌继续扫。
        let cancel = match self.warm_cancel.lock() {
            Ok(mut gate) => {
                gate.queued = false;
                gate.pending = true;
                gate.token.clone()
            }
            // 锁只在赋值期间短暂持有，中毒说明工作线程崩了：退化成一份不可取消的令牌。
            Err(_) => CancelToken::new(),
        };
        loop {
            // 有新请求进来先处理搜索：后台建索引不该让用户等它跑完。
            if let Ok(request) = requests.try_recv() {
                *deferred = Some(request);
                break;
            }
            if cancel.is_cancelled() {
                // 用户已经继续输入或点了取消：这一轮让路，不能记 `unusable`——
                // 主动让路不等于这卷建不出索引。
                break;
            }
            let task = match self.warm_cancel.lock() {
                Ok(mut gate) => gate.take_task(),
                Err(_) => None,
            };
            let Some(task) = task else {
                break;
            };
            let root = task.root;
            if task.rebuild {
                // 重建要先把上一轮的结论清掉：`warm_skips` 会跳过已就绪与已判死的卷，
                // 不清就等于「点了重建什么都不发生」。
                self.reset_verdict(&root);
            } else if self.warm_skips(&root) {
                continue;
            }
            if self.total_heap_bytes() >= WARM_HEAP_BUDGET {
                // 预算已满：这一轮不再建其余卷，清掉待办免得自动续建空转。
                if let Ok(mut gate) = self.warm_cancel.lock() {
                    gate.tasks.clear();
                    gate.pending = false;
                }
                break;
            }
            // 先探一次 USN 日志再做整卷扫描：非提权路径的 `prepare` 会先 `build_scanned`
            // 把整卷递归一遍，扫完才发现没有日志再整份 `forget`——那份扫描纯属白烧
            //（映射网络盘上还会真的走网络）。日志拿不到就直接记 `unusable`。
            if !Self::journal_available(&root) {
                self.mark_unusable(&root, IndexProblem::NoJournal);
                continue;
            }
            let built = self.prepare(&root, &cancel, &sink)
                && self
                    .volumes
                    .get(&volume_key(&root))
                    .is_some_and(|volume| volume.has_journal);
            if !built && cancel.is_cancelled() {
                let mut gate = self.warm_cancel.lock().ok();
                let halted = gate.as_ref().is_none_or(|gate| gate.halted);
                if let Some(gate) = gate.as_mut() {
                    if halted {
                        // 用户取消：状态退回「尚未建立」，卷留在表里供下次普通补建续扫。
                        gate.push_task(root.clone(), false);
                    } else {
                        // 搜索让路：放回队首，搜索结束后自动续建。
                        gate.requeue_front(root.clone());
                    }
                }
                if halted {
                    self.set_state(&root, VolumeIndexState::NotBuilt);
                }
                break;
            }
            if !built {
                // 建不出来（非 NTFS / 不可读 / 超预算）或没有 USN 日志：建好也刷不新，
                // 这一轮会话就不用它，别让搜索读到过期的结果。
                self.forget(&root);
                self.mark_unusable(&root, IndexProblem::Unreadable);
            }
        }
        // 收尾：还有待办且没被用户叫停就保持 `pending`，`run` 空闲时会自动续建；
        // 队列清空（全部做完 / 预算已满）或用户取消时收掉标记。
        if let Ok(mut gate) = self.warm_cancel.lock() {
            gate.queued = false;
            gate.pending = !gate.halted && !gate.tasks.is_empty();
        }
    }

    /// 撤掉一个卷的旧索引、判死结论与一次性重建机会（用户明确要求重建时用）。
    pub(super) fn reset_verdict(&mut self, root: &Path) {
        let key = volume_key(root);
        self.forget(root);
        // 用户明确要求重建：之前被取消的旧扫描进度也不能再接着用。
        self.paused_scans.remove(&key);
        self.stale_retry.remove(&key);
        if let Ok(mut unusable) = self.unusable.write() {
            unusable.remove(&key);
        }
    }

    /// 记下「这个卷建不出可用索引」以及原因，随后每一轮搜索都跳过它。
    pub(super) fn mark_unusable(&self, root: &Path, problem: IndexProblem) {
        let key = volume_key(root);
        if let Ok(mut unusable) = self.unusable.write() {
            unusable.insert(key);
        }
        self.set_state(root, VolumeIndexState::Unavailable(problem));
    }

    /// 改一块卷的状态，保留已经记下的建立时间。
    pub(super) fn set_state(&self, root: &Path, state: VolumeIndexState) {
        if let Ok(mut statuses) = self.statuses.write() {
            statuses
                .entry(volume_key(root))
                .or_insert(IndexStatus::NOT_BUILT)
                .state = state;
        }
    }

    pub(super) fn is_unusable(&self, root: &Path) -> bool {
        self.unusable
            .read()
            .is_ok_and(|unusable| unusable.contains(&volume_key(root)))
    }


    /// 补建要不要跳过这个根：已就绪（索引就在内存里）与已判死（建好也刷不新）
    /// 都不该再整卷扫一遍——前者白扫，后者每轮搜索都会重排一次。
    pub(super) fn warm_skips(&self, root: &Path) -> bool {
        self.is_unusable(root) || self.volumes.contains_key(&volume_key(root))
    }

    pub(super) fn total_heap_bytes(&self) -> usize {
        self.volumes
            .values()
            .map(|volume| volume.index.heap_bytes())
            .sum()
    }

    /// 查一个已经就绪的卷：身份还在、日志能回放，才算可信。
    pub(super) fn refresh(&mut self, root: &Path, cancel: &CancelToken) -> bool {
        enum State {
            Fresh,
            Cancelled,
            /// 索引不再可信。`rebuildable` 为真表示整卷重建有机会修好
            /// （日志被重建 / 游标过期），只有没有可回放日志的卷才直接判死。
            Stale { rebuildable: bool },
        }

        if self
            .volumes
            .get(&volume_key(root))
            .is_some_and(|volume| !root_still_current(root, volume))
        {
            self.forget(root);
            self.mark_unusable(root, IndexProblem::Unreadable);
            return false;
        }
        let heartbeat = Arc::clone(&self.heartbeat);
        let state = match self.volumes.get_mut(&volume_key(root)) {
            None => return false,
            // 没有可回放的日志，索引建好那一刻就开始过期；重扫也换不来增量能力。
            Some(volume) if !volume.has_journal => State::Stale { rebuildable: false },
            Some(volume) => match apply_journal(volume, cancel, &heartbeat) {
                JournalStatus::Current => State::Fresh,
                JournalStatus::Interrupted => State::Cancelled,
                // 日志被重建 / 游标过期：索引不再可信，但整卷重扫可以修好。
                JournalStatus::Invalid => State::Stale { rebuildable: true },
            },
        };
        match state {
            State::Fresh => {
                // 重建 / 回放成功后清掉一次性机会，下次再过期还能再修。
                self.stale_retry.remove(&volume_key(root));
                true
            }
            State::Cancelled => false,
            State::Stale { rebuildable } if rebuildable => {
                self.drop_stale(root, IndexProblem::Stale, true)
            }
            State::Stale { .. } => self.drop_stale(root, IndexProblem::NoJournal, false),
        }
    }

    /// 丢掉过期索引并决定要不要留一次重建机会。
    ///
    /// 阈值是一次：日志被重建 / 游标过期可以靠整卷重扫修复，但同一卷连续两次都
    /// 过期就说明重扫也治不好，记进 `unusable`，不再每轮搜索都扫一遍整卷。
    pub(super) fn drop_stale(&mut self, root: &Path, problem: IndexProblem, rebuildable: bool) -> bool {
        let key = volume_key(root);
        self.forget(root);
        if rebuildable && self.stale_retry.insert(key) {
            // 重建留给 [`Self::warm`]：这里不主动整卷扫，否则每一轮搜索都会变慢。
            return false;
        }
        self.mark_unusable(root, problem);
        false
    }

    /// 丢掉一个根的索引，同时撤掉「已就绪」标记。
    pub(super) fn forget(&mut self, root: &Path) {
        let key = volume_key(root);
        self.volumes.remove(&key);
        if let Ok(mut ready) = self.ready.write() {
            ready.remove(&key);
        }
        // 索引不在内存里了，状态退回「尚未建立」；建立时间留着，
        // 设置页仍能说清这块盘上一次是什么时候建的。
        self.set_state(root, VolumeIndexState::NotBuilt);
    }

    pub(super) fn mark_ready(&mut self, root: &Path) {
        let key = volume_key(root);
        if let Ok(mut ready) = self.ready.write() {
            ready.insert(key);
        }
        if let Ok(mut statuses) = self.statuses.write() {
            statuses.insert(
                volume_key(root),
                IndexStatus {
                    state: VolumeIndexState::Ready,
                    built_at: Some(SystemTime::now()),
                },
            );
        }
    }

    /// 保证 `root` 在缓存里。返回 `false` 表示这个根用不了索引。
    pub(super) fn prepare(&mut self, root: &Path, cancel: &CancelToken, sink: &Sender<Event>) -> bool {
        if self
            .volumes
            .get(&volume_key(root))
            .is_some_and(|volume| !root_still_current(root, volume))
        {
            self.forget(root);
        }
        let elevated = is_elevated();
        let heartbeat = Arc::clone(&self.heartbeat);
        if let Some(volume) = self.volumes.get_mut(&volume_key(root)) {
            // 每次搜索前回放一遍 USN：文件增删改名立刻可见，代价是一次
            // `FSCTL_READ_USN_JOURNAL`（没有变更时几乎为零）。
            // 普通权限句柄也能读日志（`FSCTL_READ_UNPRIVILEGED_USN_JOURNAL`），
            // 所以这里不按提权门控——否则非提权会话会一直拿建索引那一刻的旧结果。
            if volume.has_journal {
                match apply_journal(volume, cancel, &heartbeat) {
                    JournalStatus::Current => return true,
                    JournalStatus::Interrupted => return false,
                    JournalStatus::Invalid => {}
                }
                // 日志被重建 / 游标过期：索引不可信，下面重建。
            } else {
                return true;
            }
        }
        self.forget(root);
        if cancel.is_cancelled() {
            // 让路 / 取消：扫描进度留在 `paused_scans`，状态仍算「建立中」（待续建），
            // 不要退回「尚未建立」让人以为这块盘从来没开始建。
            self.set_state(root, VolumeIndexState::Building);
            return false;
        }
        // 从这里开始真的扫盘：设置页要能看出这块盘正在建立（`Ready` 之外的第二种「有活」）。
        self.set_state(root, VolumeIndexState::Building);
        let _ = sink.send(Event::Indexing {
            root: root.to_path_buf(),
            indexed: 0,
        });

        let built = if elevated {
            match self.load_snapshot(root, cancel) {
                Some(volume) => Ok(volume),
                None if cancel.is_cancelled() => return false,
                // MFT 只有 NTFS 有，非 NTFS 卷上先问一句能省掉一次注定失败的 FSCTL 尝试；
                // 快照仍照读——那是我们自己的格式，与文件系统无关。
                None if !crate::drives::is_ntfs(root) => {
                    self.build_scanned(root, cancel, sink)
                }
                // MFT 失败（非 NTFS / 权限不足）也要退回扫描，不能直接判为“用不了”。
                None => self.build_elevated(root, cancel, sink).or_else(|error| {
                    if cancel.is_cancelled() {
                        Err(error)
                    } else {
                        self.build_scanned(root, cancel, sink)
                    }
                }),
            }
        } else {
            self.build_scanned(root, cancel, sink)
        };

        match built {
            Ok(volume) if !cancel.is_cancelled() && root_still_current(root, &volume) => {
                if volume.has_journal && elevated {
                    // 落盘失败不影响本次搜索：下次重建即可。
                    if let Some(path) = snapshot_path(root, volume.serial) {
                        let _ = volume.save(&path);
                    }
                }
                self.volumes.insert(volume_key(root), volume);
                self.mark_ready(root);
                true
            }
            // 建不出来（被取消 / 非 NTFS / 不可读）：取消是「等会儿接着建」，状态留
            // 在「建立中」；其余情况退回「尚未建立」，要不要判死由调用方决定。
            _ => {
                self.set_state(
                    root,
                    if cancel.is_cancelled() {
                        VolumeIndexState::Building
                    } else {
                        VolumeIndexState::NotBuilt
                    },
                );
                false
            }
        }
    }

    pub(super) fn build_elevated(
        &self,
        root: &Path,
        cancel: &CancelToken,
        sink: &Sender<Event>,
    ) -> usn::Result<VolumeIndex> {
        let mut last = 0usize;
        let heartbeat = Arc::clone(&self.heartbeat);
        build_from_mft(
            root,
            true,
            true,
            cancel,
            &mut |indexed| {
                heartbeat.store(now_millis(), Ordering::Release);
                if indexed.saturating_sub(last) >= PROGRESS_ROWS {
                    last = indexed;
                    let _ = sink.send(Event::Indexing {
                        root: root.to_path_buf(),
                        indexed,
                    });
                }
            },
        )
    }

    pub(super) fn build_scanned(
        &mut self,
        root: &Path,
        cancel: &CancelToken,
        sink: &Sender<Event>,
    ) -> usn::Result<VolumeIndex> {
        let key = volume_key(root);
        let mut scan = match self.paused_scans.remove(&key) {
            Some(scan) if scan.matches_root(root) => scan,
            _ => PendingScan::begin(root, cancel)?,
        };
        let mut last = 0usize;
        let heartbeat = Arc::clone(&self.heartbeat);
        let outcome = scan.advance(cancel, &mut |indexed| {
            heartbeat.store(now_millis(), Ordering::Release);
            if indexed.saturating_sub(last) >= PROGRESS_ROWS {
                last = indexed;
                let _ = sink.send(Event::Indexing {
                    root: root.to_path_buf(),
                    indexed,
                });
            }
        });
        let volume = match outcome {
            Ok(Some(volume)) => volume,
            // 被取消：留着已扫部分，下一轮补建从剩下的目录继续，别从零重扫。
            Ok(None) => {
                self.paused_scans.insert(key, scan);
                return Err(cabin_core::ports::PortError::Cancelled.into());
            }
            Err(error) => return Err(error),
        };
        let _ = sink.send(Event::Indexing {
            root: root.to_path_buf(),
            indexed: volume.index.len(),
        });
        Ok(volume)
    }

    /// 从磁盘快照恢复：卷序列号、根目录引用号和日志 id 必须一致。
    pub(super) fn load_snapshot(&self, root: &Path, cancel: &CancelToken) -> Option<VolumeIndex> {
        cancel.check().ok()?;
        let snapshot_root = crate::native::volume_root(root)?;
        let (serial, id, attributes) = crate::native::identity(&snapshot_root).ok()?;
        let path = snapshot_path(root, serial)?;
        let mut volume = VolumeIndex::load(&path).ok()?;
        if attributes & crate::native::REPARSE != 0
            || !matches_identity(&volume, serial, id)
            || !volume
                .root
                .to_string_lossy()
                .eq_ignore_ascii_case(&root.to_string_lossy())
        {
            return None;
        }
        matches!(
            apply_journal(&mut volume, cancel, &self.heartbeat),
            JournalStatus::Current
        )
        .then_some(volume)
    }
}
