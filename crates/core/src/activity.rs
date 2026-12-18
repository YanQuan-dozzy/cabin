//! 本应用内的文件变更时间线。
//!
//! 口径只到这里：**这个进程自己发起、并且进了撤销栈的变更**——重命名、移动、复制、
//! 删除到回收站、新建文件夹、创建快捷方式。它不是系统级监控，也不打算装成那样：
//! 别的程序改文件、用户按 `Shift+Delete` 的永久删除、Shell 扩展自己做的写操作，
//! 这里都不会出现。界面文案与文档都要写清这条边界（B7）。
//!
//! 记录挂在 `AppCore::record_undo` 上：这是所有可撤销变更的唯一入口，
//! 在别处补记会漏掉新增的变更类型，也会让「撤销栈里有、时间线里没有」再次发生。

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::undo::UndoAction;

/// 时间线保留多少条。浏览历史用不上更长，超过就丢最旧的。
pub const MAX_ACTIVITY: usize = 200;

/// 一条记录最多带几条完整路径；其余只计数，避免一次粘贴一万项把内存撑起来。
const MAX_PATHS: usize = 8;

/// 变更类型。动词在渲染时翻译，不在这里拼字符串（切语言后旧记录也要跟着变）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityKind {
    Rename,
    RenameMany,
    Move,
    Copy,
    Delete,
    CreateFolder,
    Shortcut,
    Attributes,
}

impl ActivityKind {
    /// 中文原文即翻译键（见 `i18n` 模块说明）。
    pub fn label(self) -> &'static str {
        match self {
            Self::Rename => "重命名",
            Self::RenameMany => "批量重命名",
            Self::Move => "移动",
            Self::Copy => "复制",
            Self::Delete => "删除到回收站",
            Self::CreateFolder => "新建文件夹",
            Self::Shortcut => "创建快捷方式",
            Self::Attributes => "修改属性",
        }
    }
}

/// 一条变更记录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub kind: ActivityKind,
    /// 变更之后的位置（删除是删除前的路径）。超过 [`MAX_PATHS`] 时只留前几条。
    pub paths: Vec<PathBuf>,
    /// 涉及的项目总数，可能大于 `paths.len()`。
    pub count: usize,
    pub at: SystemTime,
}

impl Activity {
    /// 首项显示名。路径不存在时也能显示——时间线记的是历史，不该因为文件被删而变空。
    pub fn subject(&self) -> String {
        self.paths
            .first()
            .map(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            })
            .unwrap_or_default()
    }

    fn new(kind: ActivityKind, paths: Vec<PathBuf>, count: usize, at: SystemTime) -> Self {
        let paths = paths.into_iter().take(MAX_PATHS).collect();
        Self { kind, paths, count: count.max(1), at }
    }
}

/// 时间线本体，新的在前。
#[derive(Clone, Debug, Default)]
pub struct ActivityLog {
    entries: Vec<Activity>,
}

