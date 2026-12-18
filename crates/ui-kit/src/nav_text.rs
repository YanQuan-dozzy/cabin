//! 按导航项实际可用的 DIP 宽度测量行数。拉丁字母、汉字和单词边界不能用字符数替代。
use std::cell::RefCell;
use std::collections::HashMap;

use cabin_core::Lang;
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_WRAP, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::core::{HSTRING, w};

use crate::Tokens;

type FontKey = (&'static str, f32, Lang);

struct NavText {
    key: FontKey,
    factory: IDWriteFactory,
    format: IDWriteTextFormat,
    // 只保留每个名称最近一次测量的宽度，避免拖动分隔线时积累每一帧的记录。
    measured: HashMap<String, (f32, bool)>,
}

thread_local! {
    static NAV_TEXT: RefCell<Option<NavText>> = const { RefCell::new(None) };
}

impl NavText {
    fn new(key: FontKey) -> windows::core::Result<Self> {
        let (family, size, lang) = key;
        let locale = if lang.is_english() { w!("en-US") } else { w!("zh-CN") };
        // SAFETY: 字体名和区域名在调用期间有效，空字体集合表示使用系统字体。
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
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            (factory, format)
        };
        Ok(Self { key, factory, format, measured: HashMap::new() })
    }

    fn fits(&mut self, text: &str, width: f32) -> windows::core::Result<bool> {
        if let Some(&(previous, fits)) = self.measured.get(text) {
            if previous == width {
                return Ok(fits);
            }
        }
        let utf16: Vec<_> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: 文本缓冲和格式在测量期间有效，输出写入完整的指标结构。
        // 不限制测量高度，否则无法区分恰好两行与需要第三行的名称。
        unsafe {
            let layout = self.factory.CreateTextLayout(&utf16, &self.format, width, f32::MAX)?;
            layout.GetMetrics(&mut metrics)?;
        }
        let fits = metrics.lineCount <= 2;
        if self.measured.len() >= 2048 {
            self.measured.clear();
        }
        self.measured.insert(text.to_owned(), (width, fits));
        Ok(fits)
    }
}

/// 名称能否在两行内完整显示。测量失败时使用单行省略，悬停仍可查看全名。
pub fn nav_label_fits_two_lines(text: &str, width: f64, tokens: &Tokens) -> bool {
    if !width.is_finite() || width <= 0.0 {
        return false;
    }
    let key = (tokens.font_ui, tokens.nav_font_size as f32, cabin_core::i18n::lang());
    NAV_TEXT.with(|slot| {
        let mut cached = slot.borrow_mut();
        if cached.as_ref().is_none_or(|font| font.key != key) {
            *cached = NavText::new(key).ok();
        }
        cached.as_mut().is_some_and(|font| font.fits(text, width as f32).unwrap_or(false))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_core::ThemeFamily;

    #[test]
    fn navigation_remeasures_the_same_name_after_resize_and_font_change() {
        let mut tokens = Tokens::for_family(ThemeFamily::Win11);
        tokens.adapt_win11_to_win10();
        let fits = |text, width| nav_label_fits_two_lines(text, width, &tokens);
        assert!(fits("Windows", 120.0));
        assert!(fits("目录名称测试文件", 62.0));
        assert!(!fits("目录名称测试文件", 48.0));
        assert!(fits("目录名称测试文件", 62.0));
        assert!(!nav_label_fits_two_lines("目录名称测试文件", 62.0, &tokens.with_text_scale(1.3)));
        assert!(fits("Program Files (x86)", 120.0));
        assert!(!fits("VeryLongFolderNameWithoutSpaces", 56.0));
        assert!(!fits("Windows", 0.0));
    }
}
