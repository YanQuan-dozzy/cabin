use super::*;
use cabin_core::this_pc::{ThisPcFields, ThisPcOrder};

impl ExplorerView {
    pub(in crate::explorer) fn this_pc_page(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
    ) -> View {
        // 聚合页同样跟着「查看」档位走：原生在详细信息里给的是带列头的表，
        // 平铺是 A01 的横排卡片，其余档位共用等宽格子（小图标 / 列表是紧凑行，
        // 内容是大图标行，图标档位是图标在上的格子）。
        match self.listing_view_mode() {
            ViewMode::Tiles => self.this_pc_tiles_page(context, column),
            ViewMode::Details => self.this_pc_details_page(context, column),
            mode => self.this_pc_cards_page(context, column, mode),
        }
    }

    pub(super) fn this_pc_order(&self) -> ThisPcOrder {
        if self.theme.family().is_win11() {
            self.core.settings.this_pc_order
        } else {
            ThisPcOrder::default()
        }
    }

    pub(super) fn this_pc_fields(&self, id: &EntryId) -> ThisPcFields {
        if let Some(drive) = self.this_pc_drive_for(id) {
            let space = drive.space.filter(|space| space.total != 0);
            return ThisPcFields {
                name: self.this_pc_drive_label(drive),
                kind: drive.kind_label().unwrap_or_default(),
                total: space.map(|space| space.total),
                free: space.map(|space| space.free),
            };
        }
        ThisPcFields {
            name: self.this_pc_places.iter().find(|place| &place.location == id)
                .map(|place| place.name.clone()).unwrap_or_default(),
            kind: tr("系统文件夹"),
            total: None,
            free: None,
        }
    }

    pub(in crate::explorer) fn this_pc_groups(&self) -> (Vec<&ThisPcPlace>, Vec<&ThisPcPlace>) {
        let mut folders: Vec<_> = self
            .this_pc_visible_places()
            .filter(|place| place.kind == ThisPcKind::Folder)
            .collect();
        folders.sort_by(|left, right| WindowsNameOrder.compare(&left.name, &right.name));
        // 不分组时先合流再生成卡片，所有项共用设备列宽和键盘行宽。
        let mut devices = if self.this_pc_order().grouped {
            Vec::new()
        } else {
            std::mem::take(&mut folders)
        };
        devices.extend(self.this_pc_namespace_devices());
        (folders, devices)
    }

    /// 文件区实际可用的宽度：`content_width` 已扣掉左留白和右窗格，这里只给滚动条让位。
    pub(in crate::explorer) fn this_pc_available(&self) -> f64 {
        let tokens = self.theme.tokens;
        (self.content_width() - tokens.scroll_overlay_gutter()).max(0.0)
    }

    /// 小图标、列表和内容档位继续平分每行的空间。
    pub(in crate::explorer) fn this_pc_max_columns(&self) -> usize {
        if self.theme.tokens.family.is_win11() {
            3
        } else {
            4
        }
    }

    /// 设备和盘符按相同列距换行，最后一行保留空白，容量条不随窗口拉长。
    pub(in crate::explorer) fn this_pc_tiles_page(&self, context: &mut ViewContext<Self>, column: i32) -> View {
        let tokens = self.theme.tokens;
        let (folders, devices) = self.this_pc_groups();
        let available = self.this_pc_available();
        let folder_width = tokens.this_pc_tile_width.min(available);
        let (columns, device_width) = drive_tile_layout(available, &tokens);
        let folder_columns = tile_columns(available, folder_width, 0.0, 4);
        let folder_cards = folders
            .iter()
            .map(|place| {
                (
                    place.location.clone(),
                    self.this_pc_place_tile(context, place, folder_width),
                )
            })
            .collect();
        let mut device_cards: Vec<(EntryId, View)> = devices
            .iter()
            .map(|place| {
                (
                    place.location.clone(),
                    self.this_pc_place_tile(context, place, device_width),
                )
            })
            .collect();
        device_cards.extend(self.this_pc_visible_drives().map(|drive| {
            (
                EntryId::from(drive.path.as_path()),
                self.this_pc_drive_tile(context, drive, device_width),
            )
        }));
        self.this_pc_assembled(
            context,
            column,
            Vec::new(),
            folder_cards,
            folder_columns,
            0.0,
            device_cards,
            columns,
            tokens.icon_gap,
        )
    }

    /// 详细信息：完整列头的表（名称 / 类型 / 总共大小 / 可用空间），每行一项占满宽度。
    pub(in crate::explorer) fn this_pc_details_page(&self, context: &mut ViewContext<Self>, column: i32) -> View {
        let tokens = self.theme.tokens;
        let (folders, devices) = self.this_pc_groups();
        let width = self.this_pc_available();
        let height = tokens.row_height;
        let folder_cards = folders
            .iter()
            .map(|place| {
                (
                    place.location.clone(),
                    self.this_pc_details_place(context, place, width, height),
                )
            })
            .collect();
        let mut device_cards: Vec<(EntryId, View)> = devices
            .iter()
            .map(|place| {
                (
                    place.location.clone(),
                    self.this_pc_details_place(context, place, width, height),
                )
            })
            .collect();
        device_cards.extend(self.this_pc_visible_drives().map(|drive| {
            (
                EntryId::from(drive.path.as_path()),
                self.this_pc_details_drive(context, drive, width, height),
            )
        }));
        let leading = vec![self.this_pc_details_header(&tokens)];
        self.this_pc_assembled(context, column, leading, folder_cards, 1, 0.0, device_cards, 1, 0.0)
    }

    /// 小图标 / 列表 / 内容 / 各档图标共用的等宽格子。
    pub(in crate::explorer) fn this_pc_cards_page(
        &self,
        context: &mut ViewContext<Self>,
        column: i32,
        mode: ViewMode,
    ) -> View {
        let tokens = self.theme.tokens;
        let (folders, devices) = self.this_pc_groups();
        let (columns, width) = self.this_pc_card_metrics(mode);
        let place_height = self.this_pc_card_height(mode, false);
        let drive_height = self.this_pc_card_height(mode, true);
        let folder_cards = folders
            .iter()
            .map(|place| {
                (
                    place.location.clone(),
                    self.this_pc_place_card(context, place, mode, width, place_height),
                )
            })
            .collect();
        let mut device_cards: Vec<(EntryId, View)> = devices
            .iter()
            .map(|place| {
                (
                    place.location.clone(),
                    // 设备组里云盘与盘符同排，高度统一按带容量条的那种算，行才齐。
                    self.this_pc_place_card(context, place, mode, width, drive_height),
                )
            })
            .collect();
        device_cards.extend(self.this_pc_visible_drives().map(|drive| {
            (
                EntryId::from(drive.path.as_path()),
                self.this_pc_drive_card(context, drive, mode, width, drive_height),
            )
        }));
        // 紧凑行之间不留大缝，其它档位沿用图标间距。
        let gap = if matches!(mode, ViewMode::SmallIcons | ViewMode::List) {
            tokens.hairline_width * 2.0
        } else {
            tokens.icon_gap
        };
        self.this_pc_assembled(
            context,
            column,
            Vec::new(),
            folder_cards,
            columns,
            gap,
            device_cards,
            columns,
            gap,
        )
    }
}
