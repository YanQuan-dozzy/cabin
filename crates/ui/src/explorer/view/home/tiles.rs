use super::*;

impl ExplorerView {
    /// 卡片 / 行的公共外壳：悬停底色、右键菜单、键盘菜单、文件夹拖放。
    pub(in crate::explorer) fn home_button(
        &self,
        sender: &LocalSender<Msg>,
        path: &Path,
        label: &str,
        kind: HomeItemKind,
        content: impl Into<View>,
        droppable: bool,
    ) -> Border {
        let tokens = self.theme.tokens;
        let target = path.to_path_buf();
        let folder = kind == HomeItemKind::Folder;
        let context_menu = move || match kind {
            HomeItemKind::Folder => Msg::NavContext(Some(target.clone())),
            HomeItemKind::Favorite => Msg::FileFavoriteContext(target.clone()),
            HomeItemKind::Recent => Msg::NavRecentContext(target.clone()),
        };
        let pointer_sender = sender.clone();
        let pointer_menu = context_menu.clone();
        let middle_tab =
            (droppable && self.tabs_visible()).then(|| (EntryId::from(path), label.to_string()));
        let context_pointer = Callback::new(move |info: PointerEventInfo| {
            if info.is_right_button_pressed {
                let _ = pointer_sender.send(pointer_menu());
            } else if info.is_middle_button_pressed {
                if let Some((location, title)) = &middle_tab {
                    let _ = pointer_sender.send(Msg::OpenLocationInBackgroundTab {
                        location: location.clone(),
                        title: title.clone(),
                    });
                }
            }
        });
        let keyboard_sender = sender.clone();
        let keyboard_path = path.to_path_buf();
        let context_key = RoutedCallback::new(move |info: KeyEventInfo| {
            // 原生 `Alt+Enter`：查看焦点项的系统属性表。
            if info.key == VirtualKey::ENTER && info.modifiers == InputModifiers::ALT {
                if info.status.was_down {
                    return true;
                }
                let _ = keyboard_sender.send(Msg::NavProperties(keyboard_path.clone()));
                return true;
            }
            if (info.key, info.modifiers) != (VK_APPS, InputModifiers::NONE)
                && (info.key, info.modifiers) != (VK_F10, InputModifiers::SHIFT)
            {
                return false;
            }
            info.status.was_down || keyboard_sender.send(context_menu())
        });
        let item = Border::new()
            .corner_radius(CornerRadius::uniform(tokens.corner_radius))
            .hover_background(Color::transparent(), color(tokens.palette.row_hover))
            .content(content)
            .on_pointer_pressed(context_pointer)
            .on_preview_key_down(context_key);
        if !droppable || !folder {
            return item;
        }
        let destination = EntryId::from(path);
        let hover = self.drop_hover.as_ref() == Some(&destination);
        let drop = row_drop(sender, destination);
        item.border_brush(color(if hover {
            tokens.palette.accent
        } else {
            cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
        }))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .drop_policy(drop.policy)
        .on_drop(drop.on_drop)
        .on_drag_enter(drop.on_enter)
        .on_drag_leave(drop.on_leave)
    }

    pub(in crate::explorer) fn home_item_surface(
        &self,
        path: Option<&Path>,
        label: &str,
        folder: bool,
        open: Callback<()>,
    ) -> Grid {
        let tokens = self.theme.tokens;
        let edge = tokens.details_row_icon_size;
        let icon = match path {
            Some(path) => self.home_icon(path, folder, edge),
            None if folder => cabin_ui_kit::folder_placeholder(edge, tokens.palette.folder_icon),
            None => FontIcon::new()
                .glyph(self.theme.glyph(IconRef::Document).to_string())
                .font_size(edge)
                .foreground(color(tokens.palette.text_secondary))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
        };
        let mut labels: Vec<View> = vec![TextBlock::new()
            .text(label)
            .font_size(tokens.font_size_ui)
            .foreground(color(tokens.palette.text_primary))
            .text_trimming(TextTrimming::CharacterEllipsis)
            .max_lines(1)
            .into()];
        if let Some(parent) = path.and_then(Path::parent).filter(|parent| !parent.as_os_str().is_empty()) {
            labels.push(
                TextBlock::new()
                    .text(parent.to_string_lossy())
                    .font_size(tokens.font_size_secondary)
                    .foreground(color(tokens.palette.text_secondary))
                    .text_trimming(TextTrimming::CharacterEllipsis)
                    .max_lines(1)
                    .into(),
            );
        }
        home_icon_and_lines(icon, edge, labels, label, open, &tokens)
            .min_height(tokens.home_recent_height)
    }

    /// 卡片 / 行共用的图标：优先取 Shell 位图，其次文件夹占位，最后文档字形。
    pub(in crate::explorer) fn home_icon(&self, path: &Path, folder: bool, edge: f64) -> View {
        let tokens = self.theme.tokens;
        let large = if folder && edge == tokens.home_icon_size {
            self.nav_icons.get(&Self::quick_tile_key(path, tokens.family))
        } else {
            None
        };
        let bitmap = large.or_else(|| self.nav_icons.get(&Self::nav_key(path))).or_else(|| {
            if folder {
                None
            } else {
                self.nav_file_type_icon(path)
            }
        });
        match bitmap {
            Some(png) => Image::new()
                .source_data(EncodedImage::new(Arc::clone(png)))
                .width(edge)
                .height(edge)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
            None if folder => cabin_ui_kit::folder_placeholder(edge, tokens.palette.folder_icon),
            None => FontIcon::new()
                .glyph(self.theme.glyph(IconRef::Document).to_string())
                .font_size(edge)
                .foreground(color(tokens.palette.text_secondary))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center)
                .into(),
        }
    }

    /// Win10 用「此电脑」里实际的文件夹名和卷标，保留重定向后的桌面、文档等位置。
    pub(in crate::explorer) fn quick_access_location(&self, path: &Path) -> String {
        let folders = self.this_pc_places.iter()
            .filter(|place| place.kind == ThisPcKind::Folder)
            .filter_map(|place| Some((place.location.as_path()?, place.name.as_str())));
        let drives = self.drives.iter().map(|drive| (drive.path.as_path(), self.this_pc_drive_label(drive)));
        quick_location_text(path, folders, drives)
    }

    /// 卡片第二行 / 表格副标题：原生「本地存储」或盘符 + 所在子目录。
    pub(in crate::explorer) fn home_location_text(&self, path: &Path) -> String {
        let mut known: Vec<(PathBuf, String)> = self
            .this_pc_places
            .iter()
            .filter_map(|place| {
                place
                    .location
                    .as_path()
                    .map(|root| (root.to_path_buf(), place.name.clone()))
            })
            .collect();
        // 有些版本（24H2 起）的「此电脑」不再枚举用户文件夹分组，快速访问里仍有这些
        // 带 Shell 显示名的目录；只把用户配置目录下的项补进来，避免把任意固定盘目录
        // 当成「本地存储」。
        if let Some(profile) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            for place in self.navigation_items() {
                if !path_within(&profile, &place.path) {
                    continue;
                }
                if known.iter().any(|(root, _)| same_folder(root, &place.path)) {
                    continue;
                }
                known.push((place.path.clone(), place.name.clone()));
            }
        }
        let drives: Vec<(PathBuf, String)> = self
            .drives
            .iter()
            .map(|drive| (drive.path.clone(), drive.display_name()))
            .collect();
        let profile = std::env::var_os("USERPROFILE").map(PathBuf::from);
        home_location_text(path, &drives, &known, profile.as_deref())
    }
}
