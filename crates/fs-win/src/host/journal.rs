use super::*;

pub(super) fn root_still_current(root: &Path, volume: &VolumeIndex) -> bool {
    crate::native::identity(root).is_ok_and(|(serial, id, attributes)| {
        attributes & crate::native::REPARSE == 0 && matches_identity(volume, serial, id)
    })
}

pub(super) fn matches_identity(volume: &VolumeIndex, serial: u32, root_id: u64) -> bool {
    volume.serial == serial && volume.index.ids.first() == Some(&root_id)
}

pub(super) enum JournalStatus {
    Current,
    Interrupted,
    Invalid,
}

/// 取消后保留最后完整处理的 USN 页，下一轮从对应游标继续。
///
/// 每处理完一页都会刷新 `heartbeat`（与整卷扫描同一条心跳，供 `IndexHost::is_building`
/// 判断索引线程是否还活着）。
pub(super) fn apply_journal(
    volume: &mut VolumeIndex,
    cancel: &CancelToken,
    heartbeat: &AtomicU64,
) -> JournalStatus {
    use JournalStatus::{Current, Interrupted, Invalid};

    if cancel.is_cancelled() {
        return Interrupted;
    }
    if !volume.has_journal {
        return Invalid;
    }
    let root = volume.root.clone();
    let Ok(mut reader) = usn::Volume::open_changes(&root) else {
        return Invalid;
    };
    if !matches_identity(volume, reader.serial, reader.root_id) {
        return Invalid;
    }
    let journal = match reader.journal(cancel) {
        Ok(journal) => journal,
        Err(_) if cancel.is_cancelled() => return Interrupted,
        Err(_) => return Invalid,
    };
    if journal.id != volume.journal_id || volume.checkpoint < journal.lowest_valid {
        return Invalid;
    }

    let mut deleted = 0usize;
    for _ in 0..10_000 {
        heartbeat.store(now_millis(), Ordering::Release);
        let page = match reader.changes(volume.checkpoint, volume.journal_id, cancel) {
            Ok(page) => page,
            Err(_) if cancel.is_cancelled() => return Interrupted,
            Err(_) => return Invalid,
        };
        if (page.next as i64) < volume.checkpoint {
            return Invalid;
        }
        let empty = page.records.is_empty();
        for record in &page.records {
            if !apply_record(&mut volume.index, record, &mut deleted) {
                return Invalid;
            }
        }
        volume.checkpoint = page.next as i64;
        if empty {
            break;
        }
    }
    if cancel.is_cancelled() {
        return Interrupted;
    }
    // 删除行只置标记；死行占比高时才整体压缩，否则每敲一个字都搬一次百万行。
    if deleted > 0 && deleted * 8 >= volume.index.len() && volume.index.compact().is_err() {
        return Invalid;
    }
    Current
}

/// 把一条 USN 记录落到索引上。返回 `false` 表示这条记录的信息不够（常见于普通权限
/// 读到的不带名字的记录），索引需要整卷重建。
pub(super) fn apply_record(
    index: &mut crate::index::Index,
    record: &usn::Record,
    deleted: &mut usize,
) -> bool {
    /// 文件被删除（`FILE_DELETE` 也可能和 `FILE_CREATE` 同时出现，那种不是删除）。
    const FILE_CREATE: u32 = 0x0000_0100;
    const FILE_DELETE: u32 = 0x0000_0200;
    const RENAME_OLD_NAME: u32 = 0x0000_1000;

    let deleting = record.reason & FILE_DELETE != 0 && record.reason & FILE_CREATE == 0;
    if deleting {
        *deleted += 1;
        index.delete_id(record.id);
        return true;
    }
    // 文件改名会先来一条「旧名字」：把旧行删掉，等「新名字」那条重新追加，
    // 否则同一个文件会在索引里留下两个路径。
    if record.reason & RENAME_OLD_NAME != 0 && record.attributes & usn::DIRECTORY == 0 {
        *deleted += 1;
        index.delete_id(record.id);
        return true;
    }
    if record.name.is_empty() {
        return false;
    }
    let Some(parent) = index.dir_row_for_id(record.parent) else {
        return false;
    };
    let flags = crate::volume::flags_for(record.attributes, &record.name, true);
    // USN 记录不带大小 / 修改时间。新追加的行本来就是未知（显示 0）；
    // 已有行保留上一次重建时的值，宁可旧一点，也不要每次改动都掉成 0。
    index
        .upsert_child(record.id, parent, &record.name, flags)
        .is_ok()
}

/// 快照目录：`%LOCALAPPDATA%\Cabin\index`。与设置 / 会话文件同一个根。
pub(super) fn snapshot_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|value| PathBuf::from(value).join("Cabin").join("index"))
}

/// 快照文件名按「盘符 + 卷序列号」：换了盘（序列号变了）自然读到旧文件也不用。
pub(super) fn snapshot_path(root: &Path, serial: u32) -> Option<PathBuf> {
    let mut components = root.components();
    let Some(std::path::Component::Prefix(prefix)) = components.next() else {
        return None;
    };
    let std::path::Prefix::Disk(letter) = prefix.kind() else {
        return None;
    };
    if components.next() != Some(std::path::Component::RootDir) || components.next().is_some() {
        return None;
    }
    let letter = (letter as char).to_ascii_uppercase();
    Some(snapshot_dir()?.join(format!("{letter}-{serial:08X}.idx")))
}

/// 从快照文件名解析「盘符 + 卷序列号」。不符合本程序命名的文件一律不动。
pub(super) fn parse_snapshot_name(name: &str) -> Option<(char, u32)> {
    let stem = name.strip_suffix(".idx")?;
    let (letter, serial) = stem.split_once('-')?;
    let mut letters = letter.chars();
    let letter = letters.next()?.to_ascii_uppercase();
    if letters.next().is_some() || !letter.is_ascii_alphabetic() || serial.len() != 8 {
        return None;
    }
    Some((letter, u32::from_str_radix(serial, 16).ok()?))
}

/// 删掉与当前挂载卷对不上的快照，返回删除个数。
///
/// `volumes` 是「当前存在的（盘符, 序列号）」；文件名对得上但序列号变了 = 换了盘，
/// 盘符根本不在列表里 = 盘被拔了。两种都清掉，下次用到时重建。
pub(super) fn prune_in(dir: &Path, volumes: &[(char, u32)]) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((letter, serial)) = parse_snapshot_name(&name) else {
            continue;
        };
        let keep = volumes
            .iter()
            .any(|(current, current_serial)| *current == letter && *current_serial == serial);
        if !keep && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// 清一遍快照目录。探测不到任何本地卷时**不清**——那多半是环境异常，
/// 把全部快照删掉只会让下次启动重建得更慢。
pub(super) fn prune_snapshots() {
    let Some(dir) = snapshot_dir() else {
        return;
    };
    let volumes: Vec<(char, u32)> = crate::drives()
        .into_iter()
        .filter_map(|drive| {
            let letter = drive.path.to_string_lossy().chars().next()?.to_ascii_uppercase();
            let (serial, _, _) = crate::native::identity(&drive.path).ok()?;
            Some((letter, serial))
        })
        .collect();
    if volumes.is_empty() {
        return;
    }
    let _ = prune_in(&dir, &volumes);
}
