use super::*;

impl ExplorerView {
    /// 保留 Shell 命名空间图标，加载前用等大的占位图稳住位置。
    pub(in crate::explorer) fn this_pc_location_icon(&self, id: &EntryId, edge: f64) -> View {
        if let Some(png) = self.this_pc_icons.get(id) {
            Image::new()
                .source_data(EncodedImage::new(Arc::clone(png)))
                .width(edge)
                .height(edge)
                .stretch(Stretch::Uniform)
                .vertical_alignment(VerticalAlignment::Center)
                .into()
        } else {
            cabin_ui_kit::folder_placeholder(edge, self.theme.tokens.palette.folder_icon)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum ThisPcKeyboardAction {
    Move(VirtualKey),
    Open,
    Menu,
    Clear,
}

pub(in crate::explorer) fn this_pc_keyboard_action(key: VirtualKey, modifiers: InputModifiers) -> Option<ThisPcKeyboardAction> {
    match (key, modifiers) {
        (VK_APPS, InputModifiers::NONE | InputModifiers::SHIFT)
        | (VK_F10, InputModifiers::SHIFT) => Some(ThisPcKeyboardAction::Menu),
        (VirtualKey::ENTER, InputModifiers::NONE) => Some(ThisPcKeyboardAction::Open),
        (VirtualKey::ESCAPE, InputModifiers::NONE) => Some(ThisPcKeyboardAction::Clear),
        (VirtualKey::LEFT | VirtualKey::RIGHT | VirtualKey::UP | VirtualKey::DOWN
            | VirtualKey::HOME | VirtualKey::END, InputModifiers::NONE) => {
                Some(ThisPcKeyboardAction::Move(key))
            }
        _ => None,
    }
}

pub(in crate::explorer) fn this_pc_move(rows: &[usize], active: Option<usize>, key: VirtualKey) -> Option<usize> {
    let last = rows.iter().sum::<usize>().checked_sub(1)?;
    if key == VirtualKey::HOME {
        return Some(0);
    }
    if key == VirtualKey::END {
        return Some(last);
    }
    let Some(index) = active.filter(|&index| index <= last) else {
        return Some(0);
    };
    if key == VirtualKey::LEFT {
        return index.checked_sub(1);
    }
    if key == VirtualKey::RIGHT {
        return (index < last).then_some(index + 1);
    }
    let mut start = 0;
    for (row, &width) in rows.iter().enumerate() {
        if index < start + width {
            let column = index - start;
            return match key {
                VirtualKey::UP => {
                    let width = *rows.get(row.checked_sub(1)?)?;
                    Some(start - width + column.min(width - 1))
                }
                VirtualKey::DOWN => {
                    let next = *rows.get(row + 1)?;
                    Some(start + width + column.min(next - 1))
                }
                _ => None,
            };
        }
        start += width;
    }
    None
}

/// 一行放 `columns` 个格子、格子间距 `gap` 时，每个格子能分到的宽度。
pub(in crate::explorer) fn this_pc_room_width(available: f64, columns: usize, gap: f64) -> f64 {
    let gaps = gap * columns.saturating_sub(1) as f64;
    ((available - gaps) / columns.max(1) as f64).max(0.0)
}

/// 非平铺档位里图标格子的边长：按档位取图，再收到格子宽度以内。
pub(in crate::explorer) fn this_pc_mode_icon_edge(mode: ViewMode, width: f64, tokens: &cabin_ui_kit::Tokens) -> f64 {
    (mode.icon_size() as f64).min((width - tokens.icon_gap * 3.0).max(0.0))
}

pub(in crate::explorer) fn this_pc_icon_edge(width: f64, device: bool, tokens: &cabin_ui_kit::Tokens) -> f64 {
    let (edge, gap) = if device {
        (tokens.device_icon_size, tokens.device_icon_gap)
    } else {
        (tokens.this_pc_icon_size, tokens.icon_gap)
    };
    edge.min((width - gap * 3.0 - tokens.hairline_width * 2.0).max(0.0))
}

pub(in crate::explorer) fn drive_tile_layout(available: f64, tokens: &cabin_ui_kit::Tokens) -> (usize, f64) {
    let width = tokens.drive_tile_width.min(available);
    let limit = if tokens.family.is_win11() { usize::MAX } else { 4 };
    (tile_columns(available, width, tokens.icon_gap, limit), width)
}

pub(in crate::explorer) fn this_pc_icon_and_text(
    icon: View,
    edge: f64,
    detail: View,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    icon_and_text(icon, edge, detail, tokens.icon_gap)
}

pub(in crate::explorer) fn icon_and_text(icon: View, edge: f64, detail: View, gap: f64) -> View {
    Border::new()
        .padding(Thickness::xy(gap, 0.0))
        .vertical_alignment(VerticalAlignment::Center)
        .content(
            Grid::new()
                .columns([GridLength::Pixel(edge), GridLength::STAR])
                .column_spacing(gap)
                .children((icon, Border::new().grid_column(1).content(detail))),
        )
        .into()
}

pub(in crate::explorer) fn this_pc_grid(cards: impl IntoIterator<Item = View>, columns: usize, gap: f64) -> View {
    let mut cards = cards.into_iter().peekable();
    let rows: Vec<View> = std::iter::from_fn(|| {
        cards.peek()?;
        let row: Vec<_> = cards.by_ref().take(columns).collect();
        Some(
            StackPanel::new()
                .orientation(Orientation::Horizontal)
                .spacing(gap)
                .children(row)
                .into(),
        )
    })
    .collect();
    StackPanel::new()
        .orientation(Orientation::Vertical)
        .spacing(gap)
        .children(rows)
        .into()
}
