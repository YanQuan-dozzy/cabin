//! 文件名索引的紧凑列存。
//!
//! 移植自 ZSDesk（MIT）`crates/zsdesk-app/src/fast_search/metadata.rs`，
//! Copyright (c) 2026 ZSDesk contributors，许可证见 `crates/fs-win/THIRD-PARTY-NOTICES.md`。
//!
//! 相对上游的改动：去掉快照（落盘）部分，只保留内存索引与它的校验/压缩逻辑；
//! 错误换成标准库 `Box<dyn Error>`，代码按项目风格展开。
//!
//! 设计要点（沿用上游，改动前先读）：
//! - 每行是 `(id, parent, name, flags)` 四列，**名称字符串池化**，同名的百万文件只存一份；
//! - MFT 枚举时父节点还不知道，先记 `parents`，枚举完用 [`Index::link_parents`] 一次连好；
//! - 行删除只置 `DEAD` 位，`compact()` 才真正搬移，避免增量回放把整表搬来搬去；
//! - 一切都是 `try_reserve`：内存不足时返回错误，而不是 abort 整个进程。

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::hash::{Hash, Hasher};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cabin_core::entry::{Entry, FileAttrs, FileTime};
use cabin_core::id::EntryId;
use cabin_search::IndexedVolume;

use crate::usn::Result;

pub const NONE: u32 = u32::MAX;
pub const DIRECTORY: u8 = 1;
pub const REPARSE: u8 = 2;
pub const DEAD: u8 = 4;
pub const EXCLUDED: u8 = 8;
/// 隐藏 / 系统位只用于过滤搜索结果，不参与目录树的可见性判断。
pub const HIDDEN: u8 = 16;
pub const BLOCKED: u8 = 32;
pub const SYSTEM: u8 = 64;
pub const UNKNOWN: u64 = u64::MAX;
pub const MAX_ROWS: usize = 32_000_000;
pub const MAX_HEAP_BYTES: usize = 512 * 1024 * 1024;

/// 一块卷的索引状态：根、卷身份、USN 游标，以及行数据。
#[derive(Debug)]
pub struct VolumeIndex {
    pub root: PathBuf,
    pub serial: u32,
    pub journal_id: u64,
    pub checkpoint: i64,
    pub has_journal: bool,
    pub mft: bool,
    pub denied: u64,
    pub index: Index,
    /// 尚未枚举的目录身份；MFT 全量建好后为空。
    pub pending_dirs: Vec<u64>,
}

/// 压缩后的列在第一次追加时会按 Vec 的默认策略翻倍；这里按目标大小精确增长，
/// 避免"增量回放一个文件、内存翻倍"。
fn reserve_column<T>(column: &mut Vec<T>, additional: usize) -> Result<()> {
    let required = column
        .len()
        .checked_add(additional)
        .ok_or_else(|| "索引列超出容量".to_string())?;
    if required > column.capacity() {
        let element = std::mem::size_of::<T>().max(1);
        let growth = (column.capacity() / 8)
            .clamp((4096 / element).max(1), (1024 * 1024 / element).max(1));
        let capacity = required.max(column.capacity().saturating_add(growth));
        column.try_reserve_exact(capacity - column.len())?;
    }
    Ok(())
}

/// 池化的名称列：`units` 是全部 UTF-16，`starts` 是每段起始下标；
/// `folded` 是预先转小写后的 UTF-8，搜索时不用每次重新分配。
#[derive(Default, Debug)]
pub struct Names {
    units: Vec<u16>,
    starts: Vec<u32>,
    folded: Vec<u8>,
    folded_starts: Vec<u32>,
    slots: HashMap<u64, u32>,
}

/// 按需索引的大小 / 修改时间 / 创建时间。排序与列显示用，缺省是 [`UNKNOWN`]。
#[derive(Debug)]
pub struct Attributes {
    pub size: Vec<u64>,
    pub modified: Vec<u64>,
    /// 创建时间。MFT 全量建索引时拿不到（USN 记录不带创建时间），只有目录扫描
    /// 与快照恢复的行有值——所以这一列允许整列 `UNKNOWN`。
    pub created: Vec<u64>,
}

