use super::*;

impl Tokens {
    /// Win10 上使用 Win11 观感时，不能让经典窗格保存的窄宽度挤掉卷名和目录名。
    pub(crate) fn adapt_win11_to_win10(&mut self) {
        self.font_ui = Self::win10().font_ui;
        self.nav_min_width = self.nav_width;
        // 两级缩进后仍容纳约 19 个拉丁字符，例如 Program Files (x86)。
        self.nav_width = 248.0;
        self.nav_wrap_labels = true;
    }

    pub fn for_family(family: ThemeFamily) -> Self {
        Self::for_family_scheme(family, ColorScheme::Light)
    }

    /// 按用户设置的字号档位缩放**所有承载文字的尺度**。
    ///
    /// 只放大字号不放大行高，第一行就会把下一行盖住；只放大行高不放大列宽和按钮宽度，
    /// 标签又会折行或截断——所以三组一起缩放：
    ///
    /// 1. 字号本身；
    /// 2. 字撑起来的行高 / 控件高度（行、列头、地址栏、功能区、菜单项、状态栏）；
    /// 3. 按文字长度分出来的宽度（导航窗格、详细信息窗格、设置标签列、菜单最小宽度）。
    ///
    /// 图标边长不缩放：Explorer 的「文本大小」设置同样不改图标像素，
    /// 图标跟着字一起放大反而会让列表失去"图标 + 名称"的原生比例。
    pub fn with_text_scale(mut self, scale: f64) -> Self {
        let scale = if scale.is_finite() {
            scale.clamp(0.8, 1.6)
        } else {
            1.0
        };
        self.text_scale = scale;
        if (scale - 1.0).abs() < f64::EPSILON {
            return self;
        }
        // 半像素粒度：13px × 1.15 = 14.95 直接取整成 15，多行叠加后不会差出 1–2px。
        let px = |value: f64| (value * scale * 2.0).round() / 2.0;

        // 字号
        self.font_size_ui = px(self.font_size_ui);
        self.font_size_secondary = px(self.font_size_secondary);
        self.font_size_icon = px(self.font_size_icon);
        self.nav_font_size = px(self.nav_font_size);
        self.file_font_size = px(self.file_font_size);
        self.tile_font_size = px(self.tile_font_size);
        self.this_pc_group_font_size = px(self.this_pc_group_font_size);
        self.details_header_font_size = px(self.details_header_font_size);
        self.ribbon_label_size = px(self.ribbon_label_size);
        self.address_font_size = px(self.address_font_size);
        self.search_placeholder_font_size = px(self.search_placeholder_font_size);
        self.status_font_size = px(self.status_font_size);
        self.menu_font_size = px(self.menu_font_size);
        self.details_title_size = px(self.details_title_size);

        // 行高 / 控件高度
        self.row_height = px(self.row_height);
        self.home_recent_height = px(self.home_recent_height)
            .max(self.home_recent_icon_size + self.hairline_width * 2.0);
        if scale > 1.0 {
            self.group_header_height = px(self.group_header_height);
            self.home_tile_height = px(self.home_tile_height);
            self.this_pc_device_height = px(self.this_pc_device_height);
        }
        self.header_height = px(self.header_height);
        self.nav_row_height = px(self.nav_row_height);
        self.toolbar_height = px(self.toolbar_height);
        self.address_box_height = px(self.address_box_height);
        self.address_arrow_size = px(self.address_arrow_size);
        self.status_bar_height = px(self.status_bar_height);
        self.menu_item_height = px(self.menu_item_height);
        self.menu_wrapped_item_height = px(self.menu_wrapped_item_height);
        self.backstage_item_height = px(self.backstage_item_height);
        self.rename_box_height = px(self.rename_box_height);
        self.rename_edit_height = px(self.rename_edit_height);
        self.ribbon_tab_height = px(self.ribbon_tab_height);
        self.ribbon_content_height = px(self.ribbon_content_height);
        self.ribbon_button_height = px(self.ribbon_button_height);
        self.ribbon_small_height = px(self.ribbon_small_height);
        self.command_area_height = px(self.command_area_height);

        // 文字宽度决定的最小宽度
        self.ribbon_button_width = px(self.ribbon_button_width);
        self.ribbon_medium_width = px(self.ribbon_medium_width);
        self.settings_label_width = px(self.settings_label_width);
        self.details_label_width = px(self.details_label_width);
        self.property_label_width = px(self.property_label_width);
        self.details_width = px(self.details_width);
        self.details_width_max = px(self.details_width_max);
        self.nav_width = px(self.nav_width);
        self.menu_min_width = px(self.menu_min_width);
        self.menu_max_width = px(self.menu_max_width);
        self.palette_width = px(self.palette_width);
        self.palette_top = px(self.palette_top);
        self.search_width = px(self.search_width);
        self.rename_box_min_width = px(self.rename_box_min_width);
        self.shortcut_key_width = px(self.shortcut_key_width);
        self
    }

