//! 尺度与配色 token。
//!
//! **业务代码里禁止出现任何颜色或尺寸字面量**——一旦出现，切 profile 就崩。
//! 所有视图只能从 `Tokens` 取值。
//!
//! 数值来源：
//! - Win10：按原生观感截图目视估算 + 10 个几何量测点。
//! - Win11：Win11 24H2（build 26200）实测：系统 API 取色 + UI Automation 量 Explorer 真实窗口几何。
//!   颜色默认值是兜底，运行时 `Theme::from_profile` 会用系统强调色覆盖。

use cabin_core::{ColumnWidths, ThemeFamily};
use cabin_core::view_mode::ViewMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a }
    }

    /// 向白色方向提亮 `amount`（0–255）。用于强调色底上的悬停态：
    /// 系统强调色每台机器不同，写死一个悬停色会在某些主题下与底色的明暗关系反掉。
    pub fn lighten(self, amount: u8) -> Self {
        let lift = |c: u8| -> u8 {
            let delta = (255 - c as u16) * amount as u16 / 255;
            (c as u16 + delta) as u8
        };
        Self {
            r: lift(self.r),
            g: lift(self.g),
            b: lift(self.b),
            a: self.a,
        }
    }

    /// 向 `target` 混合 `amount`（0–255，0 为原色、255 为目标色），alpha 保持不变。
    ///
    /// 用于自绘画面的"非活动"状态：原生在窗口失焦时把文字、列头往底色方向压一档，
    /// 而不是换成一个固定的灰——深浅两套主题下压同一比例才对得上。
    pub fn mix_toward(self, target: Self, amount: u8) -> Self {
        let mix = |from: u8, to: u8| -> u8 {
            let from = from as u32;
            let to = to as u32;
            let amount = amount as u32;
            ((from * (255 - amount) + to * amount) / 255) as u8
        };
        Self {
            r: mix(self.r, target.r),
            g: mix(self.g, target.g),
            b: mix(self.b, target.b),
            a: self.a,
        }
    }

    /// `#RRGGBB` / `#AARRGGBB` 解析，仅用于把截图取色结果搬进代码。
    pub fn hex(value: &str) -> Option<Self> {
        let hex = value.trim_start_matches('#');
        let parse = |s: &str| u8::from_str_radix(s, 16).ok();
        match hex.len() {
            6 => Some(Self::rgb(
                parse(&hex[0..2])?,
                parse(&hex[2..4])?,
                parse(&hex[4..6])?,
            )),
            8 => Some(Self::argb(
                parse(&hex[0..2])?,
                parse(&hex[2..4])?,
                parse(&hex[4..6])?,
                parse(&hex[6..8])?,
            )),
            _ => None,
        }
    }
}

/// 调色板。只放**自绘部分**用得到的颜色：系统控件跟主题走，不需要我们管。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// 窗口底色（Win10 纯色 / Win11 Mica 之下的兜底色）。
    ///
    /// Win10 资源管理器在浅色主题下**整窗是白的**：导航窗格、地址栏、列头、状态栏
    /// 都是 `#FFFFFF`，只有功能区内容区是 `#F5F6F7`。之前的 `#F3F3F3` 是旧版假设。
    pub window: Rgba,
    /// 文件列表底色。
    pub list: Rgba,
    /// 导航窗格底色，便于区分目录树和文件列表。
    pub nav_surface: Rgba,
    pub text_primary: Rgba,
    pub text_secondary: Rgba,
    pub text_disabled: Rgba,
    /// 行悬停底色。
    pub row_hover: Rgba,
    /// 行选中底色（焦点在列表上）。
    pub row_selected: Rgba,
    /// 行选中底色（焦点在别处，Explorer 会淡化）。
    pub row_selected_inactive: Rgba,
    /// 选中色带的 1px 边框。Win10 实测是 `#99D1FF`，填充 `#CCE8FF`。
    pub row_selected_border: Rgba,
    pub divider: Rgba,
    pub status_bar: Rgba,
    /// 空间不足时的驱动器容量条颜色。
    pub drive_low_space: Rgba,
    /// Win10 驱动器工具页签的强调色。
    pub drive_tools: Rgba,
    /// Win10 搜索工具页签的强调色。
    pub search_tools: Rgba,
    /// Win10「图片工具」上下文页签说明带的底色（原生实测 `#F0F182`）。
    pub picture_tools: Rgba,
    /// 导航窗格的选中色带（Win10 实测 `#D9D9D9`，不是蓝）。
    pub nav_selected: Rgba,
    /// Win11 自绘行的左侧强调条；Win10 profile 下不使用。
    pub accent_bar: Rgba,
    /// 系统强调色：「文件」页签底色与焦点框。Win10 由 `Theme` 从注册表覆盖。
    pub accent: Rgba,
    /// 强调色底上的悬停色（「文件」Backstage 菜单项）。由 `accent` 提亮得到。
    pub accent_hover: Rgba,
    /// 固定的系统蓝：导航星标、状态栏当前视图框、帮助图标。
    /// 这些控件在原生里**不跟强调色**走，始终是蓝的，别拿 `accent` 顶替。
    pub focus: Rgba,
    /// 强调色块上的文字（「文件」页签用白字）。
    pub text_on_accent: Rgba,
    /// Ribbon 内容区底色 / 文件页签右侧的灰色间隔。
    pub ribbon: Rgba,
    /// Ribbon 分组线与页签条下边界。
    pub ribbon_border: Rgba,
    /// 地址框 / 搜索框的 1px 边框。
    pub control_border: Rgba,
    /// 弹出菜单（Win11 自绘弹层）的底色。
    ///
    /// 原生是亚克力浮层，取到的是「壁纸透上来之后」的颜色；这里用接近不透明的实色近似——
    /// 自绘弹层不在 Mica 合成树里，做透明反而会露出后面的列表内容。
    pub menu_background: Rgba,
    /// 弹层四周 1px 描边（浅色下几乎看不见，但没有它圆角会糊进列表）。
    pub menu_border: Rgba,
    /// 菜单项悬停底色。Win11 是极淡的中性色，不跟随强调色。
    pub menu_hover: Rgba,
    /// 地址框左侧的文件夹小图标（原生是彩色的，这里用单色近似）。
    pub folder_icon: Rgba,
    /// 空态与占位文字。
    pub placeholder: Rgba,
}

/// 选中态的画法，两个 profile 差异最大的一处。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionStyle {
    /// Win10：直角色带，铺满整行（含列之间的空白），无指示条。
    Bar,
    /// Win11：圆角胶囊 + 左侧 3px 强调条，行内左右各留 4px 内缩。
    Pill,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandArea {
    /// Win10：`文件` + `主页 / 共享 / 查看` 三页签，可折叠。
    Ribbon,
    /// Win11：单行命令栏。
    CommandBar,
}

