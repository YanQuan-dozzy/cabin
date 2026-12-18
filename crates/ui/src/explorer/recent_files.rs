//! 主页（Win10 称「快速访问」）的最近文件快照。
use std::cmp::Reverse;
use std::sync::OnceLock;
use std::time::SystemTime;

use cabin_core::ports::{SystemRecentFile, SystemRecentFiles};
use cabin_core::recent::{RecentPlaces, MAX_RECENT_FILES};

use super::*;

const HIDDEN_LIMIT: usize = 256;
const HIDDEN_FILE: &str = "recent-files-hidden.txt";
static HISTORY: OnceLock<Mutex<RecentHistory>> = OnceLock::new();

struct RecentHistory {
    cabin: RecentPlaces,
    hidden: RecentPlaces,
    revision: u64,
}

fn recent_history(initial: &RecentPlaces) -> std::sync::MutexGuard<'static, RecentHistory> {
    HISTORY
        .get_or_init(|| {
            let mut hidden = RecentPlaces::with_limit(HIDDEN_LIMIT);
            if let Some(text) =
                config_file(HIDDEN_FILE).and_then(|path| std::fs::read_to_string(path).ok())
            {
                for path in text
                    .lines()
                    .filter_map(|line| line.strip_prefix("hidden="))
                    .filter_map(RecentPlaces::parse_line)
                {
                    hidden.insert_parsed(path);
                }
            }
            Mutex::new(RecentHistory {
                cabin: initial.clone(),
                hidden,
                revision: 0,
            })
        })
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[derive(Debug, PartialEq, Eq)]
struct RecentRow {
    path: PathBuf,
    from_cabin: bool,
    /// 系统记录的访问时间；本地旧配置没有时间时留空。
    used: Option<SystemTime>,
}

#[derive(Default)]
pub(super) struct RecentFiles {
    show_recent: bool,
    system: Vec<SystemRecentFile>,
    visible: Vec<RecentRow>,
    generation: u64,
    history_revision: u64,
    foreground: bool,
    task: Option<ComponentTask>,
}

fn merge_recent_files(
    cabin: &RecentPlaces,
    system: &[SystemRecentFile],
    hidden: &RecentPlaces,
) -> Vec<RecentRow> {
    let mut rows: Vec<RecentRow> = Vec::new();
    let mut by_path = HashMap::new();
    // 旧配置没有时间，仍保留它记录的相对访问顺序。
    for (path, from_cabin, used) in cabin
        .list()
        .iter()
        .map(|text| (Path::new(text), true, cabin.last_used(text)))
        .chain(
            system
                .iter()
                .map(|item| (item.path.as_path(), false, Some(item.used))),
        )
    {
        let key = file_path_key(path);
        if hidden.list().contains(&key) {
            continue;
        }
        let index = *by_path.entry(key).or_insert(rows.len());
        if let Some(row) = rows.get_mut(index) {
            row.used = std::cmp::max(row.used, used);
        } else {
            rows.push(RecentRow {
                path: path.to_path_buf(),
                from_cabin,
                used,
            });
        }
    }
    rows.sort_by_key(|row| Reverse(row.used));
    rows.into_iter().take(MAX_RECENT_FILES).collect()
}

impl ExplorerView {
    pub(super) fn cabin_recent_history(&self) -> RecentPlaces {
        recent_history(&self.core.settings.recent_files)
            .cabin
            .clone()
    }

    pub(super) fn recent_file_paths(&self) -> impl ExactSizeIterator<Item = &Path> {
        self.recent_files
            .visible
            .iter()
            .map(|row| row.path.as_path())
    }

    /// 系统设置是否允许显示最近文件（关闭时主页只显示提示）。
    pub(super) fn recent_files_visible(&self) -> bool {
        self.recent_files.show_recent
    }

    /// 主页「最近使用的文件」表格：路径 + 访问时间（没有时间时留空）。
    pub(super) fn recent_file_rows(
        &self,
    ) -> impl ExactSizeIterator<Item = (&Path, Option<SystemTime>)> {
        self.recent_files
            .visible
            .iter()
            .map(|row| (row.path.as_path(), row.used))
    }

