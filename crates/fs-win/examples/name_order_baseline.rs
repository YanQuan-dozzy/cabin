//! Windows 名称排序（`StrCmpLogicalW`）10k 条合成文件名的基线耗时。
//! 用法：`cargo run --release -p cabin-fs-win --example name_order_baseline`

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cabin_core::entry::{Entry, FileAttrs};
use cabin_core::id::EntryId;
use cabin_core::sort::{sort_entries, FolderOrder, SortDirection, SortKey, SortSpec};
use cabin_fs_win::WindowsNameOrder;

fn build(names: &[String]) -> Vec<Entry> {
    let parent = Arc::new(EntryId::from_path(Path::new(r"C:/Perf")));
    names
        .iter()
        .map(|name| {
            let path = format!(r"C:/Perf/{name}");
            let attrs = if name.ends_with("_dir") {
                FileAttrs(FileAttrs::DIRECTORY.0)
            } else {
                FileAttrs::default()
            };
            Entry::new(EntryId::from_path(Path::new(&path)), name.as_str(), Arc::clone(&parent), attrs)
        })
        .collect()
}

fn main() {
    let names: Vec<String> = (0..10_000)
        .map(|index| {
            if index % 19 == 0 {
                format!("Report_{index}_dir")
            } else {
                format!(
                    "{}_{index:05}.{}",
                    ["Report", "report", "Scan", "notes", "资料"][index % 5],
                    ["txt", "pdf", "png", "jpg", "docx"][index % 5]
                )
            }
        })
        .collect();
    let order = WindowsNameOrder;
    let spec = SortSpec {
        key: SortKey::Name,
        direction: SortDirection::Ascending,
        folder_order: FolderOrder::FoldersFirst,
    };
    // 预热
    sort_entries(&mut build(&names), &spec, &order);
    let mut total = Duration::ZERO;
    for _ in 0..5 {
        let mut data = build(&names);
        let started = Instant::now();
        sort_entries(&mut data, &spec, &order);
        total += started.elapsed();
    }
    let average = total / 5;
    println!(
        "WindowsNameOrder 10k 名称升序：{:.2} ms/轮（含 StrCmpLogicalW）",
        average.as_secs_f64() * 1000.0
    );
}
