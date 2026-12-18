//! 批量规则：把一组匹配条件作用到批量操作（改名 / 移动 / 属性），并生成逐项预览。
//!
//! 这一层是**纯逻辑**：目录枚举、Shell 调用都由 UI 注入。预览、冲突检测与执行统计
//! 都在这里算，`batch_rename`（查找替换）和规则批处理共用同一份预览与执行路径，
//! 两边不会各自长出一套「什么算冲突」的判断。
//!
//! 执行失败必须**逐项记录、不中断其余项**：用户勾了 200 个文件，第 3 个被别的进程占用，
//! 剩下的 197 个仍然应该完成。所以 [`execute`] 逐项调用 [`BatchExecutor`]，把每一项的
//! 失败原因收进 [`BatchReport::failures`]。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::entry::{FileAttrs, FileTime};
use crate::naming::{self, FindReplace, FindRule, NameError};
use crate::ports::CancelToken;

/// 未启用长路径前缀时，完整路径的 UTF-16 上限（260 含结尾 NUL）。
///
/// 程序 manifest 已声明 `longPathAware`，但系统还要求注册表 `LongPathsEnabled`，
/// 所以这里按最保守的经典上限提示：超过就在预览里标出来，让用户自己决定。
const MAX_PATH_UTF16: usize = 259;

const TICKS_PER_DAY: i64 = 86_400 * 10_000_000;

/// 参与批处理的一项快照。
///
/// 不直接用 `Entry`：规则只看名称、大小、时间与属性，快照能让 core 单测脱离 UI 状态，
/// 也让「执行时的名字」与「预览时的名字」来自同一份数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchItem {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: FileTime,
    pub attrs: FileAttrs,
}

/// 匹配规则。所有条件取交集（AND）；空条件不参与。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchRules {
    /// 扩展名（不含点，可多个）；大小写不敏感。空 = 不限。
    pub extensions: Vec<String>,
    /// 名称包含的子串（大小写不敏感）。`None` = 不限。
    pub name_contains: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// 修改时间在最近多少天内（相对 `now`）。`None` = 不限。
    pub modified_within_days: Option<u32>,
    /// 必须带有的属性位。
    pub required_attrs: FileAttrs,
    /// 必须不带有的属性位。
    pub excluded_attrs: FileAttrs,
    /// 是否把文件夹也纳入（默认纳入）。
    pub include_dirs: bool,
}

impl Default for BatchRules {
    fn default() -> Self {
        Self {
            extensions: Vec::new(),
            name_contains: None,
            min_size: None,
            max_size: None,
            modified_within_days: None,
            required_attrs: FileAttrs::default(),
            excluded_attrs: FileAttrs::default(),
            include_dirs: true,
        }
    }
}

impl BatchRules {
    /// 没有任何条件时等于「全选」。
    pub fn is_empty(&self) -> bool {
        self.extensions.is_empty()
            && self.name_contains.as_deref().is_none_or(str::is_empty)
            && self.min_size.is_none()
            && self.max_size.is_none()
            && self.modified_within_days.is_none()
            && self.required_attrs.0 == 0
            && self.excluded_attrs.0 == 0
            && self.include_dirs
    }

    pub fn matches(&self, item: &BatchItem, now: FileTime) -> bool {
        if item.is_dir && !self.include_dirs {
            return false;
        }
        if !self.extensions.is_empty() {
            let (_, extension) = naming::split_extension(&item.name);
            let extension = extension.trim_start_matches('.').to_lowercase();
            if !self
                .extensions
                .iter()
                .any(|candidate| candidate.trim_start_matches('.').to_lowercase() == extension)
            {
                return false;
            }
        }
        if let Some(needle) = self
            .name_contains
            .as_deref()
            .filter(|text| !text.is_empty())
        {
            if !item.name.to_lowercase().contains(&needle.to_lowercase()) {
                return false;
            }
        }
        if let Some(min) = self.min_size {
            if item.size < min {
                return false;
            }
        }
        if let Some(max) = self.max_size {
            if item.size > max {
                return false;
            }
        }
        if let Some(days) = self.modified_within_days {
            if item.modified == FileTime::ZERO {
                return false;
            }
            // 时间来自系统时钟，`now - modified` 为负说明该项的时间在未来；
            // 按「刚修改过」处理，不把时钟偏差变成一次漏选。
            let elapsed = now.0 - item.modified.0;
            if elapsed > i64::from(days) * TICKS_PER_DAY {
                return false;
            }
        }
        if !item.attrs.contains(self.required_attrs) {
            return false;
        }
        // 用交集判断「带了不该带的位」：`excluded_attrs` 为 0 时交集必然为 0。
        if item.attrs.0 & self.excluded_attrs.0 != 0 {
            return false;
        }
        true
    }
}

