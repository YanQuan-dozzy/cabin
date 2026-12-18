//! Win10 搜索功能区的筛选选项，交给现有查询引擎执行。

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, TzSpecificLocalTimeToSystemTimeEx,
};
use cabin_core::i18n::tr;
use windows_reactor::MenuItem;

/// 功能区中可以独立选择条件的筛选组。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchFilterGroup {
    Date,
    Kind,
    Size,
    Property,
}

struct FilterOption {
    label: &'static str,
    condition: FilterCondition,
}

enum FilterCondition {
    Text(&'static str),
    LocalDays { first: i64, end: i64 },
}

impl FilterOption {
    const fn new(label: &'static str, expression: &'static str) -> Self {
        Self { label, condition: FilterCondition::Text(expression) }
    }

    const fn dates(label: &'static str, first: i64, end: i64) -> Self {
        Self { label, condition: FilterCondition::LocalDays { first, end } }
    }
}

const ANY_FILTER: FilterOption = FilterOption::new("不限", "");

impl SearchFilterGroup {
    const GROUPS: [Self; 4] = [Self::Date, Self::Kind, Self::Size, Self::Property];

    fn options(self) -> &'static [FilterOption] {
        match self {
            Self::Date => DATE_OPTIONS,
            Self::Kind => KIND_OPTIONS,
            Self::Size => SIZE_OPTIONS,
            Self::Property => PROPERTY_OPTIONS,
        }
    }
}

const DATE_OPTIONS: &[FilterOption] = &[
    ANY_FILTER,
    FilterOption::dates("今天", 0, 1),
    FilterOption::dates("昨天", -1, 0),
    FilterOption::dates("最近 7 天", -6, 1),
    FilterOption::dates("最近 30 天", -29, 1),
];

const KIND_OPTIONS: &[FilterOption] = &[
    ANY_FILTER,
    FilterOption::new("文档", "ext:txt;md;rtf;pdf;doc;docx;xls;xlsx;ppt;pptx;odt;ods;odp;csv"),
    FilterOption::new("图片", "ext:jpg;jpeg;png;gif;bmp;tif;tiff;webp;avif;heic;ico;svg"),
    FilterOption::new("音乐", "ext:mp3;wav;flac;aac;m4a;wma;ogg;opus"),
    FilterOption::new("视频", "ext:mp4;mkv;avi;mov;m4v;wmv;webm;mpeg;mpg"),
    FilterOption::new("压缩包", "ext:zip;7z;rar;tar;gz;bz2;xz;zst"),
    FilterOption::new("源代码", "ext:rs;c;h;cpp;hpp;cs;js;jsx;ts;tsx;py;go;java;kt;rb;swift;sh;ps1;html;css;sql"),
];

const SIZE_OPTIONS: &[FilterOption] = &[
    ANY_FILTER,
    FilterOption::new("空（0 字节）", "size:0"),
    FilterOption::new("极小（至 16 KB）", "size:1..16384"),
    FilterOption::new("小（16 KB–1 MB）", "size:16385..1m"),
    FilterOption::new("中（1–128 MB）", "size:1048577..128m"),
    FilterOption::new("大（128 MB–1 GB）", "size:134217729..1g"),
    FilterOption::new("很大（1–4 GB）", "size:1073741825..4g"),
    FilterOption::new("巨大（超过 4 GB）", "size:>4g"),
];

const PROPERTY_OPTIONS: &[FilterOption] = &[
    ANY_FILTER,
    FilterOption::new("有扩展名", "ext:*"),
    FilterOption::new("无扩展名", "file: !ext:*"),
    FilterOption::new("名称包含空格", "\" \""),
];

/// 功能区筛选与手动键入的表达式独立。同一组可更换，其他组保留。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SearchFilters {
    choices: [usize; SearchFilterGroup::GROUPS.len()],
}

impl SearchFilters {
    pub(super) fn items(
        &self,
        group: SearchFilterGroup,
        key_for: impl Fn(usize) -> String,
    ) -> Vec<MenuItem> {
        group.options().iter().enumerate().map(|(index, option)| {
            // 选项的显示文案翻译，`label` 本身仍是英文查询表达式的一部分，不参与显示。
            let label = if self.choices[group as usize] == index {
                format!("✓ {}", tr(option.label))
            } else {
                tr(option.label).to_string()
            };
            MenuItem::item(key_for(index), label)
        })
        .collect()
    }

    pub(super) fn is_active(&self, group: SearchFilterGroup) -> bool {
        self.choices[group as usize] != 0
    }

    pub(super) fn set(&mut self, group: SearchFilterGroup, choice: usize) -> bool {
        let selected = &mut self.choices[group as usize];
        if choice >= group.options().len() || *selected == choice {
            return false;
        }
        *selected = choice;
        true
    }

