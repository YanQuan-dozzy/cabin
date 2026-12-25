//! 视图种类与主题族。
//!
//! Win11 build 26300 的「查看」菜单重新列出 8 种视图（含「内容」），与 Win10 一致；
//! 更早的 Win11 没有这一档，但多给一档不影响使用。「是否可用」仍收在这里，
//! 不能散落成 UI 的 if。

use crate::i18n::tr;

/// 两套视觉族。判定依据是 build 号，不是版本字符串（`GetVersionEx` 会撒谎）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ThemeFamily {
    Win10,
    Win11,
}

impl ThemeFamily {
    pub fn is_win11(self) -> bool {
        matches!(self, Self::Win11)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewMode {
    ExtraLargeIcons,
    LargeIcons,
    MediumIcons,
    SmallIcons,
    List,
    #[default]
    Details,
    Tiles,
    /// 横向多列的内容视图。较新的 Win11 查看菜单里有这一档，
    /// 与 Win10 共用同一套行布局。
    Content,
}

impl ViewMode {
    /// 菜单里按此顺序排列（与 Explorer 的"查看"子菜单一致）。
    pub const ALL: [ViewMode; 8] = [
        Self::ExtraLargeIcons,
        Self::LargeIcons,
        Self::MediumIcons,
        Self::SmallIcons,
        Self::List,
        Self::Details,
        Self::Tiles,
        Self::Content,
    ];

    /// Win11 主页只切换快速访问的排布，搜索结果仍使用完整的视图清单。
    pub const HOME: [ViewMode; 2] = [Self::Tiles, Self::Content];

    pub fn is_available(self, _family: ThemeFamily) -> bool {
        // 26300 起两个观感都有 8 档。保留参数是为了以后真出现差异时只改这一处。
        true
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ExtraLargeIcons => tr("超大图标"),
            Self::LargeIcons => tr("大图标"),
            // 原生菜单写的是「中图标」，早先按英文直译成「中等图标」，与截图对不上。
            Self::MediumIcons => tr("中图标"),
            Self::SmallIcons => tr("小图标"),
            Self::List => tr("列表"),
            Self::Details => tr("详细信息"),
            Self::Tiles => tr("平铺"),
            Self::Content => tr("内容"),
        }
    }

    /// 持久化用的稳定键（与显示文案解耦，改中文标签不会让设置文件失效）。
    pub fn key(self) -> &'static str {
        match self {
            Self::ExtraLargeIcons => "extra_large",
            Self::LargeIcons => "large",
            Self::MediumIcons => "medium",
            Self::SmallIcons => "small",
            Self::List => "list",
            Self::Details => "details",
            Self::Tiles => "tiles",
            Self::Content => "content",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.key() == key)
    }

    /// 该视图下单元格的图标边长（DIP）。行高 = 图标 + 文字区，由 ui-kit 的 token 再修正。
    pub fn icon_size(self) -> f32 {
        match self {
            Self::ExtraLargeIcons => 256.0,
            Self::LargeIcons => 96.0,
            Self::MediumIcons => 48.0,
            Self::SmallIcons => 16.0,
            Self::List => 16.0,
            Self::Details => 16.0,
            Self::Tiles => 48.0,
            Self::Content => 32.0,
        }
    }

    /// 是否走"详细信息"的列表（有列头、行高最小）。
    pub fn is_details_like(self) -> bool {
        matches!(self, Self::Details | Self::Content | Self::List)
    }

    /// 可用的视图列表，按 profile 过滤。
    pub fn available_for(family: ThemeFamily) -> Vec<ViewMode> {
        Self::ALL
            .into_iter()
            .filter(|mode| mode.is_available(family))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_view_is_available_on_both_families() {
        assert!(ViewMode::Content.is_available(ThemeFamily::Win10));
        // 26300 的查看菜单重新列出「内容」；两族都是 8 档。
        assert!(ViewMode::Content.is_available(ThemeFamily::Win11));
        assert_eq!(ViewMode::available_for(ThemeFamily::Win10).len(), 8);
        assert_eq!(ViewMode::available_for(ThemeFamily::Win11).len(), 8);
    }

    #[test]
    fn icon_sizes_are_descending() {
        assert!(ViewMode::ExtraLargeIcons.icon_size() > ViewMode::LargeIcons.icon_size());
        assert!(ViewMode::LargeIcons.icon_size() > ViewMode::MediumIcons.icon_size());
        assert!(ViewMode::MediumIcons.icon_size() > ViewMode::SmallIcons.icon_size());
    }

    #[test]
    fn keys_round_trip() {
        for mode in ViewMode::ALL {
            assert_eq!(ViewMode::from_key(mode.key()), Some(mode));
        }
        assert_eq!(ViewMode::from_key("bogus"), None);
    }
}
