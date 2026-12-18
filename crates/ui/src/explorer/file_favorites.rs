//! Win11 主页收藏夹的系统快照与写入确认。

use cabin_core::file_favorites::{FavoritePathMatch, find_path};
use cabin_core::ports::{FileFavoriteChange, FileFavorites};

use crate::menu::{MenuCommand, MenuRow};

use super::*;

#[derive(Default)]
pub(super) struct FileFavoriteState {
    snapshot: FileFavorites,
    generation: u64,
    read_task: Option<ComponentTask>,
    pending: Option<FavoriteChange>,
    foreground: bool,
}

struct FavoriteChange {
    path: PathBuf,
    favorite: bool,
    phase: FavoritePhase,
}

type FavoriteMenuResult = Rc<RefCell<Option<PortResult<ContextMenuOutcome>>>>;

enum FavoritePhase {
    Invoking(ComponentTask),
    SystemMenu(FavoriteMenuResult),
    Confirming { reads_left: u8 },
}

impl FileFavoriteState {
    fn membership(&self, path: &Path) -> Option<bool> {
        match find_path(path, self.snapshot.paths.iter().map(PathBuf::as_path)) {
            FavoritePathMatch::Exact(_) => Some(true),
            FavoritePathMatch::Missing => Some(false),
            FavoritePathMatch::Uncertain => None,
        }
    }
}

impl ExplorerView {
    pub(super) fn file_favorite_paths(&self) -> impl ExactSizeIterator<Item = &Path> {
        let paths = if self.theme.family().is_win11() && self.file_favorites.snapshot.available {
            self.file_favorites.snapshot.paths.as_slice()
        } else {
            &[]
        };
        paths.iter().map(PathBuf::as_path)
    }

    pub(super) fn file_favorite_icon_paths(&self) -> impl Iterator<Item = &Path> {
        // 收藏快照属于系统，缓存的类型图标可以跨观感切换复用。
        let snapshot = &self.file_favorites.snapshot;
        snapshot.paths.iter().filter(|_| snapshot.available).map(PathBuf::as_path)
    }

    pub(super) fn file_favorite_action(&self, path: &Path) -> Option<bool> {
        let state = &self.file_favorites;
        if !self.theme.family().is_win11()
            || !state.snapshot.available
            || state.pending.is_some()
            || !cabin_shell_win::is_local_file_path(path)
        {
            return None;
        }
        state.membership(path).map(|present| !present)
    }

    pub(super) fn file_favorite_menu_item(&self) -> Option<MenuRow> {
        let selection = &self.core.selection;
        if selection.len() != 1 {
            return None;
        }
        let entry = self.core.entry(selection.primary()?)?;
        if entry.is_dir {
            return None;
        }
        let path = entry.id.as_path()?;
        let favorite = self.file_favorite_action(path)?;
        let label = if favorite {
            "添加到收藏夹"
        } else {
            "从收藏夹中移除"
        };
        Some(
            MenuRow::item(
                label,
                MenuCommand::SetFileFavorite { path: path.to_path_buf(), favorite },
            )
            .glyph(self.theme.glyph(IconRef::FavoriteStar)),
        )
    }

