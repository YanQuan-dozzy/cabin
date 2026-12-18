//! 在**既有索引**上做查询：不碰磁盘，只扫内存里的行。
//!
//! 与 [`crate::walk`] 的关系：两者产出同一种 [`Hit`] 与 [`SearchStats`]，UI 不需要知道
//! 结果是走磁盘还是走索引。索引由 `cabin-fs-win` 的 `IndexHost` 持有（FSCTL / MFT 都在
//! 那边），这里只定义"查询需要索引回答什么"，因此可以用假的索引做单测。
//!
//! 为什么不让 `cabin-search` 直接依赖 `cabin-fs-win`：索引的构建需要 Windows API，
//! 而查询语义是纯逻辑。用 trait 隔开之后，打分 / 过滤 / 分批这些容易被改坏的规则
//! 都能在没有 NTFS 的环境里验证。

use std::path::{Path, PathBuf};

use cabin_core::entry::{Entry, FileAttrs, FileTime};
use cabin_core::ports::CancelToken;

use crate::query::{Candidate, Query};
use crate::walk::{Hit, SearchOptions, SearchStats};

/// 每扫多少行检查一次取消。与 `walk` 的量级一致：太勤拖慢全盘扫描，太懒则改输入后
/// 还要等上一轮跑完。
const CANCEL_CHECK_INTERVAL: u32 = 256;

/// 查询需要索引回答的最小问题集。
///
/// `row` 是索引内部的行号（`0` 固定是卷根）。实现方负责保证：`live` 为假的行
/// （已删除 / 位于被排除目录下）不会被 `entry` 还原出路径。
pub trait IndexedVolume {
    /// 索引的根（卷根或某个目录）。
    fn root(&self) -> &Path;
    /// 行数。合法行号是 `1..rows()`（根不参与搜索）。
    fn rows(&self) -> u32;
    /// 已折叠（小写）的名字，匹配用。越界返回 `None`。
    fn folded_name(&self, row: u32) -> Option<&str>;
    /// 原始大小写的名字。只有 `case:` 查询需要；缺省返回 `None` 时调用方回退到折叠名。
    fn raw_name(&self, _row: u32) -> Option<String> {
        None
    }
    /// 文件属性。索引只保留目录 / 重解析 / 隐藏 / 系统这几位。
    fn attributes(&self, row: u32) -> FileAttrs;
    /// 这一行能不能作为结果返回。
    fn live(&self, row: u32) -> bool;
    /// 扫描热路径一次取齐：行存活时给出（属性，折叠名）。
    ///
    /// 默认实现按单个方法拼；持有紧凑列存的实现应覆盖它，把存活判断、属性与名字
    /// 读取合并成一次，别让每行在多个 trait 调用之间重复查同一组标志位。
    fn scan_row(&self, row: u32) -> Option<(FileAttrs, &str)> {
        if !self.live(row) {
            return None;
        }
        Some((self.attributes(row), self.folded_name(row)?))
    }
    /// 命中后还原成 `Entry`（原始大小写的名字、完整路径、大小与修改时间）。
    fn entry(&self, row: u32) -> Option<Entry>;
    /// 完整路径，只给 `path:` 筛选与结果列用。默认不提供——不是每个索引都存了父链。
    fn full_path(&self, _row: u32) -> Option<PathBuf> {
        None
    }
    /// 大小。目录与缺元数据的行返回 `None`。
    fn size(&self, _row: u32) -> Option<u64> {
        None
    }
    /// 修改时间。缺元数据的行返回 `None`。
    fn modified(&self, _row: u32) -> Option<FileTime> {
        None
    }
    /// 目录是否没有任何子项。文件、缺父子链的索引返回 `None`——`empty:` 不猜。
    fn is_empty_dir(&self, _row: u32) -> Option<bool> {
        None
    }
    /// 把「目录范围」解析成一个行过滤器：只有过滤为真的行参与这一轮查询。
    ///
    /// 返回 `None` 表示索引回答不了这个范围——目录不在索引里、位于建库时被排除的
    /// 目录下、或它的祖先已经失效。调用方必须退回遍历：把「索引答不了」当成
    /// 「没有结果」，用户看到的就是一片空白。
    fn scope(&self, _path: &Path) -> Option<Box<dyn Fn(u32) -> bool + '_>> {
        None
    }
    /// 目录范围里的候选行（不含目录自己）。有父子链的实现可直接列子树，
    /// 不必扫完整卷再逐行判断范围。
    ///
    /// 返回 `None` 表示没有快速路径或解析不了这个范围；调用方退回 [`Self::scope`]。
    /// 实现方保证列出的行都在范围内，范围外的行可以不列；`live` / 可见性仍由扫描检查。
    fn scope_rows(&self, _scope: &Path) -> Option<Box<dyn Iterator<Item = u32> + '_>> {
        None
    }
}