    pub(super) fn recent_icon_paths(&self) -> impl Iterator<Item = &Path> {
        // 读取系统记录时可能还有离线的目标，图标查询不会为了这些导入项访问目标。
        self.recent_files
            .visible
            .iter()
            .filter(|row| row.from_cabin)
            .map(|row| row.path.as_path())
    }

    pub(super) fn is_visible_recent_file(&self, path: &Path) -> bool {
        let key = file_path_key(path);
        self.recent_file_paths()
            .any(|candidate| file_path_key(candidate) == key)
    }

    pub(super) fn refresh_recent_files(&mut self, context: &ComponentContext<Self>) {
        self.recent_files.generation = self.recent_files.generation.wrapping_add(1);
        if let Some(task) = self.recent_files.task.take() {
            task.cancel();
        }
        self.recent_files.show_recent = cabin_shell_win::explorer_shows_recent_files();
        if !self.recent_files.show_recent {
            self.recent_files.system.clear();
        }
        self.rebuild_recent_files(context);

        if self.recent_files.show_recent {
            if let Some(host) = self.shell.clone() {
                let generation = self.recent_files.generation;
                self.recent_files.task =
                    Some(
                        context.spawn_background(move |_| Msg::SystemRecentFilesLoaded {
                            generation,
                            result: host.recent_files(),
                        }),
                    );
            }
        }
    }

    pub(super) fn accept_recent_files(
        &mut self,
        generation: u64,
        result: PortResult<SystemRecentFiles>,
        context: &ComponentContext<Self>,
    ) {
        if self.recent_files.generation != generation {
            return;
        }
        self.recent_files.task = None;
        let allowed = cabin_shell_win::explorer_shows_recent_files();
        match result {
            Ok(snapshot) => {
                // 任务排队或返回时系统设置可能已经变更。
                self.recent_files.show_recent = allowed && snapshot.show_recent;
                self.recent_files.system = if self.recent_files.show_recent {
                    snapshot.files
                } else {
                    Vec::new()
                };
            }
            Err(error) => {
                tracing::warn!(%error, "读取系统最近文件失败");
                self.recent_files.show_recent = allowed;
                self.recent_files.system.clear();
            }
        }
        self.rebuild_recent_files(context);
    }

    pub(super) fn poll_recent_files(&mut self, context: &ComponentContext<Self>) {
        let foreground = self.hwnd != 0 && self.hwnd == cabin_shell_win::foreground_window();
        let regained_foreground = foreground && !self.recent_files.foreground;
        self.recent_files.foreground = foreground;
        if regained_foreground
            || self.recent_files.show_recent != cabin_shell_win::explorer_shows_recent_files()
            || self
                .recent_files
                .task
                .as_ref()
                .is_some_and(ComponentTask::is_rejected)
        {
            self.refresh_recent_files(context);
        } else if recent_history(&self.core.settings.recent_files).revision
            != self.recent_files.history_revision
        {
            self.rebuild_recent_files(context);
        }
    }

    pub(super) fn record_recent_file(
        &mut self,
        path: &Path,
        used: SystemTime,
        context: &ComponentContext<Self>,
    ) {
        let allowed = cabin_shell_win::explorer_shows_recent_files();
        if allowed != self.recent_files.show_recent {
            self.refresh_recent_files(context);
        }
        if !allowed {
            return;
        }
        let Some(text) = path.to_str() else { return };
        let changed = {
            // 多窗口都可能写设置。最近文件共用记录，避免后保存的窗口覆盖较新的打开历史。
            let mut history = recent_history(&self.core.settings.recent_files);
            let changed = !history.hidden.list().contains(&file_path_key(path))
                && history.cabin.visit_at(text, used);
            if changed {
                history.revision = history.revision.wrapping_add(1);
            }
            changed
        };
        if changed {
            self.persist_settings();
            self.rebuild_recent_files(context);
        }
    }

