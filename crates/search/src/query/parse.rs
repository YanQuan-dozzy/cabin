use super::*;

/// 切词。引号内原样保留（含空格），`<>|!` 是运算符，`!` 只有出现在词首才算取反——
/// 文件名里的感叹号（`重要!.txt`）不该被当成语法。
pub(crate) fn tokenize(input: &str) -> Result<Vec<Token>, QueryError> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    // 还没闭合的 `<` 个数。它决定一个 `>` 是分组符还是筛选器里的比较符。
    let mut open = 0usize;

    pub(crate) fn flush(tokens: &mut Vec<Token>, word: &mut String) {
        if !word.is_empty() {
            tokens.push(Token::Word(std::mem::take(word)));
        }
    }

    for ch in input.chars() {
        if ch == '"' {
            quoted = !quoted;
            continue;
        }
        if quoted {
            word.push(ch);
            continue;
        }
        // `size:>10m` / `date:<=2024` 里的 `<` `>` 是比较符，不是分组符。
        let filter_word = starts_with_ignore_case(&word, "size:")
            || starts_with_ignore_case(&word, "date:");
        // `regex:` 词内的 `|` 是正则交替（`regex:a|b` 属于同一个模式），不是查询 OR；
        // 两侧有空格时词已 flush、word 为空，`|` 仍按查询 OR 切分。
        // `<` `>` 在 Windows 文件名里非法，继续按查询分组符处理。
        let regex_word = starts_with_ignore_case(&word, "regex:");
        match ch {
            '<' if !filter_word && word.is_empty() => {
                tokens.push(Token::Open);
                open += 1;
            }
            // 有未闭合的 `<` 时，词尾的 `>` 是分组收尾；否则它属于当前这个词。
            '>' if !filter_word && (open > 0 || word.is_empty()) => {
                flush(&mut tokens, &mut word);
                tokens.push(Token::Close);
                open = open.saturating_sub(1);
            }
            '|' if regex_word => word.push(ch),
            '|' => {
                flush(&mut tokens, &mut word);
                tokens.push(Token::Or);
            }
            '!' if word.is_empty() => tokens.push(Token::Not),
            ch if ch.is_whitespace() => flush(&mut tokens, &mut word),
            ch => word.push(ch),
        }
    }
    if quoted {
        return Err(QueryError::new("引号没有闭合"));
    }
    flush(&mut tokens, &mut word);
    Ok(tokens)
}

/// 大小写不敏感的前缀比较，只比字节，不做字符串切片（词可能以非 ASCII 开头）。
pub(crate) fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

/// 词是不是大小写开关，是的话返回它要求的值（`true` = 区分大小写）。
pub(crate) fn case_modifier(word: &str) -> Option<bool> {
    if word.eq_ignore_ascii_case("case:") {
        Some(true)
    } else if word.eq_ignore_ascii_case("nocase:") {
        Some(false)
    } else {
        None
    }
}

/// 摘掉 `case:` / `nocase:` 并返回整条查询的大小写设置。
///
/// 为什么在解析布尔表达式之前做：大小写是**整条查询**的开关，不是布尔原子。
/// 留一个 `Expr::Case` 在 `|` 或 `!` 下面，语义就没法自洽（`!case:` 该取反什么？），
/// 所以这里直接规定：
///
/// - 它可以写在顶层，也可以写在 `< >` 分组里（功能区筛选会把整段输入包进 `< >`，
///   所以分组不能一概拒绝）；不管写在哪里，作用范围都是整条查询；
/// - 但不能紧跟 `!`、不能是 `|` 的某个操作数——那会让人以为开关只管一侧，直接报错；
/// - `case:` 与 `nocase:` 同时出现是同一维度的冲突，报错而不是静默取一个。
///
/// 同一个开关写两遍是幂等的，不算冲突。
pub(crate) fn take_case_modifier(tokens: &mut Vec<Token>) -> Result<bool, QueryError> {
    let mut case: Option<bool> = None;
    let mut kept = Vec::with_capacity(tokens.len());
    let mut previous: Option<Token> = None;
    let mut index = 0;
    while index < tokens.len() {
        let token = tokens[index].clone();
        let modifier = if let Token::Word(text) = &token {
            case_modifier(text)
        } else {
            None
        };
        let Some(value) = modifier else {
            kept.push(token.clone());
            previous = Some(token.clone());
            index += 1;
            continue;
        };
        match previous {
            Some(Token::Not) => {
                return Err(QueryError::new("case: / nocase: 不能取反"));
            }
            Some(Token::Or) => {
                return Err(QueryError::new(
                    "case: / nocase: 不能只作用于 `|` 的一侧",
                ));
            }
            _ => {}
        }
        if matches!(tokens.get(index + 1), Some(Token::Or)) {
            return Err(QueryError::new(
                "case: / nocase: 不能只作用于 `|` 的一侧",
            ));
        }
        match case {
            Some(existing) if existing != value => {
                return Err(QueryError::new("case: 与 nocase: 不能同时出现"));
            }
            _ => case = Some(value),
        }
        // 摘掉之后前一个记号就不算了：`case: case: a` 应当按幂等处理。
        previous = None;
        index += 1;
    }
    *tokens = kept;
    Ok(case.unwrap_or(false))
}

