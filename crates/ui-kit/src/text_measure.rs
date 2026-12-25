//! 按 DirectWrite 的实际字形度量文本宽度（DIP）。
//!
//! 列宽与列表排版原先用「ASCII ≈ 0.55 字宽、其余按全角」的估算（`estimate_text_width`），
//! 中英文混排、比例字体和 emoji 都会偏：估算只够当兜底，不能决定列宽。
//!
//! 度量单位是 DIP（1/96 英寸），与 `Tokens` 里的字号、宽度同一坐标系：显示器 DPI 改变时
//! XAML 会把整棵可视树按缩放绘制，这里的测量结果不需要跟着乘缩放系数。
//!
//! 缓存按「字体族 + 字号 + 界面语言」一份格式对象，命中同一份时只查文本表；
//! 拖动分隔线 / 滚动列表会反复问同一批名字，逐次创建 `IDWriteTextLayout` 太贵。
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::OnceLock;

use cabin_core::Lang;
use windows::core::{w, HSTRING};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};

use crate::Tokens;

/// 缓存上限：一屏文件名远小于这个量，超过就整体清空（拖动窗口会不断产生新串）。
const CACHE_LIMIT: usize = 4096;

type FontKey = (&'static str, u32, Lang);

struct TextMeasure {
    key: FontKey,
    factory: IDWriteFactory,
    format: IDWriteTextFormat,
    widths: HashMap<String, f32>,
}

thread_local! {
    static MEASURE: RefCell<Option<TextMeasure>> = const { RefCell::new(None) };
}

impl TextMeasure {
    fn new(key: FontKey) -> windows::core::Result<Self> {
        let (family, size_bits, lang) = key;
        let size = f32::from_bits(size_bits);
        let locale = if lang.is_english() {
            w!("en-US")
        } else {
            w!("zh-CN")
        };
        // SAFETY: 字体名与区域名在调用期间有效；空字体集合表示使用系统字体。
        let (factory, format) = unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = factory.CreateTextFormat(
                &HSTRING::from(family),
                None::<&IDWriteFontCollection>,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                locale,
            )?;
            // 单元格是单行：换行会让宽度变成"可用宽度"，量不出真实文本宽度。
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            (factory, format)
        };
        Ok(Self {
            key,
            factory,
            format,
            widths: HashMap::new(),
        })
    }

    fn width(&mut self, text: &str) -> f64 {
        if let Some(width) = self.widths.get(text) {
            return f64::from(*width);
        }
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: 文本缓冲与格式在测量期间有效；不换行时布局宽度不参与结果。
        let measured = unsafe {
            self.factory
                .CreateTextLayout(&utf16, &self.format, f32::MAX, f32::MAX)
                .and_then(|layout| layout.GetMetrics(&mut metrics))
        };
        let width = match measured {
            Ok(()) => metrics.widthIncludingTrailingWhitespace,
            // 度量失败（极少见：DirectWrite 不可用）时用字符近似兜底，至少不会排成 0 宽。
            Err(_) => fallback_width(text, f64::from(f32::from_bits(self.key.1))) as f32,
        };
        if self.widths.len() >= CACHE_LIMIT {
            self.widths.clear();
        }
        self.widths.insert(text.to_owned(), width);
        f64::from(width)
    }
}

/// 系统「文本大小」对字号的倍率（设置 → 辅助功能 → 文本大小，例如 110% 即 1.1）。
///
/// XAML `TextBlock` 默认 `IsTextScaleFactorEnabled = true`，渲染时会把字体再乘这个倍率；
/// 这里不乘的话，量出来的宽度会少一档（14px 菜单文字实际画成 15.4px、字距 10% 更宽），
/// 紧贴文字宽度的弹层就会触发省略号。读不到时按 100% 处理，不让测量失败。
pub(crate) fn system_text_scale() -> f64 {
    static SCALE: OnceLock<f64> = OnceLock::new();
    *SCALE.get_or_init(|| {
        windows::UI::ViewManagement::UISettings::new()
            .ok()
            .and_then(|settings| settings.TextScaleFactor().ok())
            .filter(|scale| scale.is_finite() && *scale > 0.0)
            .map_or(1.0, |scale| scale.clamp(0.5, 3.0))
    })
}

/// 文本在给定字号下的实际宽度（DIP）。空串为 0。
pub fn measure_text_width(text: &str, font_size: f64, tokens: &Tokens) -> f64 {
    let effective_size = font_size * system_text_scale();
    if text.is_empty() || !effective_size.is_finite() || effective_size <= 0.0 {
        return 0.0;
    }
    let key = (
        tokens.font_ui,
        // f32 没有 Eq/Hash：按位比较，界面字号只有几个档位，不会积累碎值。
        (effective_size as f32).to_bits(),
        cabin_core::i18n::lang(),
    );
    MEASURE.with(|slot| {
        let mut cached = slot.borrow_mut();
        if cached.as_ref().is_none_or(|measure| measure.key != key) {
            *cached = TextMeasure::new(key).ok();
        }
        cached.as_mut().map_or_else(
            || fallback_width(text, effective_size),
            |measure| measure.width(text),
        )
    })
}

/// 度量不可用时的近似：ASCII 按 0.55 字宽、其余按全角。只作兜底，不参与正常排版。
fn fallback_width(text: &str, font_size: f64) -> f64 {
    text.chars()
        .map(|ch| {
            if ch.is_ascii() {
                font_size * 0.55
            } else {
                font_size
            }
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::ThemeFamily;

    #[test]
    fn measured_widths_follow_the_glyphs_not_the_character_count() {
        let tokens = Tokens::for_family(ThemeFamily::Win11);
        let size = tokens.file_font_size;
        // 同一个字符串重复测量必须稳定（缓存命中也要给出同一个值）。
        let once = measure_text_width("Quarterly report.docx", size, &tokens);
        assert!(once > 0.0);
        assert_eq!(
            once,
            measure_text_width("Quarterly report.docx", size, &tokens)
        );
        // 中英文混排：全角字符比同数量的 ASCII 宽。
        assert!(
            measure_text_width("中文", size, &tokens) > measure_text_width("ab", size, &tokens)
        );
        // 字号翻倍，宽度跟着涨。
        assert!(
            measure_text_width("Quarterly report", size * 2.0, &tokens)
                > measure_text_width("Quarterly report", size, &tokens)
        );
        // 空串与非法字号不返回负值 / NaN。
        assert_eq!(measure_text_width("", size, &tokens), 0.0);
        assert_eq!(measure_text_width("x", f64::NAN, &tokens), 0.0);
    }
}