    /// 原生「紧凑视图」：只压缩文件区的行距与图标格子留白。
    ///
    /// 范围与原生一致——列出文件的行（详细信息 / 列表 / 内容 / 搜索结果）和图标格子，
    /// 导航窗格、命令栏、状态栏与右侧窗格都不跟着缩。行高不能压到装不下行内图标，
    /// 因此以 `details_row_icon_size + 2` 兜底；行距归零会让选中胶囊彼此贴住，
    /// Win11 保留 2 DIP。具体比例是估算值，等新版 Win11 实机对照后再微调。
    pub fn with_compact_layout(mut self) -> Self {
        self.compact = true;
        let half = |value: f64| (value * 2.0).round() / 2.0;
        let floor = self.details_row_icon_size + 2.0;
        self.row_height = half((self.row_height * 0.8).max(floor));
        self.row_gap = if self.row_gap > 0.0 { 2.0 } else { 0.0 };
        self.list_row_height = half((self.list_row_height * 0.8).max(floor));
        if self.family.is_win11() {
            self.home_tile_height = half((self.home_tile_height * 0.8).max(self.home_icon_size + 2.0));
        }
        self.search_result_row_height = half(self.search_result_row_height * 0.85);
        self
    }

    /// 按 profile + 亮暗配色取一套 token。
    ///
    /// 只替换调色板，几何与字体完全复用：深色主题在原生里也不改行高、字号与圆角，
    /// 另写一套构造函数只会让两边慢慢漂开。
    pub fn for_family_scheme(family: ThemeFamily, scheme: ColorScheme) -> Self {
        let mut tokens = match family {
            ThemeFamily::Win10 => Self::win10(),
            ThemeFamily::Win11 => Self::win11(),
        };
        if scheme.is_dark() {
            tokens.palette = Self::dark_palette(family);
            tokens.scheme = ColorScheme::Dark;
        }
        tokens
    }