/// 批处理动作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BatchAction {
    FindReplace(FindReplace),
    Move { destination: PathBuf },
    Attributes { set: FileAttrs, clear: FileAttrs },
}

/// 一行预览的状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewState {
    Ready,
    /// 不满足匹配规则：默认不参与，但仍然显示，用户能看到它为什么被排除。
    NotMatched,
    /// 规则命中但新旧一致，无需执行。
    Unchanged,
    /// 目标名不合法（非法字符 / 保留名 / 结尾点空格 / 名字过长）。
    InvalidName(NameError),
    /// 完整路径超过经典 MAX_PATH：能不能执行取决于系统的长路径开关。
    PathTooLong,
    /// 与目标目录中的现有项或本批其它目标重名。
    Conflict,
    /// 只改大小写：Shell 的原名占用检查会把目标当成已存在，暂不支持。
    CaseOnly,
    /// 移动的目标目录不可用（不存在、不可读或不是本地目录）。
    DestinationUnavailable,
}

impl PreviewState {
    pub fn is_ready(self) -> bool {
        matches!(self, Self::Ready)
    }
}

/// 预览的一行：旧名字、目标（改名 = 新名字；移动 = 完整路径；属性 = `None`）、状态。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewRow {
    pub source: String,
    pub target: Option<String>,
    pub state: PreviewState,
    /// 是否参与执行。只有 `Ready` 默认勾上；用户可以在界面上取消勾选。
    pub selected: bool,
}

/// 预览的计数摘要。界面的标题行与按钮可用性都读它。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PreviewSummary {
    pub ready: usize,
    pub selected: usize,
    /// 名字不合法 + 路径过长 + 只改大小写。
    pub invalid: usize,
    pub conflicts: usize,
    pub unchanged: usize,
    /// 不满足匹配规则。
    pub excluded: usize,
    pub unavailable: usize,
}

/// 预览结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchPreview {
    pub rows: Vec<PreviewRow>,
}

impl BatchPreview {
    pub fn summary(&self) -> PreviewSummary {
        let mut summary = PreviewSummary::default();
        for row in &self.rows {
            match row.state {
                PreviewState::Ready => {
                    summary.ready += 1;
                    if row.selected {
                        summary.selected += 1;
                    }
                }
                PreviewState::NotMatched => summary.excluded += 1,
                PreviewState::Unchanged => summary.unchanged += 1,
                PreviewState::InvalidName(_)
                | PreviewState::PathTooLong
                | PreviewState::CaseOnly => {
                    summary.invalid += 1;
                }
                PreviewState::Conflict => summary.conflicts += 1,
                PreviewState::DestinationUnavailable => summary.unavailable += 1,
            }
        }
        summary
    }

    /// 勾选且可执行的行数。主按钮的可用性看这个，而不是 `ready`。
    pub fn executable_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.state.is_ready() && row.selected)
            .count()
    }

    /// 切换某一行的勾选。只有可执行的行能被勾上，避免用户把冲突项也「强行」纳入。
    pub fn set_selected(&mut self, index: usize, selected: bool) {
        if let Some(row) = self.rows.get_mut(index) {
            if row.state.is_ready() {
                row.selected = selected;
            }
        }
    }
}

/// 生成预览所需的外部事实。
///
/// 收进结构体是因为参数一多就分不清「目录中的现有项」和「目标目录中的现有项」；
/// core 不碰文件系统，两份名字列表都由调用方枚举后传进来。
#[derive(Debug)]
pub struct PreviewContext<'a> {
    /// 源目录。
    pub dir: &'a Path,
    /// 源目录中的全部名字（含未选中的项）。
    pub existing: &'a [String],
    /// 移动动作的目标目录。
    pub destination: Option<&'a Path>,
    /// 目标目录中的全部名字。`None` 表示读不到目标目录。
    pub destination_existing: Option<&'a [String]>,
    /// 计算「最近 N 天」的基准时间。
    pub now: FileTime,
}

