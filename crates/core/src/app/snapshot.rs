use super::*;

impl AppCore {
    /// 收到一次完整枚举结果。
    ///
    /// 这里是"过滤 → 排序 → 裁剪选择 → 更新状态"的唯一入口，视图不需要知道顺序。
    ///
    /// 选择**按项的身份**保留（与 Explorer 的 `F5` 一致）：刷新与切视图不该把用户选好的
    /// 几个文件扔掉。索引会随排序变化，所以不能只靠 `clamp_to`——那会在项数恰好没变时
    /// 把选择挪到别的文件上。
    pub fn apply_snapshot(&mut self, entries: Vec<Entry>) {
        // 目录快照与搜索结果互斥：传进来的是一份完整目录，就不能再保留"列表里是搜索命中"
        // 这个前提——`refilter` 见到 `searching` 会整体跳过，那样 `all_entries` 换成目录、
        // `entries` 却还是上一轮搜索结果的副本，两者对不上。
        // 调用方（导航 / 「此电脑」）本来就要退出搜索，这个复位只是把不变式收进来，
        // 不让"记得先 set_searching(false)"变成隐性契约。
        self.searching = false;
        self.search_sorted = false;
        let previous = std::mem::take(&mut self.entries);
        // 先把选择原样取下来：`refilter` 里的 `clamp_to` 会按**新**的项数裁旧下标，
        // 一旦列表变短就先把"被挤到前面去的项"裁掉，之后再按身份找回就来不及了。
        let selection = std::mem::take(&mut self.selection);
        self.all_entries = Arc::new(entries.into_iter().map(Arc::new).collect());
        self.refilter();
        self.refresh_folder_kind();
        self.selection = selection;
        self.restore_selection(&previous);
        if let Some(tab) = self.tabs.active_mut() {
            tab.status = TabStatus::Loaded {
                count: self.entries.len(),
            };
        }
    }

    /// 往当前快照追加一批条目（图库分批扫描）。
    ///
    /// 与 [`Self::apply_snapshot`] 一样完整重排 / 重筛，但保留已有条目：
    /// 先到的照片先显示，后面的批次追加进来时不能把用户刚点中的项清掉。
    /// 只用于目录快照；搜索结果有自己的追加通路。
    ///
    /// 返回实际追加的条目数（被隐藏 / 系统项过滤掉的也算在返回值里，
    /// 因为它们在 `all_entries` 中占位，后续属性回填与排序仍要能找到）。
    pub fn append_snapshot(&mut self, entries: impl IntoIterator<Item = Entry>) -> usize {
        let previous = std::mem::take(&mut self.entries);
        let selection = std::mem::take(&mut self.selection);
        let mut all = (*self.all_entries).clone();
        let before = all.len();
        all.extend(entries.into_iter().map(Arc::new));
        let added = all.len() - before;
        self.all_entries = Arc::new(all);
        self.refilter();
        self.selection = selection;
        self.restore_selection(&previous);
        if let Some(tab) = self.tabs.active_mut() {
            tab.status = TabStatus::Loaded {
                count: self.entries.len(),
            };
        }
        added
    }

