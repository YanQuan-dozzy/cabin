use super::*;

impl Names {
    pub(super) fn new() -> Self {
        Self {
            starts: vec![0],
            folded_starts: vec![0],
            ..Default::default()
        }
    }

    pub(super) fn len(&self) -> usize {
        self.starts.len().saturating_sub(1)
    }

    pub(super) fn get(&self, id: u32) -> &[u16] {
        let id = id as usize;
        &self.units[self.starts[id] as usize..self.starts[id + 1] as usize]
    }

    pub(super) fn folded(&self, id: u32) -> &str {
        let id = id as usize;
        // SAFETY: `folded` 只由 `String` 的字节追加（intern 与校验过的快照），
        // `validate` 还会核对每个偏移都落在字符边界上；切片因此必是合法 UTF-8。
        // 这里省掉每行重新做一遍 UTF-8 校验——全盘查询一百万行就是一百万次。
        unsafe {
            std::str::from_utf8_unchecked(
                &self.folded[self.folded_starts[id] as usize..self.folded_starts[id + 1] as usize],
            )
        }
    }

    pub(super) fn hash(units: &[u16]) -> u64 {
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        units.hash(&mut hash);
        hash.finish()
    }

    pub(super) fn intern(&mut self, name: &OsStr) -> Result<u32> {
        let units: Vec<u16> = name.encode_wide().collect();
        self.intern_units(&units)
    }

    pub(super) fn intern_units(&mut self, units: &[u16]) -> Result<u32> {
        ensure!(
            units.len() <= 255
                && !units.iter().any(|unit| matches!(*unit, 0 | 47 | 92))
                && units != [46]
                && units != [46, 46],
            "索引名称无效"
        );
        let mut key = Self::hash(units);
        loop {
            match self.slots.get(&key).copied() {
                Some(id) if self.get(id) == units => return Ok(id),
                Some(_) => key = key.wrapping_add(1),
                None => break,
            }
        }
        ensure!(
            self.len() < MAX_ROWS && self.units.len() + units.len() < u32::MAX as usize,
            "文件名索引超出容量"
        );
        let id = self.len() as u32;
        let folded = String::from_utf16_lossy(units).to_lowercase();
        ensure!(
            self.folded.len() + folded.len() < u32::MAX as usize,
            "文件名索引超出容量"
        );
        reserve_column(&mut self.units, units.len())?;
        reserve_column(&mut self.starts, 1)?;
        reserve_column(&mut self.folded, folded.len())?;
        reserve_column(&mut self.folded_starts, 1)?;
        self.slots.try_reserve(1)?;
        self.units.extend_from_slice(units);
        self.starts.push(self.units.len() as u32);
        self.folded.extend_from_slice(folded.as_bytes());
        self.folded_starts.push(self.folded.len() as u32);
        self.slots.insert(key, id);
        Ok(id)
    }

    /// 从快照恢复后的自检：长度、偏移、折叠串一致，再重建哈希表。
    pub(super) fn validate(&mut self) -> Result<()> {
        ensure!(
            self.starts.first() == Some(&0)
                && self.folded_starts.first() == Some(&0)
                && self.starts.len() == self.folded_starts.len()
                && self.starts.last().copied() == Some(self.units.len() as u32)
                && self.folded_starts.last().copied() == Some(self.folded.len() as u32),
            "快照名称列长度不一致"
        );
        ensure!(
            self.starts.windows(2).all(|pair| pair[0] <= pair[1])
                && self
                    .folded_starts
                    .windows(2)
                    .all(|pair| pair[0] <= pair[1]),
            "快照名称偏移无效"
        );
        let folded_text = std::str::from_utf8(&self.folded)?;
        // `folded` 安全解引用依赖每个偏移都是字符边界：损坏的快照不能只保证整段
        // 是 UTF-8，还必须保证按偏移切出来的每一段都是完整字符。
        ensure!(
            self.folded_starts
                .iter()
                .all(|offset| folded_text.is_char_boundary(*offset as usize)),
            "快照名称偏移切断了 UTF-8 字符"
        );
        self.slots.clear();
        for id in 0..self.len() as u32 {
            let units = self.get(id);
            ensure!(
                units.len() <= 255
                    && !units.iter().any(|unit| matches!(*unit, 0 | 47 | 92))
                    && units != [46]
                    && units != [46, 46],
                "快照名称无效"
            );
            let expected = String::from_utf16_lossy(units).to_lowercase();
            let start = self.folded_starts[id as usize] as usize;
            let end = self.folded_starts[id as usize + 1] as usize;
            ensure!(
                self.folded.get(start..end) == Some(expected.as_bytes()),
                "快照名称规范化不一致"
            );
            let mut key = Self::hash(units);
            while self.slots.contains_key(&key) {
                key = key.wrapping_add(1);
            }
            self.slots.insert(key, id);
        }
        Ok(())
    }

    pub(super) fn bytes(&self) -> usize {
        self.units.capacity() * 2
            + self.starts.capacity() * 4
            + self.folded.capacity()
            + self.folded_starts.capacity() * 4
            + self.slots.capacity() * 24
    }

    pub(super) fn shrink(&mut self) {
        self.units.shrink_to_fit();
        self.starts.shrink_to_fit();
        self.folded.shrink_to_fit();
        self.folded_starts.shrink_to_fit();
        self.slots.shrink_to_fit();
    }
}
