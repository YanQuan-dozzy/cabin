//! 多选解压的合并队列：一条 work 依次解多个归档。
//!
//! 为什么循环在 core：取消的边界（取消后尚未开始的包一个都不开始）、失败的隔离
//! （一个包失败只记这个包，其余继续）、以及「每个包的条目进度折成整批进度」都是语义，
//! 不依赖 Windows，可以在这里用 mock 单测。平台层只负责解一个包，UI 只负责起一条
//! work、显示一张进度卡与一个取消入口。
//!
//! 目标目录的新建、撞名编号与取消 / 失败时的清理仍归平台层的单包通路：这里不碰文件
//! 系统，也就不会和那条通路的清理规则打架。

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use crate::id::EntryId;
use crate::ports::{AbortHandle, PortError, PortResult, ProgressSink};

/// 合并队列里的一个归档。
#[derive(Clone, Debug)]
pub struct ExtractTarget {
    pub id: EntryId,
    /// 新建目标目录的主干名（包名去掉容器后缀，见 [`archive_folder_stem`](crate::archive::archive_folder_stem)）。
    pub stem: String,
    /// 提示里给用户看的文件名。
    pub name: String,
}

/// 合并队列的结果。
#[derive(Debug, Default)]
pub struct ExtractBatchOutcome {
    /// 成功解出的包：包名 + 新建的目录。顺序与选择一致。
    pub extracted: Vec<(String, PathBuf)>,
    /// 失败的包：包名 + 原因。取消造成的中断不进这里（见 [`Self::cancelled`]）。
    pub failures: Vec<(String, PortError)>,
    /// 用户取消：当前包按取消收尾，之后尚未开始的包一个都没开始。
    pub cancelled: bool,
    /// 因为取消而没开始的包数。
    pub skipped: usize,
}

/// 依次解压 `targets`，所有包共用同一个 `sink` 与 `abort`。
///
/// `extract_one` 每解一个包被调用一次，实现里复用单包解压的整条通路。返回的结果把
/// 成功与失败的包分开记：UI 据此报「已解压 N 个 / M 个失败」，而不是让第一个失败
/// 盖掉整批。
pub fn extract_batch(
    targets: &[ExtractTarget],
    sink: Box<dyn ProgressSink>,
    abort: &AbortHandle,
    mut extract_one: impl FnMut(
        &ExtractTarget,
        Box<dyn ProgressSink>,
        AbortHandle,
    ) -> PortResult<PathBuf>,
) -> ExtractBatchOutcome {
    let count = targets.len() as u64;
    // 平台层要一个 `'static` 的 sink（它会跟着文件操作交给 Shell STA），所以每个包
    // 交出去的只是共享句柄；持锁只发生在一次回调里，不会和 Shell 线程抢到超时。
    let sink = Arc::new(Mutex::new(sink));
    let mut outcome = ExtractBatchOutcome::default();
    for (index, target) in targets.iter().enumerate() {
        let index = index as u64;
        // 取消后不再开始新包：整批是一条 work，这里就是唯一的边界。
        if abort.is_cancelled() {
            outcome.cancelled = true;
            outcome.skipped = targets.len() - index as usize;
            break;
        }
        if count > 1 {
            let mut outer = lock(&sink);
            // 换包时先把整批进度推到这一包的起点，进度卡不会停在上一包的最后一条。
            // 单包不发这一条：第一次进度上报留给 Shell，卡片先显示「正在准备…」，
            // 与合并之前的表现一致。
            outer.on_progress(index, count);
            // 详情行显示当前包名：包内条目名不带包名，多选时分不清在解哪个包。
            outer.on_item_done(&target.id);
        }
        let forward = BatchSink {
            outer: Arc::clone(&sink),
            index,
            count,
        };
        match extract_one(target, Box::new(forward), abort.clone()) {
            Ok(folder) => outcome.extracted.push((target.name.clone(), folder)),
            // 取消不是失败：当前包已经按取消收尾（平台层收掉了空目录），剩下的不开始。
            Err(error) if error.is_cancelled() => {
                outcome.cancelled = true;
                outcome.skipped = targets.len() - index as usize - 1;
                break;
            }
            // 单个包失败只记这一条，队列继续解下一个。
            Err(error) => outcome.failures.push((target.name.clone(), error)),
        }
    }
    outcome
}