pub(crate) struct Parser {
    pub(crate) tokens: Vec<Token>,
    pub(crate) at: usize,
    /// `case:` / `nocase:` 决定的整条查询大小写，`regex:` 编译时要用。
    pub(crate) case_sensitive: bool,
}

impl Parser {
    pub(crate) fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    pub(crate) fn or(&mut self, depth: usize) -> Result<Expr, QueryError> {
        if depth >= MAX_DEPTH {
            return Err(QueryError::new("搜索分组嵌套过深"));
        }
        let mut values = vec![self.and(depth + 1)?];
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            values.push(self.and(depth + 1)?);
        }
        Ok(if values.len() == 1 {
            values.pop().expect("至少一项")
        } else {
            Expr::Or(values)
        })
    }

    pub(crate) fn and(&mut self, depth: usize) -> Result<Expr, QueryError> {
        let mut values = Vec::new();
        while !matches!(self.peek(), None | Some(Token::Close | Token::Or)) {
            values.push(self.atom(depth + 1)?);
        }
        if values.is_empty() {
            return Err(QueryError::new("运算符缺少关键词"));
        }
        Ok(if values.len() == 1 {
            values.pop().expect("至少一项")
        } else {
            Expr::And(values)
        })
    }

    pub(crate) fn atom(&mut self, depth: usize) -> Result<Expr, QueryError> {
        if depth >= MAX_DEPTH {
            return Err(QueryError::new("搜索分组嵌套过深"));
        }
        let token = self.peek().cloned();
        self.at += 1;
        match token {
            Some(Token::Not) => Ok(Expr::Not(Box::new(self.atom(depth + 1)?))),
            Some(Token::Open) => {
                let value = self.or(depth + 1)?;
                if self.peek() != Some(&Token::Close) {
                    return Err(QueryError::new("搜索分组没有闭合：缺少 `>`"));
                }
                self.at += 1;
                Ok(value)
            }
            Some(Token::Word(text)) => parse_word(&text, self.case_sensitive),
            _ => Err(QueryError::new("搜索表达式不完整")),
        }
    }
}

