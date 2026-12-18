//! Win11 主页的 Shell 推荐快照。只在系统和用户选项允许时读取。
use super::*;
use cabin_core::ports::HomeRecommendation;

#[derive(Default)]
pub(super) struct HomeRecommendations {
    items: Vec<HomeRecommendation>,
    allowed: bool,
    foreground: bool,
    generation: u64,
    task: Option<ComponentTask>,
}

impl ExplorerView {
    fn recommendations_supported(&self) -> bool {
        self.theme.profile.family.is_win11() && self.theme.family().is_win11()
    }

    fn recommendations_allowed(&self) -> bool {
        self.recommendations_supported() && cabin_shell_win::explorer_shows_home_recommendations()
    }

    pub(super) fn recommended_items(&self) -> &[HomeRecommendation] {
        if self.recommendations_supported() && self.home_recommendations.allowed {
            &self.home_recommendations.items
        } else {
            &[]
        }
    }

    pub(super) fn refresh_home_recommendations(&mut self, context: &ComponentContext<Self>) {
        let allowed = self.recommendations_allowed();
        let state = &mut self.home_recommendations;
        state.allowed = allowed;
        if allowed && state.task.as_ref().is_some_and(|task| !task.is_rejected()) {
            return;
        }
        state.generation = state.generation.wrapping_add(1);
        if let Some(task) = state.task.take() {
            task.cancel();
        }
        if !allowed {
            state.items.clear();
            self.prune_nav_icons();
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let generation = state.generation;
        state.task = Some(context.spawn_background(move |_| Msg::HomeRecommendationsRead {
            generation,
            result: host.home_recommendations(),
        }));
    }

    pub(super) fn accept_home_recommendations(
        &mut self,
        generation: u64,
        result: PortResult<Vec<HomeRecommendation>>,
        context: &ComponentContext<Self>,
    ) {
        let allowed = self.recommendations_allowed();
        let state = &mut self.home_recommendations;
        if state.generation != generation {
            return;
        }
        state.task = None;
        state.allowed = allowed;
        state.items = match result {
            Ok(items) if allowed => items,
            Ok(_) => Vec::new(),
            Err(error) => {
                tracing::debug!(%error, "系统主页的推荐项目不可用");
                Vec::new()
            }
        };
        self.prune_nav_icons();
        self.load_home_file_type_icons(context);
    }

    pub(super) fn poll_home_recommendations(&mut self, context: &ComponentContext<Self>) {
        if !self.recommendations_supported() {
            return;
        }
        let in_home = self.is_home() && !self.core.is_searching();
        let foreground = in_home && self.hwnd != 0 && self.hwnd == cabin_shell_win::foreground_window();
        let state = &mut self.home_recommendations;
        let regained_foreground = foreground && !state.foreground;
        state.foreground = foreground;
        if in_home && (regained_foreground
            || state.allowed != cabin_shell_win::explorer_shows_home_recommendations()
            || state.task.as_ref().is_some_and(ComponentTask::is_rejected))
        {
            self.refresh_home_recommendations(context);
        }
    }

    pub(super) fn open_home_recommendation(&mut self, id: EntryId, context: &ComponentContext<Self>) {
        if !self.is_home() || self.core.is_searching() {
            return;
        }
        if !self.recommendations_allowed() {
            self.refresh_home_recommendations(context);
            return;
        }
        let Some(item) = self.recommended_items().iter().find(|item| item.id == id) else { return };
        if let Some(path) = item.path.as_deref().filter(|_| item.is_folder) {
            self.open_location(EntryId::from(path), context);
        } else {
            // 主页里的云项目可以没有本地路径，仍由系统解释原始 PIDL 的默认动作。
            self.spawn_open(id, context);
        }
    }
}
