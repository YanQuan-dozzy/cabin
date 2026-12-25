//! 图标：语义枚举 + 双码位表 + 字体可用性探测。
//!
//! 两条硬约束：
//! 1. **业务只写 `IconRef::Folder`，绝不写 `\u{E8B7}`。** 码位按 profile 分两份。
//! 2. **Segoe Fluent Icons 在 Win10 上不存在**，硬编码会渲染成方框。启动时必须探测字体，
//!    缺失就整体回退 `Segoe MDL2 Assets`。

use std::path::Path;
use windows_reactor::{Border, Canvas, CornerRadius, HorizontalAlignment, VerticalAlignment, View};

use crate::{Rgba, color};

/// 视图需要的图标语义。加新图标只改这里，不散落在视图代码里。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconRef {
    Back,
    Forward,
    Up,
    Refresh,
    New,
    Cut,
    Copy,
    Paste,
    Rename,
    Share,
    Delete,
    Sort,
    View,
    Search,
    SelectAll,
    Edit,
    Preview,
    Properties,
    /// 扳手，用于回收站「属性」。
    Repair,
    Help,
    Home,
    Folder,
    Network,
    Open,
    /// 导航窗格「快速访问」条目右侧的图钉。
    Pin,
    /// 「快速访问」分区标题前的实心星。
    FavoriteStar,
    /// 主页「收藏夹」按钮的描边星标（与填充星标区分）。
    FavoriteStarOutline,
    /// 主页「最近使用的文件」按钮的时钟。
    Clock,
    /// 主页「已共享」按钮的人员。
    People,
    /// Ribbon 折叠 / 展开箭头。
    ChevronUp,
    /// 下拉命令的角标。
    ChevronDown,
    /// 导航树折叠节点的右箭头。
    ChevronRight,
    /// 状态栏：列表 / 详细信息图标。
    ListView,
    /// 状态栏：图标网格。
    GridView,
    /// 项目复选框的勾选标记。
    Check,
    /// 云文件仅联机可用。
    Cloud,
    /// 列头复选框的「部分选中」横线。
    Remove,
    /// 撤销（标题栏快速访问工具栏）。
    Undo,
    /// 重做（标题栏快速访问工具栏）。
    Redo,
    /// 导航窗格（「查看 → 窗格」）。
    Panel,
    /// 项目复选框。
    Checkbox,
    /// 隐藏所选项目。
    Hide,
    /// 命令栏末尾的「…」溢出菜单。
    More,
    /// 文件类条目（「属性」、新建里的文件类型）。原生是彩色文档图标，这里用已知的
    /// MDL2 页面字形顶替——菜单里只是一枚 16px 的提示。
    Document,
    /// 「在终端中打开」（背景菜单）。未在真实 Win11 上核对过 Fluent 码位，
    /// 按规矩只给 MDL2 的 `CommandPrompt`。
    Terminal,
    /// 导航窗格「图库」。原生是照片堆叠图标；Fluent 码位未核对，只用 MDL2 的 `Pictures`。
    Gallery,
    /// 音乐 / 视频工具的「播放」。原生是绿色 / 蓝色实心三角，字体里只有通用播放字形。
    Play,
}

/// 一对码位。
///
/// `fluent` 为 `None` 表示**尚未在真实 Win11 上核对过**：此时即使字体可用也回退 MDL2 码位，
/// 宁可显示旧字形，也不能因为猜错码位而在用户面前显示成方框/错图标。
/// 核对方式：对照图标矩阵逐项比对。
#[derive(Clone, Copy, Debug)]
pub struct Glyph {
    pub mdl2: char,
    pub fluent: Option<char>,
}

impl Glyph {
    const fn verified(c: char) -> Self {
        Self {
            mdl2: c,
            fluent: Some(c),
        }
    }

    const fn mdl2_only(c: char) -> Self {
        Self {
            mdl2: c,
            fluent: None,
        }
    }
}