    /// 整段用户输入加一层括号，使 `甲 | 乙` 两个分支都受筛选约束。
    pub(super) fn query_text(&self, draft: &str) -> String {
        let mut filters = Vec::new();
        for group in SearchFilterGroup::GROUPS {
            let selected = self.choices[group as usize];
            if selected == 0 {
                continue;
            }
            let expression = match group.options()[selected].condition {
                FilterCondition::Text(expression) => expression.to_string(),
                FilterCondition::LocalDays { first, end } => date_expression(first, end),
            };
            filters.push(expression);
        }
        if !filters.is_empty() {
            match content_clause(draft) {
                Ok(Some((_, tail))) => {
                    let clause = draft[..draft.len() - tail.len()].trim();
                    let mut expression = clause.to_string();
                    if !tail.trim().is_empty() {
                        expression.push_str(&format!(" < {} >", tail.trim()));
                    }
                    expression.push(' ');
                    expression.push_str(&filters.join(" "));
                    return expression;
                }
                Err(_) => return draft.to_string(),
                Ok(None) => {}
            }
        }
        match (draft.trim().is_empty(), filters.is_empty()) {
            (_, true) => draft.to_string(),
            (true, false) => filters.join(" "),
            (false, false) => format!("< {draft} > {}", filters.join(" ")),
        }
    }
}

/// 正文条件位于查询开头，后续为现有 Cabin 表达式。双引号可用两个连续双引号转义。
pub(super) fn content_clause(draft: &str) -> Result<Option<(String, &str)>, &'static str> {
    let Some((field, value)) = draft.trim_start().split_once(':') else { return Ok(None) };
    if field != "内容" && !field.eq_ignore_ascii_case("content") && !field.eq_ignore_ascii_case("contents") {
        return Ok(None);
    }
    let value = value.trim_start();
    let missing = "请在正文条件后输入关键词，短语用双引号括起";
    let (phrase, tail) = if let Some(quoted) = value.strip_prefix('"') {
        let mut chars = quoted.char_indices().peekable();
        let mut phrase = String::new();
        let tail = loop {
            match chars.next() {
                Some((_, '"')) if chars.next_if(|(_, ch)| *ch == '"').is_some() => phrase.push('"'),
                Some((index, '"')) => break &quoted[index + 1..],
                Some((_, ch)) => phrase.push(ch),
                None => return Err("正文短语缺少结束引号"),
            }
        };
        (phrase, tail)
    } else {
        let end = value.find(char::is_whitespace).unwrap_or(value.len());
        let (phrase, tail) = value.split_at(end);
        if phrase.contains('"') {
            return Err("请把正文短语完整放在双引号内");
        }
        (phrase.to_string(), tail)
    };
    if phrase.trim().is_empty() || phrase.contains('\0') {
        return Err(missing);
    }
    if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
        return Err("正文短语与后续筛选之间需要空格");
    }
    Ok(Some((phrase, tail)))
}

/// 菜单只切换能在两个模式中无歧义表示的短语。单独输入的筛选条件保留原义。
pub(super) fn content_toggle(draft: &str) -> Option<String> {
    let draft = draft.trim();
    let plain = |phrase: &str| !phrase.trim().is_empty() && !phrase.contains(['"', ':', '<', '>', '|', '!', '*', '?']);
    match content_clause(draft).ok()? {
        Some((phrase, tail)) if plain(&phrase) => Some(format!("\"{phrase}\"{tail}")),
        Some(_) => None,
        None => {
            let phrase = draft.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')).unwrap_or(draft);
            plain(phrase).then(|| format!("content:\"{phrase}\""))
        }
    }
}

/// 从基线与额外筛选生成可在最近历史、保存的查询或设置变化后重放的表达式。
/// 更换正文短语需要重新请求 Windows Search。
pub(super) fn replayable_refinement(base: &str, extra: &str) -> Option<String> {
    let base = base.trim();
    let extra = extra.trim();
    if base == extra || extra.is_empty() {
        return Some(base.to_string());
    }
    let baseline = content_clause(base).ok()?;
    let additional = content_clause(extra).ok()?;
    let extra = match additional {
        None => extra,
        Some((phrase, tail)) if baseline.as_ref().is_some_and(|(original, _)| original == &phrase) => tail.trim(),
        Some(_) => return None,
    };
    if extra.is_empty() {
        return Some(base.to_string());
    }
    let Some((_, filter)) = baseline else { return Some(format!("< {base} > < {extra} >")) };
    let clause = base[..base.len() - filter.len()].trim();
    let filter = filter.trim();
    Some(if filter.is_empty() {
        format!("{clause} < {extra} >")
    } else {
        format!("{clause} < {filter} > < {extra} >")
    })
}

fn date_expression(first: i64, end: i64) -> String {
    // SAFETY: API 按值返回本地时间，无入参和出参指针。
    let today = unsafe { GetLocalTime() };
    let midnight = SYSTEMTIME {
        wYear: today.wYear,
        wMonth: today.wMonth,
        wDay: today.wDay,
        ..SYSTEMTIME::default()
    };
    if let Some((start, end)) = utc_midnight(midnight, first).zip(utc_midnight(midnight, end)) {
        return format!("date:>={start} date:<{end}");
    }
    // 保留一致的日期条件。正常的现代 Windows 日期都可以转换为 FILETIME。
    format!("date:{:04}-{:02}-{:02}", today.wYear, today.wMonth, today.wDay)
}