/// 按规则与动作生成逐项预览。
pub fn preview(
    items: &[BatchItem],
    action: &BatchAction,
    rules: &BatchRules,
    context: &PreviewContext<'_>,
) -> BatchPreview {
    let occupied: HashSet<String> = context
        .existing
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    let destination_names: Option<HashSet<String>> = context
        .destination_existing
        .map(|names| names.iter().map(|name| name.to_lowercase()).collect());

    // 正则只编译一次，整批逐项复用；写法错误时所有行按「无变化」显示，
    // 对话框自己根据 `FindReplace::prepare` 的错误给出提示并禁用执行。
    let find_rule = match action {
        BatchAction::FindReplace(rule) => rule.prepare().ok().flatten(),
        _ => None,
    };
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let matched = rules.matches(item, context.now);
        let (target, state) = if !matched {
            (None, PreviewState::NotMatched)
        } else {
            preview_target(
                item,
                action,
                find_rule.as_ref(),
                context,
                &occupied,
                destination_names.as_ref(),
            )
        };
        rows.push(PreviewRow {
            source: item.name.clone(),
            target,
            state,
            selected: state.is_ready(),
        });
    }

    // 同一批里两个项目算出了同一个目标名：两条都标冲突，而不是只标后一条——
    // 用户勾选时看到哪一条都得知道它不会被执行。
    let mut seen: HashSet<String> = HashSet::new();
    let mut duplicated: HashSet<String> = HashSet::new();
    for row in &rows {
        if let Some(target) = row.target.as_deref().filter(|_| row.state.is_ready()) {
            let key = target.to_lowercase();
            if !seen.insert(key.clone()) {
                duplicated.insert(key);
            }
        }
    }
    if !duplicated.is_empty() {
        for row in &mut rows {
            if row
                .target
                .as_deref()
                .is_some_and(|target| duplicated.contains(&target.to_lowercase()))
                && row.state.is_ready()
            {
                row.state = PreviewState::Conflict;
                row.selected = false;
            }
        }
    }
    BatchPreview { rows }
}

fn preview_target(
    item: &BatchItem,
    action: &BatchAction,
    find_rule: Option<&FindRule>,
    context: &PreviewContext<'_>,
    occupied: &HashSet<String>,
    destination_names: Option<&HashSet<String>>,
) -> (Option<String>, PreviewState) {
    match action {
        BatchAction::FindReplace(rule) => {
            let Some(target) = find_rule.and_then(|matcher| matcher.apply(&rule.replace, &item.name))
            else {
                return (None, PreviewState::Unchanged);
            };
            if let Err(error) = naming::validate(&target) {
                return (Some(target), PreviewState::InvalidName(error));
            }
            if target == item.name {
                return (Some(target), PreviewState::Unchanged);
            }
            if target.to_lowercase() == item.name.to_lowercase() {
                return (Some(target), PreviewState::CaseOnly);
            }
            if occupied.contains(&target.to_lowercase()) {
                return (Some(target), PreviewState::Conflict);
            }
            let full = context.dir.join(&target);
            if path_len_utf16(&full) > MAX_PATH_UTF16 {
                return (Some(target), PreviewState::PathTooLong);
            }
            (Some(target), PreviewState::Ready)
        }
        BatchAction::Move { destination } => {
            if context.destination.is_none() || destination_names.is_none() {
                return (None, PreviewState::DestinationUnavailable);
            }
            // 同一个目录按全仓统一的路径同一性判断（大小写、`/` 与 `\`、尾分隔符都不敏感）：
            // 直接用 `Path` 的逐字节比较会把 `C:\Photos` 与 `c:\photos\` 当成两个目录，
            // 整批变成「移动到 c:\photos\xxx」，执行时其实是在原地改名。
            if crate::folder_view::file_path_key(context.dir)
                == crate::folder_view::file_path_key(destination)
            {
                return (None, PreviewState::Unchanged);
            }
            // 源目录里的现有名字不参与目标冲突判断；目标目录的名单已经由调用方枚举。
            let Some(names) = destination_names else {
                return (None, PreviewState::DestinationUnavailable);
            };
            let full = destination.join(&item.name);
            if names.contains(&item.name.to_lowercase()) {
                return (Some(display_path(&full)), PreviewState::Conflict);
            }
            if path_len_utf16(&full) > MAX_PATH_UTF16 {
                return (Some(display_path(&full)), PreviewState::PathTooLong);
            }
            (Some(display_path(&full)), PreviewState::Ready)
        }
        BatchAction::Attributes { set, clear } => {
            let satisfies = item.attrs.contains(*set) && item.attrs.0 & clear.0 == 0;
            (
                None,
                if satisfies {
                    PreviewState::Unchanged
                } else {
                    PreviewState::Ready
                },
            )
        }
    }
}

