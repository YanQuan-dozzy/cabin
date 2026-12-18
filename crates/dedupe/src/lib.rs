//! # cabin-dedupe
//!
//! 重复文件检测。**思路**参考 czkawka 的分阶段筛选，实现自己写：
//! 它的源码是 AGPL，一行都不能搬；这里只用「先排除不可能相同、再逐层缩小」这个算法结构。
//!
//! ## 三个阶段
//!
//! 1. **按文件大小分组**：大小不同的文件内容必然不同，一次 `stat` 就能排除绝大多数文件，
//!    不读一个字节；
//! 2. **头尾块快速哈希**：同大小里绝大多数文件只差开头或结尾，读两块（默认各 4 KiB）
//!    就能拆开。文件不大于两块时「头尾块」就是整个文件，直接算全文件哈希；
//! 3. **全文件哈希**：只剩「同大小且头尾相同」的候选，按块流式读，不把整文件放进内存。
//!
//! 目录遍历与后两个阶段的文件读取 / 哈希都按 CPU 并行（[`ScanOptions::threads`]，
//! `0` 自动、上限 8）：遍历用共享目录栈，读文件按任务下标回收结果，分组与输出顺序
//! 与线程调度无关。遍历阶段不查硬链接身份，只对同大小分组按需补查。
//!
//! 三个阶段都过完还相同，才认为是一组重复。
//!
//! ## 跳过规则
//!
//! - **软链接 / 重解析点**：跟进去会成环，而且链接指向的内容在别处还会被扫到一次；
//! - **云占位符**（OneDrive 等）：读它会把文件从云端拉下来，用户只是查重却付了流量；
//! - **不可读文件**：权限不足、枚举途中被删都是常态，跳过继续，计数留给 UI 说明；
//! - **硬链接**：同一份数据挂多个名字，删掉一个不省空间。按 `(卷, 文件索引)` 只留第一次
//!   见到的那条路径，其余计为别名。
//!
//! ## 结果与进度
//!
//! 结果按「组」返回：[`DuplicateGroup`] 里一个建议保留项 + 其余候选（按路径排序），
//! 可回收空间 = 大小 × 候选数。建议保留的是**修改时间最早**的那份（同时刻按路径），
//! 因为最旧的那份最可能是原件。
//!
//! 取消与进度复用 `cabin_core::ports` 的 [`CancelToken`](cabin_core::ports::CancelToken)
//! 与 [`ProgressSink`](cabin_core::ports::ProgressSink)，不另造一套：
//! `on_progress(done, total)` 的 `total` 在当前阶段未知时为 0；换阶段时 `done` 会从头计，
//! 所以 `done` 变小就表示「进入下一阶段」。
//!
//! 平台相关的东西（文件身份、云属性）都收在 [`FileProbe`] 后面，测试注入假 probe 即可。

pub mod hash;
pub mod probe;
pub mod scan;
pub mod selection;

#[cfg(test)]
pub(crate) mod testutil;

pub use hash::Digest;
pub use probe::{
    FileIdentity, FileProbe, ProbeOutcome, ProbedFile, SkipReason, StdProbe, WithIdentity,
};
pub use scan::{
    Candidate, DuplicateFile, DuplicateGroup, ScanOptions, ScanReport, ScanStats, scan,
    scan_with_probe,
};
pub use selection::{DeletionSelection, DeletionSummary};