/// 动画时长与缓动。
///
/// Win11 的展开/选中动画普遍更长、带减速曲线；Win10 更短更硬。别指望一套曲线两边都像。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Motion {
    pub hover_ms: u32,
    pub select_ms: u32,
    /// Win11 用减速曲线，Win10 近似线性。
    pub decelerate: bool,
}

/// 亮 / 暗两套配色。与 `ThemeFamily` 正交：Win10 与 Win11 都能深色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorScheme {
    #[default]
    Light,
    Dark,
}

impl ColorScheme {
    pub fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
    }
}

/// 高对比度主题需要的系统色（`GetSysColor` 的七项）。
///
/// 只装"我们真正要用到的那几个"，不把 `SYS_COLOR_INDEX` 透进来：ui-kit 不该依赖
/// `windows` 的枚举值，测试也能自己造一组来断言对比度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemColors {
    pub window: Rgba,
    pub window_text: Rgba,
    pub gray_text: Rgba,
    pub highlight: Rgba,
    pub highlight_text: Rgba,
    pub face: Rgba,
    pub frame: Rgba,
}

/// WCAG 相对亮度（0 = 黑，1 = 白）。
///
/// 两个用途：判断一种颜色算深还是浅；在单测里算对比度（深色主题没有截图基线，只能靠数）。
pub fn luminance(color: Rgba) -> f64 {
    let channel = |value: u8| {
        let value = f64::from(value) / 255.0;
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * channel(color.r) + 0.7152 * channel(color.g) + 0.0722 * channel(color.b)
}

/// 两种颜色的 WCAG 对比度。只给单测用（`tokens` 与 `lib` 两个测试模块都要算）。
#[cfg(test)]
pub(crate) fn contrast_for_test(left: Rgba, right: Rgba) -> f64 {
    let (a, b) = (luminance(left), luminance(right));
    let (high, low) = if a > b { (a, b) } else { (b, a) };
    (high + 0.05) / (low + 0.05)
}

impl Palette {
    /// 高对比度调色板：**一处都不自己配色**，只决定"哪个位置用哪个系统色"。
    ///
    /// 高对比度用户依赖的正是他选的那套配色（黑底白字、白底黑字、大字号）。
    /// 我们自作主张调色，等于把无障碍设置当摆设。
    fn high_contrast(colors: SystemColors) -> Self {
        Self {
            window: colors.window,
            list: colors.window,
            nav_surface: colors.window,
            text_primary: colors.window_text,
            // 次要文字不降亮度：对比度模式下"淡一点"就是看不见。
            text_secondary: colors.window_text,
            text_disabled: colors.gray_text,
            row_hover: colors.face,
            row_selected: colors.highlight,
            row_selected_inactive: colors.highlight,
            row_selected_border: colors.highlight,
            divider: colors.frame,
            status_bar: colors.window,
            drive_low_space: colors.window_text,
            drive_tools: colors.highlight,
            search_tools: colors.highlight,
            // 高对比度不自己配色：说明带用窗口面底色 + 窗口文字色。
            picture_tools: colors.face,
            nav_selected: colors.highlight,
            accent_bar: colors.highlight,
            accent: colors.highlight,
            accent_hover: colors.highlight,
            // 焦点框用文字色：在任意配色下都保证可见。
            focus: colors.window_text,
            text_on_accent: colors.highlight_text,
            ribbon: colors.face,
            ribbon_border: colors.frame,
            control_border: colors.frame,
            folder_icon: colors.window_text,
            placeholder: colors.gray_text,
            menu_background: colors.window,
            menu_border: colors.frame,
            menu_hover: colors.highlight,
        }
    }
}

/// 客户区主体各槽位的实际宽度（DIP）。隐藏窗格的宽度为零。
#[derive(Clone, Copy, Debug)]
pub struct BodyPaneWidths {
    pub navigation: f64,
    pub files: f64,
    pub side: f64,
    pub nav_divider: f64,
    pub side_divider: f64,
}

/// 文件网格的一格。宽高包含外边距，虚拟列表和格子内容共用这组尺寸。
#[derive(Clone, Copy, Debug)]
pub struct IconCellLayout {
    pub mode: ViewMode,
    pub network: bool,
    pub width: f64,
    pub height: f64,
    pub icon_side: f64,
    pub gutter: f64,
    pub padding: f64,
}

/// 首选窗格宽度。拖动收起时只给恢复按钮留位置。
#[derive(Clone, Copy, Debug)]
pub enum PaneWidth {
    Hidden,
    Collapsed,
    Open(f64),
}

#[derive(Clone, Copy, Debug)]
pub struct Tokens {
    pub family: ThemeFamily,
    /// 实际生效的亮 / 暗配色。
    pub scheme: ColorScheme,
    /// 配色来自系统高对比度主题（`GetSysColor`），而不是我们自配的两套。
    ///
    /// 高对比度下 `scheme` 只是"看起来像深还是浅"的记录，真正的颜色全部由系统给；
    /// UI 据此决定窗口主题要用 `System`（让 XAML 控件也用系统色）。
    pub high_contrast: bool,
    pub palette: Palette,

    // —— 几何 ——
    /// 自绘行的圆角。Win10 = 0，Win11 = 4。
    pub corner_radius: f64,
    /// 文件列表的**视觉行高**——也就是选中胶囊自己的高度，不含行间距。
    /// **最容易看出来的一个数**。
    pub row_height: f64,
    /// 相邻两行之间的透明间距。Win11 原生行是 31 高的胶囊、行距 37，上下各留 3；
    /// Win10 的色带铺满整行，没有间距。
    ///
    /// 不要把它加进 `row_height`：行容器一旦按行距定高，胶囊就跟着变厚（这正是之前的 bug）。
    pub row_gap: f64,
    /// 设置窗口里左侧标签列的宽度（DIP）。选项按钮从左列右侧开始排。
    pub settings_label_width: f64,
    /// 列头高度。
    pub header_height: f64,
    /// 导航窗格行高（比文件列表更紧凑）。
    pub nav_row_height: f64,
    pub nav_width: f64,
    /// 导航名称可换行时，行高只作为下限，深层缩进也要为名称留出空间。
    pub nav_wrap_labels: bool,
    /// 主体窗格分隔线的抓取范围和三个窗格的拖动下限（DIP）。
    pub pane_resize_handle: f64,
    /// 收起后恢复按钮的宽度，以及从最小宽度继续拖动时触发收起的位移。
    pub pane_restore_handle: f64,
    pub pane_collapse_slop: f64,
    pub nav_min_width: f64,
    pub files_min_width: f64,
    pub side_min_width: f64,
    /// 导航项字号。单独控制，避免影响工具栏和对话框。
    pub nav_font_size: f64,
    /// 导航树顶部给第一组留下的空间。
    pub nav_top_padding: f64,
    /// 快速访问与下方命名空间之间的留白。
    pub nav_group_gap: f64,
    /// 文件视图正文的字号，各布局共用。
    pub file_font_size: f64,
    /// 详细信息列头的字号。Win10 列头比正文小一档。
    pub details_header_font_size: f64,
    /// 详细信息列头和元数据单元格共同使用的水平内边距。
    pub details_column_padding: f64,
    /// 详细信息行里的图标显示尺寸。Shell 位图仍按视图档位取超采样图。
    pub details_row_icon_size: f64,
    /// 预览窗格宽度（DIP）。
    pub preview_width: f64,
    /// 预览窗格内边距。
    pub preview_padding: f64,
    /// 音频预览的播放控件高度（DIP）。
    pub preview_audio_height: f64,
    /// 详细信息窗格宽度（DIP）。
    ///
    /// 与预览窗格同一个右侧槽位，但不需要留图片空间，所以窄一些；
    /// 再窄「修改日期: 2026/11/17 17:40」会被截成省略号。
    pub details_width: f64,
    /// 自适应详细信息窗格可扩张到的最大宽度。
    pub details_width_max: f64,
    /// 详细信息窗格左侧那枚图标（原生 48 DIP）。
    pub details_icon_size: f64,
    /// 详细信息窗格顶部预览区的高度（原生约 168 DIP，图标居中）。
    pub details_preview_height: f64,
    /// 详细信息窗格里的文件名字号（比正文大一档）。
    pub details_title_size: f64,
    /// 详细信息窗格里「标签：」那一列的宽度。
    pub details_label_width: f64,
    /// 属性对话框左侧标签列宽。
    pub property_label_width: f64,
    /// 快捷键表每栏中键位的基准宽度。窗口变窄时按比例收缩。
    pub shortcut_key_width: f64,
    /// 弹窗正文的最大宽度，不含原生弹窗边框和内边距。
    pub dialog_body_width: f64,
    /// 弹窗可滚动正文的最大高度。
    pub dialog_body_max_height: f64,
    /// 原生弹窗为边框和左右内边距预留的宽度。
    pub dialog_horizontal_insets: f64,
    /// 为原生弹窗的标题、按钮栏、内边距和窗口边界预留的高度。
    pub dialog_vertical_insets: f64,
    /// 快捷键表左右两栏之间的间距。
    pub shortcut_column_gap: f64,
    /// 列头拖拽手柄的命中宽度（视觉上只画 1px 分隔线）。
    pub column_resize_handle: f64,
    /// 列头右侧筛选箭头的宽度（悬停时出现，原生约 16 DIP）。
    pub column_filter_arrow: f64,
    /// 命令区总高（Win10 是展开的 Ribbon）。M0 只实现单行命令栏，用 `toolbar_height`。
    pub command_area_height: f64,
    /// Ribbon 页签条高度（仅 Win10 profile 使用）。
    pub ribbon_tab_height: f64,
    /// Ribbon 内容区高度（仅 Win10 profile 使用）。
    pub ribbon_content_height: f64,
    /// Ribbon 大按钮的宽 / 高。
    pub ribbon_button_width: f64,
    pub ribbon_button_height: f64,
    /// Ribbon 中按钮（图标在上、单行文字）的宽度。
    pub ribbon_medium_width: f64,
    /// Ribbon 小按钮（16px 图标在左、文字在右）的高度。
    pub ribbon_small_height: f64,
    /// Ribbon 按钮标签字号。Win10 功能区标签比正文小一号（实测 11px），
    /// 用 12 会让「新建文件夹」在 76px 的按钮里折成 4+1 两行。
    pub ribbon_label_size: f64,
    /// Ribbon 分组标题占用的高度（底部的「剪贴板 / 组织 / …」）。
    pub ribbon_group_label_height: f64,
    /// 「文件」页签的宽度；标准页签紧贴其后排列，中间不留间隔。
    pub ribbon_file_tab_width: f64,
    /// Win10「文件」Backstage 菜单左侧强调色栏的宽度。
    pub backstage_width: f64,
    /// Backstage 菜单项（含顶部返回箭头）的行高。
    pub backstage_item_height: f64,
    /// Ribbon 页签选中指示条粗细。
    pub ribbon_tab_indicator: f64,
    /// Ribbon 按钮里的图标字号。
    pub ribbon_icon_size: f64,
    /// 单行命令栏 / 地址栏高度。两个 profile 都用这一档。
    pub toolbar_height: f64,
    /// 地址栏左侧导航按钮（后退 / 前进 / 向上）的命中边长。
    ///
    /// 必须单独存：地址栏行高里还有上下留白，用「行高 - 间距」推会在行高按截图
    /// 调大之后把按钮一起放大（Win11 实测行高 60、按钮仍是 40）。
    pub address_arrow_size: f64,
    /// 地址框 / 搜索框高度（Win10 实测 23）。
    pub address_box_height: f64,
    /// 地址栏左右留白。
    ///
    /// 两个 profile 差一倍：Win10 的箭头只有 27 宽、贴着窗口边（实测左 6），
    /// Win11 的箭头 40 宽、还要和搜索框右边缘对齐（实测左 14、右 15）。
    pub address_leading: f64,
    /// 地址栏导航按钮之间的间距，也用来分隔「箭头组 → 地址框」。
    ///
    /// 实测图标中心距：Win10 30（按钮 27 + 3）、Win11 60（按钮 40 + 20）。
    /// 用 0 会让 Win11 的四个箭头挤成一团，和截图差 120px。
    pub address_nav_spacing: f64,
    /// 地址框和搜索框之间的留白，与导航按钮间距分别控制。
    pub address_search_gap: f64,
    /// 地址栏面包屑路径的字号。
    pub address_font_size: f64,
    /// 路径段右侧的子文件夹菜单按钮宽度。
    pub address_crumb_chevron_width: f64,
    /// 地址栏导航按钮的字形尺寸。
    pub address_icon_size: f64,
    /// WinUI 搜索输入框的默认字号，用于估算占位文字。
    pub search_placeholder_font_size: f64,
    /// WinUI 搜索输入框的左右内边距之和，用于扣除不可排文字的空间。
    pub search_text_horizontal_padding: f64,
    /// 地址栏右侧搜索框宽度。
    pub search_width: f64,
    /// 状态栏右侧视图切换按钮的边长。
    pub status_toggle_size: f64,
    pub status_bar_height: f64,
    /// 状态栏项目数和选中摘要的字号。
    pub status_font_size: f64,
    /// 状态栏「总数 / 选中数 / 合计大小」段落间距。
    pub status_segment_spacing: f64,
    /// 文件操作进度卡片的宽度（DIP）。原生进度框约 330–380，太窄会把项目名截没。
    pub progress_card_width: f64,
    /// 进度卡片距窗口右侧与状态栏上方的留白。
    pub progress_card_margin: f64,
    /// 进度卡片内边距。
    pub progress_card_padding: f64,
    /// 进度卡片内各行之间的间距。
    pub progress_card_gap: f64,
    /// 进度条高度（原生约 4 DIP）。
    pub progress_bar_height: f64,
    /// 行内左右内缩（Win11 的胶囊要内缩，Win10 不缩）。
    pub row_inset: f64,
    /// 列表左侧留白：Win10 列头/首列从导航窗格右侧再缩进 18px。
    pub list_inset: f64,
    /// 行内重命名框的高度（DIP）。
    ///
    /// 原生实测 20–21：比行高矮一档，上下各留一点点。再高就盖住相邻行，
    /// 再矮就会裁到字（输入框自带上下内边距，见 `rename_edit_height`）。
    pub rename_box_height: f64,
    /// 重命名框里文字与边框之间的空白（DIP，左右各一份）。原生只有 3px。
    pub rename_box_inset: f64,
    /// 重命名框的最小宽度（DIP）。单字名也要看得出那是个输入框。
    pub rename_box_min_width: f64,
    /// 重命名框文字右侧的余量（DIP）：留给光标和选区，也吸收文字宽度估算的误差。
    pub rename_box_caret_room: f64,
    /// 重命名输入框自身的高度（DIP）。
    ///
    /// Reactor 0.108 改不了 `TextBox.Padding`/`FontSize`，它自带「上 5 下 6 内边距 +
    /// 14px 字号」，高度不到 30 就会把文字裁掉（这正是之前的 bug：19px 的框里只露出
    /// 半行字）。所以让输入框比视觉框高一圈、垂直居中，多出来的部分透明。
    pub rename_edit_height: f64,
    /// WinUI `TextBox` 模板的左内边距（DIP）。
    ///
    /// 原生框只有 3px 内缩，这里用负 margin 把它抵掉，否则文字会离边框 10px。
    pub rename_edit_inset: f64,
    /// 详细信息是否使用固定列宽（Win10 原生列不撑满窗口，右侧留白）。
    pub list_columns_fixed: bool,
    /// Win11 回收站有单独的名称列缩进和类型列标题，不能通过列宽猜测所在位置。
    pub recycle_bin_columns: bool,
    /// 空态 / 错误文案距列表顶部的距离。原生在列表顶部约 10px，不是垂直居中
    /// （build-plan §1.9）。
    pub empty_state_top: f64,
    /// 空态里的操作按钮（重试 / 打开父目录）高度。
    pub state_button_height: f64,
    /// 行首项目复选框的边长。
    pub checkbox_size: f64,
    /// 此电脑页：文件夹平铺格的宽 / 高与图标边长（A01 实测 48px 图标）。
    pub this_pc_tile_width: f64,
    pub this_pc_tile_height: f64,
    pub this_pc_icon_size: f64,
    /// 此电脑页：驱动器条目的宽度与容量条尺寸。
    pub drive_tile_width: f64,
    /// 紧凑视图下估算列数的最小宽度，独立于平铺。
    pub device_list_width: f64,
    /// 平铺的容量条比图标视图里的容量条更高。
    pub drive_tile_bar_height: f64,
    /// 设备和驱动器共用的卡片高度。
    pub this_pc_device_height: f64,
    pub drive_bar_width: f64,
    pub drive_bar_height: f64,
    /// 此电脑页的分组标题高度（「文件夹 (7)」那一行）。
    pub group_header_height: f64,
    /// 此电脑页的分组标题字号。
    pub this_pc_group_font_size: f64,
    /// 主页「最近使用的文件」表格的账户 / 活动列宽（原生这两列接账号服务，固定宽度）。
    pub home_account_width: f64,
    pub home_activity_width: f64,
    /// Win10 快速访问与 Win11 此电脑平铺的文字大小。
    pub tile_font_size: f64,
    /// 设备平铺图标的边长和图文间距。
    pub device_icon_size: f64,
    pub device_icon_gap: f64,
    /// 快速访问的文件夹图标边长。
    pub home_icon_size: f64,
    /// Win10 最近文件的单行高度与图标边长。
    pub home_recent_height: f64,
    pub home_recent_icon_size: f64,
    /// 快速访问卡片高度，包含名称、位置和固定图钉。
    pub home_tile_height: f64,
    /// 快速访问卡片宽度，不含列间距。
    pub home_tile_width: f64,
    /// 导航窗格根级图标的左边距。
    pub nav_indent: f64,
    /// 导航树每深一级增加的缩进。
    pub nav_child_indent: f64,
    /// 导航树展开箭头占用的宽度（箭头本身 12–16px，留出点击区）。
    pub nav_chevron_size: f64,
    /// 导航窗格图标边长。
    pub nav_icon_size: f64,
    /// 原生 Explorer 的滚动条留白。WinUI `ScrollViewer` 布局用 `scroll_overlay_gutter()`。
    pub scroll_gutter: f64,
    /// 「列表」视图的行高。截图实测比详细信息高得多（34 DIP）。
    pub list_row_height: f64,
    /// 「列表」视图的图标边长。Win10 实测约 32 DIP（16px 图标的上一档）。
    pub list_icon_size: f64,
    /// 搜索结果同时显示名称、位置和元数据，固定行高便于虚拟滚动和框选。
    pub search_result_row_height: f64,
    /// 搜索结果左侧复选框与图标共用的内缩区。
    pub search_result_inset: f64,
    /// 搜索结果名称比下方位置和元数据大一档。
    pub search_result_name_size: f64,
    /// 「列表」视图按文件名估算出的列宽上下限。
    pub list_column_min: f64,
    pub list_column_max: f64,
    /// 「内容」视图一列的宽度（32px 图标 + 名称 + 日期 / 类型 / 大小）。
    pub content_column_width: f64,
    /// 行内图标与文件名之间的间距。
    pub icon_gap: f64,
    /// 取图标位图时的超采样倍数。
    ///
    /// `ViewMode::icon_size` 是 DIP；位图必须按物理像素取，否则 200% DPI 下 16px 图标
    /// 被拉成糊块。2.0 覆盖到 200%，更高的缩放会让缓存条目翻倍而收益很小。
    pub icon_supersample: f64,
    /// 详细信息视图的默认列宽（DIP）。Win11 名称列可按视口自动缩窄。
    pub col_name_width: f64,
    pub col_date_width: f64,
    /// 系统「拍摄日期」列的默认宽度。只有图片等带该属性的文件有值，格式与日期列一致。
    pub col_taken_width: f64,
    /// 系统「评级」列的默认宽度。五颗星的字形宽度，再宽只会留白。
    pub col_rating_width: f64,
    pub col_type_width: f64,
    pub col_size_width: f64,
    /// 搜索结果的「路径」列宽度。只在列表装的是搜索结果时出现。
    ///
    /// 原生这一列可以拖动、可以排序；这里先给固定宽度：搜索结果的文件名通常很短，
    /// 而路径才是判断"在哪"的依据，给足 280 比让用户去拖更实用。
    pub col_path_width: f64,
    /// 系统属性列（标记 / 作者 / 标题）的默认宽度。只在「选择详细信息」打开时出现。
    pub col_tags_width: f64,
    pub col_authors_width: f64,
    /// 标题通常比标记 / 作者长（是文档标题而不是短标签），默认给得更宽。
    pub col_title_width: f64,
    /// 系统「版权」/「艺术家」/「专辑」列的默认宽度。都是文本属性，给到能看全一两个词。
    pub col_copyright_width: f64,
    pub col_artist_width: f64,
    pub col_album_width: f64,
    /// 系统「时长」列。`00:00:00` 固定八字符，无需太宽。
    pub col_duration_width: f64,
    /// 回收站「原位置」列。一个完整路径，默认宽度要够看到盘符与末级目录。
    pub col_origin_width: f64,
    /// 回收站「删除日期」列，与修改日期同宽。
    pub col_deleted_width: f64,
    /// 「访问日期」列，与修改日期同宽。
    pub col_accessed_width: f64,
    /// 「属性」列。原生写成「只读、隐藏」这类短词，给到能看全两三个标记。
    pub col_attributes_width: f64,
    /// 「备注」「主题」列。都是自由文本、常被截断，给到能看清开头几个字。
    pub col_comments_width: f64,
    pub col_subject_width: f64,
    pub col_shared_width: f64,
    pub col_shared_with_width: f64,
    pub col_status_width: f64,
    /// 追加系统属性列（分辨率 / 相机 / 音频 / 文档 / 版本）的默认宽度。
    ///
    /// 这些列都是自由文本、内容长度差异大，共用一个默认宽度而不是逐列拍一个数：
    /// 用户拖动后按列记住（`ColumnWidths`），双击列头按实际文本自适应。
    pub col_property_width: f64,

    // —— 标题栏（两套 profile 都扩展客户区）——
    /// 自绘标题栏占用的高度（DIP）。0 表示用系统标题栏（当前没有 profile 走这条路）。
    ///
    /// Win10 是 32（`TitleBarHeightOption::Standard`），标题栏里放快速访问工具栏；
    /// Win11 是 48（`Tall`），标签条整个搬进标题栏（对照 Win11 实际窗口）。
    /// 那部分高度进入了客户区，算可视行数时要扣掉，否则 PageUp/PageDown 会多翻一行。
    pub title_bar_height: f64,
    /// 快速访问工具栏按钮的边长（DIP）。
    ///
    /// 标题栏高度由系统给出（96 DPI 下 31），按钮必须比它矮一档，
    /// 否则上下各留 0，视觉上顶到标题文字。
    pub qat_button_size: f64,
    /// 快速访问工具栏的图标字号，与命令栏同档。
    pub qat_icon_size: f64,
    /// 标题栏右端不许当拖动区的一条（DIP）：设置齿轮 + 三个系统标题按钮。
    ///
    /// `WM_NCHITTEST` 的兜底只在「QAT 右侧、这条左边」的中间段生效——那一段只有
    /// 标题文字，拖动它没有任何歧义；齿轮与最小化 / 最大化 / 关闭必须留给框架，
    /// 否则点一下变成拖窗。Win10 的三个按钮各 46 DIP，齿轮 26 + 6 内边距。
    pub caption_buttons_width: f64,

    // —— Win11 标签条（标题栏内）与命令栏 ——
    /// 标签条高度。要矮于 `title_bar_height`，否则标签会把标题栏撑高、
    /// 盖住系统标题按钮那一行。
    pub tab_strip_height: f64,
    /// 标签条离窗口左侧的起点，与标题栏点击区域一致。
    pub tab_strip_inset: f64,
    /// 单个标签的最大宽度（DIP）。build 26200 单个标签实测约 300。
    pub tab_max_width: f64,
    /// 标签条末尾「+」按钮占的宽度。
    pub tab_add_width: f64,
    /// Win11 命令栏按钮的宽度（纯图标那组用这个作命中区）。
    pub command_button_width: f64,
    /// Win11 命令栏按钮的高度。
    pub command_button_height: f64,
    /// Win11 命令栏里同一组按钮的间距（实测相邻图标中心距 60 = 40 + 20）。
    pub command_button_spacing: f64,
    /// 带文字的命令按钮单侧留白。
    pub command_label_padding: f64,
    /// 单行命令栏的文字字号。
    pub command_label_font_size: f64,
    /// 命令按钮下拉箭头的字形大小。
    pub command_chevron_size: f64,
    /// Win11 命令栏线条图标的画布边长。
    pub command_icon_box: f64,
    /// 命令栏分组之间的竖线高度。
    pub command_separator_height: f64,
    /// 1px 细线宽度（命令栏分组竖线这类纯分隔用）。
    pub hairline_width: f64,

    // —— Win11 弹出菜单（自绘弹层）——
    /// 菜单最小 / 最大宽度。原生按最长一项撑开，超长项夹到最大值后截断。
    pub menu_min_width: f64,
    pub menu_max_width: f64,
    /// 菜单项行高（原生 32）。
    pub menu_item_height: f64,
    /// 文字折成两行时的菜单项行高（不画省略号，放不下就多占一行）。
    pub menu_wrapped_item_height: f64,
    /// 面板四边内边距。
    pub menu_padding: f64,
    /// 菜单项左右内边距。
    pub menu_item_padding: f64,
    /// 图标列宽度。
    pub menu_icon_size: f64,
    /// 标记列到图标列的距离。为零时标记与图标共用一列。
    pub menu_mark_slot: f64,
    /// 图标列与文字之间的间距。
    pub menu_icon_gap: f64,
    /// 面板圆角 / 菜单项悬停圆角。
    pub menu_corner_radius: f64,
    pub menu_item_corner_radius: f64,
    /// 分隔线占的总高度（含上下留白）。
    pub menu_separator_height: f64,
    pub menu_font_size: f64,
    /// 弹层与窗口边缘的最小留白，也是「放不下就翻到另一侧」的判据。
    pub menu_anchor_margin: f64,
    /// 子菜单相对父面板右边缘的重叠量。
    pub menu_submenu_overlap: f64,

    // —— 命令面板（B1）——
    /// 面板宽度；窄窗口按 `viewport - 2 * menu_anchor_margin` 夹回来。
    pub palette_width: f64,
    /// 面板距客户区顶端的距离。
    pub palette_top: f64,
    /// 一次最多展示多少条结果。多出的靠输入收窄，不做纵向滚动。
    pub palette_max_rows: usize,

    // —— 字体 ——
    /// 字体缩放倍率（用户设置的字号档位）。`1.0` 是设计基准。
    ///
    /// 单独记一份是为了让测试和调用方能看出"这套 token 被缩放过"，而不是靠比较字号反推。
    pub text_scale: f64,
    /// 紧凑视图是否生效。只影响文件区的行距与图标格子，导航 / 命令栏 / 窗格不变。
    pub compact: bool,
    pub font_ui: &'static str,
    pub font_size_ui: f64,
    pub font_size_secondary: f64,
    /// 命令栏图标字号。Explorer 在 Win10/11 都用 16。
    pub font_size_icon: f64,
    pub icon_font: &'static str,

    // —— 形态 ——
    pub selection_style: SelectionStyle,
    pub command_area: CommandArea,
    pub motion: Motion,
}


mod metrics;
mod profiles;
mod win10;
mod win11;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win10_profile_is_square_and_compact() {
        let tokens = Tokens::for_family(ThemeFamily::Win10);
        assert_eq!(tokens.corner_radius, 0.0);
        assert_eq!(tokens.selection_style, SelectionStyle::Bar);
        assert!(tokens.row_height < Tokens::for_family(ThemeFamily::Win11).row_height);
        assert_eq!(tokens.command_area, CommandArea::Ribbon);
    }

    #[test]
    fn win11_profile_is_rounded_and_roomier() {
        let tokens = Tokens::for_family(ThemeFamily::Win11);
        assert!(tokens.corner_radius > 0.0);
        assert_eq!(tokens.selection_style, SelectionStyle::Pill);
        assert!(tokens.row_inset > 0.0);
        assert!(tokens.motion.select_ms > 0);
        // 标签条嵌在标题栏里（build 26200 实测标题区 50、标签 40）：
        // 标题栏必须有高度，标签条又要矮于它，否则会把系统标题按钮挤下去。
        assert!(tokens.title_bar_height > 0.0);
        assert!(tokens.tab_strip_height < tokens.title_bar_height);
    }

    #[test]
    fn dialog_body_fits_both_profiles_and_reserves_native_buttons() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            for scale in [0.9, 1.0, 1.15, 1.3] {
                let tokens = Tokens::for_family(family).with_text_scale(scale);
                assert_eq!(tokens.dialog_body_limits(1280.0, 800.0), (480.0, 420.0));
                assert_eq!(tokens.dialog_body_limits(400.0, 360.0), (348.0, 200.0));
                assert_eq!(tokens.dialog_body_limits(800.0, 320.0), (480.0, 160.0));
                assert_eq!(tokens.dialog_body_limits(0.0, 0.0), (0.0, 0.0));
            }
        }
    }

    #[test]
    fn win11_row_pitch_is_pill_plus_gap() {
        let tokens = Tokens::for_family(ThemeFamily::Win11);
        // 原生 build 26200 实测：胶囊 31、行距 37（上下各 3px 透明间隙）。
        // 这两件事必须分开存，否则行容器按行距定高会把胶囊一起撑厚。
        assert_eq!(tokens.row_height, 31.0);
        assert_eq!(tokens.row_pitch(), 37.0);
        assert!(tokens.row_height < tokens.row_pitch());
    }

    #[test]
    fn win11_automatic_details_name_width_keeps_space_after_the_last_column() {
        let win11 = Tokens::for_family(ThemeFamily::Win11);
        let win10 = Tokens::for_family(ThemeFamily::Win10);
        assert_eq!(win11.automatic_details_name_width(500.0), win11.col_name_width);
        assert_eq!(win11.automatic_details_name_width(220.0), 220.0);
        assert_eq!(win11.automatic_details_name_width(0.0), ColumnWidths::MIN);
        assert_eq!(win10.automatic_details_name_width(220.0), win10.col_name_width);
    }

    #[test]
    fn win10_rows_have_no_gap() {
        let tokens = Tokens::for_family(ThemeFamily::Win10);
        assert_eq!(tokens.row_gap, 0.0, "Win10 色带铺满整行，行间不留缝");
        assert_eq!(tokens.row_pitch(), tokens.row_height);
    }

    #[test]
    fn hex_parsing() {        assert_eq!(Rgba::hex("#CCE8FF"), Some(Rgba::rgb(0xCC, 0xE8, 0xFF)));
        assert_eq!(
            Rgba::hex("80FF0000"),
            Some(Rgba::argb(0x80, 0xFF, 0x00, 0x00))
        );
        assert_eq!(Rgba::hex("#12345"), None);
    }

    /// 深色没有截图基线可比，所以用对比度兜底：字看不清的深色主题等于没做。
    #[test]
    fn both_schemes_keep_text_readable_on_their_own_backgrounds() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            for scheme in [ColorScheme::Light, ColorScheme::Dark] {
                let tokens = Tokens::for_family_scheme(family, scheme);
                let palette = tokens.palette;
                assert!(
                    contrast_for_test(palette.text_primary, palette.list) >= 7.0,
                    "{family:?}/{scheme:?} 主文字对比度不足"
                );
                assert!(
                    contrast_for_test(palette.text_secondary, palette.list) >= 4.5,
                    "{family:?}/{scheme:?} 次要文字对比度不足"
                );
                assert!(
                    contrast_for_test(palette.placeholder, palette.list) >= 3.0,
                    "{family:?}/{scheme:?} 占位文字太淡"
                );
                assert!(
                    contrast_for_test(palette.text_on_accent, palette.accent) >= 3.5,
                    "{family:?}/{scheme:?} 强调色底上的文字看不清"
                );
                assert!(
                    contrast_for_test(palette.divider, palette.list) >= 1.1,
                    "{family:?}/{scheme:?} 分隔线完全看不见"
                );
            }
        }
    }

    #[test]
    fn dark_scheme_is_actually_dark_and_light_is_actually_light() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let dark = Tokens::for_family_scheme(family, ColorScheme::Dark);
            let light = Tokens::for_family_scheme(family, ColorScheme::Light);
            assert!(luminance(dark.palette.window) < 0.2, "{family:?} 深色底不够深");
            assert!(luminance(dark.palette.list) < 0.2);
            assert!(luminance(light.palette.list) > 0.7, "{family:?} 浅色底不够浅");
            assert_eq!(dark.scheme, ColorScheme::Dark);
            assert_eq!(light.scheme, ColorScheme::Light);
            // 几何必须完全一致：深色只换颜色，不该顺手改行高。
            assert_eq!(dark.row_height, light.row_height);
            assert_eq!(dark.nav_width, light.nav_width);
            assert_eq!(dark.col_name_width, light.col_name_width);
        }
    }

    /// `for_family` 保持旧语义（浅色），否则既有调用点会突然变深。
    #[test]
    fn for_family_defaults_to_light() {
        assert_eq!(
            Tokens::for_family(ThemeFamily::Win11).scheme,
            ColorScheme::Light
        );
    }

    #[test]
    fn icon_px_follows_view_mode_and_scale() {
        let tokens = Tokens::for_family(ThemeFamily::Win11);
        // 详细信息 16 DIP × 2 倍超采样
        assert_eq!(tokens.icon_px(ViewMode::Details), 32);
        // Win10 列表视图是 32 DIP 图标，位图要按 64px 取，不能沿用 16 DIP。
        assert_eq!(Tokens::for_family(ThemeFamily::Win10).icon_px(ViewMode::List), 64);
        assert_eq!(tokens.icon_px(ViewMode::List), 32);
        // 超大图标封顶 256：再大只会把 PNG 与内存翻倍
        assert_eq!(tokens.icon_px(ViewMode::ExtraLargeIcons), 256);
        assert_eq!(tokens.icon_px(ViewMode::LargeIcons), 192);
        assert!(tokens.icon_px(ViewMode::Details) < tokens.icon_px(ViewMode::LargeIcons));
    }

    #[test]
    fn icon_cells_grow_with_icon_size() {
        let tokens = Tokens::for_family(ThemeFamily::Win11);
        let medium = tokens.icon_cell(ViewMode::MediumIcons);
        let large = tokens.icon_cell(ViewMode::LargeIcons);
        let extra = tokens.icon_cell(ViewMode::ExtraLargeIcons);
        assert!(medium.0 < large.0 && large.0 < extra.0);
        assert!(medium.1 < large.1 && large.1 < extra.1);
        assert!(tokens.icon_cell(ViewMode::SmallIcons).0 > 0.0);
        assert!(tokens.icon_cell(ViewMode::Tiles).0 > tokens.icon_cell(ViewMode::Tiles).1);
    }

    #[test]
    fn every_icon_size_fits_two_full_name_lines_after_borders_and_spacing() {
        let system_scale = crate::text_measure::system_text_scale();
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            for size in cabin_core::TextSize::ALL {
                let base = Tokens::for_family(family).with_text_scale(size.scale());
                let compact = base.with_compact_layout();
                for mode in [
                    ViewMode::SmallIcons, ViewMode::MediumIcons,
                    ViewMode::LargeIcons, ViewMode::ExtraLargeIcons,
                ] {
                    assert!(compact.icon_cell(mode).1 < base.icon_cell(mode).1);
                    for tokens in [base, compact] {
                        let cell = tokens.icon_cell_layout(mode, false);
                        let (width, height) = tokens.icon_cell(mode);
                        let edges = 2.0 * (cell.gutter + tokens.hairline_width + cell.padding);
                        let available = height - edges - cell.icon_side - tokens.icon_gap;
                        let line = (tokens.icon_name_line_height() * system_scale).ceil();
                        assert!(width - edges >= cell.icon_side);
                        assert!(line >= (tokens.file_font_size * system_scale * 1.4).ceil());
                        assert!(
                            available >= 2.0 * line,
                            "{family:?} {mode:?} {size:?} compact={}: {available} DIP 不够两行",
                            tokens.compact,
                        );
                    }
                }
            }
        }
    }

    /// Win11 大图标格子的高度要覆盖放大后的图标位与两行名称；图库与图片文件夹都用这一档。
    #[test]
    fn win11_large_icon_cell_keeps_two_name_lines_visible() {
        for scale in [1.0, 1.3, 1.6] {
            let tokens = Tokens::for_family(ThemeFamily::Win11).with_text_scale(scale);
            let (_, height) = tokens.icon_cell(ViewMode::LargeIcons);
            // 与 icon_cell_view 对齐：gutter 2×(g/2) + 内边距 2g + 图标/名称间距 g，
            // 再加放大 1.5g 的图标位。
            let icon_side = ViewMode::LargeIcons.icon_size() as f64 + tokens.icon_gap * 1.5;
            let fixed = icon_side + tokens.icon_gap * 4.0;
            let name_height = height - fixed;
            let two_lines = tokens.file_font_size * 1.4 * 2.0;
            assert!(
                name_height + 1e-9 >= two_lines,
                "scale {scale}: 名称区只有 {name_height}，两行需要 {two_lines}"
            );
        }
    }

    #[test]
    fn rows_per_screen_never_returns_zero() {
        let tokens = Tokens::for_family(ThemeFamily::Win11);
        assert!(tokens.rows_per_screen(800.0) > 10);
        assert!(tokens.rows_per_screen(0.0) >= 1);
    }

    #[test]
    fn win10_details_use_fixed_columns_and_compact_shell() {
        let win10 = Tokens::for_family(ThemeFamily::Win10);
        assert!(win10.list_columns_fixed, "Win10 列宽不能被 STAR 撑满");
        assert_eq!(win10.col_name_width, 257.0);
        assert_eq!(
            win10.col_name_width
                + win10.col_date_width
                + win10.col_type_width
                + win10.col_size_width
                + win10.list_inset,
            619.0,
            "截图里列区域到 x≈775 结束，右侧留白"
        );
        assert!(win10.nav_width < 200.0, "Win10 导航窗格比旧假设窄");
        assert!(win10.palette.ribbon != win10.palette.window);
    }

    /// 10 个几何量测点。
    ///
    /// 数值是 Win10 19045 / Win11 26200 的实测值；改 token 就必须同步重拍基线并更新这里。
    /// 几何先钉死，截图仍由人工复核。
    ///
    /// Win10 地址栏那一项按原生量测取「功能区底边 165 / 地址框 171..193 / 列头 194 起」，
    /// 这一行只有 28 高，取 43 会把列头与所有行整体往下推 15px，因此按实测值同步首行 top。
    #[test]
    fn visual_baseline_geometry_points_are_locked() {
        let win10 = Tokens::for_family(ThemeFamily::Win10);
        let win11 = Tokens::for_family(ThemeFamily::Win11);
        for (tokens, expected) in [
            // 标题栏 / 命令区 / 地址栏 / 列头 / 行高 / 导航宽 / 状态栏 / 滚动条 / 名称列 / 内缩
            (
                &win10,
                [32.0, 130.0, 28.0, 24.0, 22.0, 156.0, 23.0, 16.0, 257.0, 18.0],
            ),
            (
                &win11,
                [48.0, 57.0, 60.0, 32.0, 31.0, 192.0, 31.0, 12.0, 340.0, 18.0],
            ),
        ] {
            let actual = [
                tokens.title_bar_height,
                tokens.command_area_height,
                tokens.toolbar_height,
                tokens.header_height,
                tokens.row_height,
                tokens.nav_width,
                tokens.status_bar_height,
                tokens.scroll_gutter,
                tokens.col_name_width,
                tokens.list_inset,
            ];
            assert_eq!(
                actual, expected,
                "{:?} 的基线几何被改动；请重新核对基线后再改",
                tokens.family
            );
        }

        // 列表首行 top = 标题栏 + 命令区 + 地址栏 + 列头。布局按这四段叠出来，
        // 任何一段改了，行位置都会跟着漂。截图里 Win10 首行顶在 y=218。
        assert_eq!(
            win10.title_bar_height
                + win10.command_area_height
                + win10.toolbar_height
                + win10.header_height,
            214.0
        );
        assert_eq!(
            win11.title_bar_height
                + win11.command_area_height
                + win11.toolbar_height
                + win11.header_height,
            197.0
        );
    }

    #[test]
    fn preview_pane_has_room_for_content() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = Tokens::for_family(family);
            assert!(tokens.preview_width > tokens.preview_padding * 4.0);
            assert!(tokens.preview_width < 640.0, "预览窗格不该挤占列表");
            // 详情窗格与预览窗格同槽位：宽度得装下「标签 + 值」，又不能比预览更宽。
            assert!(tokens.details_width >= tokens.details_label_width * 3.0);
            assert!(tokens.details_width <= tokens.preview_width);
            assert!(tokens.property_label_width > 0.0);
            assert!(tokens.shortcut_key_width > tokens.property_label_width);
            assert!(tokens.column_resize_handle >= 1.0);
            assert!(tokens.ribbon_button_height < tokens.ribbon_content_height);
            assert!(tokens.ribbon_tab_indicator >= 1.0);
        }

        let win10 = Tokens::for_family(ThemeFamily::Win10);
        assert_eq!(
            win10.ribbon_tab_height + win10.ribbon_content_height,
            win10.command_area_height,
            "Ribbon 两段高度必须等于命令区总高"
        );
    }

    #[test]
    fn pane_layout_reserves_room_for_files_and_hidden_panes_reclaim_their_dividers() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = Tokens::for_family(family);
            let wide = tokens.body_pane_widths(1400.0, PaneWidth::Open(250.0), PaneWidth::Open(480.0));
            assert_eq!((wide.navigation, wide.side), (250.0, 480.0));
            assert_eq!(wide.navigation + wide.files + wide.side + wide.nav_divider + wide.side_divider, 1400.0);

            let constrained = tokens.body_pane_widths(640.0, PaneWidth::Open(400.0), PaneWidth::Open(600.0));
            assert!(constrained.navigation >= tokens.nav_min_width);
            assert!(constrained.side >= tokens.side_min_width);
            assert!((constrained.files - tokens.files_min_width).abs() < 0.001);

            let narrow = tokens.body_pane_widths(240.0, PaneWidth::Open(400.0), PaneWidth::Open(600.0));
            assert!(narrow.navigation > 0.0 && narrow.files > 0.0 && narrow.side > 0.0);
            assert!((narrow.navigation + narrow.files + narrow.side + narrow.nav_divider + narrow.side_divider - 240.0).abs() < 0.001);

            let only_files = tokens.body_pane_widths(640.0, PaneWidth::Hidden, PaneWidth::Hidden);
            assert_eq!((only_files.navigation, only_files.files, only_files.side), (0.0, 640.0, 0.0));
        }
    }

    #[test]
    fn collapsed_panes_keep_only_the_restore_target() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let tokens = Tokens::for_family(family);
            let widths = tokens.body_pane_widths(640.0, PaneWidth::Collapsed, PaneWidth::Collapsed);
            assert_eq!((widths.navigation, widths.side), (0.0, 0.0));
            assert_eq!(widths.nav_divider, tokens.pane_restore_handle);
            assert_eq!(widths.side_divider, tokens.pane_restore_handle);
            assert_eq!(widths.files, 640.0 - widths.nav_divider - widths.side_divider);
        }
    }

    #[test]
    fn text_scale_grows_fonts_and_rows_but_not_icons() {
        let base = Tokens::for_family(ThemeFamily::Win11);
        let large = base.with_text_scale(1.3);
        assert!(large.file_font_size > base.file_font_size);
        assert!(large.font_size_ui > base.font_size_ui);
        assert!(large.row_height > base.row_height);
        assert!(large.details_width > base.details_width);
        // 图标尺寸不跟字体一起放大，列表才能保持「图标 + 名称」的比例。
        assert_eq!(large.details_row_icon_size, base.details_row_icon_size);
        // 1.0 与原值完全一致；非有限值按基准处理。
        assert_eq!(base.with_text_scale(1.0).file_font_size, base.file_font_size);
        assert_eq!(base.with_text_scale(f64::NAN).text_scale, 1.0);
        // 越界倍率被夹住，避免手改设置文件把界面撑爆。
        assert_eq!(base.with_text_scale(9.0).text_scale, 1.6);
        assert_eq!(base.with_text_scale(0.1).text_scale, 0.8);
    }

    /// 紧凑视图只压文件区的行距与图标格子，字号、导航和图标像素都不变。
    #[test]
    fn compact_layout_only_tightens_the_file_area() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            let base = Tokens::for_family(family);
            let compact = base.with_compact_layout();
            assert!(compact.compact && !base.compact);
            assert!(compact.row_pitch() < base.row_pitch());
            assert!(compact.list_row_height < base.list_row_height);
            assert!(compact.search_result_row_height < base.search_result_row_height);
            // 行高必须装得下行内图标，不能为了紧凑把图标裁掉。
            assert!(compact.row_height >= compact.details_row_icon_size);
            // 文件以外的几何保持不变。
            assert_eq!(compact.file_font_size, base.file_font_size);
            assert_eq!(compact.nav_row_height, base.nav_row_height);
            assert_eq!(compact.header_height, base.header_height);
            assert_eq!(compact.details_row_icon_size, base.details_row_icon_size);
            // 图标格子同时收窄、变矮。
            for mode in [cabin_core::ViewMode::SmallIcons, cabin_core::ViewMode::Tiles] {
                let (wide, tall) = base.icon_cell(mode);
                let (compact_wide, compact_tall) = compact.icon_cell(mode);
                assert!(compact_wide <= wide, "{family:?} {mode:?} 格子反而变宽");
                assert!(compact_tall < tall, "{family:?} {mode:?} 格子在紧凑视图里没变矮");
            }
        }
    }

    #[test]
    fn compact_layout_is_a_no_op_for_win10_rows() {
        // Win10 的详细信息行本来就只有 22，压过头会连图标都放不下。
        let win10 = Tokens::for_family(ThemeFamily::Win10).with_compact_layout();
        assert!(win10.row_height >= win10.details_row_icon_size + 2.0);
        assert_eq!(win10.row_gap, 0.0);
    }

    #[test]
    fn collapsed_command_area_keeps_only_the_tab_strip_or_button_row() {
        let win10 = Tokens::for_family(ThemeFamily::Win10);
        assert_eq!(win10.collapsed_command_area_height(), win10.ribbon_tab_height);
        // 折叠必须真的省出空间，否则按钮点了没反应（早先就只是个占位）。
        assert!(win10.collapsed_command_area_height() < win10.command_area_height);

        let win11 = Tokens::for_family(ThemeFamily::Win11);
        assert!(win11.collapsed_command_area_height() < win11.command_area_height);
        // Win11 折叠后只剩一排按钮，不能再留地址栏那一档的高度。
        assert!(win11.collapsed_command_area_height() < win11.toolbar_height);
    }
}
