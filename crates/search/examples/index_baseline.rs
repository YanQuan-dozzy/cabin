//! 整卷索引**查询**的纯逻辑基线：10 万行合成索引上跑 `search_index`。
//!
//! 用法：`cargo run --release -p cabin-search --example index_baseline`
//!
//! 只测 `cabin-search::search_index` 的扫描 / 打分 / 命中还原（用实现 `IndexedVolume`
//! 的内存假索引），不含建索引的 MFT / USN / 磁盘 I/O。结果记录在
//! 改动查询或索引扫描实现后重跑对照。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cabin_core::entry::{Entry, FileAttrs, FileTime};
use cabin_core::id::EntryId;
use cabin_core::ports::CancelToken;
use cabin_search::{search_index, IndexedVolume, Query, SearchOptions};

/// 索引总行数（含第 0 行卷根，根不参与搜索）。
const ROWS: usize = 100_000;

/// 确定性的线性同余发生器：不引 `rand`，每次运行数据完全相同。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        self.0
    }
}

/// 一行索引：折叠名给匹配用，原名与元数据给命中还原用。
struct Row {
    folded: String,
    raw: String,
    attrs: FileAttrs,
    size: u64,
    modified: FileTime,
}

/// 与 `cabin-fs-win::VolumeIndex` 同一套 `IndexedVolume` 契约的内存实现。
struct SyntheticIndex {
    root: PathBuf,
    root_id: Arc<EntryId>,
    rows: Vec<Row>,
}

impl SyntheticIndex {
    fn new() -> Self {
        let root = PathBuf::from(r"C:\");
        let root_id = Arc::new(EntryId::from_path(root.as_path()));
        let mut rng = Lcg(0x2026_1217);
        let mut rows = Vec::with_capacity(ROWS);
        // 第 0 行固定是卷根：`search_index` 从第 1 行开始扫。
        rows.push(Row {
            folded: r"c:\".to_string(),
            raw: r"C:\".to_string(),
            attrs: FileAttrs(FileAttrs::DIRECTORY.0),
            size: 0,
            modified: FileTime(0),
        });
        for index in 1..ROWS {
            let is_dir = rng.next().is_multiple_of(19);
            let stem = match rng.next() % 5 {
                0 => format!("Report_{:05}", index),
                1 => format!("report-{}-{index}", rng.next() % 997),
                2 => format!("资料_{:04}_{index}", rng.next() % 100),
                3 => format!("Scan_{:04}", rng.next() % 50),
                _ => format!("notes_{index}"),
            };
            let ext = ["txt", "pdf", "png", "jpg", "docx", "zip"][(rng.next() % 6) as usize];
            let raw = if is_dir {
                format!("{stem}_dir")
            } else {
                format!("{stem}.{ext}")
            };
            rows.push(Row {
                folded: raw.to_lowercase(),
                raw,
                attrs: if is_dir {
                    FileAttrs(FileAttrs::DIRECTORY.0)
                } else {
                    FileAttrs::default()
                },
                size: rng.next() % 8_000_000,
                modified: FileTime(133_000_000_000_000_000 + (rng.next() % 90_000_000_000) as i64),
            });
        }
        Self {
            root,
            root_id,
            rows,
        }
    }
}

impl IndexedVolume for SyntheticIndex {
    fn root(&self) -> &Path {
        &self.root
    }

    fn rows(&self) -> u32 {
        self.rows.len() as u32
    }

    fn folded_name(&self, row: u32) -> Option<&str> {
        self.rows.get(row as usize).map(|row| row.folded.as_str())
    }

    fn raw_name(&self, row: u32) -> Option<String> {
        self.rows.get(row as usize).map(|row| row.raw.clone())
    }

    fn attributes(&self, row: u32) -> FileAttrs {
        self.rows
            .get(row as usize)
            .map_or_else(FileAttrs::default, |row| row.attrs)
    }

    fn live(&self, row: u32) -> bool {
        (row as usize) < self.rows.len()
    }

    fn entry(&self, row: u32) -> Option<Entry> {
        let row = self.rows.get(row as usize)?;
        let path = self.root.join(&row.raw);
        let mut entry = Entry::new(
            EntryId::from_path(path.as_path()),
            row.raw.clone(),
            Arc::clone(&self.root_id),
            row.attrs,
        );
        entry.size = row.size;
        entry.mtime = row.modified;
        Some(entry)
    }

    fn size(&self, row: u32) -> Option<u64> {
        self.rows.get(row as usize).map(|row| row.size)
    }

    fn modified(&self, row: u32) -> Option<FileTime> {
        self.rows.get(row as usize).map(|row| row.modified)
    }
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1_000.0
}

fn main() {
    let index = SyntheticIndex::new();
    let options = SearchOptions::default();
    let queries = [
        ("普通词", "report"),
        ("通配符", "*.pdf"),
        ("筛选组合", "ext:txt size:>5m"),
        ("正则", r"regex:^report_\d{5}\.(png|jpg)$"),
    ];
    println!("== 整卷索引查询 {} 行（内存假索引，不含建索引 I/O）==", ROWS - 1);
    for (label, text) in queries {
        let query = Query::parse(text).unwrap_or_else(|| panic!("查询应有效：{text}"));
        let run = || {
            let cancel = CancelToken::new();
            let mut batches = 0usize;
            let stats = search_index(
                &index,
                &query,
                &options,
                &cancel,
                &mut |_hits, _scanned| batches += 1,
            );
            (stats.matched, batches)
        };
        // 预热一次，再跑 5 轮取平均。
        let (matched, batches) = run();
        let mut elapsed = Duration::ZERO;
        for _ in 0..5 {
            let started = Instant::now();
            let _ = run();
            elapsed += started.elapsed();
        }
        println!(
            "{label:<12} {:>8.2} ms   命中 {:>6} 条   批次 {:>4}   {text}",
            millis(elapsed / 5),
            matched,
            batches
        );
    }
}
