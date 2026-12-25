use super::*;

impl ExplorerView {
    pub(in crate::explorer) fn begin_new_folder(&mut self) {
        if !self.core.command_state(CommandId::NewFolder).enabled {
            return;
        }
        // 默认名要避让已有项：`新建文件夹` 被占了就用 `新建文件夹 (2)`。
        let draft = naming::unique_new_name("新建文件夹", "", |candidate| self.core.has_name(candidate));
        self.dialog = Some(DialogState {
            kind: DialogKind::NewFolder,
            draft,
        });
    }

    /// 用所选项目新建文件夹：弹一个输入框改名字，确认后建目录并把选中项移进去。
    pub(in crate::explorer) fn begin_new_folder_with_selection(&mut self) {
        if !self.create_folder_with_selection_enabled() {
            self.notice = Some(tr("用所选项目新建文件夹需要选中当前目录里的项目").to_string());
            return;
        }
        let Some(parent) = self.current_path() else {
            return;
        };
        let items = self.core.selected_ids();
        if items.is_empty() {
            return;
        }
        let draft = naming::unique_new_name("新建文件夹", "", |candidate| self.core.has_name(candidate));
        self.dialog = Some(DialogState {
            kind: DialogKind::NewFolderWithSelection { parent, items },
            draft,
        });
    }

    /// 打开「新建 → 快捷方式」的目标路径输入框。
    pub(in crate::explorer) fn new_shortcut(&mut self) {
        let Some(parent) = self
            .current_path()
            .filter(|_| self.core.command_state(CommandId::NewFolder).enabled)
        else {
            self.notice = Some(tr("当前位置不能创建快捷方式").to_string());
            return;
        };
        self.dialog = Some(DialogState {
            kind: DialogKind::NewShortcut {
                parent,
                tab: self.core.tabs.active_id(),
            },
            draft: String::new(),
        });
    }

    pub(in crate::explorer) fn begin_rename(&mut self, context: &ComponentContext<Self>) {
        if self.batch_rename_running {
            return;
        }
        if self.is_this_pc() {
            let Some(drive) = self
                .selected_this_pc_drive()
                .filter(|drive| drive.can_rename_volume())
            else {
                return;
            };
            match cabin_fs_win::VolumeLabelTarget::from_drive(drive) {
                Ok(target) => {
                    self.dialog = Some(DialogState {
                        kind: DialogKind::RenameVolume {
                            target,
                            drive: drive.path.display().to_string(),
                        },
                        draft: drive.label.clone(),
                    });
                }
                Err(error) => self.notice = Some(tr_args("无法读取驱动器：{error}", &[("error", &error.to_string())])),
            }
            return;
        }
        if self.core.selection.len() > 1 {
            self.begin_batch_rename(context);
            return;
        }
        if !self.core.command_state(CommandId::Rename).enabled {
            return;
        }
        let Some(entry) = self.core.single_selected() else {
            return;
        };
        let (item, name) = (entry.id.clone(), entry.name().to_string());
        // 编辑框里放的是完整名，所以「列表画的是不是主干」只能按显示名比出来：
        // 两者长度不同就说明扩展名被藏起来了，进编辑态只选主干（对齐原生的手感）。
        let shown = display_name(entry, self.show_listing_extensions());
        let select = rename_selection_len(&name, shown != name);
        // 四种视图都用行内编辑；图标视图的编辑框放在格子的名称区。
        if !inline_rename_supported(self.listing_view_mode()) {
            self.dialog = Some(DialogState {
                kind: DialogKind::Rename {
                    item,
                    original: name.clone(),
                },
                draft: name,
            });
            return;
        }
        let index = self.core.selection.primary().unwrap_or(0);
        self.rename = Some(InlineRename {
            index,
            item,
            original: name.clone(),
            draft: name,
            select,
            batch: None,
        });
        self.notice = None;
        self.bump_rows();
        self.queue_rename_focus(context, 0);
    }
    /// 导航窗格行的重命名：目标不在当前列表里，走对话框（`FileOp::Rename` 直接按路径改名）。
    pub(in crate::explorer) fn begin_rename_target(&mut self, item: EntryId) {
        let Some(name) = item
            .as_path()
            .and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
        else {
            return;
        };
        self.dialog = Some(DialogState {
            kind: DialogKind::Rename { item, original: name.clone() },
            draft: name,
        });
    }

