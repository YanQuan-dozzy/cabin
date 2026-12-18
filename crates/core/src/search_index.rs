//! 卷索引的状态语义与界面文案。
//!
//! 为什么放在这里：状态词（就绪 / 建立中 / 不可用 / 被排除）和「不可用原因」的措辞
//! 都要能单测，而 `crates/ui` 依赖 `windows`，在 Linux 上跑不了测试。所以分工是：
//! 宿主（`cabin-fs-win::IndexHost`）只报告状态，视图只负责画，**语义与文案全在这一个模块**。
//!
//! 时间格式化不进来：那要按 Windows 用户区域设置走（`crates/ui/src/format.rs`），
//! 这里只接收调用方排好的文本。所有函数都不碰线程、不碰平台 API，可以当纯函数测。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::i18n::{tr, tr_args};

/// 开发目录默认不进索引的名称（小写）。
///
/// 与 `cabin-fs-win::index::excluded_name` 是同一份清单：那边只是转调
/// [`is_excluded_dir_name`]，避免「索引排除了 A、界面却提示 B」。
///
/// 这些目录本身保留在索引里（用户仍能看到文件夹），只是不展开它们的子项——
/// 否则一次全盘索引会被 `node_modules` / `target` 撑大一个数量级。
pub const EXCLUDED_DIR_NAMES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    ".cache",
    "cache",
    "caches",
    "__pycache__",
    ".venv",
    "venv",
    ".next",
    ".nuxt",
    ".gradle",
    ".cargo",
    ".rustup",
    ".npm",
    ".pnpm-store",
    ".yarn",
    ".m2",
    ".ivy2",
    ".tox",
    ".turbo",
    ".vs",
    "cmakefiles",
    "temp",
    "tmp",
];

/// 名字是不是被排除的开发目录。
///
/// 大小写不敏感：Windows 路径不区分大小写，`Node_Modules` 与 `node_modules` 是同一个目录。
pub fn is_excluded_dir_name(name: &str) -> bool {
    EXCLUDED_DIR_NAMES
        .iter()
        .any(|excluded| name.eq_ignore_ascii_case(excluded))
}

/// `path` 里最近的被排除目录名（保留用户原来的大小写，用于提示文案）。
///
/// 返回 `Some` 表示这个位置的文件不会出现在索引里：搜索它只能退回磁盘遍历。
///
/// 按 `\` 与 `/` 一起切段，而不是用 [`Path::components`]：本程序只在 Windows 上跑，
/// 但这条判断要能在 Linux 上单测（`cargo test -p cabin-core`），而 Linux 把 `C:\a\b`
/// 当成一个文件名——那样测出来的永远是「不在排除目录里」。
pub fn excluded_dir_in(path: &Path) -> Option<&str> {
    path.to_str()?
        .split(['\\', '/'])
        .find(|segment| !segment.is_empty() && is_excluded_dir_name(segment))
}

/// 这个卷上的索引是否适用：只对本地 NTFS 卷建立索引。
///
/// 与 `crates/ui` 的搜索路线同一条判断（`indexable`）：网络驱动器整卷扫描会真的走网络，
/// 非 NTFS 卷没有 USN 变更日志，建出来也刷不新。这类卷在界面上显示「被排除」，
/// 而不是「不可用」——用户不需要为它们做任何事。
pub fn index_applies(filesystem: Option<&str>, local_volume: bool) -> bool {
    local_volume && filesystem.is_some_and(|name| name.eq_ignore_ascii_case("NTFS"))
}

/// 一个卷上索引的状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VolumeIndexState {
    /// 索引已经在内存里，搜索直接用它。
    Ready,
    /// 正在后台建立（整卷扫描）。
    Building,
    /// 这个卷建不出可用索引，原因见 [`IndexProblem`]。
    Unavailable(IndexProblem),
    /// 索引不适用于这个卷（见 [`index_applies`]）。
    Excluded,
    /// 本次会话还没建过：在这块盘上搜索时会自动建立。
    NotBuilt,
}

/// 「不可用」的原因。只用于界面说明，不参与搜索决策（那边只看 `unusable` 集合）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexProblem {
    /// 卷上没有可回放的 USN 变更日志（非 NTFS / 日志被关闭）。
    NoJournal,
    /// 索引已过期（日志被重建 / 游标失效），重扫也修不好。
    Stale,
    /// 读不到卷，或建库过程中失败（权限、介质被拔出）。
    Unreadable,
}

/// 一块卷的索引状态快照。宿主只读上报，界面只读展示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexStatus {
    pub state: VolumeIndexState,
    /// 本次会话最近一次**建好**索引的时间。
    ///
    /// 只记「建库完成」，不记增量回放：回放几乎每轮搜索都会发生，
    /// 拿它当「最近建立」会让时间一直在跳，反而看不出索引是什么时候建出来的。
    pub built_at: Option<SystemTime>,
}