    /// 高对比度：颜色全部取系统色，几何仍用 profile 的那一套。
    ///
    /// 和 `for_family_scheme` 的关系是"覆盖"而不是"另一条路"：先搭出该 profile 的几何，
    /// 再把调色板整块换掉，避免两套构造函数慢慢漂开。
    pub fn for_high_contrast(family: ThemeFamily, colors: SystemColors) -> Self {
        let mut tokens = match family {
            ThemeFamily::Win10 => Self::win10(),
            ThemeFamily::Win11 => Self::win11(),
        };
        tokens.palette = Palette::high_contrast(colors);
        tokens.high_contrast = true;
        // 只用来决定根节点底色要不要透明 / 图标衬底；真正的颜色由 palette 决定。
        tokens.scheme = if luminance(colors.window) < 0.5 {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        tokens
    }

    /// 深色调色板。几何 / 字体完全复用亮色那一套，只有颜色不同。
    ///
    /// 取值参考 Win10 19045 与 Win11 22H2 的深色 Explorer，**属于目视估算**：
    /// 没有截图基线可对（目前只有浅色基线），
    /// 所以这里用对比度单测兜底——文字在各自底色上的 WCAG 对比度不达标会直接红。
    /// 精确到像素的校准仍待后续实测。
    pub(super) fn dark_palette(family: ThemeFamily) -> Palette {
        // 两个 profile 的深色底一致；差异在功能区（Win11 不用 Ribbon）与次要文字亮度。
        let (secondary, accent_hover) = match family {
            ThemeFamily::Win10 => (Rgba::rgb(0xB9, 0xB9, 0xB9), Rgba::rgb(0x1A, 0x8B, 0xDD)),
            ThemeFamily::Win11 => (Rgba::rgb(0xC8, 0xC8, 0xC8), Rgba::rgb(0x2B, 0x93, 0xE0)),
        };
        let ribbon = match family {
            ThemeFamily::Win10 => Rgba::rgb(0x2B, 0x2B, 0x2B),
            ThemeFamily::Win11 => Rgba::rgb(0x20, 0x20, 0x20),
        };
        Palette {
            window: Rgba::rgb(0x20, 0x20, 0x20),
            list: Rgba::rgb(0x20, 0x20, 0x20),
            nav_surface: match family {
                ThemeFamily::Win10 => Rgba::rgb(0x20, 0x20, 0x20),
                ThemeFamily::Win11 => Rgba::rgb(0x24, 0x26, 0x29),
            },
            text_primary: Rgba::rgb(0xFF, 0xFF, 0xFF),
            text_secondary: secondary,
            text_disabled: Rgba::rgb(0x6D, 0x6D, 0x6D),
            row_hover: Rgba::rgb(0x2D, 0x2D, 0x2D),
            // 深色下的选中是"强调色的暗调"，不是浅色那种天蓝。
            row_selected: Rgba::rgb(0x26, 0x4B, 0x6B),
            row_selected_inactive: Rgba::rgb(0x33, 0x33, 0x33),
            row_selected_border: Rgba::rgb(0x4C, 0x6E, 0x8F),
            divider: Rgba::rgb(0x33, 0x33, 0x33),
            status_bar: Rgba::rgb(0x20, 0x20, 0x20),
            drive_low_space: Rgba::rgb(0xE7, 0x79, 0x80),
            drive_tools: Rgba::rgb(0x25, 0x5B, 0x38),
            search_tools: Rgba::rgb(0x9C, 0x4E, 0x2D),
            // 深色下压暗成橄榄色，白字仍可读。
            picture_tools: Rgba::rgb(0x4A, 0x4B, 0x1E),
            nav_selected: Rgba::rgb(0x3A, 0x3A, 0x3A),
            accent_bar: Rgba::rgb(0x00, 0x78, 0xD4),
            accent: Rgba::rgb(0x00, 0x78, 0xD4),
            accent_hover,
            // 深色底上的焦点框用亮蓝，否则和底色糊在一起。
            focus: Rgba::rgb(0x4C, 0xC2, 0xFF),
            text_on_accent: Rgba::rgb(0xFF, 0xFF, 0xFF),
            ribbon,
            ribbon_border: Rgba::rgb(0x1F, 0x1F, 0x1F),
            control_border: Rgba::rgb(0x4A, 0x4A, 0x4A),
            folder_icon: Rgba::rgb(0xE8, 0xB4, 0x4A),
            placeholder: Rgba::rgb(0x9A, 0x9A, 0x9A),
            // 深色浮层比列表底亮一档，否则和背景糊在一起。
            menu_background: Rgba::rgb(0x2C, 0x2C, 0x2C),
            menu_border: Rgba::rgb(0x3A, 0x3A, 0x3A),
            menu_hover: Rgba::rgb(0x3A, 0x3A, 0x3A),
        }
    }
}
