//! 「图库」的数据来源：递归枚举「图片」已知文件夹，只收图片与视频。
//!
//! 原生图库走 Windows 索引；Cabin 没有订阅照片索引，只能自己走目录树。取舍写在
//! 首屏比原生慢，换来的是不依赖
//! 索引服务、离线目录与网络重定向目录也能用。
//!
//! 只读本地路径（不碰 COM），可以单测；返回的 `Entry` 与目录枚举完全同构，
//! 图标、缩略图、排序、右键菜单都复用现有通路。

use std::path::{Path, PathBuf};

use cabin_core::entry::{Entry, FileAttrs};
use cabin_core::ports::{CancelToken, PortError, PortResult};

use crate::enumerate_dir;

/// 一个目录树里有多少层就展开多少层。隐藏 / 系统 / 重解析点目录不跟，避免把
/// `AppData`、OneDrive 占位符或链接环卷进来。
pub fn gallery_entries(root: &Path, cancel: &CancelToken) -> PortResult<Vec<Entry>> {
    let mut media = Vec::new();
    gallery_entries_streaming(root, cancel, usize::MAX, |batch| {
        media.extend(batch);
        true
    })?;
    Ok(media)
}

/// 分批枚举：每攒够 `batch_size` 条媒体回调一次（最后不足一批也会回调）。
///
/// 图库要「边扫边显示」：等整棵「图片」树扫完才出第一屏，大库会长时间只有一个
/// 「正在读取…」。回调返回 `false` 表示调用方要求停止（例如已经切走）。
/// 每批（含尾批）回传前都会检查取消：`annotate` 为云文件打开属性句柄后，
/// 扫描要能在切走时立刻停下，而不是再交出一批迟到结果。
pub fn gallery_entries_streaming(
    root: &Path,
    cancel: &CancelToken,
    batch_size: usize,
    on_batch: impl FnMut(Vec<Entry>) -> bool,
) -> PortResult<()> {
    let workers = gallery_worker_count(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1));
    gallery_entries_streaming_with_workers(root, cancel, batch_size, workers, on_batch)
}

/// 并行遍历目录树的线程数上限：8 足够盖住目录枚举（元数据 + 偶尔的云属性查询）的延迟，
/// 再往上只是在网络盘 / 机械盘上互相排队。返回 1 时走顺序遍历，不创建线程。
fn gallery_worker_count(available: usize) -> usize {
    available.clamp(1, 8)
}

/// 指定遍历线程数的入口：`workers <= 1` 走原有顺序路径，其余用共享目录栈 + 通道。
///
/// 顺序与并行两条路径都保持「每批不超过 `batch_size`、取消在批次前生效」的契约；
/// 并行时批内顺序由线程调度决定（图库按日期分组排序，不依赖遍历顺序）。
pub fn gallery_entries_streaming_with_workers(
    root: &Path,
    cancel: &CancelToken,
    batch_size: usize,
    workers: usize,
    on_batch: impl FnMut(Vec<Entry>) -> bool,
) -> PortResult<()> {
    if workers <= 1 {
        return gallery_entries_streaming_serial(root, cancel, batch_size, on_batch);
    }
    gallery_entries_streaming_parallel(root, cancel, batch_size, workers, on_batch)
}

/// 原来的单线程遍历：逐目录深度优先，一个目录读完再读下一个。
fn gallery_entries_streaming_serial(
    root: &Path,
    cancel: &CancelToken,
    batch_size: usize,
    mut on_batch: impl FnMut(Vec<Entry>) -> bool,
) -> PortResult<()> {
    // 0 会在每个文件后都回调，没有意义；按 1 兜底。
    let batch_size = batch_size.max(1);
    cancel.check()?;
    let mut batch: Vec<Entry> = Vec::with_capacity(batch_size.min(256));
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        cancel.check()?;
        let entries = match enumerate_dir(&dir, cancel) {
            Ok(entries) => entries,
            // 取消是用户意图，必须一路传出去；单个子目录没权限只跳过它。
            Err(PortError::Cancelled) => return Err(PortError::Cancelled),
            Err(_) => continue,
        };
        for mut entry in entries {
            if entry.is_dir {
                if let Some(path) = gallery_child_dir(&entry) {
                    pending.push(path);
                }
            } else if cabin_core::gallery::is_media_name(entry.name()) {
                // 只给媒体文件补云状态：图库之前完全不标注，仅联机照片会被当成普通文件
                // 请求缩略图（`listing_thumbnails` 只在 `cloud` 为未就绪时才跳过），
                // 可能触发下载。这里失败不改变条目，也不会把整批扫描变成错误。
                // 标注只在这一处做，UI 的批次接收不再重复标注。`cloud` 模块按平台门控，
                // 非 Windows 构建里图库本来就没有云状态。
                #[cfg(windows)]
                crate::cloud::annotate(&mut entry);
                batch.push(entry);
                if batch.len() >= batch_size {
                    // 每批回传前重新确认一次：`annotate` 会为云文件打开属性句柄，
                    // 大图库扫到一半被切走时要尽快退出。
                    if !flush_batch(&mut batch, batch_size.min(256), cancel, &mut on_batch)? {
                        return Ok(());
                    }
                }
            }
        }
    }
    if !batch.is_empty() {
        // 尾批同样先确认取消：取消可能落在最后一个目录的中途（`annotate` 已经开了
        // 属性句柄），不能因为「只剩最后一批」就把它交出去。
        flush_batch(&mut batch, batch_size.min(256), cancel, &mut on_batch)?;
    }
    Ok(())
}

