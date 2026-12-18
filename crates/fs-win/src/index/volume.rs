use super::*;

/// 把紧凑索引接到查询层：`cabin-search` 只认这个 trait，不认识 NTFS。
impl IndexedVolume for VolumeIndex {
    fn root(&self) -> &Path {
        &self.root
    }

    fn rows(&self) -> u32 {
        self.index.len() as u32
    }

    fn folded_name(&self, row: u32) -> Option<&str> {
        if (row as usize) < self.index.len() && self.index.live(row) {
            Some(self.index.folded_name(row))
        } else {
            None
        }
    }

    fn raw_name(&self, row: u32) -> Option<String> {
        self.index.name_string(row)
    }

    fn attributes(&self, row: u32) -> FileAttrs {
        self.index
            .flags(row)
            .map(attrs_from_flags)
            .unwrap_or_default()
    }

    fn scan_row(&self, row: u32) -> Option<(FileAttrs, &str)> {
        let flags = self.index.flags(row)?;
        if !self.index.searchable(row) {
            return None;
        }
        Some((attrs_from_flags(flags), self.index.folded_name(row)))
    }

    fn live(&self, row: u32) -> bool {
        self.index.searchable(row)
    }

    fn full_path(&self, row: u32) -> Option<PathBuf> {
        self.index.path(&self.root, row)
    }

    fn size(&self, row: u32) -> Option<u64> {
        // 目录没有可比较的"大小"（原生也不做递归合计），带 `size:` 时按未知处理。
        if self.attributes(row).contains(FileAttrs::DIRECTORY) {
            return None;
        }
        let attributes = self.index.attributes.as_ref()?;
        let size = attributes.size.get(row as usize).copied()?;
        (size != UNKNOWN).then_some(size)
    }

    fn modified(&self, row: u32) -> Option<FileTime> {
        let attributes = self.index.attributes.as_ref()?;
        let modified = attributes.modified.get(row as usize).copied()?;
        (modified != UNKNOWN).then_some(FileTime(modified as i64))
    }

    fn is_empty_dir(&self, row: u32) -> Option<bool> {
        // 非目录没有"空目录"语义；父子链只有目录才有意义。
        self.index
            .is_dir(row)
            .then(|| !self.index.has_live_child(row))
    }

    fn scope(&self, path: &Path) -> Option<Box<dyn Fn(u32) -> bool + '_>> {
        let scope = self.index.row_for_path(&self.root, path)?;
        Some(Box::new(move |row| self.index.is_descendant(row, scope)))
    }

    fn scope_rows(&self, scope: &Path) -> Option<Box<dyn Iterator<Item = u32> + '_>> {
        let row = self.index.row_for_path(&self.root, scope)?;
        Some(self.index.subtree_rows(row))
    }

    fn entry(&self, row: u32) -> Option<Entry> {
        let path = self.index.path(&self.root, row)?;
        let name = self.index.name_string(row)?;
        let parent = path.parent()?;
        let attrs = self.attributes(row);
        let mut entry = Entry::new(
            EntryId::from_path(Arc::from(path.as_path())),
            name,
            Arc::new(EntryId::from_path(Arc::from(parent))),
            attrs,
        );
        if let Some(attributes) = &self.index.attributes {
            // 索引只存 size / mtime / ctime 三列：`FileIdBothDirectoryInfo` 里能顺手拿到
            // 的元数据就这些，MFT 路径连 ctime 都要另查。所以这里**故意**不填
            // `atime` 与 `cloud`：
            // - 访问时间（atime）另有实验证明大量机器默认关闭更新，且加一列就要改快照
            //   格式、让已有的 `CABINLS*` 快照整份失效；
            // - 云状态要逐个路径问 CfAPI，属于每文件一次系统调用，全盘索引里做不起。
            // 结果是全盘搜索里「访问日期」列为空——这是已知限制，不是漏改。
            let size = attributes.size.get(row as usize).copied().unwrap_or(UNKNOWN);
            let modified = attributes
                .modified
                .get(row as usize)
                .copied()
                .unwrap_or(UNKNOWN);
            let created = attributes
                .created
                .get(row as usize)
                .copied()
                .unwrap_or(UNKNOWN);
            // 目录不显示大小；`UNKNOWN` 表示 USN 回放后还没补到元数据，也按 0 处理。
            let visible_size = if attrs.contains(FileAttrs::DIRECTORY) || size == UNKNOWN {
                0
            } else {
                size
            };
            entry = entry.with_size(visible_size);
            if modified != UNKNOWN {
                entry = entry.with_mtime(FileTime(modified as i64));
            }
            if created != UNKNOWN {
                entry = entry.with_ctime(FileTime(created as i64));
            }
        }
        Some(entry)
    }
}