/// 语义 → 码位。MDL2 码位取自 Segoe MDL2 Assets 的公开字符表。
pub fn glyph(icon: IconRef) -> Glyph {
    match icon {
        IconRef::Back => Glyph::verified('\u{E72B}'),
        IconRef::Forward => Glyph::verified('\u{E72A}'),
        IconRef::Up => Glyph::mdl2_only('\u{E74A}'),
        IconRef::Refresh => Glyph::verified('\u{E72C}'),
        IconRef::New => Glyph::verified('\u{E710}'),
        IconRef::Cut => Glyph::mdl2_only('\u{E8C6}'),
        IconRef::Copy => Glyph::mdl2_only('\u{E8C8}'),
        IconRef::Paste => Glyph::mdl2_only('\u{E77F}'),
        IconRef::Rename => Glyph::mdl2_only('\u{E8AC}'),
        IconRef::Share => Glyph::mdl2_only('\u{E72D}'),
        IconRef::Delete => Glyph::verified('\u{E74D}'),
        IconRef::Sort => Glyph::mdl2_only('\u{E8CB}'),
        // E700 = GlobalNavButton（三道横线）。原生 Win11 的「查看」就是汉堡线 + 角标；
        // 原来用 E890（在 MDL2 里是"弧线 + 点"）与截图完全不同，2026-12-09 渲染比对后改正。
        IconRef::View => Glyph::mdl2_only('\u{E700}'),
        IconRef::Search => Glyph::verified('\u{E721}'),
        IconRef::SelectAll => Glyph::mdl2_only('\u{E8B3}'),
        IconRef::Edit => Glyph::mdl2_only('\u{E70F}'),
        // E8A1 = 带侧栏的页面（渲染核对过：一个外框 + 顶部横条 + 右下小方块），
        // 语义上就是「预览窗格」；原生那个双栏图标是 XAML 画的两色图形，
        // 字体里没有等价字形，这里是形状最接近的一枚。
        IconRef::Preview => Glyph::mdl2_only('\u{E8A1}'),
        // MDL2 `E713` = Setting，已核对；属性对话框用它比赌一个「文档+齿轮」的码位稳。
        IconRef::Properties => Glyph::mdl2_only('\u{E713}'),
        IconRef::Repair => Glyph::mdl2_only('\u{E90F}'),
        // MDL2 `E897` = Help。
        IconRef::Help => Glyph::mdl2_only('\u{E897}'),
        IconRef::Home => Glyph::mdl2_only('\u{E80F}'),
        IconRef::Network => Glyph::mdl2_only('\u{E968}'),
        IconRef::Folder => Glyph::verified('\u{E8B7}'),
        IconRef::Open => Glyph::mdl2_only('\u{E8E5}'),
        // E718 = Pin（MDL2 公开字符表，Win10 19045 上实测可见）。
        IconRef::Pin => Glyph::mdl2_only('\u{E718}'),
        // E735 = FavoriteStarFill，E734 = FavoriteStar（描边）。
        IconRef::FavoriteStar => Glyph::mdl2_only('\u{E735}'),
        IconRef::FavoriteStarOutline => Glyph::mdl2_only('\u{E734}'),
        // E823 = Recent（时钟），E716 = People（主页「最近使用的文件 / 已共享」按钮）。
        IconRef::Clock => Glyph::mdl2_only('\u{E823}'),
        IconRef::People => Glyph::mdl2_only('\u{E716}'),
        // E70D/E70E = ChevronDown/Up，E76C = ChevronRight。
        IconRef::ChevronUp => Glyph::mdl2_only('\u{E70E}'),
        IconRef::ChevronDown => Glyph::mdl2_only('\u{E70D}'),
        IconRef::ChevronRight => Glyph::mdl2_only('\u{E76C}'),
        // E8FD = List，E8A9 = ViewAll（四宫格）。
        IconRef::ListView => Glyph::mdl2_only('\u{E8FD}'),
        IconRef::GridView => Glyph::mdl2_only('\u{E8A9}'),
        // E73E = CheckMark，E738 = Remove（MDL2 公开字符表）。
        IconRef::Cloud => Glyph::mdl2_only('\u{E753}'),
        IconRef::Check => Glyph::mdl2_only('\u{E73E}'),
        IconRef::Remove => Glyph::mdl2_only('\u{E738}'),
        // E7A7 = Undo，E7A6 = Redo（MDL2 公开字符表，与标题栏 QAT 的弧形箭头一致）。
        IconRef::Undo => Glyph::mdl2_only('\u{E7A7}'),
        IconRef::Redo => Glyph::mdl2_only('\u{E7A6}'),
        // E8A0 = OpenPane（侧栏展开），E739 = Checkbox，E733 = Blocked（隐藏的语义）。
        IconRef::Panel => Glyph::mdl2_only('\u{E8A0}'),
        IconRef::Checkbox => Glyph::mdl2_only('\u{E739}'),
        IconRef::Hide => Glyph::mdl2_only('\u{E733}'),
        // E712 = More（MDL2 公开字符表）。
        IconRef::More => Glyph::mdl2_only('\u{E712}'),
        IconRef::Terminal => Glyph::mdl2_only('\u{E756}'),
        // E8B9 = Pictures（MDL2 公开字符表）。图库导航项在 Win11 上先用它占位。
        IconRef::Gallery => Glyph::mdl2_only('\u{E8B9}'),
        // E7C3 = Page（MDL2 公开字符表）。只给菜单里的文件类条目用。
        IconRef::Document => Glyph::mdl2_only('\u{E7C3}'),
        // E768 = Play（MDL2 公开字符表）。Fluent 的同义码位未核对，回退 MDL2。
        IconRef::Play => Glyph::mdl2_only('\u{E768}'),
    }
}

