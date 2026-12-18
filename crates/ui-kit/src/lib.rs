//! # cabin-ui-kit
//!
//! 主题与尺度的唯一来源：profile 探测、token 下发、双图标码位表、Reactor 资源翻译。
//!
//! 视图层从这里拿 `Theme`，**不自己写任何颜色或尺寸字面量**——否则一换 profile 就崩。

mod command_icons;
pub mod icons;
mod nav_text;
pub mod profile;
pub mod resources;
mod ribbon_icons;
mod text_measure;
pub mod tokens;

pub use command_icons::{CommandIcon, command_icon};
pub use icons::{folder_placeholder, glyph, IconFontSet, IconRef};
pub use nav_text::nav_label_fits_two_lines;
pub use profile::{BuildTier, ThemeProfile};
pub use resources::{backdrop, button_overrides, color, text_box_overrides};
pub use ribbon_icons::{RibbonIcon, ribbon_icon};
pub use text_measure::measure_text_width;
pub use tokens::{
    ColorScheme, CommandArea, Motion, Palette, Rgba, SelectionStyle, SystemColors, Tokens,
    luminance,
};

use cabin_core::{Lang, Settings, ThemeFamily};

/// 一次装载完成的主题：profile（系统事实）+ tokens（实际生效的尺度）+ 图标字体。
///
/// 注意 `profile.family` 与 `tokens.family` **可能不同**：用户在 Win11 上强制 Win10 观感时，
/// 前者仍是 `Win11`（系统事实），后者是 `Win10`（我们该画成什么样）。两者都要保留。
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub profile: ThemeProfile,
    pub tokens: Tokens,
    pub icons: IconFontSet,
}

impl Theme {
    pub fn load(settings: &Settings) -> Result<Self, profile::UnsupportedOs> {
        let profile = ThemeProfile::detect()?;
        Ok(Self::from_profile(profile, settings))
    }

    pub fn from_profile(profile: ThemeProfile, settings: &Settings) -> Self {
        // 主题只决定亮 / 暗，与 profile 正交：Win10 观感也能是深色。
        let scheme = if settings.theme.is_dark(system_prefers_dark()) {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        Self::build(profile, settings, scheme)
    }

    /// 系统亮暗变化时的重装入口：新值已经由窗口事件给出，不再读注册表。
    ///
    /// 与 [`Self::from_profile`] 的区别只有"深色从哪里知道"——这条让"跟随系统"能做到
    /// 用户改系统主题后立刻跟上，而不是等下次启动。
    pub fn with_system_scheme(
        profile: ThemeProfile,
        settings: &Settings,
        system_prefers_dark: bool,
    ) -> Self {
        let scheme = if settings.theme.is_dark(system_prefers_dark) {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        };
        Self::build(profile, settings, scheme)
    }

    fn build(profile: ThemeProfile, settings: &Settings, scheme: ColorScheme) -> Self {
        Self::build_with(profile, settings, scheme, high_contrast_colors())
    }

    /// 单测入口：把"系统是否高对比度"显式传进来，否则测试结果取决于跑测试的那台机器。
    pub(crate) fn build_with(
        profile: ThemeProfile,
        settings: &Settings,
        scheme: ColorScheme,
        high_contrast: Option<SystemColors>,
    ) -> Self {
        let family: ThemeFamily = settings.family(profile.family);
        let icons = IconFontSet::detect();
        let mut tokens = match high_contrast {
            Some(colors) => Tokens::for_high_contrast(family, colors),
            None => Tokens::for_family_scheme(family, scheme),
        };
        if family.is_win11() && !profile.family.is_win11() {
            // Win10 没有随系统安装 Segoe UI Variable，显式选用系统已有的 Segoe UI。
            tokens.adapt_win11_to_win10();
        }
        // 用户选的字号档位在这里一次生效：之后所有视图读到的都是缩放后的 token，
        // 视图层不需要知道"字体大小"这个设置存在。
        tokens = tokens.with_text_scale(settings.text_size.scale());
        // 紧凑视图只压缩文件区行距，放在字号缩放之后，比例才对所有档位一致。
        if settings.compact {
            tokens = tokens.with_compact_layout();
        }
        // 「文件」页签底色 / 选中左侧强调条都用系统强调色。不读的话每台机器都成一个蓝块，
        // 与用户桌面上的 Explorer 并排看立刻露馅；注册表读不到时保留默认蓝。
        // 高对比度下**不能**覆盖：那里的 accent 就是系统高亮色，必须原样保留。
        if !tokens.high_contrast {
            if let Some(accent) = system_accent() {
                tokens.palette.accent = accent;
                // Backstage 菜单项的悬停色跟着强调色走，避免深色主题下比底色还暗。
                tokens.palette.accent_hover = accent.lighten(40);
                // Win11 选中行左侧的 3px 强调条也用系统色；Win10 没有强调条，但赋同值无害。
                tokens.palette.accent_bar = accent;
            }
        }
        Self {
            profile,
            tokens,
            icons,
        }
    }

    pub fn family(&self) -> ThemeFamily {
        self.tokens.family
    }

    /// 图标字体的族名（与 UI 字体分开）。
    pub fn icon_font(&self) -> &'static str {
        self.icons.family
    }

