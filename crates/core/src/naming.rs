//! 文件名规则：合法性校验与「重名自动编号」。
//!
//! 新建文件夹、重命名、粘贴都走这里，避免三处各写一套判断。规则按 Windows 的真实约束写：
//! 非法字符、保留设备名、结尾的点/空格、UTF-16 长度上限。**大小写不敏感**也要在这里表达，
//! 因为 `exists` 回调来自 Shell / fs，比较口径由调用方决定（Windows 一律忽略大小写）。
//!
//! 注意：不在这里做「去掉非法字符」的静默修正。Explorer 会提示用户，而不是背着用户改名。

use std::collections::HashSet;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::regex::{Regex, RegexError};

/// 撞名兜底用的进程内序号。
///
/// 走到这里意味着一万次候选都撞名，多半是调用方给的 `exists` 有问题——但兜底名本身仍然
/// 必须唯一。用 `process::id()` 会让同一个进程里连续两次调用生成同一个名字，那正是兜底
/// 最不该出现的行为。
static FALLBACK_SERIAL: AtomicUsize = AtomicUsize::new(0);

fn fallback_serial() -> usize {
    FALLBACK_SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// 一个名字为什么不合法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    /// `\ / : * ? " < > |` 与控制字符。
    InvalidChar(char),
    /// `CON`、`NUL`、`COM1`… 这些是设备名，不能当文件名（带扩展名也不行）。
    Reserved,
    /// 以点或空格结尾：Shell 会静默截掉，用户看到的名字和实际不一致。
    TrailingDotOrSpace,
    /// UTF-16 长度超过 255。
    TooLong,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str(crate::i18n::tr("名称不能为空")),
            Self::InvalidChar(c) => f.write_str(&crate::i18n::tr_fill(
                "名称不能包含字符 {}",
                &[&c.to_string()],
            )),
            Self::Reserved => f.write_str(crate::i18n::tr("该名称是系统保留名")),
            Self::TrailingDotOrSpace => {
                f.write_str(crate::i18n::tr("名称不能以点或空格结尾"))
            }
            Self::TooLong => f.write_str(crate::i18n::tr("名称过长")),
        }
    }
}

impl std::error::Error for NameError {}

const MAX_NAME_UTF16: usize = 255;

const RESERVED_STEMS: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// 校验一个用户输入的名字（已去掉首尾空白的版本由调用方决定，这里只 `trim` 首尾空格用于判断）。
pub fn validate(name: &str) -> Result<(), NameError> {
    let trimmed = name.trim_end_matches([' ', '.']);
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if trimmed.len() != name.len() {
        return Err(NameError::TrailingDotOrSpace);
    }
    if name == "." || name == ".." {
        return Err(NameError::InvalidChar('.'));
    }
    if let Some(bad) = name
        .chars()
        .find(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || (*c as u32) < 0x20)
    {
        return Err(NameError::InvalidChar(bad));
    }
    if name.encode_utf16().count() > MAX_NAME_UTF16 {
        return Err(NameError::TooLong);
    }
    // 设备名判定用「点之前的部分」，且忽略大小写：`con.txt` 同样打不开。
    let stem = match name.find('.') {
        Some(dot) => &name[..dot],
        None => name,
    };
    if RESERVED_STEMS
        .iter()
        .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    {
        return Err(NameError::Reserved);
    }
    Ok(())
}

/// 把一个名字拆成 `(主名, 扩展名含点)`。
///
/// `.gitignore` 这类点开头文件视为「没有扩展名」，与 Explorer 的「隐藏扩展名」判断一致。
pub fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot < name.len() - 1 => (&name[..dot], &name[dot..]),
        _ => (name, ""),
    }
}

/// 「查找替换」的参数。批量重命名预览用它算每个项目的新名字。
///
/// 默认做**字面量**替换；`regex` 为真时 `find` 按 [`crate::regex`] 的正则匹配（与搜索的
/// `regex:` 共用同一台引擎，不引第三方 crate）。Windows 的文件名比较忽略大小写，所以
/// `match_case` 默认 `false` 更接近原生口径；字面量折叠用 `char::to_lowercase` 的**首字符**，
/// 同时保留原始字节偏移，替换时不会破坏中文等多字节字符。
///
/// 正则模式的替换串支持 `$0`（整段命中）、`$1`–`$9`（捕获组，未参与匹配的组为空）与
/// `$$`（字面 `$`）；其它 `$` 写法保留原样。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindReplace {
    pub find: String,
    pub replace: String,
    pub match_case: bool,
    /// 把 `find` 当正则表达式匹配（默认 false：字面量）。
    pub regex: bool,
}