impl IndexStatus {
    /// 本次会话还没有为这个卷建过索引。
    pub const NOT_BUILT: Self = Self {
        state: VolumeIndexState::NotBuilt,
        built_at: None,
    };
}

impl Default for IndexStatus {
    fn default() -> Self {
        Self::NOT_BUILT
    }
}

/// 状态词。中文原文即键，英文界面查词典。
pub fn state_label(state: VolumeIndexState) -> &'static str {
    match state {
        VolumeIndexState::Ready => "就绪",
        VolumeIndexState::Building => "建立中",
        VolumeIndexState::Unavailable(_) => "不可用",
        VolumeIndexState::Excluded => "被排除",
        VolumeIndexState::NotBuilt => "尚未建立",
    }
}

/// 「不可用」的原因。
pub fn problem_label(problem: IndexProblem) -> &'static str {
    match problem {
        IndexProblem::NoJournal => "卷上没有可回放的变更日志",
        IndexProblem::Stale => "索引已过期，重扫也修不好",
        IndexProblem::Unreadable => "读不到卷或建库失败",
    }
}

/// 状态下面那行说明（为什么不可用 / 什么时候用遍历 / 最近建立时间）。
///
/// `built_at` 是调用方按本地时间格式化好的文本；空串表示没有记录。
pub fn state_detail(state: VolumeIndexState, built_at: &str) -> String {
    let has_time = !built_at.is_empty();
    match state {
        VolumeIndexState::Ready if has_time => tr_args("最近建立：{time}", &[("time", built_at)]),
        VolumeIndexState::Ready => tr("本次会话新建，没有记录时间").to_string(),
        VolumeIndexState::Building => tr("正在建立索引…").to_string(),
        VolumeIndexState::Unavailable(problem) if has_time => tr_args(
            "{reason}（最近建立：{time}）",
            &[("reason", tr(problem_label(problem))), ("time", built_at)],
        ),
        VolumeIndexState::Unavailable(problem) => tr(problem_label(problem)).to_string(),
        VolumeIndexState::Excluded => tr(
            "网络驱动器、非 NTFS 或没有介质的卷不建立索引，搜索时直接遍历",
        )
        .to_string(),
        VolumeIndexState::NotBuilt => {
            tr("本次会话还没建立；在这块盘上搜索时会自动建立").to_string()
        }
    }
}

/// 这一行能不能点「重建索引」。
///
/// 建立中再排一轮只会让两次整卷扫描叠在一起；被排除的卷没有索引可建。
pub fn can_rebuild(state: VolumeIndexState) -> bool {
    matches!(
        state,
        VolumeIndexState::Ready | VolumeIndexState::Unavailable(_) | VolumeIndexState::NotBuilt
    )
}

/// 界面最终看到的状态：索引不适用于这个卷时一律是「被排除」。
pub fn effective_state(status: IndexStatus, applies: bool) -> VolumeIndexState {
    if applies {
        status.state
    } else {
        VolumeIndexState::Excluded
    }
}

/// 设置页里的一行「按卷索引状态」。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VolumeStatusRow {
    /// 卷根（`C:\`）：重建索引时要原样交回宿主。
    pub root: PathBuf,
    /// 盘符 + 卷标，由调用方拼好（core 不认识 Shell 的显示名）。
    pub volume: String,
    pub state: VolumeIndexState,
    /// 状态下面那行说明，已经在 [`state_detail`] 里定好。
    pub detail: String,
    pub can_rebuild: bool,
}

/// 组装一行。`built_at` 由调用方按本地时间格式化，空串表示没有记录。
pub fn status_row(
    root: PathBuf,
    volume: String,
    status: IndexStatus,
    applies: bool,
    built_at: &str,
) -> VolumeStatusRow {
    let state = effective_state(status, applies);
    VolumeStatusRow {
        root,
        volume,
        state,
        detail: state_detail(state, built_at),
        can_rebuild: can_rebuild(state),
    }
}