    /// 收到一批增量变化（目录监听 / 后台对账）。
    ///
    /// 只动受影响的项：按名字覆盖或插入，其余项（连同选择、滚动位置）原地不动。
    /// 删除与改名都表现为"这个名字不见了"，所以 `removed` 只装名字。
    ///
    /// 返回实际发生的增删改数量——为 0 表示这一批是空转（例如自己刚执行过的操作又被
    /// 监听报了一遍），调用方不必重建行。
    pub fn apply_delta(&mut self, delta: SnapshotDelta) -> DeltaStats {
        if delta.is_empty() || self.searching {
            return DeltaStats::default();
        }
        let previous = self.entries.clone();
        let selection = std::mem::take(&mut self.selection);

        let removed_keys: std::collections::HashSet<String> =
            delta.removed.iter().map(|name| name_key(name)).collect();
        let all_entries = Arc::make_mut(&mut self.all_entries);
        let before = all_entries.len();
        if !removed_keys.is_empty() {
            all_entries.retain(|entry| !removed_keys.contains(&name_key(entry.name())));
        }
        let mut stats = DeltaStats {
            removed: before - all_entries.len(),
            ..DeltaStats::default()
        };

        // 一次监听批量往往几十到几百条（解压、批量改名、`git checkout`）。进循环前建一次
        // 名字 → 下标的表：逐项 `position` 是 O(n·m)，而且每次比较都要现算两遍 `name_key`，
        // 这些开销全落在 UI 线程上。
        let mut positions: HashMap<String, usize> = HashMap::with_capacity(all_entries.len());
        for (index, entry) in all_entries.iter().enumerate() {
            // 键相同的重复项（非 NTFS 介质）保留第一个，与原来 `position` 取首个命中一致。
            positions.entry(name_key(entry.name())).or_insert(index);
        }

        for mut entry in delta.upserted {
            let key = name_key(entry.name());
            match positions.get(&key).copied() {
                Some(index) => {
                    // 目录监听给出的是「没读过属性」的新条目；直接替换会把已回填的
                    // 标记 / 作者 / 标题清空（改一次名就白读一遍）。先沿用旧值，
                    // UI 随后把这一项重新排进属性队列，真的变了会在下一块回执里覆盖。
                    let current = &all_entries[index];
                    entry.tags = current.tags.clone();
                    entry.authors = current.authors.clone();
                    entry.title = current.title.clone();
                    entry.date_taken = current.date_taken;
                    entry.rating = current.rating;
                    entry.copyright = current.copyright.clone();
                    entry.artist = current.artist.clone();
                    entry.album = current.album.clone();
                    entry.duration = current.duration;
                    entry.comments = current.comments.clone();
                    entry.subject = current.subject.clone();
                    entry.original_location = current.original_location.clone();
                    entry.date_deleted = current.date_deleted;
                    entry.extras = current.extras.clone();
                    entry.sharing = current.sharing.clone();
                    all_entries[index] = Arc::new(entry);
                    stats.updated += 1;
                }
                None => {
                    // 同一批里重复出现的名字，后面的条目要能查到刚追加的这一项。
                    positions.insert(key, all_entries.len());
                    all_entries.push(Arc::new(entry));
                    stats.added += 1;
                }
            }
        }

        if stats.is_empty() {
            self.selection = selection;
            return stats;
        }

        self.refilter();
        self.refresh_folder_kind();
        self.selection = selection;
        stats.deselected = self.restore_selection(&previous);
        if let Some(tab) = self.tabs.active_mut() {
            tab.status = TabStatus::Loaded {
                count: self.entries.len(),
            };
        }
        stats
    }

