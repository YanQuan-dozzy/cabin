use super::*;

impl Index {
    pub fn begin_build(&mut self) {
        self.building = true;
    }

    /// 追加一行。构建期间不维护 `delta`，`link_parents`/`reindex` 统一收尾。
    pub fn append(&mut self, id: u64, parent: u32, name: &OsStr, flags: u8) -> Result<u32> {
        ensure!(self.len() < MAX_ROWS, "索引项目数量超过上限");
        if self.len().is_multiple_of(4096) {
            ensure!(
                self.heap_bytes() < MAX_HEAP_BYTES,
                "自带索引超过内存预算，请启用开发目录排除或关闭属性索引"
            );
        }
        reserve_column(&mut self.ids, 1)?;
        reserve_column(&mut self.parent, 1)?;
        reserve_column(&mut self.name, 1)?;
        reserve_column(&mut self.flags, 1)?;
        reserve_column(&mut self.first, 1)?;
        reserve_column(&mut self.next, 1)?;
        if let Some(attributes) = &mut self.attributes {
            reserve_column(&mut attributes.size, 1)?;
            reserve_column(&mut attributes.modified, 1)?;
            reserve_column(&mut attributes.created, 1)?;
        }
        if !self.building {
            self.delta.try_reserve(1)?;
            self.delta.entry(id).or_default().try_reserve(1)?;
        }
        let name = self.names.intern(name)?;
        let row = self.len() as u32;
        self.ids.push(id);
        self.parent.push(parent);
        self.name.push(name);
        self.flags.push(flags);
        self.first.push(NONE);
        self.next.push(NONE);
        if let Some(attributes) = &mut self.attributes {
            attributes.size.push(UNKNOWN);
            attributes.modified.push(UNKNOWN);
            attributes.created.push(UNKNOWN);
        }
        if (parent as usize) < self.first.len() {
            self.next[row as usize] = self.first[parent as usize];
            self.first[parent as usize] = row;
        }
        if !self.building {
            self.delta.entry(id).or_default().push(row);
        }
        Ok(row)
    }

    /// 增量回放用：同一目录同一个名字只保留一行，目录移动要改挂父节点。
    pub fn upsert_child(&mut self, id: u64, parent: u32, name: &OsStr, flags: u8) -> Result<u32> {
        let units: Vec<u16> = name.encode_wide().collect();
        if flags & DIRECTORY != 0 {
            let start = self
                .order
                .partition_point(|row| self.ids[*row as usize] < id);
            let existing = self.order[start..]
                .iter()
                .take_while(|row| self.ids[**row as usize] == id)
                .chain(self.delta.get(&id).into_iter().flatten())
                .copied()
                .find(|row| self.is_dir(*row));
            if let Some(row) = existing {
                ensure!(row != 0, "不能移动索引根目录");
                let mut ancestor = parent;
                for _ in 0..1024 {
                    ensure!(ancestor != row, "目录父节点形成循环");
                    if ancestor == NONE || ancestor == 0 {
                        break;
                    }
                    ancestor = self.parent[ancestor as usize];
                }
                let old = self.parent[row as usize];
                if old != parent {
                    if old != NONE {
                        let mut current = self.first[old as usize];
                        let mut previous = NONE;
                        while current != NONE {
                            if current == row {
                                if previous == NONE {
                                    self.first[old as usize] = self.next[row as usize];
                                } else {
                                    self.next[previous as usize] = self.next[row as usize];
                                }
                                break;
                            }
                            previous = current;
                            current = self.next[current as usize];
                        }
                    }
                    self.parent[row as usize] = parent;
                    self.next[row as usize] = self.first[parent as usize];
                    self.first[parent as usize] = row;
                }
                self.name[row as usize] = self.names.intern_units(&units)?;
                self.flags[row as usize] = flags;
                return Ok(row);
            }
        }
        if let Some(row) = self
            .rows_for_id(id)
            .into_iter()
            .find(|row| {
                self.parent[*row as usize] == parent && self.names.get(self.name[*row as usize]) == units
            })
        {
            self.flags[row as usize] = flags;
            return Ok(row);
        }
        self.append(id, parent, name, flags)
    }

