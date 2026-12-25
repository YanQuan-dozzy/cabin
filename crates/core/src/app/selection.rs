use super::*;

fn item_count(count: usize) -> String {
    let mut digits = count.to_string();
    let mut index = digits.len();
    while index > 3 {
        index -= 3;
        digits.insert(index, ',');
    }
    digits
}

#[test]
fn status_groups_long_counts_by_thousands() {
    assert_eq!(item_count(999), "999");
    assert_eq!(item_count(18_166), "18,166");
    assert_eq!(item_count(1_000_000), "1,000,000");
}

impl AppCore {
    /// 状态栏的三个独立段落：总数常显，选中数与合计大小按需出现。
    /// 键入定位：敲一个字符并跳到第一个匹配项。返回是否改变了选择。
    ///
    /// 「同一个字符重复」走循环语义（从当前项的下一个开始找），否则从当前项开始找；
    /// 前缀没命中任何项时选择不动——用户还在拼前缀，半路乱跳比不动更糟。
    pub fn type_ahead_push(&mut self, ch: char) -> bool {
        let now = std::time::Instant::now();
        if self.type_ahead.push(ch, now).is_none() {
            return false;
        }
        // 先算好前缀与起点，再动选择：前缀借在 `type_ahead` 上，不能跨可变借用。
        let cycle = self.type_ahead.repeats_one();
        let prefix = if cycle {
            match self.type_ahead.buffer().chars().next() {
                Some(first) => first.to_string(),
                None => return false,
            }
        } else {
            self.type_ahead.buffer().to_string()
        };
        let from = match self.selection.focus() {
            Some(focus) if cycle => focus + 1,
            Some(focus) => focus,
            None => 0,
        };
        let Some(index) = find_prefix(&self.entries, &prefix, from) else {
            return false;
        };
        self.selection.set_single(index);
        true
    }

    /// 退格：缩短前缀并重新定位。前缀空了就返回 `false`。
    pub fn type_ahead_backspace(&mut self) -> bool {
        let now = std::time::Instant::now();
        if !self.type_ahead.backspace(now) {
            return false;
        }
        let prefix = self.type_ahead.buffer().to_string();
        let from = self.selection.focus().unwrap_or(0);
        let Some(index) = find_prefix(&self.entries, &prefix, from) else {
            return false;
        };
        self.selection.set_single(index);
        true
    }

    /// 清空前缀。换目录、点选其它项时调用：下一次敲键从新前缀开始。
    pub fn type_ahead_reset(&mut self) {
        self.type_ahead.clear();
    }

    pub fn status_segments(&self) -> StatusSegments {
        let selected_count = self.selection.len();
        let selected = match selected_count {
            0 => None,
            1 => Some(tr("选中 1 个项目").to_string()),
            count => Some(tr_fill("已选择 {} 个项目", &[&item_count(count)])),
        };
        // 原生只在选中的全是文件时显示合计大小；选中文件夹或混合选择都不显示。
        // 0 字节文件仍要显示 `0 字节`，所以不能用 sum == 0 判断有无大小段。
        let size = (selected_count > 0)
            .then(|| {
                self.selection.iter().try_fold(0u64, |total, index| {
                    self.entries
                        .get(index)
                        .filter(|entry| !entry.is_dir)
                        .map(|entry| total.saturating_add(entry.size))
                })
            })
            .flatten();
        StatusSegments {
            total: tr_fill("{} 个项目", &[&item_count(self.entries.len())]),
            selected,
            size,
        }
    }
    /// 还原全部与清空都针对完整快照，列筛选只影响可见行与选区。
    pub fn recycle_restore_targets(&self, all: bool) -> Vec<EntryId> {
        if !self.is_recycle_bin() {
            return Vec::new();
        }
        if all {
            self.all_entries.iter().map(|entry| entry.id.clone()).collect()
        } else {
            self.selected_ids()
        }
    }
    // —— 选中项 ——

    /// 选中项的位置标识，顺序与列表一致（复制/粘贴/删除都按这个顺序提交）。
    pub fn selected_ids(&self) -> Vec<EntryId> {
        self.selection
            .iter()
            .filter_map(|index| self.entries.get(index))
            .map(|entry| entry.id.clone())
            .collect()
    }

    /// 唯一的选中项（重命名、属性这类只对单项生效的命令用）。
    pub fn single_selected(&self) -> Option<&Entry> {
        if self.selection.len() != 1 {
            return None;
        }
        self.selection
            .primary()
            .and_then(|index| self.entries.get(index))
            .map(Arc::as_ref)
    }

    /// 选中项本身，顺序与 [`Self::selected_ids`] 一致。
    ///
    /// 只读属性（云状态、共享信息）要按项判断时用它；`selected_ids` 那边拿不到状态。
    pub fn selected_entries(&self) -> Vec<&Entry> {
        self.selection
            .iter()
            .filter_map(|index| self.entries.get(index))
            .map(Arc::as_ref)
            .collect()
    }

    /// 系统提取向导一次只接受一个磁盘归档文件。
    pub fn selected_archive(&self) -> Option<&EntryId> {
        let entry = self.single_selected()?;
        let path = entry.id.as_path()?;
        (!entry.is_dir && crate::archive::is_archive_path(path)).then_some(&entry.id)
    }

