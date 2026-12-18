//! 按文件夹记住的视图状态。
//!
//! 原生资源管理器为**每个文件夹**记住视图模式、排序、分组与列宽：`D:\照片` 用大图标、
//! 按日期降序；`C:\Windows` 用详细信息、按名称升序。Cabin 之前只有一份全局列宽 + 每个标签
//! 各带一份排序，换个目录会把上一个目录的视图带过去。
//!
//! 这里的存储刻意做得"小"：
//!
//! - 键是**规范化路径**（小写、`/` 归成 `\`、去掉尾部反斜杠），所以 `C:\Windows` 与
//!   `c:\windows\` 命中同一条；
//! - 最多 [`MAX_FOLDERS`] 条，最近使用的排前面，超了丢最久没用的——不做无限增长的设置文件；
//! - 编码成**一行一个文件夹**写进 `settings.txt`（`folder_view=…`），路径做百分号转义，
//!   这样路径里有 `|`、`%`、`=` 也不会把格式撑破。
//!
//! 列集合与列宽一起按目录记忆：原生资源管理器为每个文件夹保存"显示哪些列、什么顺序"，
//! 换目录时列头跟着换（Files 的 `LayoutPreferencesManager` 按路径记布局、yazi 的
//! per-directory view 也是同一套思路）。
//!
//! 标签把滚动位置保存在 `ViewState::scroll_offset` 中。

use std::path::Path;

use crate::columns::{ColumnSet, column_from_key};
use crate::settings::{ColumnId, ColumnWidths};
use crate::sort::{FolderOrder, SortDirection, SortKey, SortSpec};
use crate::view_mode::ViewMode;

/// 最多记住多少个文件夹。128 条 × 每条约 80 字节，对设置文件可以忽略。
pub const MAX_FOLDERS: usize = 128;

/// 列宽段的列序。**段数是持久化协议**：旧行按段数认列，新列只能追加到
/// [`ColumnSet::ALL`] 尾部。
///
/// 5 / 6 / 8 / 9 段冻结在「拍摄日期」插进 `ALL` 之前的布局上：它们只会由旧版本写出来，
/// 改动就等于把旧设置里的宽度摊到别的列。10 段起才是 `ALL` 的前缀，
/// `every_width_table_matches_the_front_of_all` 守着这两条；24 段就是当前的 `ALL`，
/// 直接取 `&ColumnSet::ALL[..24]`，不再单列一张会跟着 `ALL` 漂移的表。
const WIDTH_COLUMNS_5: [ColumnId; 5] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
];

const WIDTH_COLUMNS_6: [ColumnId; 6] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
];

const WIDTH_COLUMNS_8: [ColumnId; 8] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
];

const WIDTH_COLUMNS_9: [ColumnId; 9] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
];

const WIDTH_COLUMNS_10: [ColumnId; 10] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::DateTaken,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
];

const WIDTH_COLUMNS_11: [ColumnId; 11] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::DateTaken,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
    ColumnId::Rating,
];

const WIDTH_COLUMNS_15: [ColumnId; 15] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::DateTaken,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
    ColumnId::Rating,
    ColumnId::Copyright,
    ColumnId::Artist,
    ColumnId::Album,
    ColumnId::Duration,
];

const WIDTH_COLUMNS_17: [ColumnId; 17] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::DateTaken,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
    ColumnId::Rating,
    ColumnId::Copyright,
    ColumnId::Artist,
    ColumnId::Album,
    ColumnId::Duration,
    ColumnId::OriginalLocation,
    ColumnId::DateDeleted,
];

const WIDTH_COLUMNS_20: [ColumnId; 20] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::DateTaken,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
    ColumnId::Rating,
    ColumnId::Copyright,
    ColumnId::Artist,
    ColumnId::Album,
    ColumnId::Duration,
    ColumnId::OriginalLocation,
    ColumnId::DateDeleted,
    ColumnId::Shared,
    ColumnId::SharedWith,
    ColumnId::Status,
];

const WIDTH_COLUMNS_21: [ColumnId; 21] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::DateTaken,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
    ColumnId::Rating,
    ColumnId::Copyright,
    ColumnId::Artist,
    ColumnId::Album,
    ColumnId::Duration,
    ColumnId::OriginalLocation,
    ColumnId::DateDeleted,
    ColumnId::Shared,
    ColumnId::SharedWith,
    ColumnId::Status,
    ColumnId::DateAccessed,
];