/// 预览里显示移动目标的完整路径。用 `display()` 的字符串，不在这里做格式化以外的判断。
fn display_path(path: &Path) -> String {
    path.display().to_string()
}

fn path_len_utf16(path: &Path) -> usize {
    path.to_string_lossy().encode_utf16().count()
}

/// 执行器：一次处理一项，返回 `Err(原因)` 就记录失败并继续下一项。
///
/// 为什么不让 core 直接调 Shell：`crates/core` 零平台依赖，
/// 而且单测用 mock 执行器就能验证「失败不中断」和「取消」两件事。
pub trait BatchExecutor {
    /// 返回 Shell 实际写入的名字：大小写或冲突策略可能让它与请求不同。
    fn rename(&mut self, from: &str, to: &str) -> Result<String, String>;
    fn move_item(&mut self, from: &str, to: &str) -> Result<(), String>;
    fn set_attributes(
        &mut self,
        name: &str,
        set: FileAttrs,
        clear: FileAttrs,
    ) -> Result<(), String>;
}

/// 一项失败的原因。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchFailure {
    pub source: String,
    pub reason: String,
}

/// 执行统计。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchReport {
    /// 成功的 (源名字, 实际目标)。改名时目标可能是 Shell 修正过的名字。
    pub done: Vec<(String, String)>,
    pub failures: Vec<BatchFailure>,
    /// 未勾选或状态不可执行的行数。
    pub skipped: usize,
    /// 因取消而没有尝试的行数。
    pub remaining: usize,
    pub cancelled: bool,
}

impl BatchReport {
    /// 状态栏用的一句话摘要。
    pub fn summary(&self) -> String {
        if self.cancelled {
            crate::i18n::tr_args(
                "已取消，完成 {count} 项，失败 {failed} 项，还有 {remaining} 项未执行",
                &[
                    ("count", &self.done.len().to_string()),
                    ("failed", &self.failures.len().to_string()),
                    ("remaining", &self.remaining.to_string()),
                ],
            )
        } else if self.failures.is_empty() {
            crate::i18n::tr_args(
                "完成 {count} 项",
                &[("count", &self.done.len().to_string())],
            )
        } else {
            crate::i18n::tr_args(
                "完成 {count} 项，{failed} 项失败",
                &[
                    ("count", &self.done.len().to_string()),
                    ("failed", &self.failures.len().to_string()),
                ],
            )
        }
    }
}