/// 把一个包的进度折进整批：每个包等权，包内条目进度是该包的完成比例。
///
/// 传给上层的是 `(index * total + done, count * total)`，比值等于
/// `(index + done / total) / count`。单包时 `index` 为 0、`count` 为 1，退化成原来的
/// `(done, total)`——单包解压的进度显示与合并之前一致。
struct BatchSink {
    outer: Arc<Mutex<Box<dyn ProgressSink>>>,
    index: u64,
    count: u64,
}

impl ProgressSink for BatchSink {
    fn on_progress(&mut self, done: u64, total: u64) {
        if total == 0 {
            // 分母未知：原样传「不确定」，别用 0 当分母伪造一个百分比。
            lock(&self.outer).on_progress(0, 0);
            return;
        }
        lock(&self.outer).on_progress(self.index * total + done, self.count * total);
    }

    fn on_item_done(&mut self, item: &EntryId) {
        lock(&self.outer).on_item_done(item);
    }
}

fn lock(sink: &Arc<Mutex<Box<dyn ProgressSink>>>) -> MutexGuard<'_, Box<dyn ProgressSink>> {
    // 中毒只可能来自一次 panic；进度回调不值得再 panic 一次。
    sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Call {
        Progress(u64, u64),
        Item(String),
    }

    /// 记录上层 sink 收到的每一次回调，用来核对整批进度的换算。
    #[derive(Default)]
    struct RecordingSink {
        calls: Arc<Mutex<Vec<Call>>>,
    }

    impl ProgressSink for RecordingSink {
        fn on_progress(&mut self, done: u64, total: u64) {
            self.calls.lock().unwrap().push(Call::Progress(done, total));
        }

        fn on_item_done(&mut self, item: &EntryId) {
            let name = item
                .as_path()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.calls.lock().unwrap().push(Call::Item(name));
        }
    }

    fn target(name: &str) -> ExtractTarget {
        let path = Path::new("/下载").join(name);
        ExtractTarget {
            id: EntryId::from(path.as_path()),
            stem: crate::archive::archive_folder_stem(name),
            name: name.to_string(),
        }
    }

    /// 上层 sink 收到的「当前包名」序列，用来核对每个包都真的轮到了。
    fn started_archives(calls: &[Call]) -> Vec<String> {
        calls
            .iter()
            .filter_map(|call| match call {
                Call::Item(name) => Some(name.clone()),
                Call::Progress(..) => None,
            })
            .collect()
    }

    fn progress_calls(calls: &[Call]) -> Vec<(u64, u64)> {
        calls
            .iter()
            .filter_map(|call| match call {
                Call::Progress(done, total) => Some((*done, *total)),
                Call::Item(_) => None,
            })
            .collect()
    }

    /// 一个包失败不能把整批带走：其余包照常解，失败只记在它自己名下。
    #[test]
    fn one_failed_archive_does_not_stop_the_rest() {
        let targets = vec![target("一.zip"), target("二.zip"), target("三.zip")];
        let sink = RecordingSink::default();
        let calls = Arc::clone(&sink.calls);
        let outcome = extract_batch(
            &targets,
            Box::new(sink),
            &AbortHandle::default(),
            |target, _, _| {
                if target.name == "二.zip" {
                    return Err(PortError::Io("磁盘已满".into()));
                }
                Ok(PathBuf::from(format!("/tmp/{}", target.stem)))
            },
        );

        assert_eq!(outcome.extracted.len(), 2, "其余两个包应当照常解出");
        assert_eq!(outcome.extracted[0].0, "一.zip");
        assert_eq!(outcome.extracted[1].0, "三.zip");
        assert_eq!(outcome.failures.len(), 1);
        assert_eq!(outcome.failures[0].0, "二.zip");
        assert!(outcome.failures[0].1.to_string().contains("磁盘已满"));
        assert!(!outcome.cancelled);
        assert_eq!(outcome.skipped, 0);
        let started = started_archives(&calls.lock().unwrap());
        assert_eq!(started, ["一.zip", "二.zip", "三.zip"], "每个包都要轮到");
    }

    /// 一上来就取消：一个包都不该开始，且取消不算失败。
    #[test]
    fn cancelling_before_the_first_archive_starts_nothing() {
        let targets = vec![target("一.zip"), target("二.zip"), target("三.zip")];
        let abort = AbortHandle::default();
        abort.cancel();
        let mut started = 0;
        let outcome = extract_batch(
            &targets,
            Box::new(RecordingSink::default()),
            &abort,
            |_, _, _| {
                started += 1;
                Ok(PathBuf::from("/tmp/不该出现"))
            },
        );

        assert_eq!(started, 0, "取消后尚未开始的包不能开始");
        assert!(outcome.extracted.is_empty());
        assert!(outcome.failures.is_empty(), "取消不是失败");
        assert!(outcome.cancelled);
        assert_eq!(outcome.skipped, 3);
    }

    /// 解到一半取消：当前包按取消收尾，后面的包一个都不开始。
    #[test]
    fn cancelling_midway_does_not_start_the_remaining_archives() {
        let targets = vec![target("一.zip"), target("二.zip"), target("三.zip")];
        let abort = AbortHandle::default();
        let mut started = Vec::new();
        let outcome = extract_batch(
            &targets,
            Box::new(RecordingSink::default()),
            &abort,
            |target, _, _| {
                started.push(target.name.clone());
                if target.name == "二.zip" {
                    // 用户在第二个包解压期间按了 Esc：Shell 用 Cancelled 收尾这一包。
                    abort.cancel();
                    return Err(PortError::Cancelled);
                }
                Ok(PathBuf::from(format!("/tmp/{}", target.stem)))
            },
        );

        assert_eq!(started, ["一.zip", "二.zip"], "第三个包不该开始");
        assert_eq!(outcome.extracted.len(), 1);
        assert_eq!(outcome.extracted[0].0, "一.zip");
        assert!(outcome.failures.is_empty(), "取消不算失败");
        assert!(outcome.cancelled);
        assert_eq!(outcome.skipped, 1);
    }

    /// 每个包的条目进度折进整批：比值单调不减，最后一包解完就是 100%。
    #[test]
    fn progress_of_each_archive_is_folded_into_one_bar() {
        let targets = vec![target("一.zip"), target("二.zip")];
        let sink = RecordingSink::default();
        let calls = Arc::clone(&sink.calls);
        let outcome = extract_batch(
            &targets,
            Box::new(sink),
            &AbortHandle::default(),
            |target, mut sink, _| {
                // 每个包内部各报两条：半包、整包。直接透传会让进度条各走一遍 0→100%。
                sink.on_progress(1, 2);
                sink.on_progress(2, 2);
                Ok(PathBuf::from(format!("/tmp/{}", target.stem)))
            },
        );

        assert_eq!(outcome.extracted.len(), 2);
        let ratios: Vec<f64> = progress_calls(&calls.lock().unwrap())
            .into_iter()
            .map(|(done, total)| done as f64 / total as f64)
            .collect();
        assert!(!ratios.is_empty());
        assert!(
            ratios.windows(2).all(|pair| pair[1] >= pair[0]),
            "整批进度不能倒退，实际 {ratios:?}"
        );
        assert_eq!(ratios.last().copied(), Some(1.0), "整批解完应当是 100%");
        // 第一包半条 → 1/4；第二包半条 → 3/4。
        assert!(ratios.contains(&0.25));
        assert!(ratios.contains(&0.75));
    }

    /// 单包不缩放：进度卡片仍按 Shell 的条目计数显示（合并前的语义）。
    #[test]
    fn a_single_archive_keeps_the_raw_item_progress() {
        let targets = vec![target("一.zip")];
        let sink = RecordingSink::default();
        let calls = Arc::clone(&sink.calls);
        let outcome = extract_batch(
            &targets,
            Box::new(sink),
            &AbortHandle::default(),
            |_, mut sink, _| {
                sink.on_progress(3, 7);
                Ok(PathBuf::from("/tmp/一"))
            },
        );

        assert_eq!(outcome.extracted.len(), 1);
        let calls = calls.lock().unwrap();
        assert_eq!(
            progress_calls(&calls),
            vec![(3, 7)],
            "单包的条目计数必须原样上报，且不额外插一条整批进度"
        );
        // 单包不在详情行回显包名：那是包内条目名的位置。
        assert!(
            !calls.iter().any(|call| matches!(call, Call::Item(_))),
            "单包不该伪造当前包名，实际 {calls:?}"
        );
    }

    /// 空选择不该凭空开一条 work。
    #[test]
    fn an_empty_batch_reports_nothing() {
        let outcome = extract_batch(
            &[],
            Box::new(RecordingSink::default()),
            &AbortHandle::default(),
            |_, _, _| {
                panic!("空选择不该解任何包");
            },
        );
        assert!(outcome.extracted.is_empty());
        assert!(outcome.failures.is_empty());
        assert!(!outcome.cancelled);
        assert_eq!(outcome.skipped, 0);
    }
}