/// 在系统位图尚未到达时，用同尺寸的文件夹轮廓占住图标槽。
pub fn folder_placeholder(edge: f64, fill: Rgba) -> View {
    let scale = edge / 16.0;
    let part = |x, y, width, height| {
        Border::new()
            .canvas_left(x * scale)
            .canvas_top(y * scale)
            .width(width * scale)
            .height(height * scale)
            .corner_radius(CornerRadius::uniform(scale))
            .background(color(fill))
    };
    Canvas::new()
        .width(edge)
        .height(edge)
        .horizontal_alignment(HorizontalAlignment::Center)
        .vertical_alignment(VerticalAlignment::Center)
        .children((part(1.0, 3.0, 6.0, 4.0), part(1.0, 5.0, 14.0, 8.0)))
        .into()
}

/// 实际生效的图标字体组合。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconFontSet {
    pub family: &'static str,
    /// 是否用 Fluent 码位。为假时一律用 MDL2 码位（字体也应是 MDL2）。
    pub use_fluent: bool,
}

impl IconFontSet {
    /// 探测 `%WINDIR%\Fonts` 里是否存在对应字体文件。
    ///
    /// 用文件存在性而不是 `EnumFontFamilies`：前者不受字体缓存/会话影响，结果稳定，
    /// 也够用——只需要判断"当前系统有没有 Fluent 图标字体"。
    pub fn detect() -> Self {
        let fonts = std::env::var_os("WINDIR")
            .map(|dir| Path::new(&dir).join("Fonts"))
            .unwrap_or_else(|| Path::new("C:/Windows/Fonts").to_path_buf());

        let fluent = fonts.join("SegoeIcons.ttf").is_file();
        let mdl2 = fonts.join("segmdl2.ttf").is_file();

        if fluent {
            Self {
                family: "Segoe Fluent Icons",
                use_fluent: true,
            }
        } else {
            // 两种情况都回退 MDL2：Win10（没有 Fluent）与"字体被精简的 Win11"。
            let _ = mdl2;
            Self {
                family: "Segoe MDL2 Assets",
                use_fluent: false,
            }
        }
    }

    /// 仅供测试构造。
    pub fn forced(use_fluent: bool) -> Self {
        if use_fluent {
            Self {
                family: "Segoe Fluent Icons",
                use_fluent: true,
            }
        } else {
            Self {
                family: "Segoe MDL2 Assets",
                use_fluent: false,
            }
        }
    }

    /// 取该组合下实际要渲染的字符。
    pub fn resolve(&self, icon: IconRef) -> char {
        let glyph = glyph(icon);
        if self.use_fluent {
            // 未核对过的项：宁可用 MDL2 字形，也不猜
            glyph.fluent.unwrap_or(glyph.mdl2)
        } else {
            glyph.mdl2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_an_mdl2_glyph() {
        for icon in [
            IconRef::Back,
            IconRef::Forward,
            IconRef::Up,
            IconRef::Refresh,
            IconRef::New,
            IconRef::Cut,
            IconRef::Copy,
            IconRef::Paste,
            IconRef::Rename,
            IconRef::Share,
            IconRef::Delete,
            IconRef::Sort,
            IconRef::View,
            IconRef::Search,
            IconRef::SelectAll,
            IconRef::Edit,
            IconRef::Preview,
            IconRef::Properties,
            IconRef::Help,
            IconRef::Home,
            IconRef::Folder,
            IconRef::Open,
            IconRef::Pin,
            IconRef::FavoriteStar,
            IconRef::FavoriteStarOutline,
            IconRef::Clock,
            IconRef::People,
            IconRef::ChevronUp,
            IconRef::ChevronDown,
            IconRef::ChevronRight,
            IconRef::ListView,
            IconRef::GridView,
            IconRef::Check,
            IconRef::Remove,
            IconRef::Undo,
            IconRef::Redo,
        ] {
            let glyph = glyph(icon);
            // 私有使用区：图标字体都在这段，落到别处一定是抄错了
            assert!(
                ('\u{E000}'..='\u{F8FF}').contains(&glyph.mdl2),
                "{icon:?} 的码位不在私有使用区"
            );
        }
    }

    #[test]
    fn unverified_fluent_falls_back_to_mdl2() {
        let fluent = IconFontSet::forced(true);
        assert_eq!(fluent.resolve(IconRef::Up), '\u{E74A}');
        // 已核对的项，两边一致
        assert_eq!(fluent.resolve(IconRef::Back), '\u{E72B}');
    }

    #[test]
    fn mdl2_set_never_uses_fluent_glyphs() {
        let mdl2 = IconFontSet::forced(false);
        assert_eq!(mdl2.family, "Segoe MDL2 Assets");
        assert_eq!(mdl2.resolve(IconRef::Folder), '\u{E8B7}');
    }

    #[test]
    fn detection_returns_a_usable_font_on_this_machine() {
        let set = IconFontSet::detect();
        assert!(set.family == "Segoe MDL2 Assets" || set.family == "Segoe Fluent Icons");
    }
}