/// 搜索选项里那一行汇总：每种状态各有几块卷。
///
/// 一行放得下的前提下，用户最先要知道的是「现在的搜索会不会走索引」，
/// 而不是每块盘的细节——细节在设置页与子菜单里。
pub fn summary(rows: &[VolumeStatusRow]) -> String {
    if rows.is_empty() {
        return tr("索引：没有可用的本地磁盘").to_string();
    }
    let mut parts: Vec<String> = Vec::new();
    let mut part = |state: VolumeIndexState, count: usize| {
        if count > 0 {
            parts.push(tr_args(
                "{state} {count} 块",
                &[("state", tr(state_label(state))), ("count", &count.to_string())],
            ));
        }
    };
    let count_of = |pick: fn(VolumeIndexState) -> bool| rows.iter().filter(|row| pick(row.state)).count();
    part(VolumeIndexState::Ready, count_of(|state| state == VolumeIndexState::Ready));
    part(VolumeIndexState::Building, count_of(|state| state == VolumeIndexState::Building));
    part(
        VolumeIndexState::Unavailable(IndexProblem::Unreadable),
        rows.iter()
            .filter(|row| matches!(row.state, VolumeIndexState::Unavailable(_)))
            .count(),
    );
    part(VolumeIndexState::Excluded, count_of(|state| state == VolumeIndexState::Excluded));
    part(VolumeIndexState::NotBuilt, count_of(|state| state == VolumeIndexState::NotBuilt));
    // 中文用顿号、英文词典把它折成 ", "，两边都是列表分隔符。
    tr_args("索引：{parts}", &[("parts", &parts.join(tr("、")))]).to_string()
}

