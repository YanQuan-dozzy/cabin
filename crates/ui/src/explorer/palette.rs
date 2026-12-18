//! 命令面板（B1）：浮层、键盘导航与执行。
//!
//! 命令源只有一处：`QatCommand::all()`。显示名与可用性都取自 `qat_item`，
//! 执行也走同一个 `Msg`，因此面板不会和功能区 / 命令栏 / 右键菜单各自演化。
//!
//! 匹配与最近使用排序在 `cabin_core::palette`（纯函数，可单测）；这里只做映射和渲染。

use super::*;
use cabin_core::palette::{self, PaletteItem};

/// 面板状态。关闭时整体置空，聚焦重试的定时器也随之取消。
pub(in crate::explorer) struct PaletteState {
    pub draft: String,
    /// 当前高亮的结果下标（指回 `palette_view_model` 的 hits）。
    pub selected: usize,
    /// 渲染提交后申请焦点；失败就再排一次。
    pub focus_timer: Option<ComponentTimer>,
}

/// 一条命令的显示信息。`label` 是 `qat_item` 里已经翻译并去掉省略号的文案。
struct PaletteEntry {
    command: QatCommand,
    label: String,
    enabled: bool,
}

impl ExplorerView {
    pub(in crate::explorer) fn update_palette(
        &mut self,
        message: Msg,
        context: &ComponentContext<Self>,
    ) {
        match message {
            Msg::PaletteOpen => {
                // 面板是模态浮层：菜单开着时先收掉，避免两张弹层抢键盘。
                self.menu = None;
                self.palette = Some(PaletteState {
                    draft: String::new(),
                    selected: 0,
                    focus_timer: None,
                });
                self.focus_palette_editor(0, context);
            }
            Msg::PaletteClose => self.palette = None,
            Msg::PaletteDraft(text) => {
                let Some(state) = &mut self.palette else {
                    return;
                };
                // 受控输入框会把程序写回的值再发一次，不能因此重置高亮。
                if state.draft == text {
                    return;
                }
                state.draft = text;
                state.selected = 0;
            }
            Msg::PaletteKey { key, backwards } => self.palette_key(key, backwards, context),
            Msg::PaletteHover(index) => {
                if let Some(state) = &mut self.palette {
                    state.selected = index;
                }
            }
            Msg::PalettePick(index) => {
                let Some(state) = &mut self.palette else {
                    return;
                };
                state.selected = index;
                self.palette_execute(index, context);
            }
            Msg::FocusPaletteEditor { attempt } => self.focus_palette_editor(attempt, context),
            _ => debug_assert!(false, "update_palette 收到不属于本域的消息"),
        }
    }

    fn palette_key(
        &mut self,
        key: VirtualKey,
        backwards: bool,
        context: &ComponentContext<Self>,
    ) {
        if key == VirtualKey::ESCAPE {
            self.palette = None;
            return;
        }
        let count = self.palette_view_model().1.len();
        let mut execute = None;
        {
            let Some(state) = &mut self.palette else {
                return;
            };
            match key {
                VirtualKey::UP => state.selected = state.selected.saturating_sub(1),
                VirtualKey::DOWN if count > 0 => {
                    state.selected = (state.selected + 1).min(count - 1);
                }
                // Tab 也留在面板里循环：焦点始终在输入框，不跑到背后的列表上。
                VirtualKey::TAB if count > 0 => {
                    state.selected = if backwards {
                        (state.selected + count - 1) % count
                    } else {
                        (state.selected + 1) % count
                    };
                }
                VirtualKey::ENTER => execute = Some(state.selected),
                _ => {}
            }
        }
        if let Some(index) = execute {
            self.palette_execute(index, context);
        }
    }

    /// 执行一条命令。不可用的命令只保留在面板里（原因已经写在行上）。
    fn palette_execute(&mut self, index: usize, context: &ComponentContext<Self>) {
        let (entries, hits) = self.palette_view_model();
        let Some(hit) = hits.get(index) else {
            return;
        };
        let entry = &entries[hit.index];
        let command = entry.command;
        if !entry.enabled {
            return;
        }
        let key = command.key().into_owned();
        self.palette_recent.record(&key);
        save_palette_recent(&self.palette_recent);
        self.palette = None;
        // 与功能区 / 命令栏同一条消息，但必须异步派发：在 `update_palette` 里
        // 直接调 `self.update(..)` 会跑一遍完整收尾，外层 `update` 返回后再跑一遍
        // （`QatInvoke` 走键盘 / F 区入口只跑一遍，两条入口应当一致）。
        let _ = context.sender().send(Msg::QatInvoke(command));
    }

