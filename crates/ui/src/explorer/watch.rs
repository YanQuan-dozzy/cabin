//! 目录变更监听：把 `ReadDirectoryChangesW` 的通知折算成刷新决策。
//!
//! 同一目录只允许一轮增量读取在途。读取未完成时按名称合并后续通知，避免旧结果覆盖新状态。
use cabin_core::reconcile::{name_key, split_change};
use cabin_fs_win::DirWatcher;

use super::*;

/// 读盘持续阻塞时收敛待处理名单，避免慢盘上积压无限多的文件名。
const MAX_PENDING_NAMES: usize = 4096;

enum NameChange {
    Remove(String),
    Read(String),
}

pub(super) enum WatchWork {
    Reload,
    Read {
        removed: Vec<String>,
        dirty: Vec<String>,
    },
}

/// 一轮导航内的目录对账队列。枚举与增量读取期间，后续通知保留在此处。
#[derive(Default)]
pub(super) struct WatchRefresh {
    names: HashMap<String, NameChange>,
    reload: bool,
    reading: bool,
    task: Option<ComponentTask>,
}

impl WatchRefresh {
    pub(super) fn queue(&mut self, change: DirChange) {
        if self.reload || change.reload {
            self.require_reload();
            return;
        }

        let (removed, dirty) = split_change(
            &change.added,
            &change.removed,
            &change.modified,
            &change.renamed,
        );
        // 批次内的删后重建由 `split_change` 处理；批次之间保留最后一次通知的动作和拼写。
        for name in removed {
            self.names.insert(name_key(&name), NameChange::Remove(name));
        }
        for name in dirty {
            self.names.insert(name_key(&name), NameChange::Read(name));
        }
        if self.names.len() > MAX_PENDING_NAMES {
            self.require_reload();
        }
    }

    pub(super) fn require_reload(&mut self) {
        self.reload = true;
        self.names.clear();
    }

    fn lose_read(&mut self) {
        self.finish();
        self.require_reload();
    }

    pub(super) fn next(&mut self) -> Option<WatchWork> {
        if self.task.as_ref().is_some_and(ComponentTask::is_rejected) {
            // 派发时已取走名称。结果进不了消息队列时，整扫才能补回这批变化。
            self.lose_read();
        }
        if self.reading {
            return None;
        }
        if std::mem::take(&mut self.reload) {
            return Some(WatchWork::Reload);
        }
        if self.names.is_empty() {
            return None;
        }
        self.reading = true;
        let mut removed = Vec::new();
        let mut dirty = Vec::new();
        for change in self.names.drain().map(|(_, change)| change) {
            match change {
                NameChange::Remove(name) => removed.push(name),
                NameChange::Read(name) => dirty.push(name),
            }
        }
        Some(WatchWork::Read { removed, dirty })
    }

    pub(super) fn track(&mut self, task: ComponentTask) {
        self.task = Some(task);
    }

    pub(super) fn finish(&mut self) -> bool {
        self.task = None;
        std::mem::take(&mut self.reading)
    }
}

impl Drop for WatchRefresh {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }
}

/// 监听线程已退出（`DirChange::lost`）时该做什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LostWatch {
    /// 过期监听的迟到消息。
    Ignore,
    /// 正在枚举：本轮结果就是最新的，不需要补读。
    Wait,
    /// 目录已经稳定：补一次整目录重读，把真实状态显示出来。
    Reload,
}

pub(super) fn lost_watch_action(revision: u64, current: u64, loading: bool) -> LostWatch {
    if revision != current {
        LostWatch::Ignore
    } else if loading {
        LostWatch::Wait
    } else {
        LostWatch::Reload
    }
}

/// 监听消息到达 UI 后该做什么。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WatchAction {
    /// 过期监听的迟到消息，或者这次变化不影响列表（净效果为空）。
    Ignore,
    /// 列表正在枚举：先攒到队列里，等 `Msg::Loaded` 之后再对账。
    Defer,
    /// 列表已经稳定：直接刷新。
    Reload,
}

pub(super) fn watch_action(revision: u64, current: u64, loading: bool, change: &DirChange) -> WatchAction {
    if revision != current || change.is_empty() {
        return WatchAction::Ignore;
    }
    if loading {
        WatchAction::Defer
    } else {
        WatchAction::Reload
    }
}

/// 名称和目录类型决定补全候选，普通内容写入无需触发枚举。
pub(super) fn affects_address_suggestions(change: &DirChange) -> bool {
    change.reload
        || !change.added.is_empty()
        || !change.removed.is_empty()
        || !change.renamed.is_empty()
}

