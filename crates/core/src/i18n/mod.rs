//! 界面文案的多语言层。
//!
//! 采用 gettext 的做法：**中文原文就是键**。这样有两件事是白拿的——
//! 1. 没翻译的文案自动回落成中文，不会出现空标签或 `key.missing`；
//! 2. 迁移可以按界面一块一块做，中间态始终能编译、能跑。
//!
//! 为什么语言是进程级全局（[`set_lang`]）而不是一路传参：视图层有 2000 多处文案，
//! 每个函数都多一个 `lang` 参数会把签名和调用点全部改一遍，收益为零——一个进程只可能
//! 有一种界面语言。真正的取舍在测试：默认值是中文，所以历史断言（大量中文标签）
//! 不受影响；需要验证英文的测试用 [`tr_in`] 显式传语言，不碰全局。
//!
//! 语言探测不在这里：`cabin-core` 不依赖 `windows`（见 crate 文档），
//! 系统语言由 `cabin-ui-kit::locale` 探测后交给 [`Language::resolve`]。

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

/// 实际生效的界面语言。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Lang {
    /// 简体中文。
    #[default]
    Chinese,
    English,
}

impl Lang {
    pub fn is_english(self) -> bool {
        matches!(self, Self::English)
    }

    fn code(self) -> u8 {
        match self {
            Self::Chinese => 0,
            Self::English => 1,
        }
    }

    fn from_code(code: u8) -> Self {
        if code == 1 { Self::English } else { Self::Chinese }
    }
}

/// 设置里的语言选择：「跟随系统」是默认值。
///
/// 与 [`Lang`] 分开：`Language` 是用户意图，`Lang` 是解析后的结果。
/// 和 `ThemeChoice` / `ProfileChoice` 同样的分层。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Language {
    #[default]
    FollowSystem,
    Chinese,
    English,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::FollowSystem, Self::Chinese, Self::English];

    /// 设置窗口里的标签。本身也要翻译（英文界面里「跟随系统」应显示 "Follow system"）。
    pub fn label(self) -> &'static str {
        match self {
            Self::FollowSystem => tr("跟随系统"),
            Self::Chinese => tr("中文"),
            Self::English => "English",
        }
    }

    /// 把「跟随系统」折成实际语言。core 不知道系统语言，由调用方传进来。
    pub fn resolve(self, system: Lang) -> Lang {
        match self {
            Self::FollowSystem => system,
            Self::Chinese => Lang::Chinese,
            Self::English => Lang::English,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::FollowSystem => "system",
            Self::Chinese => "zh",
            Self::English => "en",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        // 接受 BCP 47 的常见写法，手改设置文件时不会因为 `zh-CN` 失效。
        let key = key.trim().to_ascii_lowercase();
        match key.as_str() {
            "system" => Some(Self::FollowSystem),
            "zh" | "zh-cn" | "zh-hans" => Some(Self::Chinese),
            "en" | "en-us" | "en-gb" => Some(Self::English),
            _ => None,
        }
    }
}

/// 进程级当前语言。默认中文：未调用 [`set_lang`] 时行为与引入多语言之前一致。
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_lang(lang: Lang) {
    CURRENT.store(lang.code(), Ordering::Relaxed);
}

pub fn lang() -> Lang {
    Lang::from_code(CURRENT.load(Ordering::Relaxed))
}

/// 取当前语言的文案。**中文原文即键**；没有译文时原样返回。
pub fn tr(text: &str) -> &str {
    tr_in(lang(), text)
}