/// 并行遍历：工作线程共享一棵待展开的目录栈，把媒体条目成块送进通道；
/// 调用线程在通道另一端重新攒成 `batch_size` 并逐批回调（回调与取消都只在调用线程上）。
///
/// 为什么共享栈 + 通道而不是按子树切分：图库的目录树深浅差很大（「图片」下往往有一两个
/// 大目录挂很多年份子目录），静态切分会让其余线程早早闲着；共享栈让谁空了谁去领下一个目录。
fn gallery_entries_streaming_parallel(
    root: &Path,
    cancel: &CancelToken,
    batch_size: usize,
    workers: usize,
    mut on_batch: impl FnMut(Vec<Entry>) -> bool,
) -> PortResult<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::sync::{Condvar, Mutex};

    let batch_size = batch_size.max(1);
    cancel.check()?;

    struct Queue {
        dirs: Vec<PathBuf>,
        /// 正在读目录的线程数；为 0 且栈空表示可以收工。
        active: usize,
    }

    let queue = Mutex::new(Queue {
        dirs: vec![root.to_path_buf()],
        active: 0,
    });
    let ready = Condvar::new();
    let stop = AtomicBool::new(false);
    let (sender, receiver) = mpsc::channel::<Vec<Entry>>();
    // 线程内攒多少条发一次：太小会让通道成为热点，太大则小目录要等凑批才出现在首屏。
    let chunk = batch_size.clamp(1, 64);

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let sender = sender.clone();
            let queue = &queue;
            let ready = &ready;
            let stop = &stop;
            scope.spawn(move || {
                let mut local: Vec<Entry> = Vec::new();
                loop {
                    if stop.load(Ordering::Acquire) || cancel.is_cancelled() {
                        break;
                    }
                    let dir = {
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
                    let Some(dir) = dir else { break };
                    let mut children = Vec::new();
                    let mut aborted = false;
                    match enumerate_dir(&dir, cancel) {
                        Ok(entries) => {
                            for mut entry in entries {
                                if stop.load(Ordering::Acquire) || cancel.is_cancelled() {
                                    aborted = true;
                                    break;
                                }
                                if entry.is_dir {
                                    if let Some(path) = gallery_child_dir(&entry) {
                                        children.push(path);
                                    }
                                } else if cabin_core::gallery::is_media_name(entry.name()) {
                                    // 与顺序路径一致：云状态标注只给真正收进图库的媒体做，
                                    // 失败不改变条目，也不会把整批扫描变成错误。
                                    #[cfg(windows)]
                                    crate::cloud::annotate(&mut entry);
                                    local.push(entry);
                                    if local.len() >= chunk {
                                        let batch = std::mem::take(&mut local);
                                        if sender.send(batch).is_err() {
                                            // 调用方已结束（回调要求停止 / 取消后丢弃接收端）。
                                            aborted = true;
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                        Err(PortError::Cancelled) => aborted = true,
                        // 单个子目录没权限只跳过它，与顺序路径相同。
                        Err(_) => {}
                    }
                    if !local.is_empty() && !aborted {
                        let batch = std::mem::take(&mut local);
                        if sender.send(batch).is_err() {
                            aborted = true;
                        }
                    }
                    {
                        let mut guard = queue.lock().unwrap_or_else(|error| error.into_inner());
                        // 先交还子目录再减 active：否则等待者会先看到「栈空 + active 归零」而退出。
                        guard.dirs.extend(children);
                        guard.active -= 1;
                        ready.notify_all();
                    }
                    if aborted {
                        break;
                    }
                }
            });
        }
        drop(sender);

        let mut result: PortResult<()> = Ok(());
        let mut batch: Vec<Entry> = Vec::with_capacity(batch_size.min(256));
        let mut stopped_early = false;
        'consume: for chunk_entries in receiver {
            for entry in chunk_entries {
                batch.push(entry);
                if batch.len() >= batch_size {
                    match flush_batch(&mut batch, batch_size.min(256), cancel, &mut on_batch) {
                        Ok(true) => {}
                        Ok(false) => {
                            result = Ok(());
                            stopped_early = true;
                            break 'consume;
                        }
                        Err(error) => {
                            result = Err(error);
                            stopped_early = true;
                            break 'consume;
                        }
                    }
                }
            }
        }
        if !stopped_early {
            if !batch.is_empty() {
                match flush_batch(&mut batch, batch_size.min(256), cancel, &mut on_batch) {
                    Ok(_) => {}
                    Err(error) => result = Err(error),
                }
            }
            if result.is_ok() {
                result = cancel.check();
            }
        }
        // 调用方不接了 / 出错了：通知仍在等目录的工作线程退出，接收端已随循环结束被丢弃，
        // 发送失败也会让它们尽快退出；`thread::scope` 在这里等待所有线程收尾。
        stop.store(true, Ordering::Release);
        {
            let _guard = queue.lock().unwrap_or_else(|error| error.into_inner());
            ready.notify_all();
        }
        result
    })
}

/// 回传一批并重置缓冲。返回 `false` 表示调用方要求停止。
///
/// 抽成函数是为了让「每批先检查取消」（含尾批）只有一处实现，也让这个顺序能被
/// 单测直接覆盖，不必在真实目录树上制造竞态。
fn flush_batch(
    batch: &mut Vec<Entry>,
    capacity: usize,
    cancel: &CancelToken,
    on_batch: &mut impl FnMut(Vec<Entry>) -> bool,
) -> PortResult<bool> {
    cancel.check()?;
    let delivered = on_batch(std::mem::take(batch));
    if delivered {
        *batch = Vec::with_capacity(capacity);
    }
    Ok(delivered)
}

/// 可以继续展开的子目录。与原生「不显示隐藏项」一致：隐藏项不参与图库。
fn gallery_child_dir(entry: &Entry) -> Option<PathBuf> {
    if entry.attrs.is_hidden()
        || entry.attrs.is_system()
        || entry.attrs.contains(FileAttrs::REPARSE_POINT)
    {
        return None;
    }
    entry.id.as_path().map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("工作区目录")
            .join("fixtures/FT-Fixture")
    }

    #[test]
    fn walks_subdirectories_and_keeps_only_media() {
        let entries = gallery_entries(&fixture_root(), &CancelToken::new()).expect("枚举素材目录");
        assert!(
            entries.len() >= 15,
            "素材目录里的图片和视频都应被收录，实际 {} 项",
            entries.len()
        );
        assert!(entries.iter().all(|entry| cabin_core::gallery::is_media_name(entry.name())));
        assert!(
            entries.iter().any(|entry| entry.name() == "照片-01.jpg"),
            "必须递归到子目录（04-缩略图）"
        );
        assert!(
            entries.iter().any(|entry| entry.name() == "sample.mp4"),
            "视频也要收"
        );
        assert!(
            !entries.iter().any(|entry| entry.name() == "README.txt"),
            "文本文档不能进图库"
        );
        // `parent` 必须指向真实所在目录：后面的打开、属性、删除都靠它。
        let photo = entries
            .iter()
            .find(|entry| entry.name() == "照片-01.jpg")
            .expect("照片-01.jpg");
        assert!(photo.parent.as_path().is_some_and(|path| path.ends_with("04-缩略图")));
    }

    #[test]
    fn cancelled_scan_returns_cancelled() {
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(
            gallery_entries(&fixture_root(), &cancel).unwrap_err(),
            PortError::Cancelled
        );
    }

    #[test]
    fn a_missing_root_yields_an_empty_gallery() {
        let missing = fixture_root().join("definitely-missing-9f3a");
        let entries = gallery_entries(&missing, &CancelToken::new()).expect("容错为空列表");
        assert!(entries.is_empty());
    }

    #[test]
    fn streaming_reports_media_in_batches() {
        let mut batches = 0usize;
        let mut names = Vec::new();
        gallery_entries_streaming(&fixture_root(), &CancelToken::new(), 2, |batch| {
            assert!(batch.len() <= 2, "每批不超过 batch_size");
            batches += 1;
            names.extend(batch.into_iter().map(|entry| entry.name().to_string()));
            true
        })
        .expect("分批枚举素材目录");
        assert!(batches > 1, "素材目录应当分成多批，实际 {batches} 批");
        assert!(names.iter().any(|name| name == "sample.mp4"));
        assert!(!names.iter().any(|name| name == "README.txt"));
    }

    #[test]
    fn a_batch_callback_can_stop_the_scan() {
        let mut seen = 0usize;
        gallery_entries_streaming(&fixture_root(), &CancelToken::new(), 1, |batch| {
            seen += batch.len();
            false
        })
        .expect("回调返回 false 是正常停止，不是错误");
        assert_eq!(seen, 1, "停止后不应再继续回调");
    }

    /// 素材目录不是同步根：媒体标注必须是空操作，普通文件的 `cloud` 保持 `None`。
    /// 真正的占位文件需要 OneDrive 等 CfAPI 客户端，只能在实机上核对。
    #[test]
    fn ordinary_media_keeps_no_cloud_state() {
        let entries = gallery_entries(&fixture_root(), &CancelToken::new()).expect("枚举素材目录");
        assert!(!entries.is_empty());
        if entries.iter().any(|entry| entry.cloud.is_some()) {
            // 仓库被放在 OneDrive 等同步根下时，标注会按 CfAPI 的真实状态填 `cloud`，
            // 「普通文件没有云状态」这条前提并不成立。明确跳过并说明原因，
            // 不要让断言在同步根上假失败，也不要用 `return` 假装通过。
            eprintln!("素材目录位于同步根内，跳过「普通文件无云状态」断言（需要干净的本地目录）");
            return;
        }
        assert!(
            entries.iter().all(|entry| entry.cloud.is_none()),
            "非占位文件的云状态必须留空"
        );
    }

    /// 一回调就要取消：下一批回传前必须停下，不能把整棵「图片」树扫完。
    #[test]
    fn cancelling_between_batches_stops_the_scan() {
        let cancel = CancelToken::new();
        let mut calls = 0usize;
        let result = gallery_entries_streaming(&fixture_root(), &cancel, 1, |_| {
            calls += 1;
            cancel.cancel();
            true
        });
        assert_eq!(result.unwrap_err(), PortError::Cancelled);
        assert_eq!(calls, 1, "取消后不应再回传批次");
    }

    /// 并行遍历与顺序遍历的结果集合一致（顺序由线程调度决定，图库按日期排序）。
    #[test]
    fn parallel_scan_collects_the_same_media_as_serial() {
        use std::collections::BTreeSet;

        let collect = |workers: usize| {
            let mut names = BTreeSet::new();
            gallery_entries_streaming_with_workers(
                &fixture_root(),
                &CancelToken::new(),
                3,
                workers,
                |batch| {
                    names.extend(batch.into_iter().map(|entry| {
                        entry.id.as_path().expect("本地媒体").to_path_buf()
                    }));
                    true
                },
            )
            .expect("枚举素材目录");
            names
        };
        let serial = collect(1);
        let parallel = collect(4);
        assert!(!serial.is_empty());
        assert_eq!(parallel, serial);
    }

    /// 并行路径同样在回调返回 false 时立即停止，不再回调第二批。
    #[test]
    fn parallel_scan_stops_when_callback_declines() {
        let mut calls = 0usize;
        gallery_entries_streaming_with_workers(
            &fixture_root(),
            &CancelToken::new(),
            1,
            4,
            |_| {
                calls += 1;
                false
            },
        )
        .expect("回调返回 false 是正常停止");
        assert_eq!(calls, 1, "停止后不应再回调");
    }

    /// 并行路径的取消与顺序路径同义：令牌已取消时直接返回 Cancelled。
    #[test]
    fn parallel_scan_respects_a_cancelled_token() {
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(
            gallery_entries_streaming_with_workers(&fixture_root(), &cancel, 2, 4, |_| true)
                .unwrap_err(),
            PortError::Cancelled
        );
    }

    /// 尾批同样走取消检查：否则切走后还会收到最后一批迟到结果。
    /// 直接测 `flush_batch`，不在真实目录树上制造「最后一刻取消」的竞态。
    #[test]
    fn a_cancelled_token_stops_the_trailing_batch() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut batch: Vec<Entry> = Vec::new();
        let mut delivered = false;
        let result = flush_batch(&mut batch, 2, &cancel, &mut |_| {
            delivered = true;
            true
        });
        assert_eq!(result.unwrap_err(), PortError::Cancelled);
        assert!(!delivered, "取消后不应回传尾批");
    }
}