/// 编译好的查找规则：批量预览对整批只编译一次正则，逐项调用 [`FindRule::apply`]。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindRule {
    Literal { find: String, match_case: bool },
    Regex(Regex),
}

impl FindRule {
    /// 把草稿规则编译成可执行形式；空查找词返回 `Ok(None)`。
    pub fn prepare(rule: &FindReplace) -> Result<Option<Self>, RegexError> {
        if rule.find.is_empty() {
            return Ok(None);
        }
        if rule.regex {
            Regex::compile(&rule.find, !rule.match_case).map(|regex| Some(Self::Regex(regex)))
        } else {
            Ok(Some(Self::Literal {
                find: rule.find.clone(),
                match_case: rule.match_case,
            }))
        }
    }

    /// 替换 `name`；没有命中或替换结果与原名相同时返回 `None`。
    pub fn apply(&self, replacement: &str, name: &str) -> Option<String> {
        match self {
            Self::Literal { find, match_case } => {
                apply_literal(name, find, replacement, *match_case)
            }
            Self::Regex(regex) => regex
                .replace_all(name, replacement)
                .filter(|target| target != name),
        }
    }
}

impl FindReplace {
    /// 有没有可执行的查找词。空查找词不改变任何名字。
    pub fn is_active(&self) -> bool {
        !self.find.is_empty()
    }

    /// 编译查找规则；正则写法错误时返回具体原因（界面据此提示并禁止执行）。
    pub fn prepare(&self) -> Result<Option<FindRule>, RegexError> {
        FindRule::prepare(self)
    }

    /// 返回替换后的名字；没有命中，或替换结果与原名相同时返回 `None`。
    ///
    /// 返回 `None` 而不是原名，是为了让调用方能区分「没匹配」和「匹配了但结果一样」：
    /// 前者不该出现在待执行列表里，后者应该在预览里明确标成「无变化」。
    pub fn apply(&self, name: &str) -> Option<String> {
        let rule = self.prepare().ok()??;
        rule.apply(&self.replace, name)
    }
}

/// 字面量查找替换：支持大小写不敏感。
fn apply_literal(name: &str, find: &str, replace: &str, match_case: bool) -> Option<String> {
    let ranges = match_ranges(name, find, match_case);
    if ranges.is_empty() {
        return None;
    }
    let mut replaced = String::with_capacity(name.len());
    let mut last = 0;
    for (start, end) in ranges {
        replaced.push_str(&name[last..start]);
        replaced.push_str(replace);
        last = end;
    }
    replaced.push_str(&name[last..]);
    (replaced != name).then_some(replaced)
}

/// 找出所有不重叠的命中区间（字节下标），支持大小写不敏感。
fn match_ranges(text: &str, needle: &str, match_case: bool) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let fold = |c: char| if match_case { c } else { c.to_lowercase().next().unwrap_or(c) };
    let hay: Vec<char> = chars.iter().map(|(_, c)| fold(*c)).collect();
    let needle: Vec<char> = needle.chars().map(fold).collect();
    if needle.is_empty() || needle.len() > hay.len() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut index = 0;
    while index + needle.len() <= hay.len() {
        if hay[index..index + needle.len()] == needle[..] {
            let start = chars[index].0;
            let end = chars
                .get(index + needle.len())
                .map_or(text.len(), |(offset, _)| *offset);
            ranges.push((start, end));
            index += needle.len();
        } else {
            index += 1;
        }
    }
    ranges
}

/// 一项本地重命名，名称均相对于同一父目录。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenameChange {
    pub from: String,
    pub to: String,
}

impl RenameChange {
    pub fn reversed(&self) -> Self {
        Self { from: self.to.clone(), to: self.from.clone() }
    }
}

/// 依照视图顺序给选区编号，并保留每个文件自己的扩展名。
pub fn numbered_renames<'a>(
    stem: &str,
    sources: &[(String, bool)],
    existing: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<RenameChange>, NameError> {
    validate(stem)?;
    let mut occupied: HashSet<_> = existing.into_iter().map(str::to_lowercase).collect();
    // 也保留选区的源名称，防止换序时一个待改名项目挡住另一个。
    occupied.extend(sources.iter().map(|(name, _)| name.to_lowercase()));
    let mut changes = Vec::with_capacity(sources.len());
    let mut number = 1;
    for (from, is_dir) in sources {
        let extension = if *is_dir { "" } else { split_extension(from).1 };
        loop {
            let to = format!("{stem} ({number}){extension}");
            number += 1;
            validate(&to)?;
            if &to == from {
                break;
            }
            if occupied.insert(to.to_lowercase()) {
                changes.push(RenameChange { from: from.clone(), to });
                break;
            }
        }
    }
    Ok(changes)
}