    pub fn glyph(&self, icon: IconRef) -> char {
        self.icons.resolve(icon)
    }
}

/// `HIGHCONTRASTW` 的 `dwFlags` 位：高对比度已打开（WinUser.h）。
const HCF_HIGHCONTRASTON: u32 = 0x0000_0001;

/// `HIGHCONTRASTW` 的等价布局。
///
/// 不 import 绑定里的同名结构体：它在这个 `windows` 版本的 feature 分组里不可见
/// （`Win32_UI_Accessibility` 与 `WindowsAndMessaging` 都不是），而 `#[repr(C)]` 布局
/// 与 `HCF_HIGHCONTRASTON` 的值都是公开契约，自己声明反而更稳。
#[repr(C)]
#[derive(Default)]
struct HighContrast {
    cb_size: u32,
    flags: u32,
    default_theme: *mut u16,
}

/// 系统是否开着高对比度主题（「设置 → 辅助功能 → 对比度主题」）。
///
/// 返回 `Some` 时**必须**用系统色：高对比度用户依赖的就是他选的那套配色。
fn high_contrast_colors() -> Option<SystemColors> {
    use windows::Win32::Graphics::Gdi::{
        COLOR_BTNFACE, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW,
        COLOR_WINDOWFRAME, COLOR_WINDOWTEXT, GetSysColor,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };

    let mut info = HighContrast {
        cb_size: std::mem::size_of::<HighContrast>() as u32,
        ..Default::default()
    };
    // SAFETY: 结构体按 Win32 约定填好 cbSize，指针只在调用期间有效。
    let queried = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            info.cb_size,
            Some(&mut info as *mut HighContrast as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    if queried.is_err() || (info.flags & HCF_HIGHCONTRASTON) == 0 {
        return None;
    }

    // COLORREF 是 0x00BBGGRR（低字节是红），与 Rgba::rgb(r, g, b) 的顺序相反。
    let color = |index| {
        // SAFETY: GetSysColor 对任意 SYS_COLOR_INDEX 都返回一个颜色，不会失败。
        let value = unsafe { GetSysColor(index) };
        Rgba::rgb(
            (value & 0xFF) as u8,
            ((value >> 8) & 0xFF) as u8,
            ((value >> 16) & 0xFF) as u8,
        )
    };

    Some(SystemColors {
        window: color(COLOR_WINDOW),
        window_text: color(COLOR_WINDOWTEXT),
        gray_text: color(COLOR_GRAYTEXT),
        highlight: color(COLOR_HIGHLIGHT),
        highlight_text: color(COLOR_HIGHLIGHTTEXT),
        face: color(COLOR_BTNFACE),
        frame: color(COLOR_WINDOWFRAME),
    })
}

/// 读 `HKCU` 下一个 DWORD 值。读不到（键不存在 / 类型不对 / 无权限）一律 `None`。
///
/// 强调色与"系统是否偏好深色"都从这里读：同一套 `RegOpenKeyExW` + `RegQueryValueExW`，
/// 拆成两个函数只会让 SAFETY 注释重复两遍。
fn read_dword(subkey: windows::core::PCWSTR, name: windows::core::PCWSTR) -> Option<u32> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_VALUE_TYPE, RegCloseKey,
        RegOpenKeyExW, RegQueryValueExW,
    };

    let mut key = HKEY::default();
    // SAFETY: 只读打开一个固定子键；成功时句柄在函数末尾关闭。
    let opened = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey, Some(0), KEY_READ, &mut key) };
    if opened.is_err() {
        return None;
    }

    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let mut kind = REG_VALUE_TYPE::default();
    // SAFETY: 缓冲区是 u32，长度按字节给出；key 有效且只在本函数内使用。
    let queried = unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            Some(&mut kind),
            Some(&mut value as *mut u32 as *mut u8),
            Some(&mut size),
        )
    };
    // SAFETY: 与上面的成功打开配对。
    unsafe {
        let _ = RegCloseKey(key);
    }
    if queried.is_err() || kind != REG_DWORD || size < 4 {
        return None;
    }
    Some(value)
}

