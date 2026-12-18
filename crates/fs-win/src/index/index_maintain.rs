use super::*;

impl Index {
    pub fn apply_exclusions(&mut self, enabled: bool) {
        for row in 1..self.len() {
            self.flags[row] &= !EXCLUDED;
            if enabled
                && self.flags[row] & DIRECTORY != 0
                && excluded_name(self.names.folded(self.name[row]))
            {
                self.flags[row] |= EXCLUDED;
            }
        }
    }

    /// 真正搬掉 `DEAD` / 不可搜索的行，并压缩所有列。
    pub fn compact(&mut self) -> Result<()> {
        let end = self.len() as u32;
        let first_removed = (1..end).find(|row| !self.searchable(*row));
        // 大多数快照只含存活行且名称全被引用：保留现有字符串池，
        // 不要为了压缩临时再分配一份完整拷贝。
        if first_removed.is_none() {
            let mut referenced = vec![false; self.names.len()];
            for &name in &self.name {
                referenced[name as usize] = true;
            }
            if referenced.into_iter().all(|used| used) {
                self.name.shrink_to_fit();
                self.shrink_columns();
                return Ok(());
            }
        }
        let first = first_removed.unwrap_or(end);
        let keep: Vec<_> = (0..first)
            .chain((first.saturating_add(1)..end).filter(|row| self.searchable(*row)))
            .collect();
        let mut remap = vec![NONE; self.len()];
        for (next, old) in keep.iter().enumerate() {
            remap[*old as usize] = next as u32;
        }
        let mut names = Names::new();
        let mut name_ids = Vec::with_capacity(keep.len());
        for row in &keep {
            name_ids.push(names.intern_units(self.names.get(self.name[*row as usize]))?);
        }
        for (next, old) in keep.iter().enumerate() {
            let old = *old as usize;
            self.ids[next] = self.ids[old];
            self.flags[next] = self.flags[old];
            self.parent[next] = self
                .parent
                .get(old)
                .filter(|parent| **parent != NONE)
                .map_or(NONE, |parent| remap[*parent as usize]);
            if let Some(attributes) = &mut self.attributes {
                attributes.size[next] = attributes.size[old];
                attributes.modified[next] = attributes.modified[old];
                attributes.created[next] = attributes.created[old];
            }
        }
        self.ids.truncate(keep.len());
        self.flags.truncate(keep.len());
        self.parent.truncate(keep.len());
        self.name = name_ids;
        self.names = names;
        if let Some(attributes) = &mut self.attributes {
            attributes.size.truncate(keep.len());
            attributes.modified.truncate(keep.len());
            attributes.created.truncate(keep.len());
        }
        self.shrink_columns();
        Ok(())
    }

    pub(super) fn shrink_columns(&mut self) {
        if let Some(attributes) = &mut self.attributes {
            attributes.size.shrink_to_fit();
            attributes.modified.shrink_to_fit();
            attributes.created.shrink_to_fit();
        }
        self.ids.shrink_to_fit();
        self.flags.shrink_to_fit();
        self.parent.shrink_to_fit();
        self.names.shrink();
        self.reindex();
        self.rebuild_children();
    }

    /// 从快照恢复后的完整自检（列长度、父子关系、名称引用、目录环）。
    pub fn validate(&mut self) -> Result<()> {
        let n = self.len();
        ensure!(
            n > 0
                && n <= MAX_ROWS
                && self.parent.len() == n
                && self.name.len() == n
                && self.flags.len() == n,
            "快照索引列长度无效"
        );
        ensure!(
            self.parent[0] == NONE && self.flags[0] == DIRECTORY,
            "快照根节点无效"
        );
        self.names.validate()?;
        ensure!(
            self.name.iter().all(|id| (*id as usize) < self.names.len()),
            "快照名称引用无效"
        );
        ensure!(
            self.names.get(self.name[0]).is_empty()
                && self.name.iter().skip(1).all(|id| !self.names.get(*id).is_empty()),
            "快照空名称无效"
        );
        ensure!(
            self.flags
                .iter()
                .all(|flags| flags & !(DIRECTORY | REPARSE | DEAD | EXCLUDED | HIDDEN | BLOCKED | SYSTEM) == 0),
            "快照属性无效"
        );
        ensure!(
            self.parent.iter().enumerate().skip(1).all(|(index, parent)| {
                (*parent as usize) < n
                    && *parent as usize != index
                    && self.flags[*parent as usize] & DIRECTORY != 0
            }),
            "快照父节点无效"
        );
        let mut seen = vec![0u8; n];
        seen[0] = 2;
        for start in 1..n {
            let mut at = start;
            let mut trail = Vec::new();
            while seen[at] == 0 {
                seen[at] = 1;
                trail.push(at);
                at = self.parent[at] as usize;
            }
            ensure!(seen[at] == 2, "快照目录循环");
            for row in trail {
                seen[row] = 2;
            }
        }
        if let Some(attributes) = &self.attributes {
            ensure!(
                attributes.size.len() == n
                    && attributes.modified.len() == n
                    && attributes.created.len() == n,
                "快照属性列长度无效"
            );
        }
        self.reindex();
        self.rebuild_children();
        Ok(())
    }

    pub fn heap_bytes(&self) -> usize {
        self.ids.capacity() * 8
            + self.parent.capacity() * 4
            + self.name.capacity() * 4
            + self.flags.capacity()
            + (self.order.capacity() + self.first.capacity() + self.next.capacity()) * 4
            + self.delta.capacity() * 40
            + self
                .delta
                .values()
                .map(|rows| rows.capacity() * 4)
                .sum::<usize>()
            + self.names.bytes()
            + self.attributes.as_ref().map_or(0, |attributes| {
                (attributes.size.capacity()
                    + attributes.modified.capacity()
                    + attributes.created.capacity())
                    * 8
            })
    }

    /// 搜索时按 id 取折叠后的名字（Ember 排序 / 匹配都用它）。
    pub fn folded_name(&self, row: u32) -> &str {
        self.names.folded(self.name[row as usize])
    }

    /// 是否还有存活的直接子项。`empty:` 判定空目录用。
    ///
    /// 删除只置 `DEAD` 位、不摘链，所以这里跳过已删除的子行；被排除目录下的子项
    /// 仍然是真实存在的条目，照常算"非空"。
    pub fn has_live_child(&self, row: u32) -> bool {
        let mut at = self.first.get(row as usize).copied().unwrap_or(NONE);
        for _ in 0..self.len() {
            if at == NONE {
                return false;
            }
            if self.live(at) {
                return true;
            }
            at = self.next.get(at as usize).copied().unwrap_or(NONE);
        }
        false
    }

    /// 原始大小写的名字（搜索结果要还原成 `Entry`，不能拿折叠串当文件名）。
    pub fn name_string(&self, row: u32) -> Option<String> {
        let name = self.name.get(row as usize)?;
        Some(String::from_utf16_lossy(self.names.get(*name)))
    }

    /// 行上的紧凑标志位（DIRECTORY / REPARSE / HIDDEN / SYSTEM…）。
    pub fn flags(&self, row: u32) -> Option<u8> {
        self.flags.get(row as usize).copied()
    }

    /// 按文件引用号找**目录行**。增量回放要用它把「父引用号」落到「父行」上。
    pub fn dir_row_for_id(&self, id: u64) -> Option<u32> {
        self.rows_for_id(id)
            .into_iter()
            .find(|row| self.is_dir(*row))
    }
}