/// 生成不与现有项冲突的「副本」名字：`报告 - 副本.docx` → `报告 - 副本 (2).docx` …
///
/// `exists` 必须是大小写不敏感的比较（Windows 语义）；调用方传 Shell 的判断函数进来。
pub fn unique_copy_name(name: &str, exists: impl Fn(&str) -> bool) -> String {
    let (stem, ext) = split_extension(name);
    // 已经叫「X - 副本」的再加一次副本时，继续用 (2) 而不是叠成「X - 副本 - 副本」。
    let base = stem.strip_suffix(" - 副本").unwrap_or(stem);
    let first = format!("{base} - 副本{ext}");
    if !exists(&first) {
        return first;
    }
    for index in 2..10_000 {
        let candidate = format!("{base} - 副本 ({index}){ext}");
        if !exists(&candidate) {
            return candidate;
        }
    }
    // 一万次都撞名说明调用方给的 exists 有问题；给个必然唯一的兜底而不是死循环。
    format!("{base} - 副本 ({}){ext}", fallback_serial())
}

/// 源名字里哪些在目标目录中已经存在（Windows 语义：忽略大小写）。
///
/// 返回源名字的原样拼写，顺序与输入一致。调用方用它决定冲突策略：跳过时按这批名字
/// 把项从操作里剔除，展示时直接拼文案。目标目录的现有项由调用方提供，因为这个函数
/// 不能碰平台 API（可能来自 `std::fs`，也可能来自 Shell 命名空间）。
pub fn conflicting_names<'a>(
    sources: impl IntoIterator<Item = &'a str>,
    existing: impl IntoIterator<Item = &'a str>,
) -> Vec<String> {
    let existing: HashSet<String> = existing.into_iter().map(str::to_lowercase).collect();
    sources
        .into_iter()
        .filter(|name| existing.contains(&name.to_lowercase()))
        .map(str::to_string)
        .collect()
}

/// 生成不冲突的默认新建名：`新建文件夹`、`新建文件夹 (2)` …
pub fn unique_new_name(base: &str, ext: &str, exists: impl Fn(&str) -> bool) -> String {
    let first = format!("{base}{ext}");
    if !exists(&first) {
        return first;
    }
    for index in 2..10_000 {
        let candidate = format!("{base} ({index}){ext}");
        if !exists(&candidate) {
            return candidate;
        }
    }
    format!("{base} ({}){ext}", fallback_serial())
}

