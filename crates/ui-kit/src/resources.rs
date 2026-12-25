//! 把 token 翻译成 Reactor 能吃的类型。
//!
//! ## 能力边界（已实测，别按设计文档 v0.3 的假设写）
//!
//! `ResourceOverrides` 在 windows-reactor 0.100 **的声明层只挂在 `Button` 上**（逐个控件手写的
//! 属性），0.108 的原生实现其实已经是通用的：`apply_property` 对 `PropertyId::Resources`
//! 直接走 `FrameworkElement.Resources`，与控件类型无关。缺的只是"哪个控件能声明"。
//! 仓库里的补丁副本因此给 `TextBox` 也开了这个口子（搜 `[cabin patch]`），
//! 行内重命名用它抹掉聚焦态的强调色下划线。
//!
//! 仍然没有全局 `Application.Resources` 入口，所以设计文档 §5.4「第一层：资源覆盖」能覆盖的
//! 面比预期小：给单个控件换资源可以，全局砍圆角 / 换调色板不行。
//!
//! 结论：Win10 的直角与紧凑感，**只能靠第二层（自绘行 / 组合式控件）实现**。
//! 这正是我们把文件列表做成 `ItemsRepeater` + 自绘行的原因之一——行外观压根不经过模板。

use cabin_core::ThemeFamily;
use windows_reactor::{
    Border, Color, CornerRadius, Grid, HorizontalAlignment, ResourceOverrides, ScrollBarVisibility,
    Thickness, VerticalAlignment, View, WindowBackdrop,
};

use crate::profile::ThemeProfile;
use crate::tokens::{Rgba, Tokens};

pub fn color(value: Rgba) -> Color {
    Color::argb(value.a, value.r, value.g, value.b)
}

/// Reactor 未开放 ThemeShadow。用逐层变淡的圆角底衬模拟向下的菜单投影。
pub fn menu_shadow((x, y): (f64, f64), (width, height): (f64, f64), tokens: &Tokens) -> View {
    let layers: Vec<View> = [(1.0, 2.0, 14), (3.0, 4.0, 10), (5.0, 5.0, 8),
        (7.0, 6.0, 6), (10.0, 7.0, 4), (13.0, 8.0, 3), (16.0, 9.0, 2)]
        .into_iter()
        .map(|(spread, offset, alpha)| {
            Border::new()
                .horizontal_alignment(HorizontalAlignment::Left)
                .vertical_alignment(VerticalAlignment::Top)
                .margin(Thickness::new(x - spread, y + offset - spread, 0.0, 0.0))
                .width(width + spread * 2.0)
                .height(height + spread * 2.0)
                .corner_radius(tokens.menu_corner_radius + spread)
                .background(color(Rgba::argb(alpha, 0, 0, 0)))
                .into()
        })
        .collect();
    Grid::new().children(layers).into()
}

/// Mica 需要系统与所选外观都支持。Win10 19045 下即使强制 Win11 外观也用纯色底。
pub fn backdrop(profile: ThemeProfile, tokens: &Tokens) -> WindowBackdrop {
    if profile.family.is_win11() && tokens.family.is_win11() {
        WindowBackdrop::Mica
    } else {
        WindowBackdrop::None
    }
}

/// 主浏览区域按所选观感决定何时显示滚动条，悬停和辅助功能仍由 WinUI 处理。
pub fn scrollbar_visibility(tokens: &Tokens) -> ScrollBarVisibility {
    match tokens.family {
        ThemeFamily::Win10 => ScrollBarVisibility::Visible,
        ThemeFamily::Win11 => ScrollBarVisibility::Auto,
    }
}

/// 输入框（行内重命名 / 地址栏编辑 / 搜索框）的资源覆盖。
///
/// WinUI 的 `TextBox` 一聚焦就把边框切成「2px 强调色下划线」——那是视觉状态里写死的，
/// 改 `BorderThickness` 压不住；而原生这三个输入框都是自绘的一圈 1px 实线，没有下划线。
/// 这里把聚焦态的**边框颜色**指到透明，框的外观全部交给外层自绘的 `Border`。
///
/// **只能改颜色，不能改粗细**：`TextControlBorderThemeThicknessFocused` 是
/// `ObjectAnimationUsingKeyFrames` 直接消费的值，而 Reactor 存进去的是
/// `IReference<Thickness>`，XAML 解不出来就抛 0x800F1001（"不是这个属性的合法值"），
/// 进程随即以 0xC000027b 起不来。
///
/// 选中高亮也一起指到系统蓝：`TextBox` 默认用强调色，用户换了橙色主题就会和原生
/// （固定 `#0078D4`）不一致。
pub fn text_box_overrides(tokens: &Tokens) -> ResourceOverrides {
    ResourceOverrides::new()
        .set("TextControlBorderBrushFocused", color(Rgba::argb(0, 0, 0, 0)))
        .set("TextControlSelectionHighlightColor", color(tokens.palette.focus))
}

/// 控件级资源覆盖（目前只有 `Button` 与行内重命名的 `TextBox` 支持）。
///
/// Win11 profile 返回 `None`：走 Fluent 默认值，不折腾。
pub fn button_overrides(tokens: &Tokens) -> Option<ResourceOverrides> {
    match tokens.family {
        ThemeFamily::Win11 => None,
        ThemeFamily::Win10 => Some(
            ResourceOverrides::new()
                .set("ControlCornerRadius", CornerRadius::uniform(0.0))
                // Win10 的按钮内边距比 Fluent 2 更紧
                .set("ButtonPadding", Thickness::xy(8.0, 2.0)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mica_requires_native_windows_11_and_the_windows_11_appearance() {
        let win10 = ThemeProfile::from_build(19_045).unwrap();
        let win11 = ThemeProfile::from_build(26_200).unwrap();
        let win10_tokens = Tokens::for_family(ThemeFamily::Win10);
        let win11_tokens = Tokens::for_family(ThemeFamily::Win11);

        assert_eq!(backdrop(win10, &win11_tokens), WindowBackdrop::None);
        assert_eq!(backdrop(win11, &win10_tokens), WindowBackdrop::None);
        assert_eq!(backdrop(win11, &win11_tokens), WindowBackdrop::Mica);
    }

    #[test]
    fn scrollbar_policy_follows_appearance_and_reserves_the_expanded_overlay() {
        let win10 = Tokens::for_family(ThemeFamily::Win10);
        let win11 = Tokens::for_family(ThemeFamily::Win11);

        assert_eq!(scrollbar_visibility(&win10), ScrollBarVisibility::Visible);
        assert_eq!(scrollbar_visibility(&win11), ScrollBarVisibility::Auto);
        assert_eq!(win10.scroll_overlay_gutter(), 16.0);
        assert_eq!(win11.scroll_overlay_gutter(), 16.0);
    }
}