/// 系统是否偏好深色（「设置 → 个性化 → 颜色 → 选择默认应用模式」）。
///
/// `AppsUseLightTheme` 为 1 是浅色、0 是深色；值不存在（旧系统 / 从未改过）按浅色处理，
/// 与 Windows 的出厂默认一致。
pub fn system_prefers_dark() -> bool {
    use windows::core::w;
    match read_dword(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("AppsUseLightTheme"),
    ) {
        Some(value) => value == 0,
        None => false,
    }
}

/// 系统强调色：`HKCU\Software\Microsoft\Windows\DWM\ColorizationColor`。
///
/// 选这个值而不是 `UISettings`：它不需要 WinRT 激活，注册表读取是同步且几乎零代价的。
/// DWORD 是 `0xAARRGGBB`，alpha 是 DWM 的着色透明度，对「文件」页签底色没有意义，
/// 这里只取 RGB。
fn system_accent() -> Option<tokens::Rgba> {
    use windows::core::w;
    let value = read_dword(
        w!(r"Software\Microsoft\Windows\DWM"),
        w!("ColorizationColor"),
    )?;
    Some(tokens::Rgba::rgb(
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
    ))
}

/// 系统界面语言折成当前支持的两档。
///
/// 用 `GetUserDefaultUILanguage` 而不是 `GetSystemDefaultUILanguage`：界面语言是"用户
/// 给自己选的显示语言"，系统语言是"安装时选的"，两者在多语言设备上经常不一致。
/// 只有中文（任意地区变体）算中文，其余一律英文——我们暂时只有这两套词典。
pub fn system_language() -> Lang {
    // SAFETY: 无参数、无副作用的纯查询。
    let langid = unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() };
    // LANGID 低 10 位是主语言 ID；0x04 是 LANG_CHINESE。
    if langid & 0x03ff == 0x0004 {
        Lang::Chinese
    } else {
        Lang::English
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::{ProfileChoice, ThemeChoice};

    #[test]
    fn text_size_setting_reaches_the_tokens() {
        let profile = ThemeProfile::from_build(22_631).unwrap();
        let standard = Theme::build_with(profile, &Settings::default(), ColorScheme::Light, None);
        assert_eq!(standard.tokens.text_scale, 1.0);

        let large = Theme::build_with(
            profile,
            &Settings {
                text_size: cabin_core::TextSize::Large,
                ..Settings::default()
            },
            ColorScheme::Light,
            None,
        );
        assert_eq!(large.tokens.text_scale, 1.15);
        assert!(large.tokens.file_font_size > standard.tokens.file_font_size);
        assert!(large.tokens.row_height > standard.tokens.row_height);
    }

    #[test]
    fn compact_view_setting_reaches_the_tokens() {
        let profile = ThemeProfile::from_build(22_631).unwrap();
        let standard = Theme::build_with(profile, &Settings::default(), ColorScheme::Light, None);
        let compact = Theme::build_with(
            profile,
            &Settings {
                compact: true,
                ..Settings::default()
            },
            ColorScheme::Light,
            None,
        );
        assert!(!standard.tokens.compact);
        assert!(compact.tokens.compact);
        assert!(compact.tokens.row_pitch() < standard.tokens.row_pitch());
        // 紧凑视图不改字号，也不影响导航窗格。
        assert_eq!(compact.tokens.file_font_size, standard.tokens.file_font_size);
        assert_eq!(compact.tokens.nav_row_height, standard.tokens.nav_row_height);
    }

    #[test]
    fn forced_win10_on_win11_keeps_both_facts() {
        let profile = ThemeProfile::from_build(22_631).unwrap();
        let settings = Settings {
            profile: ProfileChoice::ForceWin10,
            ..Settings::default()
        };
        let theme = Theme::from_profile(profile, &settings);
        // 系统事实仍是 Win11
        assert_eq!(theme.profile.family, ThemeFamily::Win11);
        // 但画成 Win10
        assert_eq!(theme.tokens.family, ThemeFamily::Win10);
        assert_eq!(theme.tokens.row_height, 22.0);
    }

    #[test]
    fn forced_win11_uses_the_host_ui_font_on_windows_10() {
        let settings = Settings {
            profile: ProfileChoice::ForceWin11,
            ..Settings::default()
        };
        let win10 = ThemeProfile::from_build(19_045).unwrap();
        let win11 = ThemeProfile::from_build(26_200).unwrap();
        let overridden = Theme::build_with(win10, &settings, ColorScheme::Light, None);
        let native = Theme::build_with(win11, &settings, ColorScheme::Light, None);

        assert_eq!(overridden.tokens.family, ThemeFamily::Win11);
        assert_eq!(overridden.tokens.row_height, native.tokens.row_height);
        assert_eq!(overridden.tokens.font_ui, "Segoe UI");
        assert_eq!(native.tokens.font_ui, "Segoe UI Variable Text");
    }

    #[test]
    fn only_fluent_on_win10_protects_nav_names_from_narrow_saved_widths() {
        use crate::tokens::PaneWidth;
        let theme = |build, profile| Theme::build_with(
            ThemeProfile::from_build(build).unwrap(),
            &Settings { profile, ..Settings::default() },
            ColorScheme::Light,
            None,
        ).tokens;
        let adapted = theme(19_045, ProfileChoice::ForceWin11);
        let native = theme(26_200, ProfileChoice::ForceWin11);
        assert!(adapted.nav_wrap_labels);
        assert!(!native.nav_wrap_labels);
        assert!(!theme(19_045, ProfileChoice::ForceWin10).nav_wrap_labels);
        assert!(!theme(26_200, ProfileChoice::ForceWin10).nav_wrap_labels);
        assert!(adapted.nav_width > native.nav_width);
        let widths = |saved| adapted.body_pane_widths(
            1280.0, PaneWidth::Open(saved), PaneWidth::Hidden,
        );
        assert_eq!(widths(138.0).navigation, native.nav_width);
        assert_eq!(widths(300.0).navigation, 300.0);
        let narrow = adapted.body_pane_widths(320.0, PaneWidth::Open(138.0), PaneWidth::Hidden);
        assert!(narrow.navigation < adapted.nav_min_width);
        assert!(narrow.files > 0.0);
    }

    #[test]
    fn follow_system_matches_detected_family() {
        let profile = ThemeProfile::from_build(19_045).unwrap();
        let theme = Theme::from_profile(profile, &Settings::default());
        assert_eq!(theme.tokens.family, ThemeFamily::Win10);
        assert_eq!(theme.tokens.selection_style, SelectionStyle::Bar);
    }

    /// 高对比度：颜色全部来自系统，且"最要紧的几组"对比度必须足够。
    ///
    /// 用两组造出来的系统色（黑底白字 / 白底黑字）覆盖两种常见对比度主题。
    #[test]
    fn high_contrast_palette_only_uses_system_colors() {
        let profile = ThemeProfile::from_build(19_045).unwrap();
        let settings = Settings::default();
        let cases = [
            // 高对比度黑：黑底白字 + 青色高亮
            SystemColors {
                window: tokens::Rgba::rgb(0x00, 0x00, 0x00),
                window_text: tokens::Rgba::rgb(0xFF, 0xFF, 0xFF),
                gray_text: tokens::Rgba::rgb(0x3F, 0xF2, 0x3F),
                highlight: tokens::Rgba::rgb(0x1A, 0xEB, 0xFF),
                highlight_text: tokens::Rgba::rgb(0x00, 0x00, 0x00),
                face: tokens::Rgba::rgb(0x00, 0x00, 0x00),
                frame: tokens::Rgba::rgb(0xFF, 0xFF, 0xFF),
            },
            // 高对比度白：白底黑字 + 蓝高亮
            SystemColors {
                window: tokens::Rgba::rgb(0xFF, 0xFF, 0xFF),
                window_text: tokens::Rgba::rgb(0x00, 0x00, 0x00),
                gray_text: tokens::Rgba::rgb(0x60, 0x00, 0x60),
                highlight: tokens::Rgba::rgb(0x00, 0x00, 0x99),
                highlight_text: tokens::Rgba::rgb(0xFF, 0xFF, 0xFF),
                face: tokens::Rgba::rgb(0xFF, 0xFF, 0xFF),
                frame: tokens::Rgba::rgb(0x00, 0x00, 0x00),
            },
        ];

        for colors in cases {
            let theme =
                Theme::build_with(profile, &settings, ColorScheme::Light, Some(colors));
            let palette = theme.tokens.palette;
            assert!(theme.tokens.high_contrast, "必须标记为高对比度");
            assert_eq!(palette.window, colors.window);
            assert_eq!(palette.text_primary, colors.window_text);
            assert_eq!(palette.accent, colors.highlight);
            assert_eq!(palette.text_on_accent, colors.highlight_text);
            assert!(
                tokens::contrast_for_test(palette.text_primary, palette.list) >= 7.0,
                "对比度主题下主文字必须够清楚"
            );
            assert!(
                tokens::contrast_for_test(palette.text_on_accent, palette.accent) >= 4.5,
                "选中行（高亮底）上的文字必须看得清"
            );
        }
    }

    /// 没有高对比度时按请求的亮 / 暗走；这条不读注册表，可以稳定断言。
    #[test]
    fn explicit_scheme_is_respected_without_high_contrast() {
        let profile = ThemeProfile::from_build(22_631).unwrap();
        let settings = Settings::default();
        let dark = Theme::build_with(profile, &settings, ColorScheme::Dark, None);
        let light = Theme::build_with(profile, &settings, ColorScheme::Light, None);
        assert!(!dark.tokens.high_contrast);
        assert_eq!(dark.tokens.scheme, ColorScheme::Dark);
        assert_eq!(light.tokens.scheme, ColorScheme::Light);
    }

    /// 强制深色不看系统设置；几何必须保持不变（深色只换调色板）。
    #[test]
    fn forced_dark_switches_only_the_palette() {
        let profile = ThemeProfile::from_build(19_045).unwrap();
        let settings = Settings {
            theme: ThemeChoice::Dark,
            ..Settings::default()
        };
        let light = Theme::build_with(profile, &settings, ColorScheme::Light, None);
        let dark = Theme::build_with(profile, &settings, ColorScheme::Dark, None);
        assert_eq!(light.tokens.scheme, ColorScheme::Light);
        assert_eq!(dark.tokens.scheme, ColorScheme::Dark);
        assert_eq!(dark.tokens.row_height, light.tokens.row_height);
        assert_eq!(dark.tokens.nav_width, light.tokens.nav_width);
        assert_ne!(dark.tokens.palette.list, light.tokens.palette.list);
    }
}
