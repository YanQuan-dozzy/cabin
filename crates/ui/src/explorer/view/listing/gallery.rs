use super::*;

impl ExplorerView {
    /// 图库页：顶部「集锦」选择条 + 下方固定的大图标网格。
    ///
    /// 原生图库同样在照片区上方留一条集锦入口；空态 / 加载 / 错误占位仍由
    /// `icon_view` 自己处理，标题条不会跟着消失。
    pub(in crate::explorer) fn gallery_page(&self, context: &mut ViewContext<Self>, column: i32) -> View {
        Grid::new()
            .grid_column(column)
            .rows([GridLength::Auto, GridLength::STAR])
            .children((
                self.gallery_header(context),
                Border::new()
                    .grid_row(1)
                    .content(self.icon_view(context, 0)),
            ))
            .into()
    }

    /// 图库顶部的集锦下拉。菜单项带勾，与原生「集锦」下拉一致。
    pub(in crate::explorer) fn gallery_header(&self, context: &mut ViewContext<Self>) -> View {
        let tokens = self.theme.tokens;
        let sender = context.sender();
        let collections = self.gallery_collections();
        let selected = self.gallery_selected.clone();
        let checked = |path: &Path| {
            selected
                .as_deref()
                .is_some_and(|current| current.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()))
        };
        let mut items = vec![MenuItem::item(
            "all",
            gallery_menu_label("所有照片", selected.is_none()),
        )];
        for (index, (path, label)) in collections.iter().enumerate() {
            items.push(MenuItem::item(
                format!("collection-{index}"),
                gallery_menu_label(label, checked(path)),
            ));
        }
        items.push(MenuItem::separator("collections-end"));
        items.push(MenuItem::item("manage", crate::menu::menu_label("管理集锦…")));
        let paths: Vec<PathBuf> = collections.into_iter().map(|(path, _)| path).collect();
        let menu = Menu::new(items, move |key: Key| {
            let Some(key) = key.as_str() else {
                return;
            };
            match key {
                "all" => {
                    let _ = sender.send(Msg::GallerySelect(None));
                }
                "manage" => {
                    let _ = sender.send(Msg::GalleryManage);
                }
                _ => {
                    let index = key
                        .strip_prefix("collection-")
                        .and_then(|index| index.parse::<usize>().ok());
                    if let Some(path) = index.and_then(|index| paths.get(index)).cloned() {
                        let _ = sender.send(Msg::GallerySelect(Some(path)));
                    }
                }
            }
        });
        // 只压模板自己的内边距，和命令栏按钮同一套写法。
        //
        // 不能在这里再叠 `quiet_button_overrides`：`Subtle` 样式 + 那一整组
        // `ButtonBackground/ButtonCornerRadius…` 资源覆盖同时写，XAML 应用样式时会抛
        // 未处理异常（0xC000027B / `Attach` 返回 E_FAIL），打开图库几秒内整个窗口崩溃。
        let dropdown = Button::new()
            .style(ButtonStyle::Subtle)
            .resource_overrides(ResourceOverrides::new().set("ButtonPadding", Thickness::uniform(0.0)))
            .automation_name(tr("集锦"))
            .min_width(0.0)
            .min_height(0.0)
            .height(tokens.command_button_height)
            .horizontal_content_alignment(HorizontalAlignment::Left)
            .vertical_content_alignment(VerticalAlignment::Center)
            .content(
                Border::new()
                    .padding(Thickness::xy(tokens.icon_gap, 0.0))
                    .content(
                        StackPanel::new()
                            .orientation(Orientation::Horizontal)
                            .spacing(tokens.icon_gap / 2.0)
                            .vertical_alignment(VerticalAlignment::Center)
                            .children((
                                TextBlock::new()
                                    .text(self.gallery_selection_label())
                                    .font_size(tokens.command_label_font_size)
                                    .foreground(color(tokens.palette.text_primary))
                                    .vertical_alignment(VerticalAlignment::Center),
                                command_icon(CommandIcon::ChevronDown, true, &tokens),
                            )),
                    ),
            )
            .menu(menu);
        Border::new()
            .height(tokens.command_button_height + tokens.icon_gap)
            .padding(Thickness::new(tokens.list_inset, 0.0, tokens.icon_gap, 0.0))
            .background(color(tokens.palette.list))
            .content(
                StackPanel::new()
                    .orientation(Orientation::Horizontal)
                    .spacing(tokens.icon_gap)
                    .vertical_alignment(VerticalAlignment::Center)
                    .children((
                        TextBlock::new()
                            .text(tr("集锦"))
                            .font_size(tokens.font_size_secondary)
                            .foreground(color(tokens.palette.text_secondary))
                            .vertical_alignment(VerticalAlignment::Center),
                        dropdown,
                    )),
            )
            .into()
    }
}
