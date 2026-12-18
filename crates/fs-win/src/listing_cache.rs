//! 目录快照落盘（参考 nexus-explorer 的 cache-first 模型）。
//!
//! 重进一个上次看过的目录时，先把上次的列表垫出来，再在后台重新枚举并用新结果覆盖。
//! 快照只加速"看到内容"这一步，不参与判断：打开、属性、删除仍以重新枚举后的条目为准。
//!
//! 纯本地文件读写（不碰 Shell），可以单测。格式是自定义二进制：文件名里可能有制表符，
//! 用文本分隔不可靠；版本号或目录路径对不上就整份丢弃，宁缺毋滥。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cabin_core::entry::{Entry, FileAttrs, FileTime};
use cabin_core::id::EntryId;

/// 快照文件头。格式一变就换版本号，旧文件自然失效。
///
/// `2`：每项多存一次最后访问时间（「访问日期」列首屏不空）。
const MAGIC: &[u8; 8] = b"CABINLS2";

/// 单个目录最多记多少项。再大的目录枚举本身也慢，写几 MB 快照得不偿失。
pub const MAX_SNAPSHOT_ENTRIES: usize = 4096;

/// 缓存目录里最多保留多少份快照；超了按修改时间删最旧的。
pub const MAX_SNAPSHOTS: usize = 256;

/// 目录快照缓存。`Read` / `Write` 都只做尽力而为：任何错误都不影响正常浏览。
#[derive(Clone, Debug)]
pub struct ListingCache {
    dir: PathBuf,
}

impl ListingCache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// 读某个目录的快照。缺失、损坏、版本不符、路径不匹配都返回 `None`。
    pub fn read(&self, folder: &Path) -> Option<Vec<Entry>> {
        let bytes = fs::read(self.path_for(folder)).ok()?;
        decode(&bytes, folder)
    }

    /// 写某个目录的快照。超过 [`MAX_SNAPSHOT_ENTRIES`] 或空目录直接跳过。
    pub fn write(&self, folder: &Path, entries: &[Entry]) {
        if entries.is_empty() || entries.len() > MAX_SNAPSHOT_ENTRIES {
            return;
        }
        // 只缓存能按「路径 + 名称」原样重建的条目；Shell 命名空间项的 PIDL 身份
        // 不能靠拼路径还原，缓存下来反而会换成另一个对象。
        if entries.iter().any(|entry| entry.id.as_path().is_none()) {
            return;
        }
        let Some(bytes) = encode(folder, entries) else {
            return;
        };
        if fs::create_dir_all(&self.dir).is_err() {
            return;
        }
        let target = self.path_for(folder);
        // 只有新增目录才需要裁剪：同一目录反复访问不应每次都扫一遍缓存目录。
        let existed = target.exists();
        let temp = target.with_extension("tmp");
        // 先写临时文件再改名：半截文件在读取时会被当作损坏整份丢弃，
        // 但改名是原子操作，正常情况下不会读到写了一半的快照。
        let Ok(mut file) = fs::File::create(&temp) else {
            return;
        };
        if file.write_all(&bytes).is_err() || file.flush().is_err() {
            let _ = fs::remove_file(&temp);
            return;
        }
        drop(file);
        if fs::rename(&temp, &target).is_err() {
            let _ = fs::remove_file(&temp);
            return;
        }
        if !existed {
            self.prune();
        }
    }

    fn path_for(&self, folder: &Path) -> PathBuf {
        self.dir.join(format!("{:016x}.bin", path_hash(folder)))
    }

    /// 超过上限时删最旧的快照。失败（权限 / 目录被删）只当没裁剪。
    fn prune(&self) {
        let Ok(read) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(std::time::SystemTime, PathBuf)> = read
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let path = entry.path();
                (path.extension().is_some_and(|ext| ext == "bin")).then(|| {
                    let modified = entry
                        .metadata()
                        .and_then(|metadata| metadata.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    (modified, path)
                })
            })
            .collect();
        if files.len() <= MAX_SNAPSHOTS {
            return;
        }
        files.sort_by_key(|(modified, _)| *modified);
        let remove = files.len() - MAX_SNAPSHOTS;
        for (_, path) in files.into_iter().take(remove) {
            let _ = fs::remove_file(path);
        }
    }
}

/// 目录路径的稳定散列（FNV-1a 64）。大小写不敏感，与 Windows 路径语义一致。
fn path_hash(path: &Path) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in path.to_string_lossy().to_lowercase().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn encode(folder: &Path, entries: &[Entry]) -> Option<Vec<u8>> {
    let folder = folder.to_string_lossy();
    let folder_bytes = folder.as_bytes();
    let folder_len = u16::try_from(folder_bytes.len()).ok()?;
    let count = u32::try_from(entries.len()).ok()?;
    let mut bytes = Vec::with_capacity(64 + entries.len() * 64);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&folder_len.to_le_bytes());
    bytes.extend_from_slice(folder_bytes);
    bytes.extend_from_slice(&count.to_le_bytes());
    for entry in entries {
        let name = entry.name();
        let name_bytes = name.as_bytes();
        let name_len = u16::try_from(name_bytes.len()).ok()?;
        bytes.extend_from_slice(&name_len.to_le_bytes());
        bytes.extend_from_slice(name_bytes);
        bytes.extend_from_slice(&entry.attrs.0.to_le_bytes());
        bytes.extend_from_slice(&entry.size.to_le_bytes());
        bytes.extend_from_slice(&entry.mtime.0.to_le_bytes());
        bytes.extend_from_slice(&entry.ctime.0.to_le_bytes());
        bytes.extend_from_slice(&entry.atime.0.to_le_bytes());
    }
    Some(bytes)
}