impl ActivityLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// 从一条刚入栈的撤销动作派生记录。时间取「现在」。
    pub fn record_undo(&mut self, action: &UndoAction) {
        self.record_undo_at(action, SystemTime::now());
    }

    /// 同上，但时间由调用方给（单测用固定时间，避免依赖时钟）。
    pub fn record_undo_at(&mut self, action: &UndoAction, at: SystemTime) {
        let (kind, paths, count) = match action {
            UndoAction::Rename { dir, to, .. } => {
                (ActivityKind::Rename, vec![dir.join(to)], 1)
            }
            UndoAction::RenameMany { dir, changes } => (
                ActivityKind::RenameMany,
                changes.iter().map(|change| dir.join(&change.to)).collect(),
                changes.len(),
            ),
            UndoAction::Move { to, names, .. } => (
                ActivityKind::Move,
                names.iter().map(|name| to.join(name)).collect(),
                names.len(),
            ),
            UndoAction::Copy { to, names, .. } => (
                ActivityKind::Copy,
                names.iter().map(|name| to.join(name)).collect(),
                names.len(),
            ),
            UndoAction::Delete { items } => {
                (ActivityKind::Delete, items.clone(), items.len())
            }
            UndoAction::CreateFolder { parent, name } => {
                (ActivityKind::CreateFolder, vec![parent.join(name)], 1)
            }
            UndoAction::CreateShortcuts { changes } => (
                ActivityKind::Shortcut,
                changes.iter().map(|change| change.path.clone()).collect(),
                changes.len(),
            ),
            UndoAction::Attributes { changes } => (
                ActivityKind::Attributes,
                changes.iter().map(|change| change.path.clone()).collect(),
                changes.len(),
            ),
            UndoAction::MoveIntoNewFolder { parent, folder, names } => (
                ActivityKind::Move,
                names.iter().map(|name| parent.join(folder).join(name)).collect(),
                names.len(),
            ),
        };
        if count == 0 {
            return;
        }
        self.push(Activity::new(kind, paths, count, at));
    }

    fn push(&mut self, activity: Activity) {
        if self.entries.len() == MAX_ACTIVITY {
            self.entries.pop();
        }
        self.entries.insert(0, activity);
    }

    /// 新到旧。
    pub fn entries(&self) -> &[Activity] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// 落在某个位置下面的记录条数（含该位置自身）。时间线按位置过滤用。
    pub fn count_under(&self, root: &Path) -> usize {
        self.entries
            .iter()
            .filter(|activity| {
                activity
                    .paths
                    .iter()
                    .any(|path| path.starts_with(root))
            })
            .count()
    }
}

/// 「多久以前」。不引日期库：相对时间不涉及时区，也就不用碰系统时钟格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgeBucket {
    JustNow,
    Minutes(u32),
    Hours(u32),
    Days(u32),
}

impl AgeBucket {
    pub fn from_elapsed(elapsed: Duration) -> Self {
        let seconds = elapsed.as_secs();
        match seconds {
            0..=59 => Self::JustNow,
            60..=3_599 => Self::Minutes((seconds / 60) as u32),
            3_600..=86_399 => Self::Hours((seconds / 3_600) as u32),
            _ => Self::Days((seconds / 86_400) as u32),
        }
    }

    /// 界面上的相对时间；时钟回拨（`SystemTime::elapsed` 报错）按「刚刚」处理。
    pub fn text(self) -> String {
        use crate::i18n::tr_args;
        match self {
            Self::JustNow => crate::i18n::tr("刚刚").to_string(),
            Self::Minutes(count) => {
                tr_args("{count} 分钟前", &[("count", &count.to_string())])
            }
            Self::Hours(count) => tr_args("{count} 小时前", &[("count", &count.to_string())]),
            Self::Days(count) => tr_args("{count} 天前", &[("count", &count.to_string())]),
        }
    }
}

