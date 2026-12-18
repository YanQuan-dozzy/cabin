use super::*;


/// 列表型视图的行布局。`Details` 是四列，`List` 只有图标 + 名称，
/// `Content` 是 32px 图标 + 名称 + 日期 / 类型 / 大小。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum RowLayout {
    Details,
    List,
    Content,
    Search,
}

pub(in crate::explorer) fn background_right_edge(content_width: f64, row_width: Option<f64>, tokens: &cabin_ui_kit::Tokens) -> f64 {
    tokens.list_inset + (content_width - tokens.scroll_overlay_gutter()).max(row_width.unwrap_or_default())
}

/// 横向滚动条的槽位从视口底边向上占满一条滚动条留白。
pub(in crate::explorer) fn background_bottom_edge(listing_height: f64, tokens: &cabin_ui_kit::Tokens) -> f64 {
    (listing_height - tokens.scroll_overlay_gutter()).max(0.0)
}

impl RowLayout {
    // 组标题、普通行和还在等内容的虚拟容器必须占相同的行距，远距离跳转才不会改变滚动范围。
    pub(in crate::explorer) fn height_and_gap(self, tokens: &cabin_ui_kit::Tokens) -> (f64, f64) {
        match self {
            Self::Details => (tokens.row_height, tokens.row_gap),
            Self::List | Self::Content => (tokens.list_row_height, 0.0),
            Self::Search => (tokens.search_result_row_height, 0.0),
        }
    }

    pub(in crate::explorer) fn fixed_source(self, source: VirtualSource, tokens: &cabin_ui_kit::Tokens) -> VirtualSource {
        let (height, gap) = self.height_and_gap(tokens);
        source.with_fixed_row_height(height + gap)
    }
}
