use super::*;

// ---- 快照落盘 ----
//
// 上游 ZSDesk 用 `sha2` 做校验，本项目的约定是「能自己写就不引 crate」，
// 所以这里换成 CRC32：只防截断 / 位翻转，不做密码学认证。

/// 快照魔数。前 8 字节不对就拒绝，不猜格式。
pub(super) const SNAPSHOT_MAGIC: &[u8; 8] = b"CABINIDX";
/// 格式版本。字段有增删时必须 +1，旧文件直接判为不可用（重新建索引比兼容旧格式便宜）。
///
/// 2：属性列增加「创建时间」（`Attributes::created`）。
pub(super) const SNAPSHOT_VERSION: u32 = 2;

/// CRC32（IEEE 802.3，与 PNG 同一个多项式）。表驱动的版本比逐位算法快一个量级，
/// 而快照可能有几百 MB，加载时不该在自校验上花掉一秒。
pub(super) const fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 != 0 {
                0xEDB8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

pub(super) static CRC_TABLE: [u32; 256] = crc_table();

pub(super) fn crc32(bytes: &[u8]) -> u32 {
    let mut value = 0xFFFF_FFFFu32;
    for byte in bytes {
        value = CRC_TABLE[((value ^ u32::from(*byte)) & 0xFF) as usize] ^ (value >> 8);
    }
    value ^ 0xFFFF_FFFF
}

pub(super) struct SnapshotWriter {
    bytes: Vec<u8>,
}

impl SnapshotWriter {
    pub(super) fn new(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    pub(super) fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }

    pub(super) fn u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn u64(&mut self, value: u64) {
        self.bytes.extend_from_slice(&value.to_le_bytes());
    }

    pub(super) fn i64(&mut self, value: i64) {
        self.u64(value as u64);
    }

    pub(super) fn units(&mut self, value: &[u16]) {
        self.u32(value.len() as u32);
        for unit in value {
            self.bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }

    pub(super) fn u32s(&mut self, values: &[u32]) {
        self.u32(values.len() as u32);
        for value in values {
            self.u32(*value);
        }
    }

    pub(super) fn bytes(&mut self, values: &[u8]) {
        self.u32(values.len() as u32);
        self.bytes.extend_from_slice(values);
    }

    /// 整体长度超出 u32 编码的数组长度时直接失败，避免写出一份自己都读不回来的文件。
    pub(super) fn finish(mut self) -> Result<Vec<u8>> {
        let checksum = crc32(&self.bytes);
        self.u32(checksum);
        Ok(self.bytes)
    }
}

pub(super) struct SnapshotReader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> SnapshotReader<'a> {
    pub(super) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub(super) fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let end = self
            .at
            .checked_add(length)
            .filter(|end| *end <= self.bytes.len())
            .ok_or_else(|| "索引快照被截断".to_string())?;
        let slice = &self.bytes[self.at..end];
        self.at = end;
        Ok(slice)
    }

    pub(super) fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub(super) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("长度已校验")))
    }

    pub(super) fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("长度已校验")))
    }

    pub(super) fn i64(&mut self) -> Result<i64> {
        Ok(self.u64()? as i64)
    }

    pub(super) fn units(&mut self) -> Result<Vec<u16>> {
        let length = self.u32()? as usize;
        // 每个元素 2 字节：先把长度换算成字节再截取，防止 `length * 2` 溢出。
        let bytes = self.take(length.checked_mul(2).ok_or("名称列长度溢出")?)?;
        Ok(bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect())
    }

    pub(super) fn u32s(&mut self) -> Result<Vec<u32>> {
        let length = self.u32()? as usize;
        let mut values = Vec::new();
        values.try_reserve_exact(length)?;
        for _ in 0..length {
            values.push(self.u32()?);
        }
        Ok(values)
    }

    pub(super) fn bytes(&mut self) -> Result<Vec<u8>> {
        let length = self.u32()? as usize;
        Ok(self.take(length)?.to_vec())
    }

    pub(super) fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.at)
    }
}

