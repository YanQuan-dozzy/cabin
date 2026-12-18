//! 建索引的两条路：MFT 全量（需要提权）与目录扫描（普通权限）。
//!
//! MFT 流程沿用 ZSDesk（MIT）的 `build_volume`：
//! 查 USN 日志 → 从 MFT 枚举全部记录 → 先追加行 → 枚举完统一连父子 → 压缩列。
//! 扫描流程是我们自己加的回退（上游 `native_scan` 只做目录枚举）：用
//! `FileIdBothDirectoryInfo` 拿文件引用号做身份，BFS 逐目录追加行。
//!
//! 权限：MFT 枚举需要管理员 / 卷句柄 `GENERIC_READ`；普通权限走 [`build_from_scan`]，
//! 速度慢一些（每个目录一次系统调用），但不需要提权，仍然是"整卷只扫一次"。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use cabin_core::ports::CancelToken;

use crate::index::{excluded_name, Index, VolumeIndex, DIRECTORY, EXCLUDED, NONE, REPARSE};
use crate::native;
use crate::usn::{self, Result};

/// MFT 里 0–15 号是 NTFS 自己的元数据文件（`$MFT`、`$LogFile` 等），不索引。
const FIRST_USER_RECORD: u64 = 16;
/// 文件引用号低 48 位是 MFT 记录号，高 16 位是序列号。
const RECORD_MASK: u64 = 0x0000_ffff_ffff_ffff;