/// 逐项执行预览里勾选的行。
///
/// 失败只记录、不返回、不中断；取消只在**两项之间**检查，正在执行的那一项由平台层决定
/// 是否能中止（单条 Shell 调用通常不可中断）。
pub fn execute(
    preview: &BatchPreview,
    action: &BatchAction,
    executor: &mut dyn BatchExecutor,
    cancel: &CancelToken,
) -> BatchReport {
    let mut report = BatchReport::default();
    let planned = preview
        .rows
        .iter()
        .filter(|row| row.state.is_ready() && row.selected)
        .count();
    report.skipped = preview.rows.len() - planned;
    let mut attempted = 0usize;
    for row in &preview.rows {
        if !row.state.is_ready() || !row.selected {
            continue;
        }
        if cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        attempted += 1;
        let result = match action {
            BatchAction::FindReplace(_) => {
                let target = row.target.clone().unwrap_or_default();
                executor
                    .rename(&row.source, &target)
                    .map(|actual| (row.source.clone(), actual))
            }
            BatchAction::Move { .. } => {
                let target = row.target.clone().unwrap_or_default();
                executor
                    .move_item(&row.source, &target)
                    .map(|()| (row.source.clone(), target))
            }
            BatchAction::Attributes { set, clear } => executor
                .set_attributes(&row.source, *set, *clear)
                .map(|()| (row.source.clone(), row.source.clone())),
        };
        match result {
            Ok(done) => report.done.push(done),
            Err(reason) => report.failures.push(BatchFailure {
                source: row.source.clone(),
                reason,
            }),
        }
    }
    if report.cancelled {
        report.remaining = planned.saturating_sub(attempted);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(
        name: &str,
        size: u64,
        modified_days_ago: i64,
        attrs: FileAttrs,
        is_dir: bool,
    ) -> BatchItem {
        let now = FileTime(1_000_000 * TICKS_PER_DAY);
        BatchItem {
            name: name.into(),
            is_dir,
            size,
            modified: FileTime(now.0 - modified_days_ago * TICKS_PER_DAY),
            attrs,
        }
    }

    fn ctx<'a>(dir: &'a Path, existing: &'a [String]) -> PreviewContext<'a> {
        PreviewContext {
            dir,
            existing,
            destination: None,
            destination_existing: None,
            now: FileTime(1_000_000 * TICKS_PER_DAY),
        }
    }

    #[test]
    fn empty_rules_match_everything() {
        let rules = BatchRules::default();
        assert!(rules.is_empty());
        assert!(rules.matches(
            &item("a.txt", 1, 3, FileAttrs::default(), false),
            FileTime(0)
        ));
        assert!(rules.matches(&item("dir", 0, 3, FileAttrs::DIRECTORY, true), FileTime(0)));
    }

    #[test]
    fn rules_match_extension_name_size_date_and_attributes() {
        let rules = BatchRules {
            extensions: vec!["jpg".into(), ".PNG".into()],
            name_contains: Some("IMG".into()),
            min_size: Some(10),
            max_size: Some(100),
            modified_within_days: Some(7),
            required_attrs: FileAttrs::READONLY,
            excluded_attrs: FileAttrs::HIDDEN,
            include_dirs: false,
        };
        let now = FileTime(1_000_000 * TICKS_PER_DAY);
        let hit = BatchItem {
            name: "img_001.PNG".into(),
            is_dir: false,
            size: 50,
            modified: FileTime(now.0 - 2 * TICKS_PER_DAY),
            attrs: FileAttrs::READONLY,
        };
        assert!(rules.matches(&hit, now));

        let mut miss = hit.clone();
        miss.name = "photo.png".into();
        assert!(!rules.matches(&miss, now), "名称不包含 IMG");
        miss.name = "img_001.png".into();
        miss.size = 5;
        assert!(!rules.matches(&miss, now), "小于下限");
        miss.size = 50;
        miss.modified = FileTime(now.0 - 30 * TICKS_PER_DAY);
        assert!(!rules.matches(&miss, now), "超出最近 7 天");
        miss.modified = FileTime(now.0 - TICKS_PER_DAY);
        miss.attrs = FileAttrs::READONLY | FileAttrs::HIDDEN;
        assert!(!rules.matches(&miss, now), "带了排除属性");
        miss.attrs = FileAttrs::default();
        assert!(!rules.matches(&miss, now), "缺了必需属性");
        miss.attrs = FileAttrs::READONLY;
        miss.is_dir = true;
        assert!(!rules.matches(&miss, now), "不包含文件夹");
    }

    #[test]
    fn find_replace_preview_reports_ready_unchanged_and_not_matched() {
        let dir = Path::new(r"C:\work");
        let existing = vec!["a.txt".to_string(), "b.txt".to_string()];
        let rule = FindReplace {
            find: "a".into(),
            replace: "c".into(),
            match_case: true,
            regex: false,
        };
        let items = vec![
            item("a.txt", 1, 0, FileAttrs::default(), false),
            item("b.txt", 1, 0, FileAttrs::default(), false),
        ];
        let preview = preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert_eq!(preview.rows[0].target.as_deref(), Some("c.txt"));
        assert_eq!(preview.rows[0].state, PreviewState::Ready);
        assert!(preview.rows[0].selected);
        assert_eq!(preview.rows[1].state, PreviewState::Unchanged);
        assert!(!preview.rows[1].selected);
        assert_eq!(preview.summary().ready, 1);
        assert_eq!(preview.summary().selected, 1);
    }

    #[test]
    fn preview_flags_invalid_names_conflicts_and_case_only_changes() {
        let dir = Path::new(r"C:\work");
        let existing = vec!["report.txt".to_string(), "taken.txt".to_string()];
        let items = vec![
            item("report.txt", 1, 0, FileAttrs::default(), false),
            item("other.txt", 1, 0, FileAttrs::default(), false),
            item("UPPER.txt", 1, 0, FileAttrs::default(), false),
        ];
        let rule = FindReplace {
            find: "eport".into(),
            replace: "eport".into(),
            match_case: true,
            regex: false,
        };
        let unchanged = super::preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        // 匹配到了，但替换结果与原名一致：按「无变化」处理，不占用冲突名额。
        assert_eq!(unchanged.rows[0].state, PreviewState::Unchanged);

        let rule = FindReplace {
            find: "other".into(),
            replace: "taken".into(),
            match_case: false,
            regex: false,
        };
        let conflict = super::preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert_eq!(
            conflict.rows[1].state,
            PreviewState::Conflict,
            "目标被目录里的现有项占用"
        );

        let rule = FindReplace {
            find: "UPPER".into(),
            replace: "upper".into(),
            match_case: false,
            regex: false,
        };
        let case_only = super::preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert_eq!(case_only.rows[2].state, PreviewState::CaseOnly);
        assert_eq!(case_only.summary().invalid, 1);
    }

    #[test]
    fn preview_flags_invalid_characters() {
        let dir = Path::new(r"C:\work");
        let existing = vec!["a.txt".to_string(), "b.txt".to_string()];
        let items = vec![
            item("a.txt", 1, 0, FileAttrs::default(), false),
            item("b.txt", 1, 0, FileAttrs::default(), false),
        ];
        let rule = FindReplace {
            find: ".txt".into(),
            replace: "?.txt".into(),
            match_case: false,
            regex: false,
        };
        let preview = preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert!(matches!(
            preview.rows[0].state,
            PreviewState::InvalidName(_)
        ));
        assert!(matches!(
            preview.rows[1].state,
            PreviewState::InvalidName(_)
        ));
        assert_eq!(preview.summary().invalid, 2);
    }

    #[test]
    fn duplicate_targets_are_all_marked_as_conflicts() {
        // 目录里没有现有项，两条不同大小写的源名替换后都得到 "b.txt"。
        // Windows 目录里不会同时出现这两个源名，但核心是平台无关的，逻辑仍要成立。
        let dir = Path::new(r"C:\work");
        let existing: Vec<String> = Vec::new();
        let items = vec![
            item("a.txt", 1, 0, FileAttrs::default(), false),
            item("A.txt", 1, 0, FileAttrs::default(), false),
        ];
        let rule = FindReplace {
            find: "a".into(),
            replace: "b".into(),
            match_case: false,
            regex: false,
        };
        let preview = preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert_eq!(preview.rows[0].target.as_deref(), Some("b.txt"));
        assert_eq!(preview.rows[0].state, PreviewState::Conflict);
        assert_eq!(
            preview.rows[1].state,
            PreviewState::Conflict,
            "重复目标两行都要标出来"
        );
        assert_eq!(preview.summary().conflicts, 2);
    }

    #[test]
    fn preview_flags_paths_over_max_path() {
        let long_dir = format!(r"C:\{}", "a".repeat(255));
        let dir = Path::new(&long_dir);
        let existing = vec!["a.txt".to_string()];
        let items = vec![item("a.txt", 1, 0, FileAttrs::default(), false)];
        let rule = FindReplace {
            find: "a".into(),
            replace: "b".into(),
            match_case: true,
            regex: false,
        };
        let preview = preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert_eq!(preview.rows[0].state, PreviewState::PathTooLong);
        assert_eq!(preview.summary().invalid, 1);
    }

    #[test]
    fn regex_find_replace_previews_captures_and_treats_bad_pattern_as_noop() {
        let dir = Path::new(r"C://work");
        let existing = vec!["IMG_001.jpg".to_string(), "notes.txt".to_string()];
        let items = vec![
            item("IMG_001.jpg", 1, 0, FileAttrs::default(), false),
            item("notes.txt", 1, 0, FileAttrs::default(), false),
        ];
        let rule = FindReplace {
            find: r"^IMG_(\d+)\.jpg$".into(),
            replace: "photo_$1.jpg".into(),
            match_case: false,
            regex: true,
        };
        let matched = preview(
            &items,
            &BatchAction::FindReplace(rule),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert_eq!(matched.rows[0].target.as_deref(), Some("photo_001.jpg"));
        assert_eq!(matched.rows[0].state, PreviewState::Ready);
        assert_eq!(matched.rows[1].state, PreviewState::Unchanged);

        let bad = FindReplace {
            find: "(IMG".into(),
            replace: "x".into(),
            match_case: false,
            regex: true,
        };
        let blocked = preview(
            &items,
            &BatchAction::FindReplace(bad),
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert!(
            blocked.rows.iter().all(|row| row.state == PreviewState::Unchanged && !row.selected),
            "正则写错时整批不可执行，由界面单独提示错误"
        );
        assert_eq!(blocked.executable_count(), 0);
    }

    #[test]
    fn unmatched_items_are_not_selected_by_default() {
        let dir = Path::new(r"C:\work");
        let existing = vec!["a.txt".to_string()];
        let items = vec![item("a.txt", 1, 0, FileAttrs::default(), false)];
        let rules = BatchRules {
            extensions: vec!["png".into()],
            ..BatchRules::default()
        };
        let rule = FindReplace {
            find: "a".into(),
            replace: "b".into(),
            match_case: true,
            regex: false,
        };
        let preview = preview(
            &items,
            &BatchAction::FindReplace(rule),
            &rules,
            &ctx(dir, &existing),
        );
        assert_eq!(preview.rows[0].state, PreviewState::NotMatched);
        assert!(!preview.rows[0].selected);
        assert_eq!(preview.summary().excluded, 1);
    }

    #[test]
    fn move_preview_checks_destination_names_and_availability() {
        let dir = Path::new(r"C:\work");
        let destination = Path::new(r"D:\archive");
        let existing = vec!["a.txt".to_string(), "b.txt".to_string()];
        let destination_existing = vec!["b.txt".to_string()];
        let items = vec![
            item("a.txt", 1, 0, FileAttrs::default(), false),
            item("b.txt", 1, 0, FileAttrs::default(), false),
        ];
        let action = BatchAction::Move {
            destination: destination.to_path_buf(),
        };
        let context = PreviewContext {
            dir,
            existing: &existing,
            destination: Some(destination),
            destination_existing: Some(&destination_existing),
            now: FileTime(0),
        };
        let ready = super::preview(&items, &action, &BatchRules::default(), &context);
        assert_eq!(ready.rows[0].state, PreviewState::Ready);
        assert!(ready.rows[0].target.as_deref().unwrap().contains("a.txt"));
        assert_eq!(ready.rows[1].state, PreviewState::Conflict);

        let unavailable = PreviewContext {
            destination: Some(destination),
            destination_existing: None,
            ..context
        };
        let unavailable_preview =
            super::preview(&items, &action, &BatchRules::default(), &unavailable);
        assert_eq!(
            unavailable_preview.rows[0].state,
            PreviewState::DestinationUnavailable
        );
        assert_eq!(unavailable_preview.summary().unavailable, 2);
    }

    /// 源与目标只是写法不同（大小写、`/`、尾分隔符）时是同一个目录，整批应当判成
    /// 「不变」；按 `Path` 逐字节比较会给出"移动到 c:\photos\xxx"，而执行时其实是原地改名。
    #[test]
    fn move_preview_treats_the_same_directory_spelled_differently_as_unchanged() {
        let dir = Path::new(r"C:\Photos");
        let destination = Path::new("c:/photos/");
        let existing = vec!["a.txt".to_string()];
        let destination_existing = vec!["a.txt".to_string()];
        let items = vec![item("a.txt", 1, 0, FileAttrs::default(), false)];
        let action = BatchAction::Move {
            destination: destination.to_path_buf(),
        };
        let context = PreviewContext {
            dir,
            existing: &existing,
            destination: Some(destination),
            destination_existing: Some(&destination_existing),
            now: FileTime(0),
        };
        let preview = preview(&items, &action, &BatchRules::default(), &context);
        assert_eq!(preview.rows[0].state, PreviewState::Unchanged);
    }

    #[test]
    fn attribute_preview_marks_rows_that_already_match() {
        let dir = Path::new(r"C:\work");
        let existing = vec!["a.txt".to_string(), "b.txt".to_string()];
        let items = vec![
            item("a.txt", 1, 0, FileAttrs::READONLY, false),
            item("b.txt", 1, 0, FileAttrs::default(), false),
        ];
        let action = BatchAction::Attributes {
            set: FileAttrs::READONLY,
            clear: FileAttrs::default(),
        };
        let preview = preview(
            &items,
            &action,
            &BatchRules::default(),
            &ctx(dir, &existing),
        );
        assert_eq!(preview.rows[0].state, PreviewState::Unchanged);
        assert_eq!(preview.rows[1].state, PreviewState::Ready);
    }

    struct MockExecutor {
        fail: HashSet<String>,
        calls: Vec<String>,
    }

    impl MockExecutor {
        fn new(fail: &[&str]) -> Self {
            Self {
                fail: fail.iter().map(|name| (*name).to_string()).collect(),
                calls: Vec::new(),
            }
        }
    }

    impl BatchExecutor for MockExecutor {
        fn rename(&mut self, from: &str, to: &str) -> Result<String, String> {
            self.calls.push(format!("rename {from} -> {to}"));
            if self.fail.contains(from) {
                Err("被占用".into())
            } else {
                Ok(to.to_string())
            }
        }

        fn move_item(&mut self, from: &str, to: &str) -> Result<(), String> {
            self.calls.push(format!("move {from} -> {to}"));
            if self.fail.contains(from) {
                Err("目标不可写".into())
            } else {
                Ok(())
            }
        }

        fn set_attributes(
            &mut self,
            name: &str,
            _set: FileAttrs,
            _clear: FileAttrs,
        ) -> Result<(), String> {
            self.calls.push(format!("attrs {name}"));
            if self.fail.contains(name) {
                Err("拒绝访问".into())
            } else {
                Ok(())
            }
        }
    }

    fn ready_preview(names: &[&str]) -> BatchPreview {
        let rows = names
            .iter()
            .map(|name| PreviewRow {
                source: (*name).to_string(),
                target: Some(format!("{name}.new")),
                state: PreviewState::Ready,
                selected: true,
            })
            .collect();
        BatchPreview { rows }
    }

    #[test]
    fn execute_records_every_failure_and_continues() {
        let preview = ready_preview(&["a.txt", "b.txt", "c.txt"]);
        let action = BatchAction::FindReplace(FindReplace::default());
        let mut executor = MockExecutor::new(&["b.txt"]);
        let report = execute(&preview, &action, &mut executor, &CancelToken::new());
        assert_eq!(report.done.len(), 2);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].source, "b.txt");
        assert!(!report.cancelled);
        assert_eq!(executor.calls.len(), 3, "失败项后面的项目仍然执行");
    }

    #[test]
    fn execute_counts_skipped_rows_and_reports_cancellation() {
        let mut preview = ready_preview(&["a.txt", "b.txt", "c.txt"]);
        preview.rows[1].selected = false;
        let action = BatchAction::FindReplace(FindReplace::default());
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut executor = MockExecutor::new(&[]);
        let report = execute(&preview, &action, &mut executor, &cancel);
        assert!(report.cancelled);
        assert!(report.done.is_empty());
        assert_eq!(report.skipped, 1);
        assert_eq!(report.remaining, 2);
        assert!(executor.calls.is_empty());
    }

    #[test]
    fn execute_uses_the_actual_name_reported_by_the_platform() {
        struct CaseFixer;
        impl BatchExecutor for CaseFixer {
            fn rename(&mut self, _from: &str, to: &str) -> Result<String, String> {
                Ok(to.to_uppercase())
            }
            fn move_item(&mut self, _from: &str, _to: &str) -> Result<(), String> {
                Ok(())
            }
            fn set_attributes(
                &mut self,
                _name: &str,
                _set: FileAttrs,
                _clear: FileAttrs,
            ) -> Result<(), String> {
                Ok(())
            }
        }
        let preview = ready_preview(&["a.txt"]);
        let action = BatchAction::FindReplace(FindReplace::default());
        let report = execute(&preview, &action, &mut CaseFixer, &CancelToken::new());
        assert_eq!(
            report.done[0],
            ("a.txt".to_string(), "A.TXT.NEW".to_string())
        );
    }

    #[test]
    fn report_summary_mentions_failures_and_cancellation() {
        let mut report = BatchReport::default();
        report.done.push(("a".into(), "b".into()));
        report.failures.push(BatchFailure {
            source: "c".into(),
            reason: "占用".into(),
        });
        assert_eq!(report.summary(), "完成 1 项，1 项失败");
        report.cancelled = true;
        report.remaining = 2;
        assert!(report.summary().contains("已取消"));
    }
}
