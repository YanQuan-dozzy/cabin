//! Shell 文档预览的装载和视口同步。处理程序的 COM 操作留在 Shell STA。

use std::time::Duration;

use super::super::*;
use cabin_core::preview::DocumentFallback;
use cabin_shell_win::preview_window::PreviewWindow;

impl ExplorerView {
    pub(in crate::explorer) fn update_document_preview(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::PreviewShellBounds { generation, bounds } if self.preview.accepts(generation) => {
                self.preview.shell_bounds = bounds;
            }
            Msg::PreviewShellLoaded { generation, result } if self.preview.accepts(generation) => {
                let Some(slot) = self.preview.shell_slot.as_mut().filter(|slot| !slot.ready) else {
                    return;
                };
                self.preview.shell_deadline = None;
                match result {
                    Ok(()) => slot.ready = true,
                    Err(error) => self.fallback_shell_preview(error, context),
                }
            }
            Msg::PreviewShellFocus { generation } if self.preview.accepts(generation) => {
                if let Some(slot) = self.preview.shell_slot.as_ref().filter(|slot| slot.visible) {
                    slot.session.focus();
                }
            }
            Msg::PreviewPdfPage { generation, index } if self.preview.accepts(generation) => {
                self.load_pdf_page(index, context);
            }
            Msg::PreviewPdfLoaded { generation, index, result } if self.preview.accepts(generation) => {
                let PreviewContent::Pdf(pdf) = &mut self.preview.content else {
                    return;
                };
                if pdf.page != index {
                    return;
                }
                self.preview.task = None;
                match result {
                    Ok(image) => {
                        pdf.page_count = image.page_count;
                        pdf.image = Some(image);
                    }
                    Err(error) => {
                        tracing::debug!(%error, "无法渲染 PDF 页面");
                        // 只让本页显示占位文案，仍允许用户翻回可读的页面。
                        pdf.failed = true;
                    }
                }
            }
            _ => {}
        }
    }

    pub(in crate::explorer) fn sync_shell_preview(&mut self, context: &ComponentContext<Self>) {
        let PreviewContent::Shell { path, .. } = &self.preview.content else {
            return;
        };
        let covered = self.menu.is_some() || self.dialog.is_some() || self.backstage
            || self.address_editing && !self.address_suggestions.is_empty();
        let bounds = self.preview.shell_bounds.filter(|_| !covered);
        if let Some(slot) = self.preview.shell_slot.as_mut() {
            if let Some(bounds) = bounds.filter(|bounds| *bounds != slot.bounds) {
                if let Err(error) = move_preview_window(&slot.window, bounds) {
                    self.fallback_shell_preview(error, context);
                    return;
                }
                if (bounds.width, bounds.height) != (slot.bounds.width, slot.bounds.height) {
                    slot.session.resize(bounds.width, bounds.height);
                }
                slot.bounds = bounds;
            }
            let visible = bounds.is_some() && slot.ready;
            if slot.visible != visible {
                // HWND 在 XAML 视觉树外；应用菜单和对话框显示前必须让出这块区域。
                slot.window.set_visible(visible);
                slot.visible = visible;
            }
            return;
        }
        let Some(bounds) = bounds.filter(|_| self.hwnd != 0) else {
            return;
        };
        let slot = self.open_shell_preview(path.clone(), bounds, context);
        match slot {
            Ok(slot) => {
                self.preview.shell_slot = Some(slot);
                self.preview.shell_deadline = Some(context.set_timeout(
                    Duration::from_secs(18),
                    Msg::PreviewShellLoaded {
                        generation: self.preview.request_generation,
                        result: Err(PortError::Io(
                            tr("系统预览处理程序没有及时响应").to_string(),
                        )),
                    },
                ));
            }
            Err(error) => self.fallback_shell_preview(error, context),
        }
    }

    fn open_shell_preview(
        &self,
        path: PathBuf,
        bounds: NativeBounds,
        context: &ComponentContext<Self>,
    ) -> PortResult<PreviewShellSlot> {
        let shell = self
            .shell
            .as_ref()
            .ok_or(PortError::Unsupported(cabin_core::i18n::tr_key("系统预览")))?;
        let window = PreviewWindow::new(self.hwnd)?;
        move_preview_window(&window, bounds)?;
        let generation = self.preview.request_generation;
        let completion = context.completion();
        let session = shell.open_shell_preview(path, window.raw(), bounds.width, bounds.height,
            move |result| {
                let _ = completion.complete(Msg::PreviewShellLoaded { generation, result });
            },
        )?;
        Ok(PreviewShellSlot { session, window, bounds, ready: false, visible: false })
    }

    fn fallback_shell_preview(&mut self, error: PortError, context: &ComponentContext<Self>) {
        self.preview.clear_shell();
        let PreviewContent::Shell { path, fallback } = &self.preview.content else {
            return;
        };
        if *fallback != DocumentFallback::None {
            tracing::debug!(%error, "系统文档预览未加载，尝试内置预览");
        }
        let path = path.clone();
        match *fallback {
            DocumentFallback::Pdf => {
                self.preview.content = PreviewContent::Pdf(PreviewPdf {
                    path,
                    page: 0,
                    page_count: 0,
                    image: None,
                    failed: false,
                });
                self.load_pdf_page(0, context);
            }
            DocumentFallback::Office(kind) => {
                let generation = self.preview.request_generation;
                self.preview.content = PreviewContent::Loading;
                self.preview.task = Some(context.spawn_background(move |cancel| Msg::PreviewText {
                    generation,
                    result: cabin_shell_win::office_preview::read(&path, kind, || cancel.is_cancelled())
                        .map(|doc| (doc, None)),
                }));
            }
            DocumentFallback::Thumbnail => self.load_preview_image(EntryId::from(path.as_path()), context),
            DocumentFallback::None => self.preview.content = PreviewContent::failed(error),
        }
    }

    pub(in crate::explorer) fn load_pdf_page(&mut self, index: u32, context: &ComponentContext<Self>) {
        let tokens = self.theme.tokens;
        let pane_width = self.side_pane_width().max(tokens.preview_width);
        let PreviewContent::Pdf(pdf) = &mut self.preview.content else {
            return;
        };
        if index >= pdf.page_count.max(1) || pdf.page == index && pdf.image.is_some() {
            return;
        }
        if let Some(task) = self.preview.task.take() {
            task.cancel();
        }
        pdf.page = index;
        pdf.image = None;
        pdf.failed = false;
        let path = pdf.path.clone();
        // 生成两倍像素的位图，普通与高 DPI 窗口共用图像。
        let width = ((pane_width - 2.0 * tokens.preview_padding) * 2.0).round() as u32;
        let generation = self.preview.request_generation;
        self.preview.task = Some(context.spawn_background(move |cancel| Msg::PreviewPdfLoaded {
            generation,
            index,
            result: cabin_shell_win::pdf::render_page(&path, index, width, || cancel.is_cancelled()),
        }));
    }
}

fn move_preview_window(window: &PreviewWindow, bounds: NativeBounds) -> PortResult<()> {
    window.move_to(bounds.x, bounds.y, bounds.width, bounds.height)
}