/// 从卷根目录建立全量索引。`progress` 每枚举一页回调一次已索引行数。
///
/// 失败时返回错误且**不留下半成品**：调用方拿到 `Err` 就继续用目录遍历，
/// 不要把空的 `VolumeIndex` 当成"这盘没文件"。
pub fn build_from_mft(
    root: &Path,
    with_metadata: bool,
    exclude_development: bool,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<VolumeIndex> {
    cancel.check()?;
    let volume_root = native::volume_root(root)
        .ok_or_else(|| "只有本地盘符根目录可以建立 MFT 索引".to_string())?;
    ensure!(
        same_root(&volume_root, root),
        "MFT 索引必须从卷根目录建立（例如 C:\\）"
    );

    let (serial, root_id, attributes) = native::identity(root)?;
    ensure!(attributes & native::REPARSE == 0, "索引根目录不能是重解析链接");

    let mut reader = usn::Volume::open(root)?;
    let journal = reader.journal(cancel)?;

    let mut index = Index::new(root_id, with_metadata);
    index.begin_build();
    // MFT 的枚举顺序不保证父节点先出现；先记父引用号，最后统一连。
    let mut parents = vec![0u64];
    let mut cursor = 0u64;
    loop {
        cancel.check()?;
        let Some(page) = reader.enumerate(cursor, cancel)? else {
            break;
        };
        ensure!(page.next > cursor, "MFT 枚举游标未向前移动");
        cursor = page.next;
        for record in page.records {
            if record.id == root_id || (record.id & RECORD_MASK) < FIRST_USER_RECORD {
                continue;
            }
            let flags = flags_for(record.attributes, &record.name, exclude_development);
            index.append(record.id, crate::index::NONE, &record.name, flags)?;
            parents.push(record.parent);
        }
        progress(index.len());
    }

    cancel.check()?;
    index.link_parents(&parents)?;
    cancel.check()?;
    index.compact()?;
    cancel.check()?;

    Ok(VolumeIndex {
        root: root.to_path_buf(),
        serial,
        journal_id: journal.id,
        checkpoint: journal.next,
        has_journal: true,
        mft: true,
        denied: 0,
        index,
        pending_dirs: Vec::new(),
    })
}

/// 用目录扫描建立索引（**不需要管理员**）。
///
/// 与 [`build_from_mft`] 的差别：
/// - 起点可以是任意本地目录（不要求卷根），但只有卷根才拿得到 USN 游标；
/// - 每个目录一次 `FileIdBothDirectoryInfo` 批量枚举，拿文件引用号与大小 / 修改时间；
/// - 读不了的目录计入 `denied` 并跳过，不中断整卷；不递归 reparse point。
///
/// 失败或取消时不返回半成品；可续传的调用方用 [`PendingScan`] 保留进度。
pub fn build_from_scan(
    root: &Path,
    cancel: &CancelToken,
    progress: &mut dyn FnMut(usize),
) -> Result<VolumeIndex> {
    let mut scan = PendingScan::begin(root, cancel)?;
    match scan.advance(cancel, progress)? {
        Some(volume) => Ok(volume),
        None => Err(cabin_core::ports::PortError::Cancelled.into()),
    }
}

/// 可续传的目录扫描状态。
///
/// 以前被取消就整轮丢掉已枚举的行，下一轮从零重扫整卷；大卷上用户继续输入或切到别的
/// 搜索就会反复烧盘。现在取消时保留已经扫过的部分与待展开队列，下一轮接着扫；
/// `IndexHost` 按卷根保存它，卷身份变化或用户要求重建时丢掉。
pub(crate) struct PendingScan {
    root: PathBuf,
    serial: u32,
    root_id: u64,
    journal_id: u64,
    checkpoint: i64,
    has_journal: bool,
    index: Index,
    parents: Vec<u64>,
    queue: VecDeque<(PathBuf, u32, u64)>,
    denied: u64,
}

impl PendingScan {
    /// 建立扫描状态并取 USN 游标。游标要在扫描**之前**取：扫描期间发生的变更留给增量回放。
    pub(crate) fn begin(root: &Path, cancel: &CancelToken) -> Result<Self> {
        cancel.check()?;
        let (serial, root_id, attributes) = native::identity(root)?;
        ensure!(attributes & native::REPARSE == 0, "索引根目录不能是重解析链接");
        let (journal_id, checkpoint, has_journal) = match usn::Volume::open_changes(root) {
            Ok(mut reader) => match reader.journal(cancel) {
                Ok(journal) => (journal.id, journal.next, true),
                Err(_) if cancel.is_cancelled() => return Err(cabin_core::ports::PortError::Cancelled.into()),
                Err(_) => (0, 0, false),
            },
            Err(_) => (0, 0, false),
        };
        let mut index = Index::new(root_id, true);
        index.begin_build();
        // 第 0 行是根，父引用号占位；之后每追加一行就把父目录的引用号压进来，
        // 最后 `link_parents` 统一把引用号解析成行号。
        let parents = vec![root_id];
        let mut queue = VecDeque::new();
        queue.push_back((root.to_path_buf(), 0, root_id));
        Ok(Self {
            root: root.to_path_buf(),
            serial,
            root_id,
            journal_id,
            checkpoint,
            has_journal,
            index,
            parents,
            queue,
            denied: 0,
        })
    }

    /// 卷根还是开始扫描时那个目录吗？换盘 / 目录被替换后旧进度作废。
    pub(crate) fn matches_root(&self, root: &Path) -> bool {
        native::identity(root).is_ok_and(|(serial, root_id, attributes)| {
            attributes & native::REPARSE == 0 && serial == self.serial && root_id == self.root_id
        })
    }

    /// 继续扫到下一个取消点或完成。`Ok(None)` 表示被取消、状态留着重试；
    /// `Ok(Some)` 时返回完整索引（此后这个 `PendingScan` 不再使用）。
    pub(crate) fn advance(
        &mut self,
        cancel: &CancelToken,
        progress: &mut dyn FnMut(usize),
    ) -> Result<Option<VolumeIndex>> {
        while let Some((dir, dir_row, dir_id)) = self.queue.pop_front() {
            if cancel.is_cancelled() {
                self.queue.push_front((dir, dir_row, dir_id));
                return Ok(None);
            }
            let mut children = Vec::new();
            let listed = native::directory(&dir, &|| cancel.is_cancelled(), |entry| {
                children.push(entry);
                Ok(())
            });
            if cancel.is_cancelled() {
                // 枚举到一半被取消：这个目录的结果不完整，放回队首下一轮重新枚举。
                self.queue.push_front((dir, dir_row, dir_id));
                return Ok(None);
            }
            if listed.is_err() {
                // 权限不足 / 枚举途中被删 / 目录链接：跳过这棵子树，但保留目录行。
                self.denied += 1;
                continue;
            }
            for child in children {
                if child.id == self.root_id {
                    // 卷影副本 / 硬链接可能把根列到自己的子树下。
                    continue;
                }
                let is_dir = child.attributes & usn::DIRECTORY != 0;
                let is_link = child.attributes & native::REPARSE != 0;
                let flags = flags_for(child.attributes, &child.name, true);
                let row = self.index.append(child.id, NONE, &child.name, flags)?;
                self.parents.push(dir_id);
                self.index.set_attributes(
                    row,
                    if is_dir { None } else { Some(child.size) },
                    Some(child.modified),
                    Some(child.created),
                );
                if is_dir && !is_link {
                    self.queue.push_back((dir.join(&child.name), row, child.id));
                }
            }
            progress(self.index.len());
        }
        if cancel.is_cancelled() {
            return Ok(None);
        }
        // 队列已空：收尾阶段不再检查取消，避免 link_parents 半途中断后无法重入。
        self.index.link_parents(&self.parents)?;
        self.index.compact()?;
        let index = std::mem::replace(&mut self.index, Index::new(self.root_id, true));
        Ok(Some(VolumeIndex {
            root: self.root.clone(),
            serial: self.serial,
            journal_id: self.journal_id,
            checkpoint: self.checkpoint,
            has_journal: self.has_journal,
            mft: false,
            denied: self.denied,
            index,
            pending_dirs: Vec::new(),
        }))
    }
}

/// 把 Win32 属性和名字折成索引标志位。两条建索引路径共用，避免 MFT / 扫描结果不一致。
pub(crate) fn flags_for(attributes: u32, name: &std::ffi::OsStr, exclude_development: bool) -> u8 {
    let is_dir = attributes & usn::DIRECTORY != 0;
    let mut flags = if is_dir { DIRECTORY } else { 0 };
    if attributes & usn::REPARSE != 0 {
        flags |= REPARSE;
    }
    if attributes & usn::HIDDEN != 0 {
        flags |= crate::index::HIDDEN;
    }
    if attributes & usn::SYSTEM != 0 {
        flags |= crate::index::SYSTEM;
    }
    if exclude_development && is_dir && excluded_name(&name.to_string_lossy().to_lowercase()) {
        flags |= EXCLUDED;
    }
    flags
}

/// 卷根路径比较忽略大小写与尾部反斜杠：`C:\` 与 `c:/` 是同一块卷。
fn same_root(a: &Path, b: &Path) -> bool {
    a.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mft_build_requires_a_volume_root() {
        let error = build_from_mft(
            Path::new(env!("CARGO_MANIFEST_DIR")),
            false,
            true,
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap_err();
        assert!(
            error.to_string().contains("卷根目录"),
            "非卷根目录应在打开卷之前就被拒绝：{error}"
        );
    }

    #[test]
    fn same_root_ignores_case_and_trailing_separator() {
        assert!(same_root(Path::new(r"C:\"), Path::new(r"c:/")));
        assert!(same_root(Path::new(r"C:\"), Path::new(r"C:\")));
        assert!(!same_root(Path::new(r"C:\"), Path::new(r"D:\")));
    }

    #[test]
    fn scan_builds_a_searchable_index_without_elevation() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let volume = build_from_scan(root, &CancelToken::new(), &mut |_| {})
            .expect("扫描 crate 目录");
        assert_ne!(volume.serial, 0, "卷序列号应从真实目录读到");
        assert!(volume.index.len() > 1, "至少应索引到 crate 里的文件");
        let row = (0..volume.index.len() as u32)
            .find(|row| volume.index.folded_name(*row) == "cargo.toml")
            .expect("应索引到 Cargo.toml");
        assert!(volume.index.searchable(row));
        assert_eq!(
            volume.index.path(&volume.root, row).expect("还原路径"),
            root.join("Cargo.toml")
        );
        let attributes = volume.index.attributes.as_ref().expect("扫描索引带属性");
        assert!(attributes.size[row as usize] > 0, "文件大小应被写入");
        assert!(attributes.modified[row as usize] > 0, "修改时间应被写入");
    }

    /// 被取消的扫描留着已扫部分，下一轮接着扫；最终结果与一次性扫完一致。
    #[test]
    fn an_interrupted_scan_resumes_without_rescanning_the_volume() {
        let root = std::env::temp_dir().join(format!(
            "cabin-resume-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        for sub in ["one", "two", "three"] {
            std::fs::create_dir_all(root.join(sub)).expect("建子目录");
            std::fs::write(root.join(sub).join("f.txt"), b"x").expect("写文件");
        }
        std::fs::write(root.join("top.txt"), b"x").expect("写文件");

        let whole = build_from_scan(&root, &CancelToken::new(), &mut |_| {}).expect("完整扫描");

        let cancel = CancelToken::new();
        let mut scan = PendingScan::begin(&root, &cancel).expect("开始扫描");
        let cancel_first = cancel.clone();
        // 根目录扫完（子目录已入队）时取消：后面的子目录还没扫。
        let paused = scan
            .advance(&cancel, &mut |_| cancel_first.cancel())
            .expect("第一次推进");
        assert!(paused.is_none(), "取消后应暂停并保留进度");

        let resumed = scan
            .advance(&CancelToken::new(), &mut |_| {})
            .expect("续扫")
            .expect("续扫应完成");
        assert_eq!(resumed.index.len(), whole.index.len(), "续扫行数应与从头扫一致");
        let mut before: Vec<_> = (0..resumed.index.len() as u32)
            .filter_map(|row| resumed.index.path(&resumed.root, row))
            .collect();
        let mut expected: Vec<_> = (0..whole.index.len() as u32)
            .filter_map(|row| whole.index.path(&whole.root, row))
            .collect();
        before.sort();
        expected.sort();
        assert_eq!(before, expected, "续扫结果集应与一次性扫完一致");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_honours_the_cancel_flag() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cancel = CancelToken::new();
        cancel.cancel();
        let error = build_from_scan(root, &cancel, &mut |_| {}).unwrap_err();
        assert!(error.to_string().contains("取消"), "{error}");
    }
}