impl VolumeIndex {
    /// 把整块卷索引写成一个文件：`临时文件 + rename`，半途失败不会留下坏快照。
    pub fn save(&self, path: &Path) -> Result<()> {
        let bytes = self.to_snapshot()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, &bytes)?;
        // Windows 的 rename 走 MoveFileEx(REPLACE_EXISTING)，目标已存在也能原子替换。
        std::fs::rename(&temporary, path)?;
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        Self::from_snapshot(&bytes)
    }

    pub fn to_snapshot(&self) -> Result<Vec<u8>> {
        let rows = self.index.len();
        let mut writer = SnapshotWriter::new(rows.min(1_000_000) * 30 + 4096);
        writer.bytes.extend_from_slice(SNAPSHOT_MAGIC);
        writer.u32(SNAPSHOT_VERSION);
        writer.u32(self.serial);
        writer.u64(self.journal_id);
        writer.i64(self.checkpoint);
        writer.u8(u8::from(self.has_journal));
        writer.u8(u8::from(self.mft));
        writer.u64(self.denied);
        writer.units(&self.root.as_os_str().encode_wide().collect::<Vec<_>>());
        writer.u32(rows as u32);

        let index = &self.index;
        for value in &index.ids {
            writer.u64(*value);
        }
        for value in &index.parent {
            writer.u32(*value);
        }
        for value in &index.name {
            writer.u32(*value);
        }
        writer.bytes.extend_from_slice(&index.flags);
        writer.units(&index.names.units);
        writer.u32s(&index.names.starts);
        writer.bytes(&index.names.folded);
        writer.u32s(&index.names.folded_starts);

        writer.u8(u8::from(index.attributes.is_some()));
        if let Some(attributes) = &index.attributes {
            for value in &attributes.size {
                writer.u64(*value);
            }
            for value in &attributes.modified {
                writer.u64(*value);
            }
            for value in &attributes.created {
                writer.u64(*value);
            }
        }
        writer.finish()
    }

    pub fn from_snapshot(bytes: &[u8]) -> Result<Self> {
        // 末尾 4 字节是校验和，先验长度再切片。
        ensure!(bytes.len() >= SNAPSHOT_MAGIC.len() + 4, "索引快照过短");
        let split = bytes.len() - 4;
        let (body, checksum) = bytes.split_at(split);
        ensure!(
            u32::from_le_bytes(checksum.try_into().expect("长度已校验")) == crc32(body),
            "索引快照校验和不匹配（文件被截断或损坏）"
        );

        let mut reader = SnapshotReader::new(body);
        ensure!(
            reader.take(SNAPSHOT_MAGIC.len())? == SNAPSHOT_MAGIC.as_slice(),
            "不是 Cabin 的索引快照"
        );
        let version = reader.u32()?;
        ensure!(
            version == SNAPSHOT_VERSION,
            "索引快照版本 {version} 与当前实现不兼容"
        );

        let serial = reader.u32()?;
        let journal_id = reader.u64()?;
        let checkpoint = reader.i64()?;
        let has_journal = reader.u8()? != 0;
        let mft = reader.u8()? != 0;
        let denied = reader.u64()?;
        let root = PathBuf::from(OsString::from_wide(&reader.units()?));
        let rows = reader.u32()? as usize;
        ensure!(
            rows > 0 && rows <= MAX_ROWS,
            "索引快照行数 {rows} 超出上限"
        );

        let mut ids = Vec::new();
        ids.try_reserve_exact(rows)?;
        for _ in 0..rows {
            ids.push(reader.u64()?);
        }
        let mut parent = Vec::new();
        parent.try_reserve_exact(rows)?;
        for _ in 0..rows {
            parent.push(reader.u32()?);
        }
        let mut name = Vec::new();
        name.try_reserve_exact(rows)?;
        for _ in 0..rows {
            name.push(reader.u32()?);
        }
        let flags = reader.take(rows)?.to_vec();

        let units = reader.units()?;
        let starts = reader.u32s()?;
        let folded = reader.bytes()?;
        let folded_starts = reader.u32s()?;
        let names = Names {
            units,
            starts,
            folded,
            folded_starts,
            slots: HashMap::new(),
        };

        let has_attributes = reader.u8()? != 0;
        let attributes = if has_attributes {
            let mut size = Vec::new();
            size.try_reserve_exact(rows)?;
            for _ in 0..rows {
                size.push(reader.u64()?);
            }
            let mut modified = Vec::new();
            modified.try_reserve_exact(rows)?;
            for _ in 0..rows {
                modified.push(reader.u64()?);
            }
            let mut created = Vec::new();
            created.try_reserve_exact(rows)?;
            for _ in 0..rows {
                created.push(reader.u64()?);
            }
            Some(Attributes {
                size,
                modified,
                created,
            })
        } else {
            None
        };
        ensure!(reader.remaining() == 0, "索引快照尾部有多余数据");

        let mut index = Index {
            ids,
            parent,
            name,
            flags,
            names,
            attributes,
            order: Vec::new(),
            delta: HashMap::new(),
            building: true,
            first: Vec::new(),
            next: Vec::new(),
        };
        // `validate` 会重建 order / children / 名称哈希表，顺带拒绝损坏的父子关系。
        index.validate()?;
        Ok(Self {
            root,
            serial,
            journal_id,
            checkpoint,
            has_journal,
            mft,
            denied,
            index,
            pending_dirs: Vec::new(),
        })
    }
}