/// 「压缩为 ZIP 文件」的默认名（不含 `.zip`）。
///
/// 与 Explorer 一致：单选文件去扩展名（`a.txt` → `a`），单选文件夹沿用文件夹名，
/// 多选给固定名「新建压缩文件夹」——原生多选也没有一个能代表全部的名字，
/// 固定名比"取第一个"更可预期（换个人选同样的项，得到的名字不该变）。
///
/// `items` 是（显示名，是否文件夹）。空列表也走固定名：调用方应该在更早的地方拦住，
/// 但这里不 panic——压缩是用户可见的动作，宁可生成一个名字再报错。
pub fn archive_stem(items: &[(&str, bool)]) -> String {
    const MULTI: &str = "新建压缩文件夹";
    match items {
        [(name, is_dir)] => {
            // 文件夹名可能带尾部分隔符（`D:\照片\`），去掉再拼 `.zip`。
            let name = name.trim_end_matches(['\\', '/']);
            if *is_dir {
                if name.is_empty() {
                    MULTI.to_string()
                } else {
                    name.to_string()
                }
            } else {
                let (stem, _) = split_extension(name);
                if stem.is_empty() {
                    name.to_string()
                } else {
                    stem.to_string()
                }
            }
        }
        _ => MULTI.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_rename_numbers_in_view_order_and_reserves_existing_names() {
        let sources = [
            ("one.TXT".into(), false),
            ("dir.with.dot".into(), true),
            (".gitignore".into(), false),
            ("two.tar.gz".into(), false),
        ];
        let changes = numbered_renames("报告", &sources, ["报告 (1).txt"]).unwrap();
        let names: Vec<_> = changes.iter().map(|change| change.to.as_str()).collect();
        assert_eq!(names, ["报告 (2).TXT", "报告 (3)", "报告 (4)", "报告 (5).gz"]);
    }

    #[test]
    fn batch_rename_leaves_an_item_with_its_planned_name_in_place() {
        let sources = [("name (1).txt".into(), false), ("other.txt".into(), false)];
        assert_eq!(
            numbered_renames("name", &sources, std::iter::empty()).unwrap(),
            [RenameChange { from: "other.txt".into(), to: "name (2).txt".into() }],
        );
    }

    #[test]
    fn find_replace_rewrites_every_occurrence() {
        let rule = FindReplace { find: "IMG".into(), replace: "照片".into(), match_case: false, regex: false };
        assert_eq!(rule.apply("IMG_001.jpg").as_deref(), Some("照片_001.jpg"));
        assert_eq!(rule.apply("a-IMG-IMG.txt").as_deref(), Some("a-照片-照片.txt"));
        // 没有命中，或替换后与原名一致，都不算待执行项。
        assert_eq!(rule.apply("readme.txt"), None);
        assert_eq!(
            FindReplace { find: "a".into(), replace: "a".into(), match_case: true, regex: false }.apply("a"),
            None
        );
    }

    #[test]
    fn find_replace_is_case_insensitive_by_default_but_can_match_case() {
        let loose = FindReplace { find: "img".into(), replace: "x".into(), match_case: false, regex: false };
        assert_eq!(loose.apply("IMG_001.JPG").as_deref(), Some("x_001.JPG"));
        let strict = FindReplace { find: "img".into(), replace: "x".into(), match_case: true, regex: false };
        assert_eq!(strict.apply("IMG_001.JPG"), None);
        assert_eq!(strict.apply("img_001.JPG").as_deref(), Some("x_001.JPG"));
    }

    #[test]
    fn find_replace_keeps_multibyte_text_intact() {
        let rule = FindReplace { find: "报告".into(), replace: "总结".into(), match_case: false, regex: false };
        assert_eq!(rule.apply("年度报告（终稿）.docx").as_deref(), Some("年度总结（终稿）.docx"));
        // 折叠大小写不能破坏字节偏移：希腊字母 / 德语的 ß 仍要原样保留。
        let rule = FindReplace { find: "a".into(), replace: "b".into(), match_case: false, regex: false };
        assert_eq!(rule.apply("Äaß.txt").as_deref(), Some("Äbß.txt"));
    }

    #[test]
    fn find_replace_ignores_an_empty_search_term() {
        let rule = FindReplace { find: String::new(), replace: "x".into(), match_case: false, regex: false };
        assert!(!rule.is_active());
        assert_eq!(rule.apply("a.txt"), None);
    }

    #[test]
    fn regex_find_replace_uses_captures_and_reports_compile_errors() {
        let rule = FindReplace {
            find: r"^IMG_(\d+)\.(jpg|png)$".into(),
            replace: "photo_$1.$2".into(),
            match_case: false,
            regex: true,
        };
        assert_eq!(rule.apply("IMG_042.JPG").as_deref(), Some("photo_042.JPG"));
        assert_eq!(rule.apply("notes.txt"), None);
        assert!(rule.prepare().expect("有效正则").is_some());

        let bad = FindReplace { find: "(ab".into(), replace: "x".into(), match_case: false, regex: true };
        let error = bad.prepare().expect_err("括号未闭合");
        assert!(error.message().contains("括号没有闭合"));
        assert_eq!(bad.apply("abc"), None, "写法错误时不产生改名目标");

        let empty = FindReplace { find: String::new(), replace: "x".into(), match_case: false, regex: true };
        assert!(empty.prepare().expect("空模式不报错").is_none());
        assert_eq!(empty.apply("a.txt"), None);
    }

    #[test]
    fn ordinary_names_pass() {
        for name in ["报告.docx", "a", "新建文件夹", "file.tar.gz", ".gitignore"] {
            assert!(validate(name).is_ok(), "{name} 应当合法");
        }
    }

    #[test]
    fn invalid_characters_are_reported_by_char() {
        assert_eq!(validate("a?b"), Err(NameError::InvalidChar('?')));
        assert_eq!(validate("a:b"), Err(NameError::InvalidChar(':')));
        assert_eq!(validate("a\u{1}b"), Err(NameError::InvalidChar('\u{1}')));
    }

    #[test]
    fn reserved_device_names_are_rejected_with_extension_too() {
        assert_eq!(validate("CON"), Err(NameError::Reserved));
        assert_eq!(validate("nul.txt"), Err(NameError::Reserved));
        assert_eq!(validate("COM1.log"), Err(NameError::Reserved));
        // 不是保留名，只是长得像
        assert!(validate("CONSOLE.txt").is_ok());
        assert!(validate("COM10.txt").is_ok());
    }

    #[test]
    fn trailing_dot_or_space_is_rejected() {
        assert_eq!(validate("abc."), Err(NameError::TrailingDotOrSpace));
        assert_eq!(validate("abc "), Err(NameError::TrailingDotOrSpace));
        assert_eq!(validate("   "), Err(NameError::Empty));
    }

    #[test]
    fn too_long_names_are_rejected() {
        let name = "a".repeat(256);
        assert_eq!(validate(&name), Err(NameError::TooLong));
        assert!(validate(&"a".repeat(255)).is_ok());
    }

    #[test]
    fn extension_split_keeps_leading_dots() {
        assert_eq!(split_extension("报告.docx"), ("报告", ".docx"));
        assert_eq!(split_extension(".gitignore"), (".gitignore", ""));
        assert_eq!(split_extension("noext"), ("noext", ""));
        assert_eq!(split_extension("a."), ("a.", ""));
    }

    #[test]
    fn copy_name_keeps_extension_and_numbers_on_collision() {
        let taken = ["报告 - 副本.docx", "报告 - 副本 (2).docx"];
        let name = unique_copy_name("报告.docx", |candidate| taken.contains(&candidate));
        assert_eq!(name, "报告 - 副本 (3).docx");

        let free = unique_copy_name("报告.docx", |_| false);
        assert_eq!(free, "报告 - 副本.docx");
    }

    #[test]
    fn copy_of_copy_does_not_stack_suffixes() {
        let name = unique_copy_name("报告 - 副本.docx", |_| false);
        assert_eq!(name, "报告 - 副本.docx");
    }

    #[test]
    fn new_name_numbers_when_taken() {
        let taken = ["新建文件夹"];
        assert_eq!(
            unique_new_name("新建文件夹", "", |c| taken.contains(&c)),
            "新建文件夹 (2)"
        );
    }

    #[test]
    fn the_last_resort_name_still_differs_between_calls() {
        // 永远"已存在"：一路撞到一万次上限，走兜底分支。
        let first = unique_copy_name("报告.docx", |_| true);
        let second = unique_copy_name("报告.docx", |_| true);
        assert_ne!(first, second, "兜底名在同一个进程里也不能重复");
        assert!(first.contains(" - 副本 ("), "兜底仍要保留副本的命名形状：{first}");
    }

    #[test]
    fn conflicts_ignore_case_and_keep_source_spelling() {
        let existing = ["Report.TXT", "图片"];
        let conflicts = conflicting_names(["report.txt", "图片", "别的.txt"], existing);
        // 返回的是源名字的原样拼写：展示冲突项时不能把用户的名字改小写。
        assert_eq!(conflicts, vec!["report.txt".to_string(), "图片".to_string()]);
    }

    #[test]
    fn no_conflicts_when_target_is_empty() {
        assert!(conflicting_names(["a.txt"], std::iter::empty::<&str>()).is_empty());
    }

    #[test]
    fn archive_name_drops_the_extension_of_a_single_file() {
        assert_eq!(archive_stem(&[("报告.docx", false)]), "报告");
        assert_eq!(archive_stem(&[("a.tar.gz", false)]), "a.tar");
        // 点开头文件没有扩展名，整个名字都是主干。
        assert_eq!(archive_stem(&[(".gitignore", false)]), ".gitignore");
        // 没有扩展名时不能拼出空名。
        assert_eq!(archive_stem(&[("readme", false)]), "readme");
    }

    #[test]
    fn archive_name_keeps_a_single_folder_name() {
        assert_eq!(archive_stem(&[("照片", true)]), "照片");
        // 带尾部分隔符的显示名不该拼出「照片\.zip」。
        assert_eq!(archive_stem(&[("照片\\", true)]), "照片");
    }

    #[test]
    fn archive_name_for_multiple_or_no_selection_is_fixed() {
        let many = [("a.txt", false), ("b.txt", false)];
        assert_eq!(archive_stem(&many), "新建压缩文件夹");
        assert_eq!(archive_stem(&[]), "新建压缩文件夹");
    }
}
