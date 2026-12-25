//! 系统属性列（标记 / 作者 / 标题）的按需读取与回填。
//!
//! 目录枚举不读属性：每个文件一次属性存储调用，大目录会被拖垮。列可见时按 16 项
//! 一块把当前目录的条目交给 Shell STA，读回一块就回填并重排；块与块之间 Shell 还能处理
//! 图标 / 缩略图请求，不会把界面拖住。离开目录后旧批次的回执按 revision 丢弃。
use std::collections::{HashSet, VecDeque};
use cabin_shell_win::ColumnRead;

use super::*;

/// 一次交给 Shell 的条目数。太小往返多，太大占住唯一的 Shell STA（读属性期间
/// 图标 / 缩略图 / 菜单请求只能排队）。48 条一块在大目录上会把一次队列占着数十毫秒，
/// 降到 16 让别的 Shell 请求能在块与块之间插进来。
const PROPERTY_CHUNK: usize = 16;

/// 攒够多少条属性才回填一次。
///
/// 每块回来就 `apply_entry_properties` + `bump_rows` 的话，成本是
/// **每条结果一次全表扫描**：五万条搜索结果要扫 1000 多遍整份列表（`Arc::make_mut`
/// 还会每遍复制一遍快照），几秒钟的卡顿就是这么来的。攒成一批再回填，
/// 扫描次数降到 1/20，而属性出现在界面上的延迟仍是亚秒级。
const PROPERTY_FLUSH: usize = 1024;

/// 需要读取系统属性时，属性列的一份清单。
///
/// 与排序键分开列：列可以隐藏，排序键仍可能停在属性上（图标视图里按评级排序）。
const PROPERTY_COLUMNS: [ColumnId; 15] = [
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
    ColumnId::DateTaken,
    ColumnId::Rating,
    ColumnId::Copyright,
    ColumnId::Artist,
    ColumnId::Album,
    ColumnId::Duration,
    ColumnId::OriginalLocation,
    ColumnId::DateDeleted,
    ColumnId::Shared,
    ColumnId::SharedWith,
    ColumnId::Comments,
    ColumnId::Subject,
];

/// 是否需要读系统属性：详细信息里打开了任一属性列，或当前按属性键排序 / 分组。
///
/// 排序 / 分组也要读：图标视图里按「评级」排序时列不显示，但行顺序依赖属性值；
/// 只按"列可见"判断会让排序看起来没生效（值全空，顺序退回名称兜底）。
pub(in crate::explorer) fn scan_needed(
    view: ViewMode,
    columns: &cabin_core::columns::ColumnSet,
    sort: cabin_core::sort::SortKey,
    group: Option<cabin_core::sort::SortKey>,
) -> bool {
    let lists_property_column =
        view == ViewMode::Details
            && (PROPERTY_COLUMNS.into_iter().any(|column| columns.contains(column))
                // 追加属性列（VIEW-2）由 core 的定义表驱动，不必在这里再抄一遍。
                || cabin_core::columns::EXTRA_COLUMNS
                    .iter()
                    .any(|spec| columns.contains(spec.id)));
    lists_property_column
        // 排序 / 分组键是否靠属性回填由 core 判断：追加属性列（VIEW-2）也在这条通路里，
        // 在这里再抄一份清单迟早会漏。
        || sort.needs_properties()
        || group.is_some_and(cabin_core::sort::SortKey::needs_properties)
}

/// 六列布局只读回收站自己的五个属性，另加文档或媒体列时才扩大读取范围。
fn recycle_column_read(
    view: ViewMode,
    columns: &ColumnSet,
    sort: SortKey,
    group: Option<SortKey>,
) -> ColumnRead {
    let mut extra = columns.clone();
    extra.set_visible(ColumnId::OriginalLocation, false);
    extra.set_visible(ColumnId::DateDeleted, false);
    let extra_key = |key| match key {
        SortKey::OriginalLocation | SortKey::DateDeleted => SortKey::Name,
        _ => key,
    };
    if scan_needed(view, &extra, extra_key(sort), group.map(extra_key)) {
        ColumnRead::RecycleBinExtended
    } else {
        ColumnRead::RecycleBin
    }
}

#[test]
fn recycle_bin_requests_extra_properties_only_for_extra_columns_or_sort_keys() {
    let mut columns = ColumnSet::recycle_bin_win11();
    assert_eq!(
        recycle_column_read(ViewMode::Details, &columns, SortKey::DateDeleted, Some(SortKey::OriginalLocation)),
        ColumnRead::RecycleBin,
    );
    assert_eq!(
        recycle_column_read(ViewMode::Tiles, &columns, SortKey::Tags, None),
        ColumnRead::RecycleBinExtended,
    );
    columns.set_visible(ColumnId::Authors, true);
    assert_eq!(
        recycle_column_read(ViewMode::Details, &columns, SortKey::Name, None),
        ColumnRead::RecycleBinExtended,
    );
}

