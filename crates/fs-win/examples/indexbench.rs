//! 整卷 / 大目录建索引的耗时基线。
//!
//! ```bash
//! cargo run -p cabin-fs-win --release --example indexbench -- C:\ readme
//! ```
//!
//! 输出三段：
//! 1. `build_from_scan`（普通权限路径，BFS 逐目录）的行数、耗时、每秒行数；
//! 2. 同一份索引上的一次查询（`search_index`）耗时；
//! 3. 索引快照落盘 / 读回的耗时——判断"下次启动直接用快照"值不值得。
//!
//! 只是测量工具，不进 `cargo test`：真实整卷扫描的时长取决于机器与盘上内容，
//! 不能当断言。10 万行的回归基线在 `fs-win` 的单测里（debug 构建）。

use std::path::PathBuf;
use std::time::Instant;

use cabin_core::ports::CancelToken;
use cabin_search::{Query, SearchOptions, search_index};

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().unwrap_or_else(|| "C:\\".to_string()));
    let text = args.next().unwrap_or_else(|| "readme".to_string());

    println!("root : {}", root.display());
    println!("query: {text}");

    let cancel = CancelToken::new();
    let started = Instant::now();
    let mut last_progress = 0usize;
    let volume = match cabin_fs_win::build_from_scan(&root, &cancel, &mut |rows| {
        last_progress = rows;
    }) {
        Ok(volume) => volume,
        Err(error) => {
            eprintln!("建索引失败：{error}");
            std::process::exit(1);
        }
    };
    let scan = started.elapsed();
    let rows = volume.index.len();
    let rows_per_sec = rows as f64 / scan.as_secs_f64().max(f64::EPSILON);
    println!(
        "scan : {rows} 行（进度回调最后 {last_progress}），{scan:?}，{rows_per_sec:.0} 行/秒，\
         拒绝访问目录 {}",
        volume.denied
    );

    let query = match Query::parse_detailed(&text) {
        Ok(Some(query)) => query,
        Ok(None) => {
            println!("空查询：不执行");
            return;
        }
        Err(error) => {
            eprintln!("查询语法有误：{}", error.message());
            std::process::exit(1);
        }
    };
    let options = SearchOptions::default();
    let started = Instant::now();
    let mut hits = 0usize;
    let mut on_batch = |batch: Vec<cabin_search::Hit>, _scanned: usize| {
        hits += batch.len();
    };
    let stats = search_index(&volume, &query, &options, &cancel, &mut on_batch);
    let query_time = started.elapsed();
    println!(
        "query: {hits} 命中 / 扫描 {} 行，{query_time:?}",
        stats.scanned
    );

    // 快照往返：真实启动路径里，提权时才用快照；普通权限这里只是量一下落盘成本。
    let snapshot = std::env::temp_dir().join(format!("cabin-indexbench-{}.idx", std::process::id()));
    let started = Instant::now();
    if let Err(error) = volume.save(&snapshot) {
        eprintln!("保存快照失败：{error}");
    } else {
        let save = started.elapsed();
        let started = Instant::now();
        match cabin_fs_win::VolumeIndex::load(&snapshot) {
            Ok(loaded) => println!(
                "snap : 保存 {save:?} / 读回 {:?}，{} 行",
                started.elapsed(),
                loaded.index.len()
            ),
            Err(error) => eprintln!("读回快照失败：{error}"),
        }
    }
    let _ = std::fs::remove_file(snapshot);
}
