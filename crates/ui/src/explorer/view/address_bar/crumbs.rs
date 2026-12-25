use super::*;

impl ExplorerView {
    /// 虚拟位置的面包屑：段来自 Shell 父链，点击切到那一层。
    ///
    /// 不做拖放目标：虚拟位置（压缩包 / MTP）的落点语义与本地目录不同，
    /// 先把「能看、能点」补齐，拖入留给后续。
    pub(in crate::explorer) fn virtual_crumb_trail(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let mut items: Vec<View> = Vec::with_capacity(self.virtual_crumbs.len() * 2);
        for (index, (label, target)) in self.virtual_crumbs.iter().enumerate() {
            let on_press = context.sender().callback({
                let target = target.clone();
                let title = label.clone();
                move |info: PointerEventInfo| {
                    if info.is_middle_button_pressed {
                        Msg::OpenLocationInBackgroundTab {
                            location: target.clone(),
                            title: title.clone(),
                        }
                    } else {
                        Msg::CrumbEntry {
                            target: target.clone(),
                            window_x: info.window_x,
                            window_y: info.window_y,
                        }
                    }
                }
            });
            items.push(
                Border::new()
                    .padding(Thickness::xy(tokens.icon_gap, 0.0))
                    .vertical_alignment(VerticalAlignment::Center)
                    .automation_name(label.clone())
                    .automation_help_text(tr("转到此位置"))
                    .on_pointer_pressed(on_press)
                    .content(
                        TextBlock::new()
                            .text(label)
                            .font_size(tokens.address_font_size)
                            .foreground(color(tokens.palette.text_primary)),
                    )
                    .into(),
            );
            // 回收站只显示根段，已删除的文件夹不作为可下钻的路径分支。
            if tokens.family.is_win11() && *target == EntryId::RecycleBin {
                continue;
            }
            let child = self.virtual_crumbs.get(index + 1).map(|(_, child)| child.clone());
            items.push(self.crumb_folder_button(target.clone(), child, label, context));
        }
        crumb_scroller(items)
    }

    /// 一段右侧的下拉箭头：点开列出该处的子项。
    ///
    /// 自绘 `Border + FontIcon`，不用 `Button`——`Button` 固定小尺寸会把内容裁掉，
    /// 命令栏与状态栏的小图标都是因为这个改成自绘的。
    pub(in crate::explorer) fn crumb_folder_button(
        &self,
        parent: EntryId,
        branch: Option<EntryId>,
        label: &str,
        context: &ViewContext<Self>,
    ) -> View {
        let tokens = self.theme.tokens;
        let name = tr_args("{label}的子文件夹", &[("label", label)]);
        let sender = context.sender();
        let tab = self.core.tabs.active_id();
        let open = Callback::new(move |info: PointerEventInfo| {
            // 中键留给「段」本身（后台标签打开），箭头只处理左键。
            if !info.is_middle_button_pressed {
                // 先记坐标：不然这次按下会冒泡到面包屑的空白区，顺带切进地址编辑态。
                let _ = sender.send(Msg::CrumbControlPressed(info.window_x, info.window_y));
                let _ = sender.send(Msg::CrumbFolderMenu {
                    tab: tab.clone(),
                    parent: parent.clone(),
                    branch: branch.clone(),
                });
            }
        });
        Border::new()
            .width(tokens.address_crumb_chevron_width)
            .height(tokens.address_box_height - tokens.hairline_width * 2.0)
            .vertical_alignment(VerticalAlignment::Center)
            .automation_name(name.as_str())
            .on_pointer_pressed(open)
            .content(
                FontIcon::new()
                    .glyph(self.theme.glyph(IconRef::ChevronRight).to_string())
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .horizontal_alignment(HorizontalAlignment::Center)
                    .vertical_alignment(VerticalAlignment::Center),
            )
            .tooltip(name)
    }
}