/// 仅接受 `'static` 键的翻译：给必须保存 `&'static str` 的字段用（例如 `PortError::Unsupported`）。
pub fn tr_key(text: &'static str) -> &'static str {
    if lang().is_english() {
        english(text).unwrap_or(text)
    } else {
        text
    }
}

/// 指定语言的查询。给测试与非全局场景用；字典里没有的键回落成原文。
pub fn tr_in(lang: Lang, text: &str) -> &str {
    if lang.is_english() {
        english(text).unwrap_or(text)
    } else {
        text
    }
}

pub fn has_english(text: &str) -> bool {
    english(text).is_some()
}

/// 带占位符的文案：先翻译模板，再按顺序替换 `{}`。
///
/// `format!` 要求编译期字面量，翻译后的模板只能走运行期替换。占位符统一写 `{}`。
pub fn tr_fill(template: &str, args: &[&str]) -> String {
    let mut text = tr(template).to_string();
    for arg in args {
        if let Some(position) = text.find("{}") {
            text.replace_range(position..position + 2, arg);
        }
    }
    text
}

/// 具名占位符（`{error}` / `{count}`）的替换。
///
/// 错误信息普遍是 `format!("…：{error}")`，名字比位置更可读；翻译后的模板里占位符
/// 名字保持不变，所以可以按名字替换。
pub fn tr_args(template: &str, args: &[(&str, &str)]) -> String {
    tr_args_in(lang(), template, args)
}

/// 指定语言的具名占位符替换。全局语言不参与，便于单测固定结果。
pub fn tr_args_in(lang: Lang, template: &str, args: &[(&str, &str)]) -> String {
    let mut text = tr_in(lang, template).to_string();
    for (name, value) in args {
        text = text.replace(&format!("{{{name}}}"), value);
    }
    text
}

/// 英文词典。`OnceLock` 只建一次：400 条左右的短字符串，启动成本可以忽略。
fn table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| ENGLISH.iter().copied().collect())
}

fn english(key: &str) -> Option<&'static str> {
    table().get(key).copied()
}

mod english;

pub(crate) use english::ENGLISH;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_has_no_duplicate_keys() {
        let mut keys: Vec<_> = ENGLISH.iter().map(|(key, _)| *key).collect();
        let total = keys.len();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), total, "英文词典里有重复的中文键");
    }

    #[test]
    fn every_english_value_is_translated() {
        for (key, value) in ENGLISH {
            assert!(!value.trim().is_empty(), "{key} 的译文是空的");
            assert!(
                !value.chars().any(|ch| ('\u{4e00}'..='\u{9fff}').contains(&ch)),
                "{key} 的译文里还留着中文：{value}"
            );
        }
    }

    /// 占位符必须一一对应。
    ///
    /// `tr_args` / `tr_fill` 按名字替换：译文漏一个占位符，用户就会看到字面量
    /// `{error}`；多一个则永远替换不上，同样露出花括号。这里按出现次数比较，
    /// `{}` 这种位置参数也算一个（名字为空串）。
    #[test]
    fn every_translation_keeps_the_same_placeholders() {
        for (key, value) in ENGLISH {
            assert_eq!(
                placeholders(key),
                placeholders(value),
                "{key} 与译文 {value} 的占位符不一致"
            );
        }
    }

    /// 抽出 `{name}` / `{}` 里的名字，按字典序排列（重复出现的名字保留重复）。
    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .match_indices('{')
            .filter_map(|(start, _)| {
                let rest = &text[start + 1..];
                Some(&rest[..rest.find('}')?])
            })
            .collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn chinese_is_the_default_and_falls_back_verbatim() {
        assert_eq!(Lang::default(), Lang::Chinese);
        assert_eq!(tr_in(Lang::Chinese, "打开"), "打开");
        assert_eq!(tr_in(Lang::English, "打开"), "Open");
        // 没收录的文案回落成原文，不会消失。
        assert_eq!(tr_in(Lang::English, "一段没翻译的话"), "一段没翻译的话");
    }

    #[test]
    fn language_choice_resolves_and_round_trips_its_key() {
        assert_eq!(Language::FollowSystem.resolve(Lang::English), Lang::English);
        assert_eq!(Language::Chinese.resolve(Lang::English), Lang::Chinese);
        assert_eq!(Language::English.resolve(Lang::Chinese), Lang::English);
        for choice in Language::ALL {
            assert_eq!(Language::from_key(choice.key()), Some(choice));
        }
        assert_eq!(Language::from_key("zh-CN"), Some(Language::Chinese));
        assert_eq!(Language::from_key("fr"), None);
    }

    #[test]
    fn fill_replaces_placeholders_in_order() {
        assert_eq!(tr_fill("{} 个项目", &["3"]), "3 个项目");
        let english = |template: &str| tr_in(Lang::English, template).to_string();
        assert_eq!(
            english("已打开 {opened} 个项目").replace("{opened}", "3"),
            "Opened 3 items"
        );
        assert_eq!(
            tr_args_in(Lang::English, "已选择 {count} 个项目", &[("count", "2")]),
            "2 items selected"
        );
    }
}