    /// 提交行内改名：先做与对话框相同的校验，失败就留在编辑态并在状态栏说明原因。
    pub(in crate::explorer) fn commit_inline_rename(&mut self, context: &ComponentContext<Self>) {
        let Some(mut rename) = self.rename.take() else {
            return;
        };
        let name = rename.draft.clone();
        if let Err(error) = naming::validate(&name) {
            self.notice = Some(error.to_string());
            self.rename = Some(rename);
            self.bump_rows();
            return;
        }
        if let Some(batch) = rename.batch.take() {
            self.submit_batch_rename(batch, name, context);
            return;
        }
        if self.core.has_other_name(&name, &rename.item) {
            self.notice = Some(tr("此文件夹中已存在同名项目").to_string());
            self.rename = Some(rename);
            self.bump_rows();
            return;
        }
        self.bump_rows();
        if name == rename.original {
            return;
        }
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用").to_string());
            return;
        };
        let undo = local_rename_undo(&rename.item, &rename.original, &name);
        // 改名后要选中它：`reload` 清空选择，只能靠名字找回来。
        self.pending_select = Some(name.clone());
        let item = rename.item;
        let owner = self.hwnd;
        context.spawn_background(move |_| {
            let error = host
                .operate_with_owner(
                    owner,
                    FileOp::Rename {
                        item,
                        new_name: name,
                    },
                )
                .err()
                .map(|error| file_operation_notice("重命名", &error));
            Msg::OpDone {
                refresh: true,
                clear_clipboard: false,
                error,
                undo,
            }
        });
    }
    pub(in crate::explorer) fn focus_rename_editor(&mut self, attempt: u8, context: &ComponentContext<Self>) {
        const MAX_ATTEMPTS: u8 = 10;
        if self.rename.is_none() {
            self.rename_focus_timer = None;
            return;
        }
        if self.rename_editor.request_focus() {
            // 原生进编辑态时只选中**主干**（隐藏扩展名时），直接打字即替换名字、
            // 后缀保留；列表显示全名时才是整段选中。区间在 `begin_rename` 就算好了。
            // 这条请求排在 focus 之后，同一个队列里按顺序执行。
            let select = self.rename.as_ref().map_or(0, |rename| rename.select);
            let _ = self.rename_editor.request_select_range(0, select);
            // 原生改名框右端没有「清空 ✕」按钮；它还占掉文字宽度，长名字会被顶掉一截。
            let _ = self.rename_editor.request_remove_delete_button();
            self.rename_focus_timer = None;
        } else if attempt < MAX_ATTEMPTS {
            // 编辑框可能还在屏幕外，先实现它所在的虚拟项。
            if let Some(index) = self.rename.as_ref().map(|rename| rename.index) {
                self.reveal_listing_entry(index);
            }
            self.queue_rename_focus(context, attempt + 1);
        } else {
            tracing::debug!("行内重命名编辑框未能在重试上限内获得焦点");
            self.rename_focus_timer = None;
        }
    }
    pub(in crate::explorer) fn queue_rename_focus(&mut self, context: &ComponentContext<Self>, attempt: u8) {
        self.rename_focus_timer = Some(context.set_timeout(
            std::time::Duration::from_millis(10),
            Msg::FocusRenameEditor { attempt },
        ));
    }
    /// 「粘贴快捷方式」：为系统剪贴板中的项目在当前文件夹创建链接。
    pub(in crate::explorer) fn paste_shortcut(&mut self, context: &ComponentContext<Self>) {
        let Some(path) = self.current_path() else {
            self.notice = Some(tr("当前位置不能创建快捷方式").to_string());
            return;
        };
        let dest = EntryId::from(path);
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法创建快捷方式").to_string());
            return;
        };
        context.spawn_background(move |_| {
            let result = host.clipboard_get()
                .and_then(|content| content.ok_or(PortError::Unsupported("剪贴板里没有文件")))
                .and_then(|content| host.create_shortcuts(&content.items, &dest));
            Msg::OpDone {
                refresh: true,
                clear_clipboard: false,
                error: result
                    .err()
                    .map(|error| tr_args("创建快捷方式失败：{error}", &[("error", &error.to_string())])),
                undo: None,
            }
        });
    }
    /// 「新建项目」：弹 `ShellNew` 类型菜单，选中后按类型建一个空文件 / 文件夹。
    ///
    /// 菜单是 Win32 模态的，必须留在 UI 线程；建文件走 `IFileOperation`，
    /// 所以真正落盘在后台线程。
    pub(in crate::explorer) fn new_item_menu(&mut self, context: &ComponentContext<Self>) {
        if self.new_item_types.is_empty() {
            self.new_item_types = cabin_shell_win::new_item_types();
        }
        if self.new_item_types.is_empty() {
            self.notice = Some(tr("没有可新建的类型").to_string());
            return;
        }
        // Win11：命令栏下拉用自绘弹层；类型列表直接来自注册表，不需要再问 Shell 弹菜单。
        if self.theme.tokens.family.is_win11() {
            self.load_new_item_icons(context);
            self.open_dropdown(self.new_item_menu_rows());
            return;
        }
        let choice = match cabin_shell_win::new_item_menu(self.hwnd, &self.new_item_types) {
            Ok(choice) => choice,
            Err(error) => {
                self.notice = Some(tr_args("打开「新建」菜单失败：{error}", &[("error", &error.to_string())]));
                return;
            }
        };
        let Some(index) = choice else {
            return;
        };
        self.create_new_item(index, context);
    }
}