/// 把一个词解析成筛选器或名字词。
///
/// 关键字统一小写比较（`EXT:` 也认）；`path:` 与 `regex:` 的值保持原样（只把 `path:` 的
/// `/` 归成 `\`）。
pub(crate) fn parse_word(raw: &str, case_sensitive: bool) -> Result<Expr, QueryError> {
    let lower = raw.to_lowercase();

    if lower == "folder:" {
        return Ok(Expr::Dir(true));
    }
    if lower == "file:" {
        return Ok(Expr::Dir(false));
    }
    if lower == "empty:" {
        return Ok(Expr::Empty);
    }
    // 大小写开关在 `take_case_modifier` 里摘掉；走到这里说明用户给它带了值。
    if lower.starts_with("case:") || lower.starts_with("nocase:") {
        return Err(QueryError::new(
            "case: / nocase: 不带值，直接写 case: 或 nocase:",
        ));
    }
    if lower.starts_with("empty:") {
        return Err(QueryError::new("empty: 不带值，直接写 empty:"));
    }
    if let Some(pattern) = strip_keyword(raw, "regex:") {
        if pattern.is_empty() {
            return Err(QueryError::new("regex: 后面要写正则表达式"));
        }
        // 模式保持原大小写交给编译器：`case:` 敏感时原样比较，不敏感时由编译器折小写。
        return Regex::compile(pattern, !case_sensitive)
            .map(Expr::Regex)
            .map_err(|error: RegexError| QueryError::new(error.message()));
    }
    if let Some(value) = lower.strip_prefix("ext:") {
        let values: Vec<String> = value
            .split(';')
            .map(|part| part.trim().trim_start_matches('.'))
            .filter(|part| !part.is_empty())
            .map(str::to_string)
            .collect();
        if values.is_empty() {
            return Err(QueryError::new("ext: 后面要写扩展名，例如 ext:pdf;docx"));
        }
        return Ok(Expr::Ext(values));
    }
    // 关键字大小写不敏感认，值保持原样（`path:D:\Docs` 不该被折成小写再回写）。
    if let Some(value) = strip_keyword(raw, "path:") {
        let value = value.replace('/', "\\").to_lowercase();
        if value.is_empty() {
            return Err(QueryError::new("path: 后面要写路径片段"));
        }
        return Ok(Expr::Path(value));
    }
    if let Some(value) = lower.strip_prefix("size:") {
        return Ok(Expr::Size(parse_size(value)?));
    }
    if let Some(value) = lower.strip_prefix("date:") {
        return Ok(Expr::Date(parse_date(value)?));
    }
    // `\` 说明用户想按路径找。
    if lower.contains('\\') {
        return Ok(Expr::Path(lower.replace('/', "\\")));
    }
    if lower.contains(':') {
        return Err(QueryError::new(
            "不认识的筛选条件；可用 ext: / file: / folder: / path: / size: / date: / empty:",
        ));
    }
    Ok(Expr::Term(Term::new(raw)))
}

pub(crate) fn strip_keyword<'a>(raw: &'a str, keyword: &str) -> Option<&'a str> {
    raw.get(..keyword.len())
        .filter(|head| head.eq_ignore_ascii_case(keyword))
        .map(|_| &raw[keyword.len()..])
}

pub(crate) fn parse_size(text: &str) -> Result<SizeRange, QueryError> {
    let invalid = || QueryError::new("size: 的写法是 size:>10m、size:1k..2g 或 size:0");
    let text = text.trim();
    if text.is_empty() {
        return Err(invalid());
    }
    if let Some((low, high)) = text.split_once("..") {
        return Ok(SizeRange {
            min: Some(size_value(low).ok_or_else(invalid)?),
            max: Some(size_value(high).ok_or_else(invalid)?),
        });
    }
    // 长的前缀先匹配，否则 `>=10m` 会被当成 `>` + `=10m`。
    for (prefix, op) in [(">=", 4u8), ("<=", 3), (">", 1), ("<", 2), ("=", 0)] {
        if let Some(rest) = text.strip_prefix(prefix) {
            let value = size_value(rest).ok_or_else(invalid)?;
            return Ok(match op {
                1 => SizeRange {
                    min: Some(value.saturating_add(1)),
                    max: None,
                },
                2 => SizeRange {
                    min: None,
                    max: Some(value.saturating_sub(1)),
                },
                3 => SizeRange {
                    min: None,
                    max: Some(value),
                },
                4 => SizeRange {
                    min: Some(value),
                    max: None,
                },
                _ => SizeRange {
                    min: Some(value),
                    max: Some(value),
                },
            });
        }
    }
    let value = size_value(text).ok_or_else(invalid)?;
    Ok(SizeRange {
        min: Some(value),
        max: Some(value),
    })
}