fn utc_midnight(midnight: SYSTEMTIME, offset: i64) -> Option<String> {
    const TICKS_PER_DAY: i64 = 86_400 * 10_000_000;
    // 先在本地日历上移动天数，再分别算两个边界的时区偏移，跨夏令时时仍按当地午夜。
    let mut clock = FILETIME::default();
    // SAFETY: 两个结构体在调用期间有效。
    unsafe { SystemTimeToFileTime(&midnight, &mut clock) }.ok()?;
    let ticks = (i64::from(clock.dwHighDateTime) << 32) | i64::from(clock.dwLowDateTime);
    let ticks = ticks.checked_add(offset * TICKS_PER_DAY)?;
    let clock = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = SYSTEMTIME::default();
    let mut utc = SYSTEMTIME::default();
    // SAFETY: 结构体为有效栈变量，空时区指针表示使用系统时区。
    unsafe {
        FileTimeToSystemTime(&clock, &mut local).ok()?;
        if TzSpecificLocalTimeToSystemTimeEx(None, &local, &mut utc).is_err() {
            utc = local;
        }
    }
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        utc.wYear, utc.wMonth, utc.wDay, utc.wHour, utc.wMinute, utc.wSecond
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cabin_search::Query;

    #[test]
    fn contents_preserve_terms_and_scope_the_trailing_expression_under_ribbon_filters() {
        let mut filters = SearchFilters::default();
        assert!(filters.set(SearchFilterGroup::Kind, 1));
        let query = filters.query_text(r#"内容:"评审 ""结论""" ext:txt | ext:md"#);
        let (phrase, tail) = content_clause(&query).unwrap().unwrap();
        assert_eq!(phrase, r#"评审 "结论""#);
        assert!(tail.trim_start().starts_with("< ext:txt | ext:md > "));
        assert!(Query::parse_detailed(tail).unwrap().is_some());
        assert_eq!(content_clause(" CONTENT:minutes "), Ok(Some(("minutes".to_string(), " "))));
        assert!(content_clause("content:").is_err());
        assert!(content_clause("content:\"missing").is_err());
        assert_eq!(content_clause(r#"file:"内容:记录""#), Ok(None));
    }

    #[test]
    fn contents_toggle_and_refinement_preserve_the_original_property_conditions() {
        assert_eq!(content_toggle("项目结论 ext:txt"), None);
        assert_eq!(content_toggle("\"项目 结论\""), Some("content:\"项目 结论\"".into()));
        assert_eq!(content_toggle("content:\"项目 结论\" ext:txt"), Some("\"项目 结论\" ext:txt".into()));
        let base = "内容:\"项目 结论\" ext:txt;docx";
        let additional = "content:\"项目 结论\" size:>1k";
        let replay = replayable_refinement(base, additional).unwrap();
        let (phrase, filter) = content_clause(&replay).unwrap().unwrap();
        assert_eq!(phrase, "项目 结论");
        assert_eq!(filter, " < ext:txt;docx > < size:>1k >");
        assert!(Query::parse_detailed(filter).unwrap().is_some());
        assert_eq!(replayable_refinement(base, "content:别的"), None);
    }

    #[test]
    fn changing_kind_preserves_other_ribbon_filters_and_wraps_the_whole_draft() {
        let mut filters = SearchFilters::default();
        assert!(filters.set(SearchFilterGroup::Kind, 1));
        assert!(filters.set(SearchFilterGroup::Size, 1));
        let first = filters.query_text("report | invoice");
        assert!(first.starts_with("< report | invoice > ext:txt;"));
        assert!(first.ends_with(" size:0"));
        assert!(filters.set(SearchFilterGroup::Kind, 2));
        let second = filters.query_text("report | invoice");
        assert!(second.starts_with("< report | invoice > ext:jpg;"));
        assert!(second.ends_with(" size:0"));
    }

    #[test]
    fn date_filter_can_run_without_typed_keywords() {
        let mut filters = SearchFilters::default();
        assert!(filters.set(SearchFilterGroup::Date, 2));
        assert!(Query::parse(&filters.query_text("")).is_some());
        assert!(filters.set(SearchFilterGroup::Date, 0));
        assert!(filters.query_text("").is_empty());
    }

    /// 功能区筛选会把整段输入包进 `< >`：`case:` 在分组里也必须仍然作用于整条查询。
    #[test]
    fn ribbon_filters_keep_a_leading_case_switch_working() {
        let mut filters = SearchFilters::default();
        assert!(filters.set(SearchFilterGroup::Kind, 1));
        let text = filters.query_text("case: Report");
        assert!(text.starts_with("< case: Report >"), "{text}");
        let query = Query::parse(&text).expect("分组里的开关可以解析");
        assert!(query.case_sensitive());
    }
}
