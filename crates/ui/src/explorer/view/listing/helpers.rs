use super::*;


/// 列表视图的列宽：按最长文件名的**实际测量宽度**，再夹到 token 的上下限。
///
/// 宽度来自 `cabin_ui_kit::measure_text_width`（DirectWrite 的 DIP 度量），
/// 中英文混排与比例字体不再靠字符数近似。误差只影响右侧留白，
/// 不会像固定 200px 那样把中文名大面积截断。
#[cfg(test)]
pub(in crate::explorer) fn list_column_width(rows: &[Row], tokens: &cabin_ui_kit::Tokens) -> f64 {
    list_column_width_for_name(longest_list_name_width(rows, tokens), tokens)
}

pub(in crate::explorer) fn longest_list_name_width(rows: &[Row], tokens: &cabin_ui_kit::Tokens) -> f64 {
    rows
        .iter()
        .map(|row| measure_text_width(&row.name, tokens.file_font_size, tokens))
        .fold(0.0, f64::max)
}

pub(in crate::explorer) fn list_column_width_for_name(text: f64, tokens: &cabin_ui_kit::Tokens) -> f64 {
    let width = tokens.list_icon_size + tokens.icon_gap * 3.0 + text;
    width.clamp(tokens.list_column_min, tokens.list_column_max)
}

/// 平铺格在给定宽度下能排几列。
///
/// 调用方按当前外观选定列数上限，每行放不下时让下一项换行。
pub(in crate::explorer) fn tile_columns(available: f64, tile_width: f64, spacing: f64, max: usize) -> usize {
    if tile_width <= 0.0 {
        return 1;
    }
    // n 个格子要 n*tile + (n-1)*spacing ≤ available。
    let slot = tile_width + spacing;
    let count = ((available + spacing) / slot).floor();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let count = count.max(1.0) as usize;
    count.clamp(1, max)
}

pub(in crate::explorer) fn estimate_text_width(text: &str, font_size: f64) -> f64 {
    text.chars()
        .map(|ch| if ch.is_ascii() { font_size * 0.55 } else { font_size })
        .sum()
}

/// 单元格里显示的文本（自适应宽度按它测量）。与 `rows::cell` 的取值一一对应。
pub(in crate::explorer) fn column_cell(row: &Row, column: ColumnId) -> &str {
    match column {
        ColumnId::Name => row.name.as_ref(),
        ColumnId::DateModified => row.date.as_ref(),
        ColumnId::DateCreated => row.created.as_ref(),
        ColumnId::Type => row.kind.as_ref(),
        ColumnId::Size => row.size.as_ref(),
        ColumnId::Path => row.path.as_ref(),
        ColumnId::Tags => row.tags.as_ref(),
        ColumnId::Authors => row.authors.as_ref(),
        ColumnId::Title => row.title.as_ref(),
        ColumnId::DateTaken => row.taken.as_ref(),
        ColumnId::Rating => row.rating.as_ref(),
        ColumnId::Copyright => row.copyright.as_ref(),
        ColumnId::Artist => row.artist.as_ref(),
        ColumnId::Album => row.album.as_ref(),
        ColumnId::Duration => row.duration.as_ref(),
        ColumnId::Comments => row.comments.as_ref(),
        ColumnId::Subject => row.subject.as_ref(),
        ColumnId::OriginalLocation => row.origin.as_ref(),
        ColumnId::Shared => row.sharing.status.unwrap_or(""),
        ColumnId::SharedWith => row.sharing.shared_with.as_deref().unwrap_or(""),
        ColumnId::Status => row.cloud.map_or("", |state| tr(state.label())),
        ColumnId::DateDeleted => row.deleted.as_ref(),
        ColumnId::DateAccessed => row.accessed.as_ref(),
        ColumnId::Attributes => row.attributes.as_ref(),
        // 追加属性列（VIEW-2）：文本已由 core 格式化。
        other => row.extra(other),
    }
}

/// 把 `ui_kit` 的 DirectWrite 度量接到 core 的列宽决策上。
pub(in crate::explorer) struct MeasuredText<'a> {
    tokens: &'a cabin_ui_kit::Tokens,
}

impl cabin_core::columns::TextMeasure for MeasuredText<'_> {
    fn width(&self, text: &str, font_size: f64) -> f64 {
        measure_text_width(text, font_size, self.tokens)
    }
}

/// 列头除文字外占的宽度：两侧内边距、右缘拖动手柄，以及 Win11 常驻的筛选箭头。
///
/// 与 `resizable_header` 里 `STAR + 筛选箭头 + 拖动手柄` 的排版算式保持一致：
/// 少算一段，自适应后的列宽就会把列标题截成省略号。
pub(in crate::explorer) fn column_header_padding(tokens: &cabin_ui_kit::Tokens) -> f64 {
    let mut padding = tokens.details_column_padding * 2.0 + tokens.column_resize_handle;
    if tokens.family.is_win11() {
        // 筛选箭头常驻；再留 2 DIP 余量，避免 110% 文本缩放与布局取整把刚好等宽的标题判成溢出。
        padding += tokens.column_filter_arrow + 2.0;
    }
    padding
}