/// 当前目录的属性读取进度。换目录 / 刷新时整体重置。
#[derive(Default)]
pub(super) struct PropertyScan {
    revision: u64,
    mode: ColumnRead,
    /// 已经请求过的条目（含读取失败的），不再重复读。
    attempted: HashSet<EntryId>,
    /// 还没排进后台任务的条目。
    queue: VecDeque<(EntryId, bool)>,
    queued: HashSet<EntryId>,
    /// 已读回但还没回填的属性。见 [`PROPERTY_FLUSH`]。
    pending: Vec<cabin_core::app::EntryPropertyPatch>,
    in_flight: bool,
    selected: Option<SelectedSharing>,
}

struct SelectedSharing {
    revision: u64,
    id: EntryId,
    token: Arc<()>,
    info: Option<cabin_core::entry::SharingInfo>,
}

impl ExplorerView {
    /// 换了一整批结果（新搜索 / 退出搜索）时清空已读记录：条目对象是新的，
    /// 即使 `EntryId` 相同也要重新读一次。
    pub(in crate::explorer) fn reset_property_scan(&mut self) {
        self.property_scan = PropertyScan::default();
    }

    /// 这些条目的属性刚被改写（监听补丁 / 详情窗格保存）：移出已读集合，
    /// 下一次调度会重读。值本身由 `AppCore::apply_delta` 暂存，不会先闪成空白。
    pub(in crate::explorer) fn invalidate_property_scan(&mut self, ids: &[EntryId]) {
        // 等待中的文件可能已经被释放空间，重新按新驻留状态选择读取方式。
        let mut requeue = false;
        for id in ids {
            requeue |= self.property_scan.queued.remove(id);
            self.property_scan.attempted.remove(id);
            if self.property_scan.selected.as_ref().is_some_and(|target| target.id == *id) {
                self.property_scan.selected = None;
            }
        }
        if requeue {
            let scan = &mut self.property_scan;
            scan.queue.retain(|(id, _)| scan.queued.contains(id));
        }
    }