    pub(super) fn remove_recent_file(&mut self, path: &Path, context: &ComponentContext<Self>) {
        let key = file_path_key(path);
        let removed_local = {
            // 各窗口共用屏蔽记录，避免一个窗口刷新后又显示另一个刚移除的文件。
            let mut history = recent_history(&self.core.settings.recent_files);
            let hidden_changed = history.hidden.visit(&key);
            if hidden_changed {
                if let Some(config) = config_file(HIDDEN_FILE) {
                    if let Err(error) = config::write_atomic(
                        &config,
                        history.hidden.encode_with_key("hidden").as_bytes(),
                    ) {
                        tracing::warn!(%error, "无法保存最近文件移除记录");
                    }
                }
            }
            let local_matches: Vec<_> = history
                .cabin
                .list()
                .iter()
                .filter(|text| file_path_key(Path::new(text)) == key)
                .cloned()
                .collect();
            for text in &local_matches {
                let _ = history.cabin.remove(text);
            }
            let removed_local = !local_matches.is_empty();
            if hidden_changed || removed_local {
                history.revision = history.revision.wrapping_add(1);
            }
            removed_local
        };
        if removed_local {
            self.persist_settings();
        }
        self.rebuild_recent_files(context);
    }

    fn rebuild_recent_files(&mut self, context: &ComponentContext<Self>) {
        let (visible, revision) = {
            let history = recent_history(&self.core.settings.recent_files);
            let visible = if self.recent_files.show_recent {
                merge_recent_files(&history.cabin, &self.recent_files.system, &history.hidden)
            } else {
                Vec::new()
            };
            (visible, history.revision)
        };
        self.recent_files.history_revision = revision;
        if self.recent_files.visible != visible {
            self.recent_files.visible = visible;
            self.prune_nav_icons();
            self.load_recent_icons(context);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn merges_chronologically_without_copying_system_history_into_cabin() {
        let mut cabin = RecentPlaces::new();
        cabin.visit(r"C:\old.txt");
        cabin.visit_at(r"C:\local.txt", UNIX_EPOCH + Duration::from_secs(1));
        let system = [
            SystemRecentFile {
                path: PathBuf::from(r"\\?\c:\LOCAL.TXT"),
                used: UNIX_EPOCH + Duration::from_secs(3),
            },
            SystemRecentFile {
                path: PathBuf::from(r"C:\system.txt"),
                used: UNIX_EPOCH + Duration::from_secs(2),
            },
        ];
        let rows = merge_recent_files(&cabin, &system, &RecentPlaces::new());
        assert_eq!(
            rows.iter()
                .map(|row| row.path.as_path())
                .collect::<Vec<_>>(),
            [
                Path::new(r"C:\local.txt"),
                Path::new(r"C:\system.txt"),
                Path::new(r"C:\old.txt")
            ]
        );
        assert!(!rows[1].from_cabin);
        assert_eq!(cabin.len(), 2);
    }

    #[test]
    fn a_hidden_file_is_filtered_from_both_sources_before_the_list_limit() {
        let mut cabin = RecentPlaces::new();
        cabin.visit(r"C:\private.txt");
        let mut hidden = RecentPlaces::with_limit(HIDDEN_LIMIT);
        hidden.visit(&file_path_key(Path::new(r"C:\private.txt")));
        let mut system = vec![SystemRecentFile {
            path: PathBuf::from(r"\\?\c:\PRIVATE.TXT"),
            used: SystemTime::now(),
        }];
        system.extend((0..MAX_RECENT_FILES + 2).map(|index| SystemRecentFile {
            path: PathBuf::from(format!(r"C:\visible-{index}.txt")),
            used: UNIX_EPOCH,
        }));
        let rows = merge_recent_files(&cabin, &system, &hidden);
        assert_eq!(rows.len(), MAX_RECENT_FILES);
        assert!(rows
            .iter()
            .all(|row| !file_path_key(&row.path).contains("private")));
    }
}
