//! 图片工具异步读取系统命令状态，并把图片交给系统处理器。

use cabin_core::entry::{FileAttrs, FileTime};
use cabin_core::folder_kind::is_picture_name;
use cabin_shell_win::{PictureCapabilities, PictureRotation};

use super::*;

#[derive(PartialEq, Eq)]
struct PictureSelection {
    id: EntryId,
    attrs: FileAttrs,
    mtime: FileTime,
    size: u64,
}

#[derive(Default)]
pub(super) struct PictureCommands {
    selection: Option<PictureSelection>,
    pub(super) generation: u64,
    pub(super) capabilities: PictureCapabilities,
    load: Option<ComponentTask>,
    slideshow_available: Option<bool>,
    slideshow_check: Option<ComponentTask>,
    slideshow_launch: Option<ComponentTask>,
}

impl ExplorerView {
    fn pictures_ribbon_active(&self) -> bool {
        self.theme.tokens.command_area == CommandArea::Ribbon
            && self.effective_ribbon_tab() == RibbonTab::Pictures
    }

    fn picture_selection(&self) -> Option<PictureSelection> {
        if !self.pictures_ribbon_active() {
            return None;
        }
        let entry = self.core.single_selected()?;
        if entry.is_dir || entry.id.as_path().is_none() || !is_picture_name(&entry.name) {
            return None;
        }
        Some(PictureSelection {
            id: entry.id.clone(),
            attrs: entry.attrs,
            mtime: entry.mtime,
            size: entry.size,
        })
    }

    pub(super) fn sync_picture_commands(&mut self, context: &ComponentContext<Self>) {
        self.sync_picture_slideshow(context);
        let selection = self.picture_selection();
        let state = &mut self.picture_commands;
        if state.selection == selection
            && !state.load.as_ref().is_some_and(ComponentTask::is_rejected)
        {
            return;
        }

        // 选中项或属性变化后，旧 Shell 结果不能重新启用旧文件的按钮。
        if let Some(task) = state.load.take() {
            task.cancel();
        }
        state.generation = state.generation.wrapping_add(1);
        state.selection = selection;
        state.capabilities = PictureCapabilities::default();
        if let (Some(selection), Some(host)) = (&state.selection, self.shell.clone()) {
            let id = selection.id.clone();
            let generation = state.generation;
            state.load = Some(context.spawn_background(move |cancel| {
                let capabilities = if cancel.is_cancelled() {
                    PictureCapabilities::default()
                } else {
                    host.picture_capabilities(&id).unwrap_or_default()
                };
                Msg::PictureCapabilitiesLoaded { generation, capabilities }
            }));
        }
    }

    pub(super) fn accept_picture_capabilities(
        &mut self,
        generation: u64,
        capabilities: PictureCapabilities,
    ) {
        if self.picture_commands.generation == generation {
            self.picture_commands.load = None;
            self.picture_commands.capabilities = capabilities;
        }
    }

    pub(super) fn edit_picture(&mut self, generation: u64, context: &ComponentContext<Self>) {
        if self.picture_commands.capabilities.edit
            && self.picture_command_target(generation).is_some()
        {
            self.edit_selected(context);
        }
    }

    pub(super) fn rotate_picture(
        &mut self,
        generation: u64,
        direction: PictureRotation,
        context: &ComponentContext<Self>,
    ) {
        let capabilities = self.picture_commands.capabilities;
        let allowed = match direction {
            PictureRotation::Left => capabilities.rotate_left,
            PictureRotation::Right => capabilities.rotate_right,
        };
        if !allowed {
            return;
        }
        let (Some(id), Some(host)) = (self.picture_command_target(generation), self.shell.clone())
        else {
            return;
        };
        let location = self.core.active_location();
        context.spawn_background(move |_| Msg::PictureRotated {
            location,
            result: host.rotate_picture(&id, direction),
        });
    }

    fn picture_command_target(&self, generation: u64) -> Option<EntryId> {
        let state = &self.picture_commands;
        let selection = self.picture_selection()?;
        (state.generation == generation && state.selection.as_ref() == Some(&selection))
            .then_some(selection.id)
    }

    pub(super) fn picture_rotated(
        &mut self,
        location: Option<Arc<EntryId>>,
        result: Result<(), PortError>,
        context: &ComponentContext<Self>,
    ) {
        if self.core.active_location() != location {
            return;
        }
        self.notice = match result {
            Ok(()) => {
                self.reload(context);
                None
            }
            Err(error) => Some(tr_args(
                "旋转图片失败：{error}",
                &[("error", &error.to_string())],
            )),
        };
    }

    fn sync_picture_slideshow(&mut self, context: &ComponentContext<Self>) {
        if !self.pictures_ribbon_active() {
            return;
        }
        let state = &mut self.picture_commands;
        if state.slideshow_launch.as_ref().is_some_and(ComponentTask::is_rejected) {
            state.slideshow_launch = None;
        }
        let check_pending = state
            .slideshow_check
            .as_ref()
            .is_some_and(|task| !task.is_rejected());
        if state.slideshow_available.is_none() && !check_pending {
            if let Some(host) = self.shell.clone() {
                state.slideshow_check = Some(context.spawn_background(move |_| {
                    Msg::PictureSlideshowAvailable(host.picture_slideshow_available().unwrap_or(false))
                }));
            }
        }
    }

    pub(super) fn accept_picture_slideshow_available(&mut self, available: bool) {
        self.picture_commands.slideshow_check = None;
        self.picture_commands.slideshow_available = Some(available);
    }

    pub(in crate::explorer) fn picture_slideshow_enabled(&self) -> bool {
        self.picture_commands.slideshow_available == Some(true)
            && self.picture_commands.slideshow_launch.is_none()
            && self.core.can_start_picture_slideshow()
            && self
                .core
                .selection
                .primary()
                .and_then(|index| self.core.entry(index))
                .and_then(|entry| entry.id.as_path())
                .is_some_and(cabin_shell_win::is_local_file_path)
    }

    pub(super) fn play_picture_slideshow(&mut self, context: &ComponentContext<Self>) {
        if !self.pictures_ribbon_active() || !self.picture_slideshow_enabled() {
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        let items = self.core.picture_slideshow_targets();
        self.picture_commands.slideshow_launch = Some(context.spawn_background(move |_| {
            Msg::PictureSlideshowDone(host.play_picture_slideshow(items))
        }));
    }

    pub(super) fn picture_slideshow_done(&mut self, result: Result<(), PortError>) {
        self.picture_commands.slideshow_launch = None;
        self.notice = result.err().map(|error| {
            tr_args("播放幻灯片失败：{error}", &[("error", &error.to_string())])
        });
    }
}