const WIDTH_COLUMNS_22: [ColumnId; 22] = [
    ColumnId::Name,
    ColumnId::DateModified,
    ColumnId::DateCreated,
    ColumnId::DateTaken,
    ColumnId::Type,
    ColumnId::Size,
    ColumnId::Path,
    ColumnId::Tags,
    ColumnId::Authors,
    ColumnId::Title,
    ColumnId::Rating,
    ColumnId::Copyright,
    ColumnId::Artist,
    ColumnId::Album,
    ColumnId::Duration,
    ColumnId::OriginalLocation,
    ColumnId::DateDeleted,
    ColumnId::Shared,
    ColumnId::SharedWith,
    ColumnId::Status,
    ColumnId::DateAccessed,
    ColumnId::Attributes,
];

/// 一个文件夹的视图状态。
#[derive(Clone, Debug, PartialEq)]
pub struct FolderView {
    pub mode: ViewMode,
    pub sort: SortSpec,
    /// `None` = 不分组。
    pub group: Option<SortKey>,
    pub columns: ColumnWidths,
    /// 详细信息显示的列及其顺序。与 `columns` 的列宽分开存：
    /// 隐藏一列不会丢掉它的宽度，重新显示时还是原样。
    ///
    /// `None` 表示旧版记录里没有这一项：升级后首次进入该目录时保留当前列集合，
    /// 不拿出厂值把用户已经调好的列覆盖掉。
    pub column_set: Option<ColumnSet>,
}

impl Default for FolderView {
    fn default() -> Self {
        Self {
            mode: ViewMode::Details,
            sort: SortSpec::default(),
            group: None,
            columns: ColumnWidths::default(),
            column_set: None,
        }
    }
}

/// 按文件夹记住的视图状态，最近使用的在前。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderViews {
    entries: Vec<(String, FolderView)>,
}

impl FolderViews {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 查某个路径记住的状态。路径先规范化，大小写与尾部斜杠不影响命中。
    pub fn get(&self, path: &str) -> Option<&FolderView> {
        let key = normalize(path);
        self.entries
            .iter()
            .find(|(stored, _)| *stored == key)
            .map(|(_, view)| view)
    }

    /// 记下一个文件夹的视图状态。内容没变时返回 `false`（调用方据此跳过一次落盘）。
    pub fn remember(&mut self, path: &str, view: FolderView) -> bool {
        let key = normalize(path);
        if let Some(position) = self.entries.iter().position(|(stored, _)| *stored == key) {
            if self.entries[position].1 == view {
                return false;
            }
            let entry = self.entries.remove(position);
            self.entries.insert(0, (entry.0, view));
            return true;
        }
        self.entries.insert(0, (key, view));
        self.entries.truncate(MAX_FOLDERS);
        true
    }

    /// 只清除指定位置或模板，其余目录的视图保留。
    pub fn forget(&mut self, path: &str) {
        let key = normalize(path);
        self.entries.retain(|(stored, _)| *stored != key);
    }

    /// 忘掉所有文件夹的视图记录（设置窗口的「清除按文件夹记住的视图」）。
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// 只把列宽恢复成「自动」，保留每个文件夹记住的视图 / 排序 / 分组。
    ///
    /// 「恢复默认列宽」不该顺手抹掉视图模式：拖宽的列通常是一次临时调参，
    /// 而「这个文件夹用大图标」是用户对那个目录的常态设置。
    pub fn reset_column_widths(&mut self) {
        for (_, view) in &mut self.entries {
            view.columns = ColumnWidths::default();
        }
    }

    /// 从设置文件读回一条（保持文件里的先后顺序，不重新排序）。
    pub fn insert_parsed(&mut self, key: String, view: FolderView) {
        if self.entries.len() >= MAX_FOLDERS {
            return;
        }
        if self.entries.iter().any(|(stored, _)| *stored == key) {
            return;
        }
        self.entries.push((key, view));
    }

