//! 目录遍历搜索的耗时基线（「D 盘搜 md 会卡」的量化入口）。
//!
//! ```bash
//! cargo run -p cabin-fs-win --release --example walkbench -- D:\Git md 2 1
//! cargo run -p cabin-fs-win --release --example walkbench -- D:\Git md 2 4
//! cargo run -p cabin-fs-win --release --example walkbench -- D:\Git --enum
//! ```
//!
//! 参数：`根目录` `查询（或 --enum）` `轮数` `线程数`。
//!
//! 连跑两轮是为了区分「冷缓存」与「目录数据已在系统缓存里」：第一轮是第一次搜索的
//! 体验，第二轮是之后每敲一个字的体验，两者常常差一到两个数量级。
//!
//! `--enum` 只做目录枚举（`read_dir` + 文件属性，不判查询），用来把「读目录本身」
//! 和「打分 / 构造命中」的成本分开——两者的差额很小，说明瓶颈在 IO 而不在搜索逻辑。
//!
//! 只是测量工具，不进 `cargo test`：真实目录的规模取决于机器，不能当断言。

use std::path::{Path, PathBuf};
use std::time::Instant;

use cabin_core::ports::CancelToken;
use cabin_search::{Query, SearchOptions, search_tree};

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().unwrap_or_else(|| "C:\\".to_string()));
    let text = args.next().unwrap_or_else(|| "md".to_string());
    let enum_only = text == "--enum";
    let runs: usize = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(2);
    let threads: usize = args
        .next()
        .and_then(|value| value.parse().ok())
        .unwrap_or(1);

    println!("root : {}", root.display());
    if enum_only {
        println!("mode : 只枚举（不判查询）");
    } else {
        println!("query: {text}，线程数 {threads}");
    }

    for round in 1..=runs {
        let started = Instant::now();
        if enum_only {
            let (scanned, dirs) = enumerate(&root, &CancelToken::new());
            let elapsed = started.elapsed();
            println!(
                "run {round}: 枚举 {scanned} 项 / {dirs} 个目录，{elapsed:?}，{:.0} 项/秒，{:.0} 目录/秒",
                scanned as f64 / elapsed.as_secs_f64().max(f64::EPSILON),
                dirs as f64 / elapsed.as_secs_f64().max(f64::EPSILON)
            );
            continue;
        }
        let Some(query) = Query::parse(&text) else {
            eprintln!("查询为空或有误：{text}");
            std::process::exit(1);
        };
        let options = SearchOptions {
            threads,
            ..SearchOptions::default()
        };
        let stats = search_tree(&root, &query, &options, &CancelToken::new(), &mut |_, _| {});
        let elapsed = started.elapsed();
        println!(
            "run {round}: 扫描 {} 项，命中 {}，{elapsed:?}，{:.0} 项/秒",
            stats.scanned,
            stats.matched,
            stats.scanned as f64 / elapsed.as_secs_f64().max(f64::EPSILON)
        );
    }
}

/// 与 `cabin_search::walk` 同构的串行遍历，只用来量「读目录本身」的成本。
fn enumerate(root: &Path, cancel: &CancelToken) -> (usize, usize) {
    let mut scanned = 0usize;
    let mut dirs = 0usize;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.is_cancelled() {
            break;
        }
        let Ok(items) = std::fs::read_dir(&dir) else {
            continue;
        };
        dirs += 1;
        for item in items.flatten() {
            scanned += 1;
            if item.file_type().is_ok_and(|kind| kind.is_dir()) {
                stack.push(item.path());
            }
        }
    }
    (scanned, dirs)
}
