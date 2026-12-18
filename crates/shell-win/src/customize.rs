//! 「自定义文件夹…」：交给系统文件夹属性表的「自定义」页。
//!
//! 原生在文件夹背景菜单里点这一项，开的就是属性表的「自定义」页；`desktop.ini`
//! （`[.ShellClassInfo]` 的 `IconResource` / `FolderType` / `InfoTip`）由那一页自己写。
//! 这里刻意不自己拼 INI：键名、属性位（文件夹只读 / `desktop.ini` 隐藏+系统）和
//! `SHChangeNotify` 都归 shell 管，自己写一遍只会和系统版本慢慢错开。
//!
//! **模态**：与 `sheet::open` 同一套约束——调用会一直阻塞到用户关掉属性表，
//! 所以必须从后台线程调用，不能占着 Shell STA 或 UI 线程。

use std::path::Path;

use cabin_core::ports::{PortError, PortResult};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::UI::Shell::{SHObjectProperties, SHOP_FILEPATH};
use windows::core::{HSTRING, PCWSTR};

use crate::picker::ComApartment;

pub(crate) fn open(path: &Path) -> PortResult<()> {
    let _apartment = ComApartment::init()?;
    let name = HSTRING::from(path.to_string_lossy().as_ref());
    let page = HSTRING::from(customize_page_title());
    // SAFETY: `SHObjectProperties` 只借用两个字符串；属性表自己泵消息。
    let opened = unsafe { SHObjectProperties(None, SHOP_FILEPATH, &name, &page) };
    if opened.as_bool() {
        return Ok(());
    }
    // 页标题对不上（系统语言不在下面那张表里）时可能整张表都开不出来：
    // 退回默认页，至少让用户还能自己点到「自定义」。
    // SAFETY: 同上，页名传 NULL 表示默认页。
    let fallback = unsafe { SHObjectProperties(None, SHOP_FILEPATH, &name, PCWSTR::null()) };
    if fallback.as_bool() {
        Ok(())
    } else {
        Err(PortError::Io("系统属性表未能打开".to_string()))
    }
}

/// 「自定义」页的标题，取系统界面语言里的写法。
///
/// `SHObjectProperties` 的 `pszPropertyPage` 按页标题匹配，所以只能是本地化字符串，
/// 不能传一个语言无关的常量。这里覆盖项目实际使用的系统语言（见
/// 中文 Win10 / Win11 与英文系统），其余语言回落英文。
fn customize_page_title() -> &'static str {
    // SAFETY: 无参数、无副作用的查询。
    customize_page_title_for(unsafe { GetUserDefaultUILanguage() })
}

/// 语言 ID（LANGID）→ 页标题。拆成纯函数，便于在 Windows 设备上单测。
fn customize_page_title_for(lang: u16) -> &'static str {
    match lang {
        0x0804 => "自定义",          // 简体中文
        0x0404 | 0x0C04 => "自訂",    // 繁体中文（台湾 / 香港）
        0x0411 => "カスタマイズ",      // 日语
        _ => "Customize",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 页标题必须跟着系统语言走：中文系统用「自定义」，其它系统回落英文。
    #[test]
    fn customize_page_title_follows_the_system_language() {
        assert_eq!(customize_page_title_for(0x0804), "自定义");
        assert_eq!(customize_page_title_for(0x0404), "自訂");
        assert_eq!(customize_page_title_for(0x0411), "カスタマイズ");
        assert_eq!(customize_page_title_for(0x0409), "Customize");
        assert_eq!(customize_page_title_for(0x0407), "Customize");
    }
}