    pub fn delete(&mut self, row: u32) {
        if row != 0 {
            self.flags[row as usize] |= DEAD;
        }
    }

    pub fn delete_id(&mut self, id: u64) {
        for row in self.rows_for_id(id) {
            self.delete(row);
        }
    }

    pub fn reindex(&mut self) {
        self.order.clear();
        self.order.extend(
            self.flags
                .iter()
                .enumerate()
                .filter(|(_, flags)| **flags & DEAD == 0)
                .map(|(row, _)| row as u32),
        );
        let ids = &self.ids;
        self.order.sort_unstable_by_key(|row| ids[*row as usize]);
        self.order.shrink_to_fit();
        self.delta.clear();
        self.delta.shrink_to_fit();
        self.building = false;
    }

    /// MFT 枚举完统一连父子：枚举顺序不保证父节点先出现。
    pub fn link_parents(&mut self, parents: &[u64]) -> Result<()> {
        ensure!(parents.len() == self.len(), "父目录列长度无效");
        self.reindex();
        for (row, id) in parents.iter().enumerate().skip(1) {
            self.parent[row] = self
                .directory_for_id(*id)
                .filter(|parent| *parent as usize != row)
                .unwrap_or(NONE);
        }
        self.rebuild_children();
        Ok(())
    }

    pub(super) fn rebuild_children(&mut self) {
        self.first = vec![NONE; self.len()];
        self.next = vec![NONE; self.len()];
        for row in 1..self.len() {
            let parent = self.parent[row] as usize;
            if parent < self.len() {
                self.next[row] = self.first[parent];
                self.first[parent] = row as u32;
            }
        }
    }

    /// 把行还原成完整路径。路径只在出结果时拼，平时不占内存。
    ///
    /// 直接拼成一段 UTF-16 再建 `PathBuf`：旧写法逐段 `push(OsString::from_wide(..))`
    /// 每层都要一次分配、还可能让 `PathBuf` 扩容；百万条结果时这是实打实的开销。
    pub fn path(&self, root: &Path, row: u32) -> Option<PathBuf> {
        if row == 0 {
            return Some(root.into());
        }
        let mut names = Vec::new();
        let mut at = row;
        for _ in 0..1024 {
            if at == 0 {
                return Some(self.join_path(root, &names));
            }
            if !self.live(at) {
                return None;
            }
            names.push(self.name[at as usize]);
            at = self.parent[at as usize];
            if at == NONE {
                return None;
            }
        }
        None
    }

    /// `names` 从行到根排（逆序）；拼成 `root\a\b` 一段 UTF-16 后一次性建成路径。
    pub(super) fn join_path(&self, root: &Path, names: &[u32]) -> PathBuf {
        let extra: usize = names
            .iter()
            .map(|name| self.names.get(*name).len() + 1)
            .sum();
        let root_len = root.as_os_str().encode_wide().count();
        let mut wide: Vec<u16> = Vec::with_capacity(root_len + extra);
        wide.extend(root.as_os_str().encode_wide());
        let mut separator = !wide.is_empty()
            && !matches!(wide.last(), Some(&unit) if unit == b'\\' as u16 || unit == b'/' as u16);
        for name in names.iter().rev() {
            if separator {
                wide.push(b'\\' as u16);
            }
            separator = true;
            wide.extend_from_slice(self.names.get(*name));
        }
        PathBuf::from(OsString::from_wide(&wide))
    }

    /// 写入一行的元数据。任何一个 `None` 都会把该列置为 [`UNKNOWN`]（"不知道"，
    /// 与"零"不同：创建日期为零的项在视图里显示空白）。
    pub fn set_attributes(
        &mut self,
        row: u32,
        size: Option<u64>,
        modified: Option<u64>,
        created: Option<u64>,
    ) {
        if let Some(attributes) = &mut self.attributes {
            attributes.size[row as usize] = size.unwrap_or(UNKNOWN);
            attributes.modified[row as usize] = modified.unwrap_or(UNKNOWN);
            attributes.created[row as usize] = created.unwrap_or(UNKNOWN);
        }
    }

    pub fn invalidate_id(&mut self, id: u64) {
        for row in self.rows_for_id(id) {
            self.set_attributes(row, None, None, None);
        }
    }
}
