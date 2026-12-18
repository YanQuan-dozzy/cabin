//! Win10「音乐工具 / 视频工具」的命令状态与执行。
//!
//! 与图片工具同一套纪律：页签可见时才查询系统命令，选中项变化就作废旧结果，
//! 执行放到后台线程（Shell 的播放谓词可能等播放器起窗）。

use cabin_core::preview::MediaKind;
use cabin_shell_win::MediaCapabilities;

use super::*;

#[derive(Default)]
pub(super) struct MediaCommands {
    /// 查询能力时对应的选区；变化后旧回执不能重新启用按钮。
    selection: Vec<EntryId>,
    pub(super) generation: u64,
    pub(super) capabilities: MediaCapabilities,
    load: Option<ComponentTask>,
    running: Option<ComponentTask>,
}

impl ExplorerView {
    /// 当前停在哪一个媒体工具页签；不是这两个页签时返回 `None`。
    fn media_ribbon_kind(&self) -> Option<MediaKind> {
        if self.theme.tokens.command_area != CommandArea::Ribbon {
            return None;
        }
        match self.effective_ribbon_tab() {
            RibbonTab::MusicTools => Some(MediaKind::Audio),
            RibbonTab::VideoTools => Some(MediaKind::Video),
            _ => None,
        }
    }

    pub(super) fn sync_media_commands(&mut self, context: &ComponentContext<Self>) {
        let items = match self.media_ribbon_kind() {
            Some(_) => self.core.selected_ids(),
            None => Vec::new(),
        };
        let state = &mut self.media_commands;
        if state.running.as_ref().is_some_and(ComponentTask::is_rejected) {
            state.running = None;
            self.notice = Some(tr("未收到系统播放结果").to_string());
        }
        if state.selection == items && !state.load.as_ref().is_some_and(ComponentTask::is_rejected) {
            return;
        }

        if let Some(task) = state.load.take() {
            task.cancel();
        }
        state.generation = state.generation.wrapping_add(1);
        state.selection = items;
        state.capabilities = MediaCapabilities::default();
        if let (Some(first), Some(host)) = (state.selection.first(), self.shell.clone()) {
            let id = first.clone();
            let generation = state.generation;
            state.load = Some(context.spawn_background(move |cancel| {
                let capabilities = if cancel.is_cancelled() {
                    MediaCapabilities::default()
                } else {
                    host.media_capabilities(&id).unwrap_or_default()
                };
                Msg::MediaCapabilitiesLoaded {
                    generation,
                    capabilities,
                }
            }));
        }
    }

    pub(super) fn accept_media_capabilities(
        &mut self,
        generation: u64,
        capabilities: MediaCapabilities,
    ) {
        if self.media_commands.generation == generation {
            self.media_commands.load = None;
            self.media_commands.capabilities = capabilities;
        }
    }

    /// 「添加到播放列表」按系统注册的 `enqueue` 谓词启用。
    pub(in crate::explorer) fn enqueue_media_enabled(&self) -> bool {
        self.media_commands.capabilities.enqueue && self.media_commands.running.is_none()
    }

    pub(super) fn play_media(&mut self, all: bool, context: &ComponentContext<Self>) {
        let Some(kind) = self.media_ribbon_kind() else {
            return;
        };
        let items = if all {
            self.core.media_play_targets(kind)
        } else {
            self.core.selected_ids()
        };
        if items.is_empty() {
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法播放").to_string());
            return;
        };
        self.notice = None;
        self.media_commands.running =
            Some(context.spawn_background(move |_| Msg::MediaPlayDone(host.play_media(items))));
    }

    pub(super) fn enqueue_media(&mut self, context: &ComponentContext<Self>) {
        if !self.enqueue_media_enabled() {
            return;
        }
        let items = self.core.selected_ids();
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法加入播放列表").to_string());
            return;
        };
        self.notice = None;
        self.media_commands.running =
            Some(context.spawn_background(move |_| Msg::MediaEnqueueDone(host.enqueue_media(items))));
    }

    pub(super) fn media_play_done(&mut self, result: PortResult<()>) {
        self.media_commands.running = None;
        self.notice = result.err().map(|error| {
            tr_args("播放失败：{error}", &[("error", &error.to_string())])
        });
    }

    pub(super) fn media_enqueue_done(&mut self, result: PortResult<()>) {
        self.media_commands.running = None;
        self.notice = result
            .err()
            .map(|error| tr_args(
                "添加到播放列表失败：{error}",
                &[("error", &error.to_string())],
            ));
    }
}