/// 一行一个文件/目录的紧凑索引。
#[derive(Debug)]
pub struct Index {
    pub ids: Vec<u64>,
    pub parent: Vec<u32>,
    pub name: Vec<u32>,
    pub flags: Vec<u8>,
    pub names: Names,
    pub attributes: Option<Attributes>,
    /// 按 `ids` 排序的行号，用于按文件引用号二分。
    order: Vec<u32>,
    /// 构建完成后新增的行按 id 归组；`compact`/`reindex` 时并回 `order`。
    delta: HashMap<u64, Vec<u32>>,
    building: bool,
    first: Vec<u32>,
    next: Vec<u32>,
}

mod helpers;
mod index_core;
mod index_maintain;
mod index_mut;
mod names;
mod snapshot;
mod volume;

use helpers::{attrs_from_flags, relative_names, SubtreeRows};
pub use helpers::excluded_name;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incremental_changes_keep_compacted_memory_bounded() {
        for metadata in [false, true] {
            let mut index = Index::new(5, metadata);
            index.begin_build();
            for id in 10..60_010 {
                index
                    .append(id, 0, OsStr::new(&format!("document-{id:08}.txt")), 0)
                    .unwrap();
            }
            index.compact().unwrap();
            let compact = index.heap_bytes();
            for id in 70_000..71_000 {
                index
                    .append(id, 0, OsStr::new(&format!("new-document-{id:08}.txt")), 0)
                    .unwrap();
            }
            assert!(
                index.heap_bytes() < compact + compact / 4,
                "增量列从 {compact} 涨到 {}",
                index.heap_bytes()
            );
            assert_eq!(index.rows_for_id(70_999).len(), 1);
            index.validate().unwrap();
            assert!(index
                .path(Path::new(r"C:\"), index.rows_for_id(70_999)[0])
                .unwrap()
                .ends_with("new-document-00070999.txt"));
        }
    }

    #[test]
    fn columns_preserve_aliases_and_parent_renames() {
        let mut index = Index::new(5, false);
        let dir = index.append(8, 0, OsStr::new("中文"), DIRECTORY).unwrap();
        let a = index.append(9, dir, OsStr::new("甲.txt"), 0).unwrap();
        let b = index.append(9, 0, OsStr::new("乙.txt"), 0).unwrap();
        index.reindex();
        assert_eq!(index.rows_for_id(9).len(), 2);
        index.name[dir as usize] = index.names.intern(OsStr::new("移动后")).unwrap();
        assert_eq!(
            index.path(Path::new(r"C:\"), a).unwrap(),
            PathBuf::from(r"C:\移动后\甲.txt")
        );
        index.delete(dir);
        assert!(!index.searchable(a));
        assert!(index.searchable(b));
        index.compact().unwrap();
        assert_eq!(index.len(), 2);
        index.validate().unwrap();
    }

    #[test]
    fn ancestor_aliases_are_recognized_by_identity() {
        let mut index = Index::new(5, false);
        let a = index.append(8, 0, OsStr::new("a"), DIRECTORY).unwrap();
        let b = index.append(9, a, OsStr::new("b"), DIRECTORY).unwrap();
        index.reindex();
        for id in [5, 8, 9] {
            assert!(index.aliases_ancestor(b, id), "{id}");
        }
        assert!(!index.aliases_ancestor(a, 9));
        assert!(!index.aliases_ancestor(b, 10));
        assert!(!index.aliases_ancestor(NONE, 5));
    }

    #[test]
    fn exclusion_prunes_descendants_and_metadata_cost_is_optional() {
        let mut index = Index::new(5, false);
        let dir = index
            .append(6, 0, OsStr::new("node_modules"), DIRECTORY)
            .unwrap();
        index.append(7, dir, OsStr::new("x"), 0).unwrap();
        index.apply_exclusions(true);
        assert!(!index.searchable(2));
        assert!(index.searchable(1));
        index.compact().unwrap();
        assert_eq!(index.len(), 2);
        assert!(index.attributes.is_none());

        let mut with = Index::new(5, true);
        with.append(8, 0, OsStr::new("empty"), 0).unwrap();
        with.set_attributes(1, Some(0), Some(0), Some(0));
        assert_eq!(with.attributes.unwrap().size[1], 0);
    }

    #[test]
    fn snapshot_graph_validation_rejects_cycles_and_bad_names() {
        let mut index = Index::new(5, false);
        index.append(6, 0, OsStr::new("a"), DIRECTORY).unwrap();
        index.append(7, 1, OsStr::new("b"), DIRECTORY).unwrap();
        index.parent[1] = 2;
        assert!(index.validate().is_err());
        assert!(index.names.intern(OsStr::new("../bad")).is_err());
    }

    #[test]
    fn folded_name_is_lowercase_for_search() {
        let mut index = Index::new(5, false);
        let row = index
            .append(6, 0, OsStr::new("ReadMe.TXT"), 0)
            .unwrap();
        assert_eq!(index.folded_name(row), "readme.txt");
        assert_eq!(
            index.path(Path::new(r"C:\"), row).unwrap(),
            PathBuf::from(r"C:\ReadMe.TXT")
        );
    }

    #[test]
    fn relative_names_normalize_separators_and_case() {
        assert_eq!(
            relative_names(Path::new(r"C:\"), Path::new("C:/Users/张三")),
            Some(vec!["users".to_string(), "张三".to_string()])
        );
        assert_eq!(
            relative_names(Path::new(r"C:\"), Path::new(r"C:\")),
            Some(Vec::new()),
            "卷根本身是合法的空相对路径"
        );
        assert_eq!(relative_names(Path::new(r"C:\"), Path::new(r"D:\Users")), None);
        assert_eq!(
            relative_names(Path::new(r"C:\"), Path::new(r"C:\Users\..\x")),
            None,
            "含 .. 的路径不猜，交给调用方退回遍历"
        );
    }

    /// 目录内递归搜索靠 `row_for_path` 把路径落到行上：大小写、尾斜杠、嵌套目录都要对。
    #[test]
    fn directory_paths_resolve_to_index_rows() {
        let volume = sample_volume();
        let index = &volume.index;
        let root = Path::new(r"C:\");
        let folder = index.dir_row_for_id(6).expect("图片");
        assert_eq!(index.row_for_path(root, Path::new(r"C:\")), Some(0));
        assert_eq!(index.row_for_path(root, Path::new(r"c:\图片")), Some(folder));
        assert_eq!(index.row_for_path(root, Path::new(r"C:\图片\")), Some(folder));
        // 文件不是目录范围、卷外路径与索引里没有的目录都必须让调用方退回遍历。
        assert_eq!(index.row_for_path(root, Path::new(r"C:\图片\猫.PNG")), None);
        assert_eq!(index.row_for_path(root, Path::new(r"D:\图片")), None);
        assert_eq!(index.row_for_path(root, Path::new(r"C:\missing")), None);
    }

    #[test]
    fn scope_filter_keeps_only_the_subtree() {
        let volume = sample_volume();
        let folder = volume.index.dir_row_for_id(6).expect("图片");
        let file = *volume.index.rows_for_id(7).first().expect("猫.PNG");
        let notes = *volume.index.rows_for_id(8).first().expect("notes.txt");

        assert!(volume.index.is_descendant(file, folder));
        assert!(
            !volume.index.is_descendant(folder, folder),
            "范围目录本身不是结果，与遍历路径一致"
        );
        assert!(!volume.index.is_descendant(notes, folder));
        assert!(volume.index.is_descendant(file, 0), "卷根范围覆盖整卷");
        assert!(!volume.index.is_descendant(0, 0));

        let inside = IndexedVolume::scope(&volume, Path::new(r"C:\图片")).expect("索引里有这个目录");
        assert!(inside(file) && !inside(notes) && !inside(folder));
    }

    /// 目录范围的索引查询走子树行迭代：只访问范围内的行，结果 / 统计与整卷过滤一致。
    #[test]
    fn scoped_index_search_visits_only_the_subtree() {
        use cabin_core::ports::CancelToken;
        use cabin_search::{Query, SearchOptions, search_index, search_index_in};

        let volume = sample_volume();
        let query = Query::parse("png").expect("有效查询");
        let mut names = Vec::new();
        let stats = search_index_in(
            &volume,
            Path::new(r"C://图片"),
            &query,
            &SearchOptions::default(),
            &CancelToken::new(),
            &mut |batch, _| {
                names.extend(batch.into_iter().map(|hit| hit.entry.name.to_string()));
            },
        )
        .expect("索引里有这个目录");
        assert_eq!(names, vec!["猫.PNG"]);
        assert_eq!((stats.scanned, stats.matched), (1, 1));

        // 卷根范围与整卷查询等价（同一批行、同样的统计）。
        let mut whole = Vec::new();
        let whole_stats = search_index(
            &volume,
            &query,
            &SearchOptions::default(),
            &CancelToken::new(),
            &mut |batch, _| {
                whole.extend(batch.into_iter().map(|hit| hit.entry.name.to_string()));
            },
        );
        let mut root = Vec::new();
        let root_stats = search_index_in(
            &volume,
            Path::new(r"C://"),
            &query,
            &SearchOptions::default(),
            &CancelToken::new(),
            &mut |batch, _| {
                root.extend(batch.into_iter().map(|hit| hit.entry.name.to_string()));
            },
        )
        .expect("卷根是合法范围");
        assert_eq!(names, whole);
        assert_eq!(whole, root);
        assert_eq!(whole_stats, root_stats);

        // 子树里删掉的行不再被列出，后代也不会靠父链漏回来。
        let mut volume = sample_volume();
        let folder = volume.index.dir_row_for_id(6).expect("图片");
        let file = *volume.index.rows_for_id(7).first().expect("猫.PNG");
        volume.index.delete(file);
        let rows: Vec<u32> = volume.index.subtree_rows(folder).collect();
        assert!(rows.is_empty(), "被删行不产出：{rows:?}");
    }

    /// 建库时排除的开发目录解析为 `None`：调用方退回遍历，用户仍能搜到里面的文件。
    #[test]
    fn excluded_directories_are_not_a_valid_scope() {
        let mut index = Index::new(5, false);
        index.begin_build();
        index
            .append(6, 0, OsStr::new("node_modules"), DIRECTORY)
            .unwrap();
        index.link_parents(&[5, 5]).unwrap();
        index.apply_exclusions(true);
        assert_eq!(
            index.row_for_path(Path::new(r"C:\"), Path::new(r"C:\node_modules")),
            None
        );
    }

    fn sample_volume() -> VolumeIndex {
        let mut index = Index::new(5, true);
        index.begin_build();
        let folder = index.append(6, 0, OsStr::new("图片"), DIRECTORY).unwrap();
        let file = index.append(7, folder, OsStr::new("猫.PNG"), 0).unwrap();
        index.append(8, 0, OsStr::new("notes.txt"), 0).unwrap();
        index.link_parents(&[5, 5, 6, 5]).unwrap();
        index.set_attributes(file, Some(1024), Some(99), Some(50));
        index.compact().unwrap();
        VolumeIndex {
            root: PathBuf::from(r"C:\"),
            serial: 7,
            journal_id: 9,
            checkpoint: 11,
            has_journal: true,
            mft: false,
            denied: 3,
            index,
            pending_dirs: Vec::new(),
        }
    }

    #[test]
    fn snapshot_round_trips_columns_names_and_attributes() {
        let volume = sample_volume();
        let bytes = volume.to_snapshot().expect("序列化");
        let restored = VolumeIndex::from_snapshot(&bytes).expect("反序列化");

        assert_eq!(restored.root, volume.root);
        assert_eq!(restored.serial, 7);
        assert_eq!(restored.journal_id, 9);
        assert_eq!(restored.checkpoint, 11);
        assert_eq!(restored.index.len(), 4);
        let folder = restored.index.dir_row_for_id(6).expect("目录行");
        let file = *restored.index.rows_for_id(7).first().expect("文件行");
        assert!(!restored.index.is_dir(file));
        assert_eq!(
            restored.index.path(&restored.root, file).unwrap(),
            PathBuf::from(r"C:\图片\猫.PNG")
        );
        assert_eq!(restored.index.folded_name(file), "猫.png");
        let attributes = restored.index.attributes.as_ref().expect("属性列");
        assert_eq!(attributes.size[file as usize], 1024);
        assert_eq!(attributes.modified[file as usize], 99);
        assert_eq!(attributes.created[file as usize], 50);
        // 快照恢复后 `searchable` 依赖的父子链必须可用。
        assert!(restored.index.searchable(file));
        assert_eq!(restored.index.dir_row_for_id(6), Some(folder));
    }

    #[test]
    fn snapshot_rejects_corruption_and_truncation() {
        let volume = sample_volume();
        let bytes = volume.to_snapshot().expect("序列化");

        let mut corrupted = bytes.clone();
        let middle = corrupted.len() / 2;
        corrupted[middle] ^= 0xFF;
        let error = VolumeIndex::from_snapshot(&corrupted).unwrap_err();
        assert!(error.to_string().contains("校验和"), "{error}");

        let truncated = &bytes[..bytes.len() - 8];
        assert!(VolumeIndex::from_snapshot(truncated).is_err());

        let mut wrong_magic = bytes.clone();
        wrong_magic[0] = b'X';
        assert!(VolumeIndex::from_snapshot(&wrong_magic).is_err());
    }

    #[test]
    fn hundred_thousand_rows_are_scanned_in_linear_time() {
        use cabin_core::ports::CancelToken;
        use cabin_search::{Query, SearchOptions, search_index};
        use std::time::{Duration, Instant};

        let mut index = Index::new(5, false);
        index.begin_build();
        for value in 0..100_000u32 {
            let name = if value == 99_999 {
                "needle-099999.dat".to_string()
            } else {
                format!("file-{value:06}.dat")
            };
            index
                .append(10 + u64::from(value), 0, OsStr::new(&name), 0)
                .unwrap();
        }
        index.link_parents(&vec![5u64; 100_001]).unwrap();
        let volume = VolumeIndex {
            root: PathBuf::from(r"C:\"),
            serial: 1,
            journal_id: 0,
            checkpoint: 0,
            has_journal: false,
            mft: false,
            denied: 0,
            index,
            pending_dirs: Vec::new(),
        };

        let query = Query::parse("needle").expect("有效查询");
        let start = Instant::now();
        let mut hits = 0;
        search_index(
            &volume,
            &query,
            &SearchOptions::default(),
            &CancelToken::new(),
            &mut |batch, _| hits += batch.len(),
        );
        let elapsed = start.elapsed();
        assert_eq!(hits, 1, "十万行里只有一条命中");
        // 只防复杂度回归（O(n²) 会到几十秒），不把 CI 机器的抖动写成门槛。
        assert!(
            elapsed < Duration::from_secs(2),
            "十万行扫描用了 {elapsed:?}，疑似退化成逐行拼路径"
        );
        println!("100k 行索引扫描：{elapsed:?}");
    }

    #[test]
    fn snapshot_file_write_is_atomic_and_reloadable() {
        let volume = sample_volume();
        let root = std::env::temp_dir().join(format!(
            "cabin-index-snapshot-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or_default()
        ));
        let path = root.join("C-7.idx");
        volume.save(&path).expect("写快照");
        assert!(path.exists());
        assert!(!path.with_extension("tmp").exists(), "临时文件应已改名");

        let restored = VolumeIndex::load(&path).expect("读快照");
        assert_eq!(restored.index.len(), volume.index.len());
        let _ = std::fs::remove_dir_all(&root);
    }
}