/// 一条记录相对现在的时间文本。未来时间（时钟回拨 / 文件从别处拷来的时间）按「刚刚」。
pub fn age_text(at: SystemTime, now: SystemTime) -> String {
    let elapsed = now.duration_since(at).unwrap_or(Duration::ZERO);
    AgeBucket::from_elapsed(elapsed).text()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::naming::RenameChange;
    use crate::undo::ShortcutChange;

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn every_undo_action_lands_in_the_timeline_with_its_own_verb() {
        let mut log = ActivityLog::new();
        log.record_undo_at(
            &UndoAction::Rename {
                dir: PathBuf::from("C:\\a"),
                from: "old.txt".into(),
                to: "new.txt".into(),
            },
            at(10),
        );
        log.record_undo_at(
            &UndoAction::Move {
                from: PathBuf::from("C:\\a"),
                to: PathBuf::from("D:\\b"),
                names: vec!["x.txt".into(), "y.txt".into()],
            },
            at(11),
        );
        log.record_undo_at(
            &UndoAction::Delete { items: vec![PathBuf::from("C:\\a\\gone.txt")] },
            at(12),
        );
        let kinds: Vec<ActivityKind> = log.entries().iter().map(|entry| entry.kind).collect();
        assert_eq!(
            kinds,
            vec![ActivityKind::Delete, ActivityKind::Move, ActivityKind::Rename],
            "新的在前"
        );
        assert_eq!(log.entries()[1].count, 2);
        assert_eq!(log.entries()[1].subject(), "x.txt");
    }

    #[test]
    fn rename_many_shortcuts_and_new_folders_are_recorded_too() {
        let mut log = ActivityLog::new();
        log.record_undo_at(
            &UndoAction::RenameMany {
                dir: PathBuf::from("C:\\a"),
                changes: vec![RenameChange { from: "1.txt".into(), to: "a1.txt".into() }],
            },
            at(1),
        );
        log.record_undo_at(
            &UndoAction::CreateFolder {
                parent: PathBuf::from("C:\\a"),
                name: "新建文件夹".into(),
            },
            at(2),
        );
        log.record_undo_at(
            &UndoAction::CreateShortcuts {
                changes: vec![ShortcutChange {
                    target: crate::id::EntryId::ThisPc,
                    path: PathBuf::from("C:\\a\\pc.lnk"),
                    stamp: crate::undo::ShortcutFileStamp { volume: 0, file: 0, created: 0, modified: 0 },
                }],
            },
            at(3),
        );
        assert_eq!(log.len(), 3);
        assert_eq!(log.entries()[2].kind, ActivityKind::RenameMany);
        assert_eq!(log.entries()[1].kind, ActivityKind::CreateFolder);
        assert_eq!(log.entries()[0].kind, ActivityKind::Shortcut);
    }

    #[test]
    fn long_operations_keep_a_count_but_cap_the_paths() {
        let names: Vec<String> = (0..50).map(|index| format!("f{index}.txt")).collect();
        let mut log = ActivityLog::new();
        log.record_undo_at(
            &UndoAction::Copy {
                from: PathBuf::from("C:\\a"),
                to: PathBuf::from("D:\\b"),
                names,
            },
            at(1),
        );
        let entry = &log.entries()[0];
        assert_eq!(entry.count, 50);
        assert_eq!(entry.paths.len(), MAX_PATHS);
    }

    #[test]
    fn the_log_stops_at_the_limit_and_keeps_the_newest() {
        let mut log = ActivityLog::new();
        for index in 0..MAX_ACTIVITY + 5 {
            log.record_undo_at(
                &UndoAction::CreateFolder {
                    parent: PathBuf::from("C:\\a"),
                    name: format!("d{index}"),
                },
                at(index as u64),
            );
        }
        assert_eq!(log.len(), MAX_ACTIVITY);
        assert_eq!(log.entries()[0].subject(), format!("d{}", MAX_ACTIVITY + 4));
        assert_eq!(log.entries()[MAX_ACTIVITY - 1].subject(), "d5", "最旧的被挤掉");
    }

    #[test]
    fn clearing_and_filtering_by_folder_work() {
        let mut log = ActivityLog::new();
        log.record_undo_at(
            &UndoAction::CreateFolder {
                parent: PathBuf::from("C:\\a"),
                name: "one".into(),
            },
            at(1),
        );
        log.record_undo_at(
            &UndoAction::CreateFolder {
                parent: PathBuf::from("C:\\b"),
                name: "two".into(),
            },
            at(2),
        );
        assert_eq!(log.count_under(Path::new("C:\\a")), 1);
        assert_eq!(log.count_under(Path::new("C:\\b")), 1);
        assert_eq!(log.count_under(Path::new("C:\\c")), 0);
        log.clear();
        assert!(log.is_empty());
    }

    #[test]
    fn relative_time_buckets_cover_the_edges() {
        assert_eq!(AgeBucket::from_elapsed(Duration::from_secs(0)), AgeBucket::JustNow);
        assert_eq!(AgeBucket::from_elapsed(Duration::from_secs(59)), AgeBucket::JustNow);
        assert_eq!(AgeBucket::from_elapsed(Duration::from_secs(60)), AgeBucket::Minutes(1));
        assert_eq!(AgeBucket::from_elapsed(Duration::from_secs(3_599)), AgeBucket::Minutes(59));
        assert_eq!(AgeBucket::from_elapsed(Duration::from_secs(3_600)), AgeBucket::Hours(1));
        assert_eq!(AgeBucket::from_elapsed(Duration::from_secs(86_400)), AgeBucket::Days(1));
        // 时钟回拨时不能让相对时间变成负数或 panic。
        assert_eq!(age_text(at(10), at(5)), AgeBucket::JustNow.text());
    }
}