    /// Win10 图片工具需要从目录视图选中图片。搜索结果没有该播放入口。
    pub fn can_start_picture_slideshow(&self) -> bool {
        self.folder_kind() == FolderKind::Pictures
            && !self.is_searching()
            && !self.selection.is_empty()
            && self.selection.iter().all(|index| {
                self.entry(index).is_some_and(Self::is_slideshow_picture)
            })
    }

    /// 单选播放当前列表中的全部图片，多选只播放选中的图片，均按列表顺序播放。
    pub fn picture_slideshow_targets(&self) -> Vec<EntryId> {
        if !self.can_start_picture_slideshow() {
            return Vec::new();
        }
        if self.selection.len() > 1 {
            return self.selected_ids();
        }
        self.visible_entries()
            .iter()
            .filter(|entry| Self::is_slideshow_picture(entry))
            .map(|entry| entry.id.clone())
            .collect()
    }

    pub(super) fn is_slideshow_picture(entry: &Entry) -> bool {
        !entry.is_dir && entry.id.as_path().is_some() && is_picture_name(&entry.name)
    }

    /// 当前选区是否全是同一种媒体文件（Win10「音乐工具 / 视频工具」的显示条件）。
    ///
    /// 混合选中音乐和视频、或混入非媒体文件时不出现这两个上下文页签；搜索结果的
    /// 入口纪律与图片工具一致，不显示。
    pub fn media_selection(&self) -> Option<MediaKind> {
        if self.is_searching() {
            return None;
        }
        let mut kind: Option<MediaKind> = None;
        for index in self.selection.iter() {
            let entry = self.entry(index)?;
            if entry.is_dir || entry.id.as_path().is_none() {
                return None;
            }
            let current = MediaKind::for_name(&entry.name)?;
            match kind {
                Some(existing) if existing != current => return None,
                Some(_) => {}
                None => kind = Some(current),
            }
        }
        kind
    }

    /// 当前选区是否全是图片文件（不含文件夹与虚拟项）。
    ///
    /// 原生在选中图片时给出「图片工具 / 管理」上下文页签；混选或夹着别的类型时不出现。
    pub fn selection_is_pictures(&self) -> bool {
        if self.is_searching() || self.selection.is_empty() {
            return false;
        }
        self.selection.iter().all(|index| {
            self.entry(index).is_some_and(|entry| {
                !entry.is_dir && entry.id.as_path().is_some() && is_picture_name(&entry.name)
            })
        })
    }

    /// 当前选区是否全是可执行程序（Win10「应用程序工具」的显示条件）。
    ///
    /// 与图片工具同一纪律：必须是本地文件、不含文件夹与虚拟项，混合选区不出现；
    /// 搜索结果的入口同样不显示。`.lnk` 不属于这一类（原生另有快捷方式工具）。
    pub fn selection_is_applications(&self) -> bool {
        if self.is_searching() || self.selection.is_empty() {
            return false;
        }
        self.selection.iter().all(|index| {
            self.entry(index).is_some_and(|entry| {
                !entry.is_dir
                    && entry.id.as_path().is_some()
                    && is_application_name(&entry.name)
            })
        })
    }

    /// 「全部播放」的目标：当前视图里同类型的全部媒体，按列表顺序。
    ///
    /// 原生在音乐 / 视频工具里的「全部播放」播的是这个文件夹里的同类文件，
    /// 不是只播选中的几个；多选时用户仍看得到整组进入播放器。
    pub fn media_play_targets(&self, kind: MediaKind) -> Vec<EntryId> {
        self.visible_entries()
            .iter()
            .filter(|entry| {
                !entry.is_dir
                    && entry.id.as_path().is_some()
                    && MediaKind::for_name(&entry.name) == Some(kind)
            })
            .map(|entry| entry.id.clone())
            .collect()
    }

    /// 目录里是否已有这个名字（Windows 语义：忽略大小写）。
    ///
    /// 用 `all_entries` 而不是可见项：隐藏文件也占用名字，重名判断漏掉它会生成
    /// 两个同名文件（第二个会被 Shell 直接改成 "(2)"，用户看到的和输入的不一致）。
    pub fn has_name(&self, name: &str) -> bool {
        self.all_entries
            .iter()
            .any(|entry| name_eq(entry.name(), name))
    }

    /// 按名字（忽略大小写）找可见项索引。
    ///
    /// 新建 / 改名之后要选中刚出现的项：`reload` 会清空选择，只能靠名字找回来。
    pub fn index_of_name(&self, name: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| name_eq(entry.name(), name))
    }

    /// 除 `exclude` 外是否已有同名项。
    ///
    /// 重命名必须用它：把 `abc.txt` 改成 `ABC.txt` 是合法的「只改大小写」，
    /// 用 `has_name` 会把它自己算成冲突，改名永远提交不了。
    pub fn has_other_name(&self, name: &str, exclude: &EntryId) -> bool {
        self.all_entries
            .iter()
            .any(|entry| &entry.id != exclude && name_eq(entry.name(), name))
    }
}