    /// 把 Shell 读到的标记 / 作者 / 标题 / 拍摄日期 / 评级回填到条目上，并按当前排序与筛选重建列表。
    ///
    /// 属性读取是异步的：列可见时 UI 只请求当前目录，读回来按 `EntryId` 对齐。
    /// 回填会改变排序键（标记 / 作者 / 标题 / 拍摄日期 / 评级列）的结果，所以要像 `apply_delta` 一样
    /// 保留选择、重建可见项，再按身份找回行号。
    ///
    /// 返回是否真的改了至少一项——全都没变化时调用方不用重绘。
    pub fn apply_entry_properties(
        &mut self,
        values: &[EntryPropertyPatch],
    ) -> bool {
        if values.is_empty() {
            return false;
        }
        let lookup: HashMap<&EntryId, &EntryPropertyPatch> = values
            .iter()
            .map(|patch| (&patch.id, patch))
            .collect();
        let previous = Arc::clone(&self.entries);
        let selection = std::mem::take(&mut self.selection);
        let all_entries = Arc::make_mut(&mut self.all_entries);
        let mut changed = false;
        for entry in all_entries.iter_mut() {
            let Some(patch) = lookup.get(&entry.id) else {
                continue;
            };
            let recycle = patch.recycle.as_ref().filter(|_| *entry.parent == EntryId::RecycleBin);
            let size = recycle.and_then(|info| info.size).unwrap_or(entry.size);
            let modified = recycle.and_then(|info| info.modified).unwrap_or(entry.mtime);
            let item_type = recycle.and_then(|info| info.item_type.as_ref()).or(entry.shell_type.as_ref());
            if entry.tags == patch.tags
                && entry.size == size
                && entry.mtime == modified
                && entry.shell_type.as_ref() == item_type
                && entry.authors == patch.authors
                && entry.title == patch.title
                && entry.date_taken == patch.date_taken
                && entry.rating == patch.rating
                && entry.copyright == patch.copyright
                && entry.artist == patch.artist
                && entry.album == patch.album
                && entry.duration == patch.duration
                && entry.comments == patch.comments
                && entry.subject == patch.subject
                && entry.original_location == patch.original_location
                && entry.date_deleted == patch.date_deleted
                && entry.extras == patch.extras
                && entry.sharing == patch.sharing
            {
                continue;
            }
            let mut updated = entry.with_properties(crate::entry::EntryProperties {
                tags: patch.tags.clone(),
                authors: patch.authors.clone(),
                title: patch.title.clone(),
                date_taken: patch.date_taken,
                rating: patch.rating,
                copyright: patch.copyright.clone(),
                artist: patch.artist.clone(),
                album: patch.album.clone(),
                duration: patch.duration,
                comments: patch.comments.clone(),
                subject: patch.subject.clone(),
                original_location: patch.original_location.clone(),
                date_deleted: patch.date_deleted,
                extras: patch.extras.clone(),
                sharing: patch.sharing.clone(),
            });
            updated.size = size;
            updated.mtime = modified;
            updated.shell_type = item_type.cloned();
            *entry = Arc::new(updated);
            changed = true;
        }
        if !changed {
            self.selection = selection;
            return false;
        }
        if self.searching {
            // 属性回填替换了条目的 `Arc`：下一份搜索快照不能再按旧指针认前缀，退回完整重建。
            self.search_view_patched = true;
            self.apply_search_view();
        } else {
            self.refilter();
        }
        self.selection = selection;
        self.restore_selection(&previous);
        if let Some(tab) = self.tabs.active_mut() {
            tab.status = TabStatus::Loaded {
                count: self.entries.len(),
            };
        }
        true
    }

    /// 让选择跟着"项"走：用旧可见列表的身份找回新位置，找不到就是真的没了。
    ///
    /// 搜索结果每 200 ms 换一份快照、属性回填也会重建列表；这里不能再给每条结果
    /// clone 一份 `EntryId` 建整表哈希表——没有选择时更是白扫一遍。快照里未变的
    /// 项共享同一个 `Arc<Entry>`，先按地址匹配；对不上（目录重载、回填换了 Arc）
    /// 再只为选中的旧项按身份查一遍。
    pub(super) fn restore_selection(&mut self, previous: &[Arc<Entry>]) -> usize {
        if previous.is_empty() {
            // 列表本来就是空的（首次加载 / 刚切标签）：没有可对齐的旧项，选择必须清掉。
            self.selection.clear();
            return 0;
        }
        if self.selection.is_empty() {
            return 0;
        }
        let old_indices: Vec<usize> = self.selection.iter().collect();
        let mut moved: HashMap<usize, usize> = HashMap::with_capacity(old_indices.len());
        let mut by_pointer: HashMap<usize, usize> = HashMap::with_capacity(old_indices.len());
        for &old in &old_indices {
            if let Some(entry) = previous.get(old) {
                by_pointer.insert(Arc::as_ptr(entry) as usize, old);
            }
        }
        if !by_pointer.is_empty() {
            for (new_index, entry) in self.entries.iter().enumerate() {
                if let Some(old) = by_pointer.remove(&(Arc::as_ptr(entry) as usize)) {
                    moved.insert(old, new_index);
                    if by_pointer.is_empty() {
                        break;
                    }
                }
            }
        }
        if !by_pointer.is_empty() {
            let wanted: HashMap<&EntryId, usize> = by_pointer
                .into_values()
                .filter_map(|old| previous.get(old).map(|entry| (&entry.id, old)))
                .collect();
            if !wanted.is_empty() {
                let mut found = 0usize;
                for (new_index, entry) in self.entries.iter().enumerate() {
                    if let Some(&old) = wanted.get(&entry.id) {
                        if moved.insert(old, new_index).is_none() {
                            found += 1;
                            if found == wanted.len() {
                                break;
                            }
                        }
                    }
                }
            }
        }
        self.selection.remap(|old| moved.get(&old).copied())
    }
}
