//! 纯逻辑性能基线（10k 条合成条目）：排序与查询匹配的耗时，可重复运行。
//!
//! 用法：`cargo run --release -p cabin-search --example perf_baseline`
//!
//! 只测 `cabin-core` 的排序与 `cabin-search` 的查询打分——它们不碰 Shell / 磁盘，
//! 数字只反映本机 CPU 与算法，不含 GUI 首屏、缩略图或索引 I/O。结果记录在
//! 改动排序 / 匹配实现后重跑对照。

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cabin_core::entry::{Entry, FileAttrs, FileTime};
use cabin_core::id::EntryId;
use cabin_core::sort::{
    sort_entries, FolderOrder, NaturalOrder, SortDirection, SortKey, SortSpec,
};
use cabin_search::Query;

const ENTRIES: usize = 10_000;

/// 确定性的线性同余发生器：不引 `rand`，每次运行数据完全相同。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        self.0
    }
}

fn dataset() -> Vec<Entry> {
    let root = Arc::new(EntryId::from_path(Path::new(r"C:\Perf")));
    let mut rng = Lcg(0x2026_1217);
    let mut entries = Vec::with_capacity(ENTRIES);
    for index in 0..ENTRIES {
        let is_dir = rng.next().is_multiple_of(19);
        let stem = match rng.next() % 5 {
            0 => format!("Report_{:05}", index),
            1 => format!("report-{}-{index}", rng.next() % 997),
            2 => format!("资料_{:04}_{index}", rng.next() % 100),
            3 => format!("Scan_{:04}", rng.next() % 50),
            _ => format!("notes_{index}"),
        };
        let ext = ["txt", "pdf", "png", "jpg", "docx", "zip"][(rng.next() % 6) as usize];
        let name = if is_dir {
            format!("{stem}_dir")
        } else {
            format!("{stem}.{ext}")
        };
        let path = format!("{}\\{}", root.as_path().expect("本地根").display(), name);
        let attrs = if is_dir {
            FileAttrs(FileAttrs::DIRECTORY.0)
        } else {
            FileAttrs::default()
        };
        let mut entry = Entry::new(
            EntryId::from_path(Path::new(&path)),
            name,
            Arc::clone(&root),
            attrs,
        );
        entry.size = rng.next() % 8_000_000;
        entry.mtime = FileTime(133_000_000_000_000_000 + (rng.next() % 90_000_000_000) as i64);
        entries.push(entry);
    }
    entries
}

/// 预热一次，再跑 `rounds` 轮取平均；每轮开始前由调用方把数据准备好（不计准备时间）。
fn timed(mut prepare: impl FnMut() -> Vec<Entry>, mut run: impl FnMut(Vec<Entry>), rounds: usize) -> Duration {
    run(prepare());
    let mut elapsed = Duration::ZERO;
    for _ in 0..rounds {
        let input = prepare();
        let started = Instant::now();
        run(input);
        elapsed += started.elapsed();
    }
    elapsed / rounds as u32
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn main() {
    let base = dataset();
    let names = NaturalOrder;

    let sort_cases = [
        ("名称 升序（自然序）", SortKey::Name, SortDirection::Ascending),
        ("修改日期 降序", SortKey::DateModified, SortDirection::Descending),
        ("大小 降序", SortKey::Size, SortDirection::Descending),
        ("类型 升序", SortKey::Type, SortDirection::Ascending),
    ];
    println!("== 排序 {} 条（每项 {:.2} 万次比较量级）==", ENTRIES, ENTRIES as f64 / 10_000.0);
    for (label, key, direction) in sort_cases {
        let spec = SortSpec {
            key,
            direction,
            folder_order: FolderOrder::FoldersFirst,
        };
        let time = timed(
            dataset,
            |mut entries| sort_entries(&mut entries, &spec, &names),
            5,
        );
        println!("{label:<20} {:>8.2} ms", millis(time));
    }

    let queries = [
        ("普通词", "report"),
        ("通配符", "*.pdf"),
        ("筛选组合", "ext:txt size:>5m"),
        ("正则", r"regex:^report_\d{5}\.(png|jpg)$"),
    ];
    println!("== 查询打分 {} 条 ==", ENTRIES);
    for (label, text) in queries {
        let query = Query::parse(text).unwrap_or_else(|| panic!("查询应有效：{text}"));
        let mut matches = 0usize;
        let time = timed(
            Vec::<Entry>::new,
            |_| {
                matches = base
                    .iter()
                    .filter(|entry| query.score(entry.name()).is_some())
                    .count();
            },
            10,
        );
        println!(
            "{label:<12} {:>8.3} ms   命中 {:>5} 条   {text}",
            millis(time),
            matches
        );
    }
}