    fn focus_palette_editor(&mut self, attempt: u8, context: &ComponentContext<Self>) {
        const MAX_ATTEMPTS: u8 = 10;
        if self.palette_editor.request_focus() {
            if let Some(state) = &mut self.palette {
                state.focus_timer = None;
            }
        } else if attempt < MAX_ATTEMPTS {
            if let Some(state) = &mut self.palette {
                state.focus_timer = Some(context.set_timeout(
                    std::time::Duration::from_millis(10),
                    Msg::FocusPaletteEditor {
                        attempt: attempt + 1,
                    },
                ));
            }
        } else {
            // 拿不到焦点不是错误：用户点一下输入框即可。
            tracing::debug!("命令面板未能在重试上限内获得焦点");
            if let Some(state) = &mut self.palette {
                state.focus_timer = None;
            }
        }
    }

    /// 命令表 + 排序后的命中。渲染与键盘导航共用，保证两边看到的是同一份结果。
    fn palette_view_model(&self) -> (Vec<PaletteEntry>, Vec<palette::PaletteHit>) {
        let entries: Vec<PaletteEntry> = QatCommand::all()
            .into_iter()
            .map(|command| {
                let item = self.qat_item(command);
                PaletteEntry {
                    command,
                    label: item.label,
                    enabled: item.enabled,
                }
            })
            .collect();
        let keys: Vec<String> = entries
            .iter()
            .map(|entry| entry.command.key().into_owned())
            .collect();
        let items: Vec<PaletteItem<'_>> = entries
            .iter()
            .zip(keys.iter())
            .map(|(entry, key)| PaletteItem {
                key: key.as_str(),
                label: entry.label.as_str(),
            })
            .collect();
        let draft = self
            .palette
            .as_ref()
            .map(|state| state.draft.as_str())
            .unwrap_or_default();
        let mut hits = palette::rank(draft, &items, self.palette_recent.keys());
        hits.truncate(self.theme.tokens.palette_max_rows);
        (entries, hits)
    }