    /// 序列化成 `settings.txt` 的多行（每个文件夹一行，不含换行符）。
    ///
    /// 列宽一段是逐列追加的：5 段 → 6 段（创建日期）→ 8 段（标记 / 作者）→ 9 段（标题）
    /// → 10 段（拍摄日期）→ 11 段（评级）→ 15 段（版权 / 艺术家 / 专辑 / 时长）
    /// → 17 段（原位置 / 删除日期）→ 20 段（共享 / 共享对象 / 状态）→ 21 段（访问日期）
    /// → 22 段（属性）→ 24 段（备注 / 主题）。
    /// 解析按段数决定列序，所以旧行仍能读回。
    pub fn encode(&self) -> String {
        let mut text = String::new();
        for (path, view) in &self.entries {
            // 宽度顺序是持久化协议，新列只能追加到 ALL 尾部。
            let widths = ColumnSet::ALL.iter()
                .map(|&column| view.columns.get(column).to_string())
                .collect::<Vec<_>>()
                .join(",");
            text.push_str(&format!(
                "folder_view={}|{}|{}|{}|{}|{}|{}\n",
                escape(path),
                view.mode.key(),
                view.sort.key.key(),
                view.sort.direction.key(),
                view.group.map(SortKey::key).unwrap_or("none"),
                widths,
                view.column_set.as_ref().map_or(String::new(), ColumnSet::encode),
            ));
        }
        text
    }

    /// 解析 `encode` 写出的一行（`=` 之后的部分）。坏值返回 `None`，不影响其它行。
    pub fn parse_line(value: &str) -> Option<(String, FolderView)> {
        let mut parts = value.split('|');
        let path = normalize(&unescape(parts.next()?));
        if path.is_empty() {
            return None;
        }
        let mode = ViewMode::from_key(parts.next()?)?;
        let sort_key = SortKey::from_key(parts.next()?)?;
        let direction = SortDirection::from_key(parts.next()?)?;
        let group = match parts.next()? {
            "none" => None,
            key => Some(SortKey::from_key(key)?),
        };
        let widths = parts.next()?;
        // 第 7 段是后加的列集合；旧行没有这一段，或者这一段为空，都按"未知"处理。
        let column_set = match parts.next() {
            Some("") | None => None,
            Some(text) => {
                // 旧版把多出来的段视为坏行；保住这个判断：至少得认出一个已知列键，
                // 否则 `|extra` 这种历史坏行会被当成"全部隐藏"。
                if !text
                    .split(',')
                    .any(|token| column_from_key(token.trim()).is_some())
                {
                    return None;
                }
                Some(ColumnSet::parse(text))
            }
        };
        if parts.next().is_some() {
            return None;
        }

        let mut columns = ColumnWidths::default();
        // 列宽段是逐列追加的：5 个（到路径）→ 6 个（创建日期）→ 8 个（标记 / 作者）
        // → 9 个（标题）→ 10 个（拍摄日期）→ 11 个（评级）→ 15 个（版权等）
        // → 17 个（原位置 / 删除日期）→ 20 个（共享和云文件）→ 21 个（访问日期）
        // → 22 个（属性）→ 24 个（备注 / 主题）→ 39 个（VIEW-2 的追加属性列）。
        // 按段数认列序；其它数量是坏行，不能猜。
        let values: Vec<&str> = widths.split(',').collect();
        let order: &[ColumnId] = match values.len() {
            5 => &WIDTH_COLUMNS_5,
            6 => &WIDTH_COLUMNS_6,
            8 => &WIDTH_COLUMNS_8,
            9 => &WIDTH_COLUMNS_9,
            10 => &WIDTH_COLUMNS_10,
            11 => &WIDTH_COLUMNS_11,
            15 => &WIDTH_COLUMNS_15,
            17 => &WIDTH_COLUMNS_17,
            20 => &WIDTH_COLUMNS_20,
            21 => &WIDTH_COLUMNS_21,
            22 => &WIDTH_COLUMNS_22,
            24 => &ColumnSet::ALL[..24],
            count if count == ColumnSet::ALL.len() => &ColumnSet::ALL,
            _ => return None,
        };
        for (column, text) in order.iter().zip(values) {
            let width: f64 = text.parse().ok()?;
            // `ColumnWidths::set` 自己会夹到合法区间，坏值（负数 / NaN）落回自动。
            columns.set(*column, width);
        }

        Some((
            path,
            FolderView {
                mode,
                sort: SortSpec {
                    key: sort_key,
                    direction,
                    // 「文件夹优先」是全局显示设置，不随文件夹变化（原生也是全局开关）。
                    folder_order: FolderOrder::FoldersFirst,
                },
                group,
                columns,
                column_set,
            },
        ))
    }
}

