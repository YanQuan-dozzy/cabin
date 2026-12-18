//! 单测公用的小工具：临时目录与清理。
//!
//! 不引 `tempfile`：标准库拼一个唯一目录就够了。
//! 位置在 `std::env::temp_dir()` 下，用「进程号 + 纳秒 + 计数器」保证并行测试不撞名。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static SEQ: AtomicU64 = AtomicU64::new(0);

/// 建一个空目录，调用方负责 [`cleanup`]。
pub(crate) fn temp_root(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "cabin-dedupe-{tag}-{}-{nanos}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("建临时目录");
    root
}

pub(crate) fn cleanup(root: &Path) {
    // 失败就让系统清理：测试已经跑完，这里不值得 panic。
    let _ = std::fs::remove_dir_all(root);
}