    pub(super) fn refresh_file_favorites(&mut self, context: &ComponentContext<Self>) {
        // 此探测按实际系统门控，切换观感不会把 Win11 Shell 能力带到 Win10。
        if !self.theme.profile.family.is_win11() {
            return;
        }
        let state = &mut self.file_favorites;
        if state.read_task.as_ref().is_some_and(|task| !task.is_rejected()) {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        state.generation = state.generation.wrapping_add(1);
        let generation = state.generation;
        state.read_task = Some(context.spawn_background(move |_| Msg::FileFavoritesLoaded {
            generation,
            result: host.file_favorites(),
        }));
    }

    pub(super) fn accept_file_favorites(
        &mut self,
        generation: u64,
        result: PortResult<FileFavorites>,
        context: &ComponentContext<Self>,
    ) {
        let state = &mut self.file_favorites;
        if state.generation != generation {
            return;
        }
        state.read_task = None;
        let available = match result {
            Ok(snapshot) => {
                let available = snapshot.available;
                state.snapshot = snapshot;
                available
            }
            Err(error) => {
                tracing::warn!(%error, "读取系统文件收藏夹失败");
                false
            }
        };
        if let Some(FavoriteChange {
            path,
            favorite,
            phase: FavoritePhase::Confirming { .. },
        }) = &state.pending {
            // Shell 命令返回成功后，仍以真实收藏列表确认变更。
            if available && state.membership(path) == Some(*favorite) {
                let label = if *favorite {
                    tr("已添加到收藏夹")
                } else {
                    tr("已从收藏夹中移除")
                };
                self.notice = Some(label.to_string());
                state.pending = None;
            } else {
                self.retry_file_favorite_read();
            }
        }
        self.prune_nav_icons();
        self.load_home_file_type_icons(context);
    }

    pub(super) fn change_file_favorite(
        &mut self,
        path: PathBuf,
        favorite: bool,
        context: &ComponentContext<Self>,
    ) {
        if self.file_favorite_action(&path) != Some(favorite) {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        self.notice = None;
        let owner = self.hwnd;
        let target = path.clone();
        let write_task = context.spawn_background(move |_| {
            Msg::FileFavoriteChanged(host.set_file_favorite(owner, &target, favorite))
        });
        self.file_favorites.pending = Some(FavoriteChange {
            path,
            favorite,
            phase: FavoritePhase::Invoking(write_task),
        });
    }

    pub(super) fn accept_file_favorite_change(
        &mut self,
        result: PortResult<FileFavoriteChange>,
        context: &ComponentContext<Self>,
    ) {
        if !self.file_favorites.pending.as_ref().is_some_and(|change| {
            matches!(change.phase, FavoritePhase::Invoking(_))
        }) {
            return;
        }
        match result {
            Ok(FileFavoriteChange::Changed) => self.confirm_file_favorite_change(context),
            Ok(FileFavoriteChange::UseSystemMenu(item)) => {
                self.notice = Some(tr("请在系统菜单中选择「从收藏夹中移除」").to_string());
                // 窗口操作结束也保留一份结果，两秒轮询可兜底组件消息队列拒收。
                let outcome = FavoriteMenuResult::default();
                let result = outcome.clone();
                let queued = self.queue_context_menu(context, move |owner, position| {
                    let outcome = cabin_shell_win::file_favorite_menu(&item, owner, position);
                    *result.borrow_mut() = Some(outcome);
                    Msg::FileFavoriteMenuDone
                });
                if !queued {
                    self.file_favorites.pending = None;
                } else if let Some(change) = &mut self.file_favorites.pending {
                    change.phase = FavoritePhase::SystemMenu(outcome);
                }
            }
            Err(error) => {
                self.notice = Some(tr_args("更改文件收藏夹失败：{error}", &[("error", &error.to_string())]));
                self.file_favorites.pending = None;
                self.refresh_file_favorites(context);
            }
        }
    }

    pub(super) fn complete_file_favorite_menu(&mut self, context: &ComponentContext<Self>) {
        let Some(change) = &self.file_favorites.pending else { return };
        let FavoritePhase::SystemMenu(outcome) = &change.phase else { return };
        let Some(outcome) = outcome.borrow_mut().take() else { return };
        match outcome {
            Ok(ContextMenuOutcome::Invoked) => self.confirm_file_favorite_change(context),
            // 删除、改名等动作由普通文件菜单处理。此入口只跟踪收藏状态。
            result => {
                self.file_favorites.pending = None;
                self.notice = result
                    .err()
                    .map(|error| tr_args(
                        "打开收藏夹系统菜单失败：{error}",
                        &[("error", &error.to_string())],
                    ));
            }
        }
    }

    fn confirm_file_favorite_change(&mut self, context: &ComponentContext<Self>) {
        let state = &mut self.file_favorites;
        let Some(change) = &mut state.pending else { return };
        change.phase = FavoritePhase::Confirming { reads_left: 3 };
        // 前一次读取即使已经排队，也不能用来确认这次写入。
        if let Some(task) = state.read_task.take() {
            task.cancel();
        }
        self.refresh_file_favorites(context);
    }

    fn retry_file_favorite_read(&mut self) {
        if let Some(FavoriteChange {
            phase: FavoritePhase::Confirming { reads_left }, ..
        }) = &mut self.file_favorites.pending {
            *reads_left -= 1;
            if *reads_left == 0 {
                self.file_favorites.pending = None;
                self.notice = Some(tr("系统收藏夹尚未确认此次变更").to_string());
            }
        }
    }

    pub(super) fn poll_file_favorites(&mut self, context: &ComponentContext<Self>) {
        if !self.theme.profile.family.is_win11() {
            return;
        }
        self.complete_file_favorite_menu(context);
        let state = &mut self.file_favorites;
        let foreground = self.hwnd != 0 && self.hwnd == cabin_shell_win::foreground_window();
        let regained_foreground = foreground && !state.foreground;
        state.foreground = foreground;
        let phase = state.pending.as_ref().map(|change| &change.phase);
        let confirm = matches!(phase, Some(FavoritePhase::Confirming { .. }));
        if matches!(phase, Some(FavoritePhase::Invoking(task)) if task.is_rejected()) {
            // 消息没回来时只核对系统状态，避免重复执行原生命令。
            self.confirm_file_favorite_change(context);
            return;
        }
        let failed_read = state.read_task.as_ref().is_some_and(ComponentTask::is_rejected);
        if confirm && failed_read {
            self.retry_file_favorite_read();
        }
        if regained_foreground || failed_read || (confirm && self.file_favorites.read_task.is_none()) {
            self.refresh_file_favorites(context);
        }
    }
}