/// 目录监听的生存期与原始通知丢失标记。
pub(super) struct DirectoryWatch {
    _watcher: DirWatcher,
    missed: Arc<AtomicBool>,
}

impl DirectoryWatch {
    pub(super) fn take_missed(&self) -> bool {
        self.missed.swap(false, Ordering::AcqRel)
    }
}

/// 为目录起一个变更监听，变化经组件消息队列回到 UI 线程。
///
/// 监听失败不影响浏览（退回手动 F5），所以只记日志、不在状态栏打扰用户。
pub(super) fn start_watch(
    path: &Path,
    revision: u64,
    completion: ComponentCompletion<Msg>,
) -> Option<DirectoryWatch> {
    let missed = Arc::new(AtomicBool::new(false));
    let signal = Arc::clone(&missed);
    let sink = move |change: DirChange| {
        if !completion.clone().complete(Msg::DirChanged { revision, change }) {
            signal.store(true, Ordering::Release);
        }
    };
    match DirWatcher::start(path, CancelToken::new(), sink) {
        Ok(watcher) => Some(DirectoryWatch {
            _watcher: watcher,
            missed,
        }),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "目录监听启动失败，退回手动刷新");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_name_changes_and_reload_invalidate_address_suggestions() {
        assert!(!affects_address_suggestions(&DirChange {
            modified: vec!["report.txt".into()],
            ..DirChange::default()
        }));
        assert!(affects_address_suggestions(&DirChange {
            renamed: vec![("old".into(), "New".into())],
            ..DirChange::default()
        }));
        assert!(affects_address_suggestions(&DirChange {
            reload: true,
            ..DirChange::default()
        }));
    }

    #[test]
    fn a_lost_watch_only_triggers_a_reload_when_the_listing_is_idle() {
        assert_eq!(lost_watch_action(3, 4, false), LostWatch::Ignore);
        assert_eq!(lost_watch_action(4, 4, true), LostWatch::Wait);
        assert_eq!(lost_watch_action(4, 4, false), LostWatch::Reload);
    }

    #[test]
    fn queued_batches_wait_for_the_reader_and_keep_the_latest_change_per_name() {
        let mut watch = WatchRefresh::default();
        watch.queue(DirChange {
            modified: vec!["report.txt".into()],
            ..DirChange::default()
        });
        assert!(matches!(watch.next(), Some(WatchWork::Read { .. })));

        watch.queue(DirChange {
            removed: vec!["other.txt".into()],
            renamed: vec![("report.txt".into(), "Report.TXT".into())],
            ..DirChange::default()
        });
        watch.queue(DirChange {
            added: vec!["Other.txt".into()],
            removed: vec!["Report.TXT".into()],
            ..DirChange::default()
        });

        assert!(watch.next().is_none());
        assert!(watch.finish());
        let Some(WatchWork::Read { removed, dirty }) = watch.next() else {
            panic!("等待中的目录变化应继续对账");
        };
        assert_eq!(removed, ["Report.TXT"]);
        assert_eq!(dirty, ["Other.txt"]);
        assert!(watch.finish());
        assert!(watch.next().is_none());
    }

    #[test]
    fn overflow_supersedes_queued_names_and_waits_for_the_reader() {
        let mut watch = WatchRefresh::default();
        watch.queue(DirChange {
            added: vec!["first.txt".into()],
            ..DirChange::default()
        });
        assert!(matches!(watch.next(), Some(WatchWork::Read { .. })));

        watch.queue(DirChange {
            added: vec!["queued.txt".into()],
            ..DirChange::default()
        });
        watch.queue(DirChange {
            reload: true,
            ..DirChange::default()
        });
        watch.queue(DirChange {
            modified: vec!["late.txt".into()],
            ..DirChange::default()
        });

        assert!(watch.next().is_none());
        assert!(watch.finish());
        assert!(matches!(watch.next(), Some(WatchWork::Reload)));
        assert!(watch.next().is_none());
    }

    #[test]
    fn lost_read_allows_an_authoritative_reload() {
        let mut watch = WatchRefresh::default();
        watch.queue(DirChange {
            added: vec!["in-flight.txt".into()],
            ..DirChange::default()
        });
        assert!(matches!(watch.next(), Some(WatchWork::Read { .. })));
        watch.queue(DirChange {
            removed: vec!["queued.txt".into()],
            ..DirChange::default()
        });

        watch.lose_read();

        assert!(!watch.finish());
        assert!(matches!(watch.next(), Some(WatchWork::Reload)));
        assert!(watch.next().is_none());
    }
}
