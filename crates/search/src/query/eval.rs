use super::*;

impl Expr {
    /// 命中返回"相关性基数"，不命中返回 `None`。
    ///
    /// `fuzzy` 只影响名字词（`Term`）；`!` 取反也跟着放宽——语义上"不要包含这些字"，
    /// 与正向命中保持同一套匹配规则，否则 `!abc` 在模糊模式下会显得比正向更宽松。
    /// `case_sensitive` 同样只作用于名字词与通配符，筛选器的值保持大小写不敏感。
    pub(crate) fn evaluate(
        &self,
        candidate: &Candidate<'_>,
        fuzzy: bool,
        case_sensitive: bool,
    ) -> Option<i32> {
        match self {
            Self::Term(term) => term.score(candidate, fuzzy, case_sensitive),
            Self::Regex(regex) => {
                // 不敏感时用调用方预先折叠的名字，与普通词同一套候选字段。
                let name = if case_sensitive {
                    candidate.name
                } else {
                    candidate.folded_name
                };
                regex.is_match(name).then_some(SCORE_WILDCARD)
            }
            Self::Ext(extensions) => {
                if candidate.is_dir {
                    return None;
                }
                let (stem, ext) = candidate.folded_name.rsplit_once('.')?;
                extensions
                    .iter()
                    .any(|value| value == ext || (value == "*" && !stem.is_empty() && !ext.is_empty()))
                    .then_some(0)
            }
            Self::Path(needle) => {
                let path = candidate.path?;
                contains_folded(path, needle).then_some(0)
            }
            Self::Dir(directory) => (candidate.is_dir == *directory).then_some(0),
            Self::Size(range) => {
                let size = candidate.size?;
                (range.min.is_none_or(|min| size >= min)
                    && range.max.is_none_or(|max| size <= max))
                .then_some(0)
            }
            Self::Date(range) => {
                let modified = candidate.modified?.0;
                (range.from.is_none_or(|from| modified >= from)
                    && range.to.is_none_or(|to| modified < to))
                .then_some(0)
            }
            // 文件看大小，目录看"有没有子项"。两项都拿不到确定答案就不命中。
            Self::Empty => {
                if candidate.is_dir {
                    candidate.empty_dir?.then_some(0)
                } else {
                    (candidate.size? == 0).then_some(0)
                }
            }
            Self::And(values) => values.iter().try_fold(0i32, |sum, value| {
                value
                    .evaluate(candidate, fuzzy, case_sensitive)
                    .map(|score| sum + score)
            }),
            Self::Or(values) => values
                .iter()
                .filter_map(|value| value.evaluate(candidate, fuzzy, case_sensitive))
                .max(),
            Self::Not(value) => value
                .evaluate(candidate, fuzzy, case_sensitive)
                .is_none()
                .then_some(0),
        }
    }
}

/// 收集高亮词与候选项要提供的字段。`!` 之后的词不参与高亮，但过滤仍然要读取相应字段。
pub(crate) fn collect(expr: &Expr, negated: bool, highlights: &mut Vec<String>, fields: &mut CandidateFields) {
    match expr {
        Expr::Term(term) => {
            if !negated && !term.wildcard {
                highlights.push(term.folded.clone());
            }
        }
        Expr::Path(_) => fields.path = true,
        Expr::Size(_) => fields.size = true,
        Expr::Date(_) => fields.modified = true,
        // 文件看大小，目录看子项数：两种元数据都要请求。
        Expr::Empty => {
            fields.size = true;
            fields.empty_dir = true;
        }
        Expr::And(values) | Expr::Or(values) => {
            for value in values {
                collect(value, negated, highlights, fields);
            }
        }
        Expr::Not(value) => collect(value, !negated, highlights, fields),
        // 正则命中的是模式而不是某个可高亮的词；也不额外索取候选字段。
        Expr::Regex(_) | Expr::Ext(_) | Expr::Dir(_) => {}
    }
}

/// `needle` 已经是小写，`haystack` 保持原样；逐字符折叠后比较，不为整串分配小写副本。
pub(crate) fn contains_folded(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let needle_len = needle.chars().count();
    let chars: Vec<char> = haystack.chars().collect();
    if chars.len() < needle_len {
        return false;
    }
    chars.windows(needle_len).any(|window| {
        window
            .iter()
            .flat_map(|ch| ch.to_lowercase())
            .eq(needle.chars())
    })
}

/// 命中位置前面是不是词边界。`.txt` 的 `txt`、`my report` 的 `report` 都算。
pub(crate) fn is_word_boundary(text: &str, position: usize) -> bool {
    text[..position]
        .chars()
        .next_back()
        .is_some_and(|previous| !previous.is_alphanumeric())
}

/// `*`（任意串）与 `?`（任意一个字符）的匹配。逐字符回溯，不做递归。
pub(crate) fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    // 最近一个 `*` 的位置，以及它当时吞到的文本下标；失配时回退到这里再多吞一个字符。
    let mut star: Option<usize> = None;
    let mut star_text = 0usize;

    while ti < text.len() {
        if pi < pattern.len() && (pattern[pi] == '?' || pattern[pi] == text[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == '*' {
            star = Some(pi);
            star_text = ti;
            pi += 1;
        } else if let Some(star_pi) = star {
            pi = star_pi + 1;
            star_text += 1;
            ti = star_text;
        } else {
            return false;
        }
    }

    // 文本走完了，模式尾部剩下的只能是 `*`。
    pattern[pi..].iter().all(|&ch| ch == '*')
}