/// 搜索范围落在被排除目录里时的提示：为什么慢、慢在哪。
///
/// 返回空串表示不需要提示（目录不在排除清单里）。
pub fn exclusion_notice(path: &Path) -> String {
    match excluded_dir_in(path) {
        Some(name) => tr_args(
            "此位置位于被排除的目录（{name}），搜索会退回磁盘遍历，可能较慢",
            &[("name", name)],
        )
        .to_string(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    fn time(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn excluded_names_cover_the_development_folders() {
        for name in ["node_modules", "target", ".git", "__pycache__", "cmakefiles"] {
            assert!(is_excluded_dir_name(name), "{name} 应当被排除");
        }
        // Windows 路径不区分大小写：大小写不同仍是同一个目录。
        assert!(is_excluded_dir_name("Node_Modules"));
        assert!(is_excluded_dir_name("TARGET"));
        assert!(!is_excluded_dir_name("documents"));
        assert!(!is_excluded_dir_name("targets"));
    }

    #[test]
    fn a_nested_path_reports_the_excluded_folder() {
        assert_eq!(
            excluded_dir_in(Path::new(r"C:\repo\node_modules\pkg\src")),
            Some("node_modules")
        );
        assert_eq!(excluded_dir_in(Path::new(r"C:\repo\Target\debug")), Some("Target"));
        assert_eq!(excluded_dir_in(Path::new(r"C:\Users\me\Documents")), None);
        // 卷根本身不是被排除目录。
        assert_eq!(excluded_dir_in(Path::new(r"C:\")), None);
        // 只匹配完整路径段：`targets` 不能被当成 `target`。
        assert_eq!(excluded_dir_in(Path::new(r"C:\work\targets\x")), None);
    }

    #[test]
    fn the_exclusion_notice_names_the_folder_and_the_fallback() {
        let notice = exclusion_notice(Path::new(r"C:\repo\target\debug"));
        assert!(notice.contains("target"), "{notice}");
        assert!(notice.contains("遍历"), "{notice}");
        assert_eq!(exclusion_notice(Path::new(r"C:\repo\src")), "");
    }

    #[test]
    fn index_applies_only_to_local_ntfs_volumes() {
        assert!(index_applies(Some("NTFS"), true));
        assert!(index_applies(Some("ntfs"), true));
        assert!(!index_applies(Some("FAT32"), true));
        assert!(!index_applies(None, true), "读不到卷信息的盘不建索引");
        assert!(
            !index_applies(Some("NTFS"), false),
            "网络驱动器即使是 NTFS 也不建索引"
        );
    }

    #[test]
    fn each_state_has_its_own_word() {
        assert_eq!(state_label(VolumeIndexState::Ready), "就绪");
        assert_eq!(state_label(VolumeIndexState::Building), "建立中");
        assert_eq!(
            state_label(VolumeIndexState::Unavailable(IndexProblem::NoJournal)),
            "不可用"
        );
        assert_eq!(state_label(VolumeIndexState::Excluded), "被排除");
        assert_eq!(state_label(VolumeIndexState::NotBuilt), "尚未建立");
        // 四种「有决定」的状态词必须互不相同，否则界面上分不清。
        let words = [
            state_label(VolumeIndexState::Ready),
            state_label(VolumeIndexState::Building),
            state_label(VolumeIndexState::Excluded),
            state_label(VolumeIndexState::NotBuilt),
        ];
        for (index, word) in words.iter().enumerate() {
            assert!(
                !words[index + 1..].contains(word),
                "{word} 重复出现在状态词里"
            );
        }
    }

    #[test]
    fn unavailable_reasons_are_distinct_sentences() {
        let reasons = [
            problem_label(IndexProblem::NoJournal),
            problem_label(IndexProblem::Stale),
            problem_label(IndexProblem::Unreadable),
        ];
        for (index, reason) in reasons.iter().enumerate() {
            assert!(!reason.is_empty());
            assert!(!reasons[index + 1..].contains(reason), "{reason} 重复");
        }
    }

    #[test]
    fn ready_detail_shows_when_the_index_was_built() {
        assert_eq!(
            state_detail(VolumeIndexState::Ready, "2026/12/15 20:30"),
            "最近建立：2026/12/15 20:30"
        );
        // 时间拿不到（区域 API 被裁剪）时不能留一个空的「最近建立：」。
        assert_eq!(
            state_detail(VolumeIndexState::Ready, ""),
            "本次会话新建，没有记录时间"
        );
    }

    #[test]
    fn unavailable_detail_keeps_the_reason_and_the_build_time() {
        let detail = state_detail(
            VolumeIndexState::Unavailable(IndexProblem::NoJournal),
            "2026/12/15 20:30",
        );
        assert!(detail.contains("变更日志"), "{detail}");
        assert!(detail.contains("2026/12/15 20:30"), "{detail}");
        let without_time =
            state_detail(VolumeIndexState::Unavailable(IndexProblem::Stale), "");
        assert_eq!(without_time, "索引已过期，重扫也修不好");
    }

    #[test]
    fn excluded_and_not_built_explain_themselves() {
        assert!(
            state_detail(VolumeIndexState::Excluded, "").contains("NTFS"),
            "被排除要说明为什么"
        );
        assert!(
            state_detail(VolumeIndexState::NotBuilt, "").contains("搜索"),
            "尚未建立要说明它会在搜索时自动建立"
        );
        assert_eq!(state_detail(VolumeIndexState::Building, ""), "正在建立索引…");
    }

    #[test]
    fn rebuilding_is_only_offered_when_it_would_do_something() {
        assert!(can_rebuild(VolumeIndexState::Ready));
        assert!(can_rebuild(VolumeIndexState::NotBuilt));
        assert!(can_rebuild(VolumeIndexState::Unavailable(IndexProblem::Stale)));
        assert!(!can_rebuild(VolumeIndexState::Building), "建立中不能再排一轮");
        assert!(!can_rebuild(VolumeIndexState::Excluded), "被排除的卷没有索引可建");
    }

    #[test]
    fn an_inapplicable_volume_is_excluded_whatever_the_host_says() {
        let ready = IndexStatus {
            state: VolumeIndexState::Ready,
            built_at: Some(time(1_700_000_000)),
        };
        assert_eq!(effective_state(ready, true), VolumeIndexState::Ready);
        assert_eq!(effective_state(ready, false), VolumeIndexState::Excluded);
        // 宿主还没建过任何索引时也不能把「被排除」说成「尚未建立」。
        assert_eq!(
            effective_state(IndexStatus::NOT_BUILT, false),
            VolumeIndexState::Excluded
        );
    }

    #[test]
    fn a_status_row_carries_everything_the_view_needs() {
        let status = IndexStatus {
            state: VolumeIndexState::Ready,
            built_at: Some(time(1_700_000_000)),
        };
        let row = status_row(
            PathBuf::from(r"C:\"),
            "本地磁盘 (C:)".to_string(),
            status,
            true,
            "2026/12/15 20:30",
        );
        assert_eq!(row.root, PathBuf::from(r"C:\"));
        assert_eq!(row.state, VolumeIndexState::Ready);
        assert_eq!(row.detail, "最近建立：2026/12/15 20:30");
        assert!(row.can_rebuild);

        let excluded = status_row(
            PathBuf::from(r"Z:\"),
            "网络驱动器 (Z:)".to_string(),
            status,
            false,
            "2026/12/15 20:30",
        );
        assert_eq!(excluded.state, VolumeIndexState::Excluded);
        assert!(!excluded.can_rebuild);
    }

    #[test]
    fn summary_counts_each_state_once() {
        let row = |root: &str, state: VolumeIndexState| VolumeStatusRow {
            root: PathBuf::from(root),
            volume: root.to_string(),
            state,
            detail: String::new(),
            can_rebuild: can_rebuild(state),
        };
        let rows = vec![
            row(r"C:\", VolumeIndexState::Ready),
            row(r"D:\", VolumeIndexState::Ready),
            row(r"E:\", VolumeIndexState::Building),
            row(r"Z:\", VolumeIndexState::Excluded),
            row(r"F:\", VolumeIndexState::NotBuilt),
        ];
        let text = summary(&rows);
        assert!(text.contains("就绪 2 块"), "{text}");
        assert!(text.contains("建立中 1 块"), "{text}");
        assert!(text.contains("被排除 1 块"), "{text}");
        assert!(text.contains("尚未建立 1 块"), "{text}");
        assert!(!text.contains("不可用"), "没有不可用的卷就不该出现：{text}");
    }

    #[test]
    fn an_empty_volume_list_says_so() {
        assert_eq!(summary(&[]), "索引：没有可用的本地磁盘");
    }
}