/// 规范化路径：小写、`/` 归成 `\`、去掉尾部反斜杠（盘根 `c:\` 保留）。
pub fn normalize(path: &str) -> String {
    let mut text = path.replace('/', "\\").to_lowercase();
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text
}

/// 生成文件路径的比较键，统一普通盘符路径与带长路径前缀的盘符路径。
pub fn file_path_key(path: &Path) -> String {
    let text = path.to_string_lossy();
    let drive_path = text
        .strip_prefix(r"\\?\")
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(&text);
    normalize(drive_path)
}

/// 路径里的 `%`、`|`、控制字符转义；其余按原样写。
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '%' => out.push_str("%25"),
            '|' => out.push_str("%7C"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            ch if ch.is_control() => out.push_str(&format!("%{:02X}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' && at + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[at + 1..at + 3]).ok();
            if let Some(value) = hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(value as char);
                at += 3;
                continue;
            }
        }
        // 非转义字节按 UTF-8 原样复制：路径里的中文不会被拆坏。
        let ch = text[at..].chars().next().expect("至少一个字符");
        out.push(ch);
        at += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FolderView {
        let mut columns = ColumnWidths::default();
        columns.set(ColumnId::Name, 320.0);
        columns.set(ColumnId::Size, 120.0);
        // 故意调过顺序并显示创建日期，才能验证列集合也按文件夹往返。
        let mut column_set = ColumnSet::standard();
        column_set.set_visible(ColumnId::DateCreated, true);
        column_set.move_down(ColumnId::Type);
        FolderView {
            mode: ViewMode::LargeIcons,
            sort: SortSpec {
                key: SortKey::DateModified,
                direction: SortDirection::Descending,
                folder_order: FolderOrder::FoldersFirst,
            },
            group: Some(SortKey::Type),
            columns,
            column_set: Some(column_set),
        }
    }

    #[test]
    fn lookup_ignores_case_and_trailing_separator() {
        let mut views = FolderViews::new();
        assert!(views.remember(r"C:\Windows", sample()));

        assert!(views.get(r"c:\windows").is_some());
        assert!(views.get(r"C:\Windows\").is_some());
        assert!(views.get(r"C:/Windows").is_some());
        assert!(views.get(r"C:\Windows\System32").is_none());
    }

    #[test]
    fn remembering_moves_to_front_and_reports_changes() {
        let mut views = FolderViews::new();
        views.remember(r"C:\a", FolderView::default());
        views.remember(r"C:\b", FolderView::default());
        assert_eq!(views.len(), 2);

        // 同样的内容再记一次：不算变化，也不改顺序。
        assert!(!views.remember(r"C:\a", FolderView::default()));

        // 内容变了：移到最前，方便淘汰最久没用的。
        assert!(views.remember(r"C:\a", sample()));
        let encoded = views.encode();
        let first = encoded.lines().next().expect("至少一行");
        assert!(first.contains("c:\\a"), "最近改过的应当排在最前：{first}");
    }

    #[test]
    fn capacity_is_bounded() {
        let mut views = FolderViews::new();
        for index in 0..(MAX_FOLDERS + 10) {
            views.remember(&format!(r"C:\folder-{index}"), FolderView::default());
        }
        assert_eq!(views.len(), MAX_FOLDERS);
        assert!(views.get(r"C:\folder-0").is_none(), "最久没用的应被丢掉");
        assert!(
            views
                .get(&format!(r"C:\folder-{}", MAX_FOLDERS + 9))
                .is_some(),
            "最近写入的必须还在"
        );
    }

    #[test]
    fn encode_parse_round_trip_keeps_awkward_paths() {
        let mut views = FolderViews::new();
        let odd = ["C:\\资料|2024", "C:\\100%备份", "C:\\a=b", r"C:\带 空格"];
        for path in odd {
            views.remember(path, sample());
        }

        let text = views.encode();
        // 一行一个文件夹，行内不出现裸的 `|` 分隔冲突。
        assert_eq!(text.lines().count(), odd.len());

        let mut restored = FolderViews::new();
        for line in text.lines() {
            let value = line.strip_prefix("folder_view=").expect("固定前缀");
            let (path, view) = FolderViews::parse_line(value).expect("应当能解析");
            restored.insert_parsed(path, view);
        }

        for path in odd {
            assert_eq!(
                restored.get(path),
                Some(&sample()),
                "{path} 往返后应当一致"
            );
        }
    }

    #[test]
    fn malformed_lines_are_ignored() {
        assert!(FolderViews::parse_line("").is_none());
        assert!(FolderViews::parse_line("c:\\a|details|name|asc|none|1,2,3").is_none(), "列宽少一个");
        assert!(
            FolderViews::parse_line("c:\\a|details|name|asc|none|1,2,3,4,5|extra").is_none(),
            "多一段"
        );
        assert!(
            FolderViews::parse_line("c:\\a|weird|name|asc|none|1,2,3,4,5").is_none(),
            "未知视图模式"
        );
    }

    /// 旧版本写的是 5 个列宽（没有创建日期）；升级后这些宽度必须原样落在
    /// 老列序上，不能被当成"少一个"整行丢弃。
    #[test]
    fn five_width_lines_keep_the_old_column_order() {
        let value = "c:\\a|details|name|asc|none|320,210,120,77,240";
        let (_, view) = FolderViews::parse_line(value).expect("旧行应当还能读");
        assert_eq!(view.columns.get(ColumnId::Name), 320.0);
        assert_eq!(view.columns.get(ColumnId::DateModified), 210.0);
        assert_eq!(view.columns.get(ColumnId::Type), 120.0);
        assert_eq!(view.columns.get(ColumnId::Size), 77.0);
        assert_eq!(view.columns.get(ColumnId::Path), 240.0);
        assert_eq!(view.columns.get(ColumnId::DateCreated), ColumnWidths::AUTO);
        // 旧行没有第 7 段：列集合按"未知"读，不能因为缺段整行丢弃。
        assert_eq!(view.column_set, None);
    }

    /// 只写到 8 段（标记 / 作者，没有标题）的旧行：按当时的列序读，标题宽度落回自动。
    #[test]
    fn eight_width_lines_stop_before_title() {
        let value = "c:\\a|details|name|asc|none|320,210,140,120,77,240,90,80";
        let (_, view) = FolderViews::parse_line(value).expect("旧行应当还能读");
        assert_eq!(view.columns.get(ColumnId::Path), 240.0);
        assert_eq!(view.columns.get(ColumnId::Tags), 90.0);
        assert_eq!(view.columns.get(ColumnId::Authors), 80.0);
        assert_eq!(view.columns.get(ColumnId::Title), ColumnWidths::AUTO);
    }

    /// 只写到 9 段（标题，没有拍摄日期）的旧行：拍摄日期宽度落回自动。
    #[test]
    fn nine_width_lines_stop_before_date_taken() {
        let value = "c:\\a|details|name|asc|none|320,210,140,120,77,240,90,80,160";
        let (_, view) = FolderViews::parse_line(value).expect("旧行应当还能读");
        assert_eq!(view.columns.get(ColumnId::Authors), 80.0);
        assert_eq!(view.columns.get(ColumnId::Title), 160.0);
        assert_eq!(view.columns.get(ColumnId::DateTaken), ColumnWidths::AUTO);
    }

    /// 只写到 10 段（拍摄日期，没有评级）的旧行：评级宽度落回自动。
    #[test]
    fn ten_width_lines_stop_before_rating() {
        let value = "c:\\a|details|name|asc|none|320,210,140,130,120,77,240,90,80,160";
        let (_, view) = FolderViews::parse_line(value).expect("旧行应当还能读");
        assert_eq!(view.columns.get(ColumnId::Title), 160.0);
        assert_eq!(view.columns.get(ColumnId::Rating), ColumnWidths::AUTO);
    }

    /// 17 段（含回收站的原位置 / 删除日期）要能原样读回；15 段旧行落到自动。
    #[test]
    fn recycle_column_widths_round_trip_and_old_lines_fall_back() {
        let value = "c:\\a|details|name|asc|none|320,210,140,130,120,77,240,90,80,160,100,150,140,160,90,260,150";
        let (_, view) = FolderViews::parse_line(value).expect("17 段应当能读");
        assert_eq!(view.columns.get(ColumnId::Duration), 90.0);
        assert_eq!(view.columns.get(ColumnId::OriginalLocation), 260.0);
        assert_eq!(view.columns.get(ColumnId::DateDeleted), 150.0);

        let old = "c:\\a|details|name|asc|none|320,210,140,130,120,77,240,90,80,160,100,150,140,160,90";
        let (_, view) = FolderViews::parse_line(old).expect("15 段旧行应当还能读");
        assert_eq!(view.columns.get(ColumnId::Duration), 90.0);
        assert_eq!(
            view.columns.get(ColumnId::OriginalLocation),
            ColumnWidths::AUTO
        );
        assert_eq!(view.columns.get(ColumnId::DateDeleted), ColumnWidths::AUTO);
    }

    #[test]
    fn sharing_and_cloud_columns_preserve_widths_and_keys() {
        let mut view = sample();
        for (index, column) in ColumnSet::ALL.iter().enumerate() {
            view.columns.set(*column, 120.0 + index as f64);
        }
        view.sort.key = SortKey::SharedWith;
        view.group = Some(SortKey::Status);
        view.column_set = Some(ColumnSet::from_order([
            ColumnId::Name, ColumnId::Status, ColumnId::SharedWith, ColumnId::Shared,
        ]));
        let mut views = FolderViews::new();
        views.remember(r"C:\共享", view.clone());
        let text = views.encode();
        let (_, restored) = FolderViews::parse_line(
            text.trim().strip_prefix("folder_view=").expect("固定前缀")
        ).expect("全部列宽应可解析");
        assert_eq!(restored, view);
    }

    /// 段数表必须与 `ALL` 的前缀一致：`ALL` 重排而表没跟着改，旧设置里的宽度会静默错位。
    #[test]
    fn every_width_table_matches_the_front_of_all() {
        // 24 段直接读 `ALL`，不再单列一张表。
        let tables: [&[ColumnId]; 7] = [
            &WIDTH_COLUMNS_10,
            &WIDTH_COLUMNS_11,
            &WIDTH_COLUMNS_15,
            &WIDTH_COLUMNS_17,
            &WIDTH_COLUMNS_20,
            &WIDTH_COLUMNS_21,
            &WIDTH_COLUMNS_22,
        ];
        for table in tables {
            assert_eq!(
                table,
                &ColumnSet::ALL[..table.len()],
                "段数表与 ALL 的前缀不一致"
            );
        }
        // 24 段直接读 `ALL` 的前缀，不再单列一张表：这里钉住「前 24 列」的样子，
        // 万一 `ALL` 重排，读旧行时会把宽度静默摊到别的列上。
        assert_eq!(
            ColumnSet::ALL.len(),
            crate::settings::ColumnId::COUNT,
            "ALL 与 ColumnId 的判别值必须一一对应"
        );
        assert_eq!(ColumnSet::ALL[22], ColumnId::Comments);
        assert_eq!(ColumnSet::ALL[23], ColumnId::Subject);
        // VIEW-2 之后整段宽度直接按 `ALL` 读；尾部追加不影响前面 24 段。
        assert_eq!(ColumnSet::ALL.len(), 39, "追加属性列后应是 39 列");
        // 5 / 6 / 8 / 9 段冻结在「拍摄日期」插入之前的布局上，只能按当时的样子读。
        let without_taken: Vec<ColumnId> = ColumnSet::ALL
            .iter()
            .copied()
            .filter(|column| *column != ColumnId::DateTaken)
            .collect();
        for table in [
            &WIDTH_COLUMNS_6[..],
            &WIDTH_COLUMNS_8[..],
            &WIDTH_COLUMNS_9[..],
        ] {
            assert_eq!(
                table,
                &without_taken[..table.len()],
                "旧布局表与「去掉拍摄日期」的前缀不一致"
            );
        }
        let without_taken_created: Vec<ColumnId> = without_taken
            .iter()
            .copied()
            .filter(|column| *column != ColumnId::DateCreated)
            .collect();
        assert_eq!(&WIDTH_COLUMNS_5[..], &without_taken_created[..5]);
    }

    /// 新列只追加在尾部：24 段的宽度落在备注 / 主题上，22 段旧行仍按当时列序读。
    #[test]
    fn appended_column_widths_are_the_last_segments() {
        let mut view = sample();
        view.columns.set(ColumnId::Status, 210.0);
        view.columns.set(ColumnId::DateAccessed, 150.0);
        view.columns.set(ColumnId::Attributes, 96.0);
        view.columns.set(ColumnId::Comments, 220.0);
        view.columns.set(ColumnId::Subject, 180.0);
        let mut views = FolderViews::new();
        views.remember(r"C:\最近", view.clone());
        let text = views.encode();
        let (_, restored) = FolderViews::parse_line(
            text.trim().strip_prefix("folder_view=").expect("固定前缀")
        ).expect("24 段应可解析");
        assert_eq!(restored, view);
        assert_eq!(restored.columns.get(ColumnId::Status), 210.0);
        assert_eq!(restored.columns.get(ColumnId::DateAccessed), 150.0);
        assert_eq!(restored.columns.get(ColumnId::Attributes), 96.0);
        assert_eq!(restored.columns.get(ColumnId::Comments), 220.0);
        assert_eq!(restored.columns.get(ColumnId::Subject), 180.0);

        // 22 段旧行（只有属性）仍按当时的列序读，备注 / 主题宽度落回自动。
        let old = "c:\\a|details|name|asc|none|320,210,140,130,120,77,240,90,80,160,100,150,140,160,90,260,150,170,180,190,150,96";
        let (_, view) = FolderViews::parse_line(old).expect("22 段旧行应当还能读");
        assert_eq!(view.columns.get(ColumnId::Status), 190.0);
        assert_eq!(view.columns.get(ColumnId::DateAccessed), 150.0);
        assert_eq!(view.columns.get(ColumnId::Attributes), 96.0);
        assert_eq!(view.columns.get(ColumnId::Comments), ColumnWidths::AUTO);
        assert_eq!(view.columns.get(ColumnId::Subject), ColumnWidths::AUTO);
    }

    /// 新增的第 7 段要能原样往返：隐藏列、用户调过的顺序都不能被出厂顺序覆盖。
    #[test]
    fn column_set_round_trips_with_the_folder_view() {
        let view = sample();
        let mut views = FolderViews::new();
        views.remember(r"C:\多列", view.clone());

        let text = views.encode();
        let value = text
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("folder_view="))
            .expect("固定前缀");
        let (_, restored) = FolderViews::parse_line(value).expect("应当能解析");
        assert_eq!(restored, view);
        assert_eq!(
            restored.column_set.expect("列集合应当存在").visible(),
            vec![
                ColumnId::Name,
                ColumnId::DateModified,
                ColumnId::DateCreated,
                ColumnId::Size,
                ColumnId::Type
            ]
        );
    }

    #[test]
    fn escaping_handles_percent_and_newlines() {
        assert_eq!(escape("C:\\100%|x"), "C:\\100%25%7Cx");
        assert_eq!(unescape("C:\\100%25%7Cx"), "C:\\100%|x");
        // 不完整的转义按原样保留，不 panic。
        assert_eq!(unescape("C:\\50%"), "C:\\50%");
        assert_eq!(unescape("%zz"), "%zz");
    }

    #[test]
    fn resetting_column_widths_keeps_mode_and_sort() {
        let mut views = FolderViews::new();
        views.remember("C:\\照片", sample());
        views.reset_column_widths();

        let view = views.get("C:\\照片").cloned().expect("记录应当还在");
        assert_eq!(view.columns, ColumnWidths::default(), "列宽应恢复自动");
        // 视图 / 排序 / 分组是用户对那个目录的常态设置，不该被列宽重置带走。
        assert_eq!(view.mode, ViewMode::LargeIcons);
        assert_eq!(view.sort.key, SortKey::DateModified);
        assert_eq!(view.group, Some(SortKey::Type));
    }

    #[test]
    fn clearing_forgets_every_folder() {
        let mut views = FolderViews::new();
        views.remember("C:\\照片", sample());
        views.remember("C:\\Windows", FolderView::default());
        assert_eq!(views.len(), 2);
        views.clear();
        assert!(views.is_empty());
        assert!(views.get("C:\\照片").is_none());
    }
}