/// 扫一遍索引，按 [`Query`] 打分。语义与 [`crate::walk::search_tree`] 对齐：
///
/// - 隐藏 / 系统项按 `options` 过滤，**过滤在计数之前**，所以 `scanned` 与遍历路径一致；
/// - 不设结果上限，可停靠取消令牌；
/// - 分批回调在调用线程上执行。
pub fn search_index(
    volume: &dyn IndexedVolume,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    scan(volume, None, query, options, cancel, on_batch)
}

/// 只在 `scope` 目录之下查询索引（进入某个目录后的递归搜索）。
///
/// 返回 `None` 表示索引回答不了这个范围（见 [`IndexedVolume::scope`]），调用方应退回
/// 遍历；`Some` 的统计与遍历同一棵子树时**口径一致**：`scanned` 只数这个范围里的项。
///
/// 为什么不在调用方按路径前缀过滤结果：前缀过滤要么先扫完整卷（省不下时间），
/// 要么得让调用方知道索引的父子列（把平台细节漏到 UI）。行过滤只在索引内部做。
pub fn search_index_in(
    volume: &dyn IndexedVolume,
    scope: &Path,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> Option<SearchStats> {
    // 有父子链的索引直接把子树的行列出来：当前文件夹递归搜索不必每敲一个字
    // 都把整卷几十上百万行过一遍。
    if let Some(rows) = volume.scope_rows(scope) {
        return Some(scan_rows(
            volume,
            rows,
            None,
            query,
            options,
            cancel,
            on_batch,
        ));
    }
    let inside = volume.scope(scope)?;
    Some(scan(
        volume,
        Some(inside.as_ref()),
        query,
        options,
        cancel,
        on_batch,
    ))
}

fn scan(
    volume: &dyn IndexedVolume,
    inside: Option<&dyn Fn(u32) -> bool>,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    let rows = 1..volume.rows();
    scan_rows(volume, rows, inside, query, options, cancel, on_batch)
}

fn scan_rows(
    volume: &dyn IndexedVolume,
    rows: impl Iterator<Item = u32>,
    inside: Option<&dyn Fn(u32) -> bool>,
    query: &Query,
    options: &SearchOptions,
    cancel: &CancelToken,
    on_batch: &mut dyn FnMut(Vec<Hit>, usize),
) -> SearchStats {
    let mut stats = SearchStats::default();
    let mut batch: Vec<Hit> = Vec::with_capacity(options.batch_size);
    if cancel.is_cancelled() {
        stats.cancelled = true;
        return stats;
    }

    for (index, row) in rows.enumerate() {
        // 开跑前已经查过一次取消；之后每扫 256 行再看一眼，小目录等不到这个节拍也能停。
        if index > 0
            && index.is_multiple_of(CANCEL_CHECK_INTERVAL as usize)
            && cancel.is_cancelled()
        {
            stats.cancelled = true;
            break;
        }
        // 目录范围在读任何一列之前过滤：范围外的行既不算扫描数，也不参与打分。
        if inside.is_some_and(|inside| !inside(row)) {
            continue;
        }
        let Some((attrs, folded)) = volume.scan_row(row) else {
            continue;
        };
        if !attrs.is_visible(options.include_hidden, options.include_system) {
            continue;
        }
        stats.scanned += 1;
        let is_dir = attrs.contains(FileAttrs::DIRECTORY);
        if is_dir && options.files_only {
            continue;
        }

        // `case:` 需要原始大小写。只在打开时才向索引要，避免给普通查询逐行分配名字。
        let raw = query.case_sensitive().then(|| volume.raw_name(row)).flatten();
        let name = raw.as_deref().unwrap_or(folded);
        // 只有对应的筛选条件才需要读路径、大小和时间。普通名称查询命中后再还原条目。
        let path = query.needs_path().then(|| volume.full_path(row)).flatten();
        let path_text = path.as_deref().map(Path::to_string_lossy);
        let candidate = Candidate {
            name,
            folded_name: folded,
            is_dir,
            path: path_text.as_deref(),
            size: query.needs_size().then(|| volume.size(row)).flatten(),
            modified: query
                .needs_modified()
                .then(|| volume.modified(row))
                .flatten(),
            empty_dir: (query.needs_empty_dir() && is_dir)
                .then(|| volume.is_empty_dir(row))
                .flatten(),
        };
        // 索引里的名字已经是折叠（小写）串，跳过 `to_lowercase` 的逐行分配。
        let Some(score) = query.score_candidate(&candidate) else {
            continue;
        };
        let Some(entry) = volume.entry(row) else {
            continue;
        };
        stats.matched += 1;
        batch.push(Hit { score, entry });
        if batch.len() >= options.batch_size {
            on_batch(std::mem::take(&mut batch), stats.scanned);
            batch = Vec::with_capacity(options.batch_size);
        }
    }

    if !batch.is_empty() {
        on_batch(batch, stats.scanned);
    }
    stats
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use cabin_core::entry::FileTime;
    use cabin_core::id::EntryId;

    use super::*;
    use crate::walk::SearchOptions;

    #[derive(Default)]
    struct FakeVolume {
        root: PathBuf,
        /// `(原始名字, 折叠名字, 属性, 是否存活)`
        rows: Vec<(String, String, FileAttrs, bool)>,
        /// 每行的父行号（`0` 是卷根）。`with` 建平铺目录，`with_parents` 建树。
        parents: Vec<u32>,
    }

    impl FakeVolume {
        fn with(rows: &[(&str, FileAttrs, bool)]) -> Self {
            Self::with_parents(rows, &vec![0; rows.len()])
        }

        /// `parents` 与 `rows` 逐项对应：测试目录范围（`scope`）要有一棵真实的树。
        fn with_parents(rows: &[(&str, FileAttrs, bool)], parents: &[u32]) -> Self {
            assert_eq!(rows.len(), parents.len(), "父列必须与行一一对应");
            Self {
                root: PathBuf::from(r"C:\"),
                rows: rows
                    .iter()
                    .map(|(name, attrs, live)| {
                        ((*name).to_string(), name.to_lowercase(), *attrs, *live)
                    })
                    .collect(),
                parents: parents.to_vec(),
            }
        }

        /// `row` 是否在 `ancestor` 之下（不含自己）：与真实索引的父链判断同一语义。
        fn descendant(&self, row: u32, ancestor: u32) -> bool {
            let mut at = row;
            while at != 0 && at != ancestor {
                match self.parents.get(at as usize - 1) {
                    Some(parent) => at = *parent,
                    None => return false,
                }
            }
            row != ancestor && at == ancestor
        }

        /// 把路径解析成行：逐段按折叠名匹配子行。
        fn row_for_path(&self, path: &Path) -> Option<u32> {
            let root = self.root.to_string_lossy().replace('/', "\\");
            let root = root.trim_end_matches('\\');
            let text = path.to_string_lossy().replace('/', "\\");
            if !text.get(..root.len())?.eq_ignore_ascii_case(root) {
                return None;
            }
            let rest = text[root.len()..].trim_matches('\\');
            let mut row = 0u32;
            for name in rest.split('\\').filter(|name| !name.is_empty()) {
                let folded = name.to_lowercase();
                row = (1..=self.rows.len() as u32).find(|child| {
                    self.parents[*child as usize - 1] == row
                        && self.rows[*child as usize - 1].1 == folded
                })?;
            }
            Some(row)
        }

        fn path_of(&self, row: u32) -> Option<PathBuf> {
            if row == 0 {
                return Some(self.root.clone());
            }
            let mut names = Vec::new();
            let mut at = row;
            while at != 0 {
                names.push(self.rows.get(at as usize - 1)?.0.clone());
                at = *self.parents.get(at as usize - 1)?;
            }
            let mut path = self.root.clone();
            for name in names.into_iter().rev() {
                path.push(name);
            }
            Some(path)
        }
    }

    impl IndexedVolume for FakeVolume {
        fn root(&self) -> &Path {
            &self.root
        }

        fn rows(&self) -> u32 {
            self.rows.len() as u32 + 1
        }

        fn folded_name(&self, row: u32) -> Option<&str> {
            self.rows.get(row as usize - 1).map(|item| item.1.as_str())
        }

        fn attributes(&self, row: u32) -> FileAttrs {
            self.rows
                .get(row as usize - 1)
                .map_or(FileAttrs::default(), |item| item.2)
        }

        fn live(&self, row: u32) -> bool {
            self.rows.get(row as usize - 1).is_some_and(|item| item.3)
        }

        fn full_path(&self, row: u32) -> Option<PathBuf> {
            self.path_of(row)
        }

        fn size(&self, row: u32) -> Option<u64> {
            let (_, _, attrs, _) = self.rows.get(row as usize - 1)?;
            (!attrs.contains(FileAttrs::DIRECTORY)).then_some(12)
        }

        fn modified(&self, row: u32) -> Option<FileTime> {
            self.rows.get(row as usize - 1)?;
            Some(FileTime(34))
        }

        fn entry(&self, row: u32) -> Option<Entry> {
            let (name, _, attrs, _) = self.rows.get(row as usize - 1)?;
            let path = self.path_of(row)?;
            let parent = path.parent()?;
            Some(
                Entry::new(
                    EntryId::from_path(Arc::from(path.as_path())),
                    name.as_str(),
                    Arc::new(EntryId::from_path(Arc::from(parent))),
                    *attrs,
                )
                .with_size(12)
                .with_mtime(FileTime(34)),
            )
        }

        fn scope(&self, path: &Path) -> Option<Box<dyn Fn(u32) -> bool + '_>> {
            let scope = self.row_for_path(path)?;
            Some(Box::new(move |row| self.descendant(row, scope)))
        }
    }

    fn run(volume: &FakeVolume, query: &str, options: SearchOptions) -> (Vec<String>, SearchStats) {
        let query = Query::parse(query).expect("有效查询");
        let mut hits = Vec::new();
        let stats = search_index(
            volume,
            &query,
            &options,
            &CancelToken::new(),
            &mut |batch, _| {
                hits.extend(batch.into_iter().map(|hit| hit.entry.name.to_string()));
            },
        );
        (hits, stats)
    }

    #[test]
    fn matches_names_and_returns_original_case() {
        let volume = FakeVolume::with(&[
            ("Report.TXT", FileAttrs::default(), true),
            ("notes.md", FileAttrs::default(), true),
        ]);
        let (hits, stats) = run(&volume, "report", SearchOptions::default());
        assert_eq!(hits, vec!["Report.TXT"], "命中项保留原始大小写");
        assert_eq!(stats.matched, 1);
        assert_eq!(stats.scanned, 2);
    }

    #[test]
    fn hidden_and_dead_rows_are_skipped_before_counting() {
        let volume = FakeVolume::with(&[
            ("secret.txt", FileAttrs(FileAttrs::HIDDEN.0), true),
            ("gone.txt", FileAttrs::default(), false),
            ("plain.txt", FileAttrs::default(), true),
        ]);
        let (hits, stats) = run(&volume, "txt", SearchOptions::default());
        assert_eq!(hits, vec!["plain.txt"]);
        assert_eq!(stats.scanned, 1, "隐藏项与失效行都不该计入扫描数");

        let options = SearchOptions {
            include_hidden: true,
            ..SearchOptions::default()
        };
        let (hits, _) = run(&volume, "txt", options);
        assert_eq!(hits.len(), 2, "打开隐藏项后应看到 secret.txt");
    }

    #[test]
    fn filters_apply_to_index_rows_without_touching_disk() {
        let volume = FakeVolume::with(&[
            ("docs", FileAttrs(FileAttrs::DIRECTORY.0), true),
            ("report.txt", FileAttrs::default(), true),
        ]);

        let (hits, _) = run(&volume, "folder:", SearchOptions::default());
        assert_eq!(hits, vec!["docs"]);

        let (hits, _) = run(&volume, "ext:txt", SearchOptions::default());
        assert_eq!(hits, vec!["report.txt"]);

        let (hits, _) = run(&volume, "size:>1", SearchOptions::default());
        assert_eq!(hits, vec!["report.txt"], "目录不参与大小筛选");

        let (hits, _) = run(&volume, "!txt", SearchOptions::default());
        assert_eq!(hits, vec!["docs"], "排除项在索引路径上同样生效");
    }

    /// `path:` 比对的是索引还原出的完整路径；夹具根是 `C:\`，Linux 上 `join` 用 `/`，
    /// 分隔符不同必然不匹配。这是平台差异，不是逻辑差异，按平台 gate。
    #[cfg(windows)]
    #[test]
    fn path_filter_restores_full_path_from_index_rows() {
        let volume = FakeVolume::with(&[("docs", FileAttrs(FileAttrs::DIRECTORY.0), true)]);
        let (hits, _) = run(&volume, r"path:\docs", SearchOptions::default());
        assert_eq!(hits, vec!["docs"], "path: 走索引还原出的完整路径");
    }

    #[test]
    fn files_only_excludes_directories_without_changing_scan_count() {
        let volume = FakeVolume::with(&[
            ("md-notes", FileAttrs::DIRECTORY, true),
            ("Report.MD", FileAttrs::default(), true),
        ]);
        let options = SearchOptions {
            files_only: true,
            ..SearchOptions::default()
        };
        let (hits, stats) = run(&volume, "md", options);
        assert_eq!(hits, vec!["Report.MD"]);
        assert_eq!(stats.scanned, 2);
        assert_eq!(stats.matched, 1);
    }

    #[test]
    fn batches_and_cancellation_behave_like_the_walk_path() {
        let volume = FakeVolume::with(&[
            ("a.txt", FileAttrs::default(), true),
            ("b.txt", FileAttrs::default(), true),
            ("c.txt", FileAttrs::default(), true),
        ]);
        let query = Query::parse("txt").expect("有效查询");
        let options = SearchOptions {
            batch_size: 1,
            ..SearchOptions::default()
        };
        let mut batches = 0;
        search_index(
            &volume,
            &query,
            &options,
            &CancelToken::new(),
            &mut |_, _| {
                batches += 1;
            },
        );
        assert_eq!(batches, 3);

        let cancel = CancelToken::new();
        cancel.cancel();
        let stats = search_index(&volume, &query, &options, &cancel, &mut |_, _| {
            panic!("取消后不应再回调");
        });
        assert!(stats.cancelled);
    }

    #[test]
    fn scores_rank_prefix_hits_first() {
        let volume = FakeVolume::with(&[
            ("my-report.txt", FileAttrs::default(), true),
            ("report.txt", FileAttrs::default(), true),
        ]);
        let query = Query::parse("report").expect("有效查询");
        let mut scores = Vec::new();
        search_index(
            &volume,
            &query,
            &SearchOptions::default(),
            &CancelToken::new(),
            &mut |batch, _| scores.extend(batch.into_iter().map(|hit| hit.score)),
        );
        assert_eq!(scores.len(), 2);
        assert!(
            scores[1] > scores[0],
            "report.txt 应比 my-report.txt 更靠前"
        );
    }

    /// 目录内递归搜索的树：`docs` 下有两项、`docs/sub` 下有一项，根下另有同名的干扰项。
    fn scoped_volume() -> FakeVolume {
        let directory = FileAttrs(FileAttrs::DIRECTORY.0);
        // 行号：1 docs(0) / 2 report.txt(1) / 3 notes.txt(0) / 4 sub(1) / 5 deep.txt(4)
        FakeVolume::with_parents(
            &[
                ("docs", directory, true),
                ("report.txt", FileAttrs::default(), true),
                ("notes.txt", FileAttrs::default(), true),
                ("sub", directory, true),
                ("deep.txt", FileAttrs::default(), true),
            ],
            &[0, 1, 0, 1, 4],
        )
    }

    fn scoped_run(volume: &FakeVolume, scope: &Path, query: &str) -> (Vec<String>, SearchStats) {
        let query = Query::parse(query).expect("有效查询");
        let mut hits = Vec::new();
        let stats = search_index_in(
            volume,
            scope,
            &query,
            &SearchOptions::default(),
            &CancelToken::new(),
            &mut |batch, _| {
                hits.extend(batch.into_iter().map(|hit| hit.entry.name.to_string()));
            },
        )
        .expect("索引里有这个目录");
        hits.sort();
        (hits, stats)
    }

    /// 目录范围只保留该目录下的行：根下的同名项不能混进来，扫描数也只数这个范围。
    #[test]
    fn scope_keeps_only_rows_under_the_directory() {
        let volume = scoped_volume();
        // 大小写不同的写法要解析到同一行（Windows 路径不区分大小写）。
        let (hits, stats) = scoped_run(&volume, Path::new(r"c:\DOCS"), "txt");

        assert_eq!(
            hits,
            vec!["deep.txt", "report.txt"],
            "只保留 docs 子树；根下的 notes.txt 不属于这个范围"
        );
        assert_eq!(stats.scanned, 3, "范围目录本身不算扫描项：report.txt / sub / deep.txt");
        assert_eq!(stats.matched, 2);
    }

    /// 卷根作范围等价于整卷查询：只是去掉根行本身。
    #[test]
    fn the_volume_root_scope_matches_a_whole_volume_query() {
        let volume = scoped_volume();
        let (mut whole, whole_stats) = run(&volume, "txt", SearchOptions::default());
        whole.sort();
        let (scoped, scoped_stats) = scoped_run(&volume, Path::new(r"C:\"), "txt");
        assert_eq!(scoped, whole);
        assert_eq!(scoped_stats, whole_stats);
    }

    #[test]
    fn a_scope_the_index_cannot_resolve_asks_for_the_walk_path() {
        let volume = scoped_volume();
        let query = Query::parse("txt").expect("有效查询");
        let unresolved = |path: &str| {
            search_index_in(
                &volume,
                Path::new(path),
                &query,
                &SearchOptions::default(),
                &CancelToken::new(),
                &mut |_, _| {},
            )
            .is_none()
        };
        assert!(unresolved(r"C:\missing"), "索引里没有这个目录必须退回遍历");
        assert!(unresolved(r"D:\docs"), "别的卷的路径不该在当前索引里命中");
    }

    #[test]
    fn a_cancelled_scoped_query_stops_like_the_whole_volume_one() {
        let volume = scoped_volume();
        let query = Query::parse("txt").expect("有效查询");
        let cancel = CancelToken::new();
        cancel.cancel();
        let stats = search_index_in(
            &volume,
            Path::new(r"C:\docs"),
            &query,
            &SearchOptions::default(),
            &cancel,
            &mut |_, _| panic!("取消后不应再回调"),
        )
        .expect("索引里有这个目录");
        assert!(stats.cancelled);
    }
}