    /// 状态栏和详情即使未显示共享列也要能独立读取单选项。
    pub(super) fn sync_selected_sharing(&mut self, context: &ComponentContext<Self>) {
        let Some(entry) = self.core.single_selected().filter(|entry| {
            !self.loading && entry.id.as_path().is_some()
                && (!self.theme.tokens.family.is_win11() || self.core.settings.details_pane)
        }) else {
            self.property_scan.selected = None;
            return;
        };
        if self.property_scan.selected.as_ref().is_some_and(|pending| {
            pending.revision == self.revision && pending.id == entry.id
        }) {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let token = Arc::new(());
        let id = entry.id.clone();
        self.property_scan.selected = Some(SelectedSharing {
            revision: self.revision,
            id: id.clone(),
            token: token.clone(),
            info: None,
        });
        context.spawn_background(move |_| Msg::SelectedSharing {
            token,
            info: host.selected_sharing(id).ok(),
        });
    }

    pub(super) fn accept_selected_sharing(&mut self, token: Arc<()>, info: Option<cabin_core::entry::SharingInfo>) {
        // 连续切换 A → B → A，第一轮 A 的结果也不应覆盖第二轮。
        if let Some(target) = self.property_scan.selected.as_mut()
            .filter(|target| Arc::ptr_eq(&token, &target.token))
        {
            target.info = info;
        }
    }

    pub(super) fn sharing_for<'a>(&'a self, entry: &'a Entry) -> &'a cabin_core::entry::SharingInfo {
        self.property_scan.selected.as_ref()
            .filter(|target| target.revision == self.revision && target.id == entry.id)
            .and_then(|target| target.info.as_ref())
            .unwrap_or(&entry.sharing)
    }

    /// 是否需要读系统属性，见 [`scan_needed`]。
    fn property_scan_needed(&self) -> bool {
        scan_needed(
            self.listing_view_mode(),
            &self.core.settings.column_set,
            self.core.sort_spec().key,
            self.core.group_by(),
        )
    }

    /// 把当前目录里还没读过的条目排进队列，并按小块后台读取。
    ///
    /// 目录加载、监听补丁与列可见性 / 排序键变化后都调一次；重复调用只补新条目。
    pub(in crate::explorer) fn schedule_property_scan(&mut self, context: &ComponentContext<Self>) {
        let mode = if self.core.is_recycle_bin() {
            // 扩展读取已经覆盖默认列，同一目录收起列时不用再发一轮请求。
            if self.property_scan.revision == self.revision
                && self.property_scan.mode == ColumnRead::RecycleBinExtended
            {
                ColumnRead::RecycleBinExtended
            } else {
                recycle_column_read(
                    self.listing_view_mode(), &self.core.settings.column_set,
                    self.core.sort_spec().key, self.core.group_by(),
                )
            }
        } else if self.property_scan_needed() {
            ColumnRead::General
        } else {
            return;
        };
        if self.property_scan.revision != self.revision || self.property_scan.mode != mode {
            self.property_scan = PropertyScan {
                revision: self.revision,
                mode,
                ..PropertyScan::default()
            };
        }
        // Shell 枚举顺序与名称排序不同，先排列表开头的项目，再补齐所有被筛掉的项。
        let priority = if mode == ColumnRead::General { 0 } else { PROPERTY_CHUNK * 2 };
        let first = self.core.visible_entries().iter().take(priority);
        for entry in first.chain(self.core.all_entries()) {
            if self.property_scan.attempted.contains(&entry.id)
                || self.property_scan.queued.contains(&entry.id)
            {
                continue;
            }
            // 索引行不带 `cloud`（见 A-N6），属性里的占位标记是唯一的云状态来源：
            // 漏判就会为搜索结果里的占位文件读属性，触发一次水合下载。
            let fast_only = entry.cloud.is_some_and(|state| !state.ready())
                || entry.attrs.is_cloud_placeholder();
            self.property_scan.queue.push_back((entry.id.clone(), fast_only));
            self.property_scan.queued.insert(entry.id.clone());
        }
        self.continue_property_scan(context);
    }

    fn continue_property_scan(&mut self, context: &ComponentContext<Self>) {
        if self.property_scan.in_flight || self.property_scan.queue.is_empty() {
            return;
        }
        let Some(host) = self.shell.clone() else {
            return;
        };
        let take = self.property_scan.queue.len().min(PROPERTY_CHUNK);
        let chunk: Vec<_> = self.property_scan.queue.drain(..take).collect();
        let requested = chunk.iter().map(|(id, _)| {
            self.property_scan.queued.remove(id);
            id.clone()
        }).collect();
        let revision = self.property_scan.revision;
        let mode = self.property_scan.mode;
        self.property_scan.in_flight = true;
        context.spawn_background(move |_| {
            let values = host.read_column_batch(chunk, mode).unwrap_or_default();
            Msg::EntryProperties {
                revision,
                mode,
                requested,
                values,
            }
        });
    }

    /// 一批属性回来了：先攒着，攒够 [`PROPERTY_FLUSH`] 条或读队列排空后统一回填再排下一块。
    pub(in crate::explorer) fn update_entry_properties(
        &mut self,
        revision: u64,
        mode: ColumnRead,
        requested: Vec<EntryId>,
        values: Vec<cabin_shell_win::EntryPropertyText>,
        context: &ComponentContext<Self>,
    ) {
        // 已经换了目录 / 刷新过：这一批属于旧列表，不能按身份误配到新目录的同名项。
        if revision != self.revision || revision != self.property_scan.revision || mode != self.property_scan.mode {
            return;
        }
        let first_recycle_batch = mode != ColumnRead::General
            && self.property_scan.attempted.len() < PROPERTY_CHUNK * 2;
        self.property_scan.in_flight = false;
        for id in requested {
            self.property_scan.attempted.insert(id);
        }
        let patch: Vec<cabin_core::app::EntryPropertyPatch> = values
            .into_iter()
            .map(|row| cabin_core::app::EntryPropertyPatch {
                id: row.id,
                tags: (!row.tags.is_empty()).then(|| Arc::<str>::from(row.tags)),
                authors: (!row.authors.is_empty()).then(|| Arc::<str>::from(row.authors)),
                title: (!row.title.is_empty()).then(|| Arc::<str>::from(row.title)),
                date_taken: row.date_taken,
                rating: row.rating,
                copyright: (!row.copyright.is_empty()).then(|| Arc::<str>::from(row.copyright)),
                artist: (!row.artist.is_empty()).then(|| Arc::<str>::from(row.artist)),
                album: (!row.album.is_empty()).then(|| Arc::<str>::from(row.album)),
                duration: row.duration,
                comments: (!row.comment.is_empty()).then(|| Arc::<str>::from(row.comment)),
                subject: (!row.subject.is_empty()).then(|| Arc::<str>::from(row.subject)),
                original_location: (!row.original_location.is_empty())
                    .then(|| Arc::<str>::from(row.original_location)),
                date_deleted: row.date_deleted,
                recycle: row.recycle,
                extras: row.extras,
                sharing: row.sharing,
            })
            .collect();
        self.property_scan.pending.extend(patch);
        // 队列排空 = 这一轮读完了，剩下多少都要贴上去，不能等下一块。
        // 大回收站先交付首批可见行，再按常规阈值合并，避免每 16 项重排一次全表。
        if first_recycle_batch || self.property_scan.pending.len() >= PROPERTY_FLUSH || self.property_scan.queue.is_empty() {
            self.flush_entry_properties();
        }
        self.continue_property_scan(context);
    }

    /// 把攒下的属性一次性回填，只在批次够大或读队列排空后调用。
    fn flush_entry_properties(&mut self) {
        if self.property_scan.pending.is_empty() {
            return;
        }
        let patch = std::mem::take(&mut self.property_scan.pending);
        if self.core.apply_entry_properties(&patch) {
            self.bump_rows();
        }
    }
}