fn decode(bytes: &[u8], folder: &Path) -> Option<Vec<Entry>> {
    let mut reader = Reader { bytes, at: 0 };
    if reader.take(MAGIC.len())? != MAGIC {
        return None;
    }
    let folder_len = usize::from(reader.u16()?);
    let stored = std::str::from_utf8(reader.take(folder_len)?).ok()?;
    // 散列可能撞车；存进去的完整路径对不上就当作不是这个目录的快照。
    if !stored.eq_ignore_ascii_case(&folder.to_string_lossy()) {
        return None;
    }
    let count = usize::try_from(reader.u32()?).ok()?;
    if count > MAX_SNAPSHOT_ENTRIES {
        return None;
    }
    let parent: Arc<EntryId> = Arc::new(EntryId::from_path(Arc::from(folder)));
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let name_len = usize::from(reader.u16()?);
        // 名字先拷出来：后面的字段还要继续读同一份缓冲。
        let name = std::str::from_utf8(reader.take(name_len)?)
            .ok()?
            .to_owned();
        if name.is_empty() {
            return None;
        }
        let attrs = FileAttrs(reader.u32()?);
        let size = reader.u64()?;
        let mtime = FileTime(reader.i64()?);
        let ctime = FileTime(reader.i64()?);
        let atime = FileTime(reader.i64()?);
        let id = EntryId::from_path(Arc::from(folder.join(&name)));
        entries.push(
            Entry::new(id, name, Arc::clone(&parent), attrs)
                .with_size(size)
                .with_mtime(mtime)
                .with_ctime(ctime)
                .with_atime(atime),
        );
    }
    // 末尾还留了字节说明文件不是我们写的（或截断后又被填充）：整份丢弃。
    (reader.at == bytes.len()).then_some(entries)
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, len: usize) -> Option<&[u8]> {
        let end = self.at.checked_add(len)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-listing-cache-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("创建临时目录");
        dir
    }

    fn entry(folder: &Path, name: &str, is_dir: bool) -> Entry {
        let attrs = if is_dir { FileAttrs::DIRECTORY } else { FileAttrs::default() };
        let parent = Arc::new(EntryId::from_path(Arc::from(folder)));
        Entry::new(
            EntryId::from_path(Arc::from(folder.join(name))),
            name,
            parent,
            attrs,
        )
        .with_size(1234)
        .with_mtime(FileTime(11))
        .with_ctime(FileTime(7))
        .with_atime(FileTime(3))
    }

    #[test]
    fn round_trips_entries_and_keeps_names_with_special_characters() {
        let dir = temp_dir("roundtrip");
        let folder = Path::new(r"C:\临时\照片");
        let cache = ListingCache::new(dir.clone());
        let entries = vec![
            entry(folder, "报告\tv2.txt", false),
            entry(folder, "子目录", true),
        ];
        cache.write(folder, &entries);

        let loaded = cache.read(folder).expect("读回快照");
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].name(), "报告\tv2.txt");
        assert!(loaded[0].id.as_path().is_some_and(|path| path.ends_with("报告\tv2.txt")));
        assert!(!loaded[0].is_dir);
        assert_eq!(loaded[0].size, 1234);
        assert_eq!(loaded[0].mtime, FileTime(11));
        assert_eq!(loaded[0].atime, FileTime(3));
        assert!(loaded[1].is_dir);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_snapshot_for_another_folder_is_ignored() {
        let dir = temp_dir("mismatch");
        let cache = ListingCache::new(dir.clone());
        cache.write(Path::new(r"C:\A"), &[entry(Path::new(r"C:\A"), "a.txt", false)]);
        assert!(cache.read(Path::new(r"C:\B")).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_or_truncated_files_are_ignored() {
        let dir = temp_dir("corrupt");
        let folder = Path::new(r"C:\A");
        let cache = ListingCache::new(dir.clone());
        cache.write(folder, &[entry(folder, "a.txt", false)]);
        let path = cache.path_for(folder);
        let mut bytes = fs::read(&path).expect("读快照");
        bytes.truncate(bytes.len() - 3);
        fs::write(&path, bytes).expect("写坏文件");
        assert!(cache.read(folder).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_listings_are_not_stored() {
        let dir = temp_dir("oversize");
        let folder = Path::new(r"C:\A");
        let cache = ListingCache::new(dir.clone());
        let entries: Vec<Entry> = (0..=MAX_SNAPSHOT_ENTRIES)
            .map(|index| entry(folder, &format!("{index}.txt"), false))
            .collect();
        cache.write(folder, &entries);
        assert!(cache.read(folder).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_listings_are_not_stored() {
        let dir = temp_dir("empty");
        let folder = Path::new(r"C:\A");
        let cache = ListingCache::new(dir.clone());
        cache.write(folder, &[]);
        assert!(cache.read(folder).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_file_name_hash_follows_windows_case_rules() {
        assert_eq!(path_hash(Path::new(r"C:\Pics")), path_hash(Path::new(r"c:\pics")));
        assert_ne!(path_hash(Path::new(r"C:\Pics")), path_hash(Path::new(r"C:\Pics2")));
    }
}