/// 该列在当前 profile 下能完整显示列标题的宽度下限。
///
/// Win11 的列头两侧内边距更宽、筛选箭头常态占位，从 Win10 观感沿用下来的窄列宽
/// （或旧版自适应算出的宽度）会把「大小」这类标题截成「大..」，右对齐的大小值也跟着缺字。
/// 只抬高渲染 / 拖动时的实际宽度，不改写设置里保存的数值；Win10 仍保持原生那种
/// 可以拖得比标题更窄的窄列行为。
pub(in crate::explorer) fn column_min_width(column: ColumnId, tokens: &cabin_ui_kit::Tokens) -> f64 {
    if !tokens.family.is_win11() {
        return ColumnWidths::MIN;
    }
    let label = tr(details_column_label(column, tokens));
    let width = measure_text_width(label, tokens.details_header_font_size, tokens)
        + column_header_padding(tokens);
    width.max(ColumnWidths::MIN)
}

/// 双击列头 / 「将所有列调整为合适的大小」的宽度：表头与单元格都按**实际文本**测量。
///
/// 表头文字也参与：中文列头的宽度常常大于内容，不量它就会把表头截掉。
/// 表头与单元格的内边距分开算：表头要留给筛选箭头与拖动手柄，单元格只有两侧内边距
/// （名称列再加行首图标）。名称列另有上限 `ColumnWidths::NAME_MAX`；超长文件名在这里
/// 被上限截断，单元格本身用 `CharacterEllipsis` 收尾（`cell` / `name_cell`），不会撑破列宽。
pub(in crate::explorer) fn autofit_width(
    rows: &[Row],
    column: ColumnId,
    tokens: &cabin_ui_kit::Tokens,
) -> f64 {
    let header_padding = column_header_padding(tokens);
    let content_padding = tokens.details_column_padding * 2.0
        + if column == ColumnId::Name {
            // 名称单元格前面还有一个图标格：不加上它，自适应会把名字截掉一截。
            tokens.details_row_icon_size + tokens.icon_gap
        } else {
            0.0
        };
    let max = if column == ColumnId::Name {
        ColumnWidths::NAME_MAX
    } else {
        ColumnWidths::MAX
    };
    let measure = MeasuredText { tokens };
    // 双击自适应只量前 2000 行：十万项的目录逐行建 TextLayout 会把界面卡住一秒以上，
    // 而列头之外的极长名字在更靠后的行里很少见；超出部分按同一列宽用省略号收尾。
    const AUTOFIT_SAMPLE: usize = 2000;
    cabin_core::columns::autofit_column_width(
        tr(details_column_label(column, tokens)),
        rows.iter().take(AUTOFIT_SAMPLE).map(|row| column_cell(row, column)),
        &measure,
        tokens.details_header_font_size,
        tokens.file_font_size,
        header_padding,
        content_padding,
        ColumnWidths::MIN,
        max,
    )
}

/// 列表视图每列能放几行：先按详细信息行距折回像素，再按列表行高分列。
pub(in crate::explorer) fn list_rows_per_column(viewport_rows: usize, tokens: &cabin_ui_kit::Tokens) -> usize {
    let usable = viewport_rows as f64 * tokens.row_pitch() + tokens.header_height;
    (usable / tokens.list_row_height).floor().max(1.0) as usize
}

pub(in crate::explorer) fn compact_list_range(
    column: usize,
    per_column: usize,
    count: usize,
) -> std::ops::Range<usize> {
    let start = column.saturating_mul(per_column).min(count);
    start..start.saturating_add(per_column).min(count)
}

/// 列头全选复选框的三种状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum HeaderCheck {
    /// 没有任何选中项（或列表为空）。
    None,
    /// 全部选中。
    All,
    /// 选中了一部分。
    Partial,
}

/// 按"选中数 / 总数"算列头复选框状态。
///
/// 空列表返回 `None`：复选框仍然画（原生也画），但点了没有效果，状态只能是未选中。
pub(in crate::explorer) fn header_check_state(selected: usize, total: usize) -> HeaderCheck {
    if total == 0 || selected == 0 {
        HeaderCheck::None
    } else if selected >= total {
        HeaderCheck::All
    } else {
        HeaderCheck::Partial
    }
}

/// 列头上可选的前置复选框。
pub(in crate::explorer) struct HeaderCheckbox {
    pub(in crate::explorer) state: HeaderCheck,
    /// 勾 / 横线的字形（由主题决定，视图里不写死码位）。
    pub(in crate::explorer) glyph: char,
}