/// `10m` → 字节数。单位按 1024 进，`b` 可省。
pub(crate) fn size_value(text: &str) -> Option<u64> {
    let text = text.trim();
    let (number, unit) = match text.chars().last()? {
        ch if ch.is_ascii_alphabetic() => (&text[..text.len() - ch.len_utf8()], ch),
        _ => (text, 'b'),
    };
    let value: f64 = number.trim().parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scale = match unit.to_ascii_lowercase() {
        'b' => 1.0,
        'k' => 1024.0,
        'm' => 1024.0 * 1024.0,
        'g' => 1024.0 * 1024.0 * 1024.0,
        't' => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((value * scale).round() as u64)
}

pub(crate) fn parse_date(text: &str) -> Result<DateRange, QueryError> {
    let invalid =
        || QueryError::new("date: 的写法是 date:>2024-01-01、date:<2024 或 date:2024-01..2024-06");
    let text = text.trim();
    if text.is_empty() {
        return Err(invalid());
    }
    if let Some((low, high)) = text.split_once("..") {
        let (low_start, _) = period(low).ok_or_else(invalid)?;
        let (_, high_end) = period(high).ok_or_else(invalid)?;
        return Ok(DateRange {
            from: Some(low_start),
            // 上界写成"下一段的开头"，语义与 `..` 的直觉一致。
            to: Some(high_end),
        });
    }
    for (prefix, op) in [(">=", 4u8), ("<=", 3), (">", 1), ("<", 2)] {
        if let Some(rest) = text.strip_prefix(prefix) {
            let (start, end) = period(rest).ok_or_else(invalid)?;
            return Ok(match op {
                1 => DateRange {
                    from: Some(end),
                    to: None,
                },
                2 => DateRange {
                    from: None,
                    to: Some(start),
                },
                3 => DateRange {
                    from: None,
                    to: Some(end),
                },
                _ => DateRange {
                    from: Some(start),
                    to: None,
                },
            });
        }
    }
    let (start, end) = period(text).ok_or_else(invalid)?;
    Ok(DateRange {
        from: Some(start),
        to: Some(end),
    })
}

/// 把年、月、日或 UTC 秒时间戳解析成 `[起, 止)` 的 FILETIME 刻度。
pub(crate) fn period(text: &str) -> Option<(i64, i64)> {
    let (date, clock) = text
        .split_once('t')
        .map_or((text, None), |(date, clock)| (date, Some(clock)));
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    if !(1601..=9999).contains(&year) {
        return None;
    }
    let month: u32 = match parts.next() {
        Some(value) if !value.is_empty() => value.parse().ok()?,
        Some(_) => return None,
        None if clock.is_none() => {
            let start = days_from_civil(year, 1, 1);
            let end = days_from_civil(year + 1, 1, 1);
            return Some((ticks(start), ticks(end)));
        }
        None => return None,
    };
    if !(1..=12).contains(&month) {
        return None;
    }
    let day: u32 = match parts.next() {
        Some(value) if !value.is_empty() => value.parse().ok()?,
        Some(_) => return None,
        None if clock.is_none() => {
            let (next_year, next_month) = if month == 12 {
                (year + 1, 1)
            } else {
                (year, month + 1)
            };
            return Some((
                ticks(days_from_civil(year, month, 1)),
                ticks(days_from_civil(next_year, next_month, 1)),
            ));
        }
        None => return None,
    };
    if parts.next().is_some() || !(1..=31).contains(&day) {
        return None;
    }
    let start = days_from_civil(year, month, day);
    if let Some(clock) = clock {
        let mut parts = clock.strip_suffix('z')?.split(':');
        let hour: i64 = parts.next()?.parse().ok()?;
        let minute: i64 = parts.next()?.parse().ok()?;
        let second: i64 = parts.next()?.parse().ok()?;
        if parts.next().is_some()
            || !(0..24).contains(&hour)
            || !(0..60).contains(&minute)
            || !(0..60).contains(&second)
        {
            return None;
        }
        // 功能区按 Windows 的本地日期取边界，再转换成 UTC 序列化，用于重跑和保存。
        let instant = ticks(start) + (hour * 3600 + minute * 60 + second) * 10_000_000;
        return Some((instant, instant + 10_000_000));
    }
    Some((ticks(start), ticks(start + 1)))
}

/// 自 1970-01-01 起的天数（Howard Hinnant 的 `days_from_civil`，公历）。
pub(crate) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let month = month as i64;
    let day_of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// 天数 → FILETIME（1601 起的 100ns）。
pub(crate) fn ticks(days: i64) -> i64 {
    const EPOCH_DELTA_DAYS: i64 = 11_644_473_600 / 86_400;
    (days + EPOCH_DELTA_DAYS) * 86_400 * 10_000_000
}

