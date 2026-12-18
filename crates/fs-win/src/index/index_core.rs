use super::*;

impl Index {
    /// 建索引。第 0 行固定是卷根（空名称，`DIRECTORY`）。
    pub fn new(root_id: u64, metadata: bool) -> Self {
        let mut value = Self {
            ids: Vec::new(),
            parent: Vec::new(),
            name: Vec::new(),
            flags: Vec::new(),
            names: Names::new(),
            attributes: metadata.then(|| Attributes {
                size: Vec::new(),
                modified: Vec::new(),
                created: Vec::new(),
            }),
            order: Vec::new(),
            delta: HashMap::new(),
            building: true,
            first: Vec::new(),
            next: Vec::new(),
        };
        value
            .append(root_id, NONE, OsStr::new(""), DIRECTORY)
            .expect("根节点写入不会失败");
        value.reindex();
        value
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn live(&self, row: u32) -> bool {
        self.flags
            .get(row as usize)
            .is_some_and(|flags| flags & DEAD == 0)
    }

    /// 行本身存活，且所有祖先都不是排除目录 / 不可读目录。
    pub fn searchable(&self, row: u32) -> bool {
        let mut at = row;
        for _ in 0..1024 {
            let Some(&flags) = self.flags.get(at as usize) else {
                return false;
            };
            if flags & (DEAD | BLOCKED) != 0 || (flags & EXCLUDED != 0 && at != row) {
                return false;
            }
            if at == 0 {
                return row != 0;
            }
            at = self.parent[at as usize];
        }
        false
    }

    pub fn is_dir(&self, row: u32) -> bool {
        self.flags[row as usize] & DIRECTORY != 0
    }

    /// `row` 是否在 `ancestor` 之下（不含 `ancestor` 自己）。目录范围过滤用。
    ///
    /// 只看父链，不判可见性：可见性由查询层按 `searchable` 再筛一遍。
    pub fn is_descendant(&self, row: u32, ancestor: u32) -> bool {
        if row == 0 || row == ancestor {
            return false;
        }
        let mut at = self.parent.get(row as usize).copied().unwrap_or(NONE);
        // 父链最深也不会超过行数；固定上限只用来防坏链死循环。
        for _ in 0..1024 {
            if at == NONE {
                return false;
            }
            if at == ancestor {
                return true;
            }
            at = self.parent.get(at as usize).copied().unwrap_or(NONE);
        }
        false
    }

    /// `scope` 子树里的行（不含 `scope` 自身），按 `first` / `next` 子链遍历。
    /// `scope == 0` 是整卷，直接给线性行号，顺序与整卷扫描一致。
    pub(super) fn subtree_rows(&self, scope: u32) -> Box<dyn Iterator<Item = u32> + '_> {
        if scope == 0 {
            return Box::new(1..self.len() as u32);
        }
        let mut pending = Vec::new();
        self.push_children(scope, &mut pending);
        Box::new(SubtreeRows {
            index: self,
            pending,
        })
    }

    pub(super) fn push_children(&self, row: u32, pending: &mut Vec<u32>) {
        let mut child = self.first.get(row as usize).copied().unwrap_or(NONE);
        for _ in 0..self.len() {
            if child == NONE {
                break;
            }
            pending.push(child);
            child = self.next.get(child as usize).copied().unwrap_or(NONE);
        }
    }

    /// 把卷内路径解析成目录行，供「目录内递归搜索」按根前缀过滤。
    ///
    /// 解析不出来、或这个目录在索引里不可搜索（建库时被排除的开发目录、已失效）
    /// 时返回 `None`：调用方必须退回遍历，不能把「索引没有」当成「没有结果」。
    pub fn row_for_path(&self, root: &Path, path: &Path) -> Option<u32> {
        let names = relative_names(root, path)?;
        let mut row = 0u32;
        for name in names {
            row = self.child_dir(row, &name)?;
        }
        if row == 0 {
            // 卷根本身是合法范围：整卷查询。
            return Some(0);
        }
        (self.searchable(row) && self.flags[row as usize] & EXCLUDED == 0).then_some(row)
    }

    /// 在 `parent` 的直接子行里按折叠名找目录。目录范围逐段解析路径时用。
    pub(super) fn child_dir(&self, parent: u32, folded: &str) -> Option<u32> {
        let mut row = self.first.get(parent as usize).copied().unwrap_or(NONE);
        for _ in 0..self.len() {
            if row == NONE {
                return None;
            }
            let at = row as usize;
            let flags = *self.flags.get(at)?;
            if flags & (DEAD | BLOCKED | EXCLUDED) == 0
                && flags & DIRECTORY != 0
                && self.names.folded(self.name[at]) == folded
            {
                return Some(row);
            }
            row = *self.next.get(at)?;
        }
        None
    }

    /// 同一文件引用号可能对应多行（硬链接 / 别名），全部返回。
    pub fn rows_for_id(&self, id: u64) -> Vec<u32> {
        let start = self
            .order
            .partition_point(|row| self.ids[*row as usize] < id);
        let mut rows = self.order[start..]
            .iter()
            .take_while(|row| self.ids[**row as usize] == id)
            .copied()
            .filter(|row| self.live(*row))
            .collect::<Vec<_>>();
        rows.extend(
            self.delta
                .get(&id)
                .into_iter()
                .flatten()
                .copied()
                .filter(|row| self.live(*row)),
        );
        rows
    }

    pub(super) fn directory_for_id(&self, id: u64) -> Option<u32> {
        let start = self
            .order
            .partition_point(|row| self.ids[*row as usize] < id);
        self.order[start..]
            .iter()
            .take_while(|row| self.ids[**row as usize] == id)
            .chain(self.delta.get(&id).into_iter().flatten())
            .copied()
            .find(|row| self.live(*row) && self.is_dir(*row))
    }

    /// `id` 是否已经是 `parent` 自己或它的祖先。junction / 卷影副本
    /// 可能把目录列到自己的子树下面，这种项是别名，不能再当子节点递归。
    pub fn aliases_ancestor(&self, parent: u32, id: u64) -> bool {
        let mut at = parent;
        for _ in 0..1024 {
            let Some(&value) = self.ids.get(at as usize) else {
                return false;
            };
            if value == id {
                return true;
            }
            if at == 0 {
                return false;
            }
            at = self.parent[at as usize];
        }
        false
    }
}