    /// 不可用命令的原因。判可用性仍以 `qat_item().enabled` 为准，这里只负责解释。
    fn palette_disabled_reason(&self, command: QatCommand) -> &'static str {
        use QatCommand::*;
        let context = self.core.command_context();
        let no_selection = context.selection_len == 0;
        match command {
            Undo => tr("没有可撤销的操作"),
            Redo => tr("没有可重做的操作"),
            NewFolder => tr("当前位置不可写"),
            Paste | PasteShortcut => {
                if context.clipboard_has_files {
                    tr("当前位置不可写")
                } else {
                    tr("剪贴板里没有文件")
                }
            }
            Cut | Delete | Compress => {
                if no_selection {
                    tr("需要先选择项目")
                } else {
                    tr("当前位置不可写")
                }
            }
            Rename => {
                if context.selection_len != 1 {
                    tr("重命名需要选中一个项目")
                } else {
                    tr("当前位置不可写")
                }
            }
            Open | Edit | Copy | CopyPath | Properties | Share | MoveTo | CopyTo | HideSelected => {
                tr("需要先选择项目")
            }
            SelectNone | InvertSelection => tr("没有可操作的选择"),
            BatchRename => tr("当前选择不支持批量重命名"),
            Pin => tr("当前位置不能固定到快速访问"),
            Email | Fax => tr("没有可发送的项目"),
            BurnDisc => tr("没有可刻录的项目"),
            Print => tr("没有可打印的项目"),
            ShareWith | RemoveAccess | AdvancedSecurity => tr("没有可共享的项目"),
            CreateFolderWithSelection => tr("用所选项目新建文件夹需要选中当前目录里的项目"),
            FlattenFolder => tr("展平文件夹需要选中一个本地文件夹"),
            CalculateFolderSize => tr("需要选中本地文件夹"),
            FormatDrive => tr("请选择一个可格式化的驱动器"),
            OpenInVSCode => {
                if self.current_path().is_some() {
                    tr("未检测到 Visual Studio Code")
                } else {
                    tr("当前位置没有文件路径")
                }
            }
            PinToStart | UnpinFromStart => {
                tr("固定到「开始」菜单需要选中本地文件夹、程序或快捷方式")
            }
            _ => tr("当前状态下不可用"),
        }
    }

    /// 命令面板浮层。面板打开时盖住菜单、进度卡片与标题栏。
    pub(in crate::explorer) fn palette_overlay(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let Some(state) = &self.palette else {
            return Border::new().into();
        };
        let (entries, hits) = self.palette_view_model();
        let width = tokens
            .palette_width
            .min((self.viewport_width - tokens.menu_anchor_margin * 2.0).max(tokens.menu_min_width));

        let on_text = context
            .sender()
            .callback(|text: Rc<str>| Msg::PaletteDraft(text.to_string()));
        let editor: View = TextBox::new()
            .text(&state.draft)
            .placeholder_text(tr("搜索命令"))
            .automation_name(tr("搜索命令"))
            .accepts_return(false)
            .height(tokens.rename_edit_height)
            .resource_overrides(cabin_ui_kit::text_box_overrides(&tokens))
            .element_ref(&self.palette_editor)
            .on_text_changed(on_text)
            .into();

        let transparent = color(cabin_ui_kit::Rgba::argb(0, 0, 0, 0));
        let mut rows: Vec<View> = Vec::with_capacity(hits.len());
        for (index, hit) in hits.iter().enumerate() {
            let entry = &entries[hit.index];
            let selected = index == state.selected;
            let text_color = if entry.enabled {
                tokens.palette.text_primary
            } else {
                tokens.palette.text_disabled
            };
            let reason = (!entry.enabled).then(|| self.palette_disabled_reason(entry.command));
            let label: View = TextBlock::new()
                .text(entry.label.as_str())
                .font_size(tokens.menu_font_size)
                .foreground(color(text_color))
                .text_trimming(TextTrimming::CharacterEllipsis)
                .max_lines(1)
                .vertical_alignment(VerticalAlignment::Center)
                .into();
            let content: View = match reason {
                Some(reason) => StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(tokens.icon_gap)
                    .children((
                        label,
                        TextBlock::new()
                            .text(reason)
                            .font_size(tokens.font_size_secondary)
                            .foreground(color(tokens.palette.text_secondary))
                            .vertical_alignment(VerticalAlignment::Center),
                    ))
                    .into(),
                None => label,
            };
            let enter = context.callback(move |_: PointerEventInfo| Msg::PaletteHover(index));
            let pick = context.callback(move |_: PointerEventInfo| Msg::PalettePick(index));
            rows.push(
                Border::new()
                    .height(tokens.menu_item_height)
                    .automation_name(entry.label.as_str())
                    .automation_help_text(reason.unwrap_or_default())
                    .corner_radius(tokens.menu_item_corner_radius)
                    .padding(Thickness::new(
                        tokens.menu_item_padding,
                        0.0,
                        tokens.menu_item_padding,
                        0.0,
                    ))
                    .background(if selected {
                        color(tokens.palette.menu_hover)
                    } else {
                        transparent
                    })
                    .on_pointer_entered(enter)
                    .on_pointer_released(pick)
                    .content(content)
                    .into(),
            );
        }
        let results: View = if rows.is_empty() {
            Border::new()
                .height(tokens.menu_item_height)
                .padding(Thickness::new(
                    tokens.menu_item_padding,
                    0.0,
                    tokens.menu_item_padding,
                    0.0,
                ))
                .content(
                    TextBlock::new()
                        .text(tr("没有匹配的命令"))
                        .font_size(tokens.menu_font_size)
                        .foreground(color(tokens.palette.text_secondary))
                        .vertical_alignment(VerticalAlignment::Center),
                )
                .into()
        } else {
            StackPanel::new()
                .orientation(Orientation::Vertical)
                .children(rows)
                .into()
        };
        let hint: View = TextBlock::new()
            .text(tr("在命令面板中搜索命令；↑ / ↓ 选择，Enter 执行，Esc 关闭"))
            .font_size(tokens.font_size_secondary)
            .foreground(color(tokens.palette.text_secondary))
            .text_wrapping(TextWrapping::Wrap)
            .into();

        // 面板自己也接一遍导航键：焦点在输入框里时根节点会先处理，
        // 这里兜住「焦点被其它控件拿走」的意外路径，保证键盘不会漏到背后的列表。
        let keys = context.sender();
        let on_key = RoutedCallback::new(move |info: KeyEventInfo| match info.key {
            VirtualKey::ESCAPE | VirtualKey::UP | VirtualKey::DOWN | VirtualKey::ENTER | VirtualKey::TAB => {
                let _ = keys.send(Msg::PaletteKey {
                    key: info.key,
                    backwards: info.modifiers.contains(InputModifiers::SHIFT),
                });
                true
            }
            _ => false,
        });

        let panel: View = Border::new()
            .width(width)
            .automation_name(tr("命令面板"))
            .corner_radius(tokens.menu_corner_radius)
            .background(color(tokens.palette.menu_background))
            .border_brush(color(tokens.palette.menu_border))
            .border_thickness(Thickness::uniform(tokens.hairline_width))
            .padding(Thickness::uniform(tokens.menu_padding))
            .on_preview_key_down(on_key)
            .content(
                StackPanel::new()
                    .orientation(Orientation::Vertical)
                    .spacing(tokens.menu_padding)
                    .children((editor, results, hint)),
            )
            .into();

        let scrim = Border::new()
            .background(transparent)
            .on_pointer_pressed(context.callback(|_: PointerEventInfo| Msg::PaletteClose));
        let anchored = Border::new()
            .horizontal_alignment(HorizontalAlignment::Center)
            .vertical_alignment(VerticalAlignment::Top)
            .margin(Thickness::new(0.0, tokens.palette_top, 0.0, 0.0))
            .content(panel);
        Grid::new().children((scrim, anchored)).into()
    }
}
