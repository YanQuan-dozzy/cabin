//! 查询语义：分词、布尔表达式、筛选、匹配、打分。
//!
//! 两层语法，默认用第一层，需要时逐级加深——和原生 Explorer 一样，普通用户敲几个字
//! 就能用，不必先学语法：
//!
//! 1. **词**：空格分隔，全部命中（AND）。大小写不敏感（Unicode `to_lowercase`）。
//!    `*` / `?` 是通配符，含通配符的词匹配**整个名字**（`*.txt` 即"以 .txt 结尾"）；
//!    不含通配符的词是"名字里包含"。
//! 2. **表达式**：`"a b"` 引号保词组，`<a | b>` 分组，`|` 或，`!` 非；
//!    筛选器 `ext:pdf;docx`、`file:`、`folder:`、`path:片段`、`size:>10m`、`date:>2024-01`。
//! 3. **前缀修饰符**：`case:` / `nocase:` 是**整条查询**的大小写开关（默认不敏感，
//!    与原生一致，单独成词）；`empty:` 是普通筛选条件，匹配空文件与空目录，
//!    可以放进 `!` / `|` / 分组。`regex:<模式>` 按正则匹配文件名（见 [`crate::regex`]），
//!    同样可以取反、放进 `|` 与分组；模式里的空格要放在双引号里。
//!
//! 三层各管一件事：修饰符作用于整条查询，筛选器是布尔原子，普通词参与 AND/OR。
//! 同一维度冲突时**报错**而不是静默取一个——`case:` 与 `nocase:` 同时出现、
//! 大小写开关取反或只落在 `|` 的一侧、`empty:` / `case:` 带值，都会得到明确的提示。
//!
//! 布尔语法与筛选器关键字借自 ZSDesk 的 `fast_search/query.rs`（MIT，见
//! `crates/fs-win/THIRD-PARTY-NOTICES.md`）；打分规则是 Cabin 原有的，没有跟着搬
//! ——上游只判断"是否命中"，而这里要按"最像的排前面"排序。
//!
//! 打分只用于排序：名字开头命中 > 词边界命中（`.`/空格/`_`/`-` 之后）> 任意位置命中 >
//! 模糊（子序列）命中；同档里名字短的优先。只有筛选条件（如 `folder:`）时不比相关性，
//! 退化成按名字长度排。
//!
//! **模糊匹配默认关闭**（`Query::set_fuzzy`），思路借自 broot 的子序列匹配：连续段与词边界
//! 不给额外分，只把"字按顺序都出现"的名字收进最低一档。默认关的理由是原生 Explorer 只做
//! 子串匹配，多出来的命中会让"找某个文件"的列表变长；想要 `rpt` 也能找到 `report.txt`
//! 的用户在设置里打开。
//!
//! 通配符匹配自己写（30 行），不引 `nucleo` / `glob`：规则就这么点，
//! 引依赖会带来额外的构建时间与版本约束。

use std::fmt;

use cabin_core::entry::FileTime;

use crate::regex::{Regex, RegexError};

/// 各档命中的权重。乘 64 后减去名字长度，保证"短名优先"不会跨档。
const SCORE_PREFIX: i32 = 5;
const SCORE_BOUNDARY: i32 = 4;
const SCORE_WILDCARD: i32 = 3;
const SCORE_SUBSTRING: i32 = 2;
/// 模糊（子序列）命中。最低一档，永远排在子串命中之后。
const SCORE_FUZZY: i32 = 1;

/// 只有筛选条件时的基础权重。取 1 是为了仍能享受"短名优先"，但不冒充相关性。
/// 与模糊档同值不影响排序：带词的条件和纯筛选条件不会在同一查询里竞争同一档。
const SCORE_FILTER_ONLY: i32 = 1;

/// 输入上限。超过这个长度多半是粘贴了一大段文本，不是搜索。
const MAX_INPUT_CHARS: usize = 512;
/// 词数上限。防止用户粘一个超长表达式把解析拖成二次方。
const MAX_TOKENS: usize = 256;
/// 分组嵌套上限。
const MAX_DEPTH: usize = 32;

/// 查询表达式写错时的原因。UI 把它直接写进状态栏，所以文案要是给人看的。
///
/// `message` 存的是中文原文（也是 i18n 词典的键），[`QueryError::message`] 按当前界面
/// 语言翻译；词典里没有的键回落成原文，不会出现空提示。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueryError {
    kind: QueryErrorKind,
    message: &'static str,
}

/// 错误的大类。当前只有语法 / 取值错误（正则是其中之一）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryErrorKind {
    /// 语法或取值不合法（含正则表达式写错）。
    Syntax,
}

impl QueryError {
    fn new(message: &'static str) -> Self {
        Self {
            kind: QueryErrorKind::Syntax,
            message,
        }
    }

    pub fn kind(&self) -> QueryErrorKind {
        self.kind
    }

    pub fn message(&self) -> &str {
        cabin_core::i18n::tr(self.message)
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for QueryError {}

/// 一个匹配串。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Term {
    /// 原始大小写。`case:` 生效时用它比较。
    raw: String,
    /// 已转小写的匹配串。默认（大小写不敏感）用它比较。
    folded: String,
    /// 含 `*` / `?`：按整名匹配。
    wildcard: bool,
}

impl Term {
    fn new(raw: &str) -> Self {
        Self {
            raw: raw.to_string(),
            folded: raw.to_lowercase(),
            wildcard: raw.contains('*') || raw.contains('?'),
        }
    }

    /// 对候选名字打分。`case_sensitive` 由查询级 `case:` 决定：
    ///
    /// - 不敏感（默认）用折叠串，`candidate.folded_name` 由调用方预先小写；
    /// - 敏感时用原始串对原始名字，通配符与模糊匹配都跟着切到原始大小写。
    ///
    /// `fuzzy` 只在字面找不到时才生效，且只对普通词（不带通配符）生效：
    /// 通配符表达的是"整个名字的形状"，放宽成子序列会把语义搞丢。
    fn score(&self, candidate: &Candidate<'_>, fuzzy: bool, case_sensitive: bool) -> Option<i32> {
        let (needle, haystack) = if case_sensitive {
            (self.raw.as_str(), candidate.name)
        } else {
            (self.folded.as_str(), candidate.folded_name)
        };
        if self.wildcard {
            return glob_match(needle, haystack).then_some(SCORE_WILDCARD);
        }
        if let Some(position) = haystack.find(needle) {
            return Some(if position == 0 {
                SCORE_PREFIX
            } else if is_word_boundary(haystack, position) {
                SCORE_BOUNDARY
            } else {
                SCORE_SUBSTRING
            });
        }
        // 单字符查询做子序列匹配等于"名字里得有这么个字"，命中面太大，不进这条路径。
        if fuzzy && needle.chars().count() >= 2 && is_subsequence(needle, haystack) {
            return Some(SCORE_FUZZY);
        }
        None
    }
}

/// `needle` 的字符是否按顺序出现在 `haystack` 里（不要求连续）。
///
/// 与 broot 不同，这里不给"连续段 / 词边界"加分：那些分的用途是在模糊命中内部排序，
/// 而本项目的模糊档只有一个数值档位，档内靠名字长度决胜负（与其余档一致）。
/// 两个串都已折叠成小写，按 `char` 比较而不是字节——中文与组合字符才不会切错。
fn is_subsequence(needle: &str, haystack: &str) -> bool {
    let mut haystack = haystack.chars();
    for expected in needle.chars() {
        loop {
            match haystack.next() {
                Some(actual) if actual == expected => break,
                Some(_) => continue,
                None => return false,
            }
        }
    }
    true
}

/// 大小区间，闭区间。`None` 表示该侧不设限。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SizeRange {
    min: Option<u64>,
    max: Option<u64>,
}

/// 修改时间区间，按 `FileTime`（FILETIME 原值）左闭右开：`[from, to)`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DateRange {
    from: Option<i64>,
    to: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Expr {
    Term(Term),
    Ext(Vec<String>),
    Path(String),
    /// `true` = 只要目录，`false` = 只要文件。
    Dir(bool),
    Size(SizeRange),
    Date(DateRange),
    /// `empty:`：空文件（大小为 0）或空目录（没有子项）。
    Empty,
    /// `regex:`：对文件名做正则匹配（模式在解析时已编译，大小写跟随整条查询）。
    Regex(Regex),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
}

/// 一条待匹配的候选。字段都由调用方准备好，匹配过程不再分配。
#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a> {
    /// 原始大小写的名字（只用于算长度）。
    pub name: &'a str,
    /// 已折叠（小写）的名字。
    pub folded_name: &'a str,
    pub is_dir: bool,
    /// 完整路径。`path:` 筛选才用得到，其余情况可以传 `None`。
    pub path: Option<&'a str>,
    /// 大小与修改时间。索引里缺元数据的行传 `None`——带筛选时这类行不会被命中。
    pub size: Option<u64>,
    pub modified: Option<FileTime>,
    /// 目录是否没有任何子项。只有目录用得到；`None` = 索引答不了或调用方没查。
    ///
    /// `empty:` 对文件看 [`Candidate::size`]，对目录看这个字段；给不出确定答案时
    /// 一律不算命中——宁可少报，也不把"不知道"当成"空"。
    pub empty_dir: Option<bool>,
}

impl<'a> Candidate<'a> {
    /// 只有名字的候选：给"不关心筛选"的调用方（高亮、排序测试、老接口）。
    pub fn by_name(name: &'a str, folded_name: &'a str) -> Self {
        Self {
            name,
            folded_name,
            is_dir: false,
            path: None,
            size: None,
            modified: None,
            empty_dir: None,
        }
    }
}

/// 正文扫描的预筛条件：顶层 AND 里**必然成立**的 `ext:` / `size:`。
///
/// 为什么只认顶层 AND：条件出现在 `|` 或 `!` 下面时并不必然成立（`<ext:pdf | 报告>`
/// 里「报告」那条支路可以是任意扩展名），拿它预筛会把本该命中的文件挡在读文件之前。
/// 顶层 AND（含单个筛选词）里每一项都必须成立，才可以安全地"先筛后读"——这是本地
/// 正文回退扫描不必把整盘文件都读一遍的前提。
///
/// 预筛只允许**少读**，不允许少报：判断不了的名字（无扩展名、非 UTF-8、通配符写法）
/// 一律放行，最终命中仍由 [`Query::score`] 决定。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentPrefilter {
    /// 允许的扩展名（已小写、不带点）。`None` = 不限制。
    extensions: Option<Vec<String>>,
    /// 闭区间大小范围。`None` = 不限制。
    size: Option<(Option<u64>, Option<u64>)>,
}

impl ContentPrefilter {
    /// 是否真的带上了约束。没有约束时调用方可以省掉这两个判断。
    pub fn is_empty(&self) -> bool {
        self.extensions.is_none() && self.size.is_none()
    }

    /// 名字的扩展名是否可能命中。没有点的名字按"没有扩展名"处理，直接排除。
    pub fn accepts_name(&self, name: &str) -> bool {
        let Some(extensions) = &self.extensions else {
            return true;
        };
        let Some((_, ext)) = name.rsplit_once('.') else {
            return false;
        };
        // 只折叠扩展名本身：整名折叠会给每个候选分配一次字符串。
        let ext = ext.to_lowercase();
        extensions.contains(&ext)
    }

    /// 大小是否可能命中。闭区间，与 `Expr::Size` 的判定一致。
    pub fn accepts_size(&self, size: u64) -> bool {
        match self.size {
            None => true,
            Some((min, max)) => {
                min.is_none_or(|min| size >= min) && max.is_none_or(|max| size <= max)
            }
        }
    }

    /// 多个 `ext:` 同时出现时取交集：AND 要求每个都成立。
    fn restrict_extensions(&mut self, values: &[String]) {
        // 通配符（`ext:*`、`ext:pdf*`）的形状匹配留在打分里做，预筛只认精确扩展名。
        if values
            .iter()
            .any(|value| value.contains('*') || value.contains('?'))
        {
            return;
        }
        match &mut self.extensions {
            Some(existing) => existing.retain(|ext| values.iter().any(|value| value == ext)),
            None => self.extensions = Some(values.to_vec()),
        }
    }

    /// 多个 `size:` 同时出现时收紧区间。
    fn restrict_size(&mut self, range: &SizeRange) {
        self.size = Some(match self.size {
            None => (range.min, range.max),
            Some((min, max)) => (max_option(min, range.min), min_option(max, range.max)),
        });
    }
}

fn max_option(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

fn min_option(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.min(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

impl Query {
    /// 读文件之前就能判断的筛选条件。见 [`ContentPrefilter`]。
    pub fn content_prefilter(&self) -> ContentPrefilter {
        let mut prefilter = ContentPrefilter::default();
        collect_prefilter(&self.expr, &mut prefilter);
        prefilter
    }
}

fn collect_prefilter(expr: &Expr, out: &mut ContentPrefilter) {
    match expr {
        Expr::Ext(values) => out.restrict_extensions(values),
        Expr::Size(range) => out.restrict_size(range),
        // AND 的每个子项都必须成立；OR / NOT 里的条件不能当过滤条件用。
        Expr::And(values) => {
            for value in values {
                collect_prefilter(value, out);
            }
        }
        _ => {}
    }
}

/// 一个解析好的查询。空查询不是合法状态，所以用 `Option<Query>` 表示"没在搜索"。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    expr: Expr,
    /// 正向名字词，供高亮切分用；`!` 后面的词不算。
    highlights: Vec<String>,
    /// 只为用到这些条件的查询读取路径和元数据。
    fields: CandidateFields,
    /// 字面找不到时是否退回子序列匹配。默认关，由设置里的开关打开。
    fuzzy: bool,
    /// 名字词是否区分大小写。默认 `false`（与原生一致），由 `case:` / `nocase:` 决定。
    case_sensitive: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CandidateFields {
    path: bool,
    size: bool,
    modified: bool,
    /// 目录是否为空。`empty:` 用来决定要不要问索引 / 读目录。
    empty_dir: bool,
}

/// 词法记号。借 ZSDesk 的做法：先切记号，再按优先级下降解析，避免递归处理字符串。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Token {
    Word(String),
    Open,
    Close,
    Or,
    Not,
}

impl Query {
    /// 解析用户输入。空串或全空白返回 `None`——调用方据此退出搜索态。
    ///
    /// 表达式写错时也返回 `None`；要区分"空"与"写错"，用 [`Query::parse_detailed`]。
    pub fn parse(input: &str) -> Option<Self> {
        Self::parse_detailed(input).ok().flatten()
    }

    /// 解析并保留错误原因。`Ok(None)` = 空查询，`Err` = 语法错误。
    pub fn parse_detailed(input: &str) -> Result<Option<Self>, QueryError> {
        if input.chars().count() > MAX_INPUT_CHARS {
            return Err(QueryError::new("搜索内容过长"));
        }
        if input.contains('\0') {
            return Err(QueryError::new("搜索内容包含无效字符"));
        }
        let mut tokens = tokenize(input)?;
        if tokens.is_empty() {
            return Ok(None);
        }
        if tokens.len() > MAX_TOKENS {
            return Err(QueryError::new("搜索条件过多"));
        }
        // 大小写开关是整条查询的属性，先摘掉再解析布尔表达式。
        let case_sensitive = take_case_modifier(&mut tokens)?;
        if tokens.is_empty() {
            return Err(QueryError::new("case: / nocase: 后面要写搜索条件"));
        }

        let mut parser = Parser {
            tokens,
            at: 0,
            case_sensitive,
        };
        let expr = parser.or(0)?;
        if parser.at != parser.tokens.len() {
            return Err(QueryError::new("搜索分组不完整：多余的 `>`"));
        }

        let mut highlights = Vec::new();
        let mut fields = CandidateFields::default();
        collect(&expr, false, &mut highlights, &mut fields);
        Ok(Some(Self {
            expr,
            highlights,
            fields,
            fuzzy: false,
            case_sensitive,
        }))
    }

    /// 打开 / 关闭模糊（子序列）匹配。构造之后再设，是因为 `parse` 只认语法，
    /// 而"要不要放宽"是设置项，与输入无关。
    pub fn set_fuzzy(&mut self, on: bool) {
        self.fuzzy = on;
    }

    /// 当前是否允许模糊匹配。
    pub fn fuzzy(&self) -> bool {
        self.fuzzy
    }

    /// 名字词是否区分大小写（由 `case:` / `nocase:` 决定）。
    pub fn case_sensitive(&self) -> bool {
        self.case_sensitive
    }

    /// 用户输入的词（小写、不含通配符、不含 `!` 排除项）。UI 高亮时按这些片段切分名字。
    pub fn terms(&self) -> impl Iterator<Item = &str> {
        self.highlights.iter().map(String::as_str)
    }

    /// 有没有 `path:` 条件。索引查询据此决定要不要为每行还原路径。
    pub fn needs_path(&self) -> bool {
        self.fields.path
    }

    pub(crate) fn needs_size(&self) -> bool {
        self.fields.size
    }

    pub(crate) fn needs_modified(&self) -> bool {
        self.fields.modified
    }

    /// 要不要查"目录是否为空"。只有 `empty:` 会打开它。
    pub(crate) fn needs_empty_dir(&self) -> bool {
        self.fields.empty_dir
    }

    /// 命中打分：`None` 表示不匹配，数值越大越相关。
    ///
    /// 保留这个"只有名字"的入口，历史调用方与测试都还用它；新代码用
    /// [`Query::score_candidate`]，能带上目录位、路径与大小 / 时间。
    pub fn score(&self, name: &str) -> Option<i32> {
        let folded = name.to_lowercase();
        self.score_candidate(&Candidate::by_name(name, &folded))
    }

    /// 索引里的名字已经是折叠串，跳过 `to_lowercase` 的逐行分配。
    ///
    /// 只适用于大小写不敏感的查询：`case:` 需要原始大小写，索引路径请直接构造
    /// [`Candidate`] 调 [`Query::score_candidate`]。
    pub fn score_folded(&self, folded_name: &str) -> Option<i32> {
        self.score_candidate(&Candidate::by_name(folded_name, folded_name))
    }

    /// 完整打分：先判整棵表达式，再算相关性。
    pub fn score_candidate(&self, candidate: &Candidate<'_>) -> Option<i32> {
        let base = self
            .expr
            .evaluate(candidate, self.fuzzy, self.case_sensitive)?;
        let name = candidate.folded_name;
        // 折叠名多为 ASCII：字节数就是字符数，省掉逐字符解码；非 ASCII 仍按字符数。
        let length = if name.is_ascii() {
            name.len().min(63)
        } else {
            name.chars().count().min(63)
        } as i32;
        Some(base.max(SCORE_FILTER_ONLY) * 64 - length)
    }
}

mod eval;
mod parse;

pub(crate) use eval::*;
pub(crate) use parse::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_input_is_not_a_query() {
        assert_eq!(Query::parse(""), None);
        assert_eq!(Query::parse("   \t "), None);
        assert_eq!(Query::parse_detailed("  "), Ok(None));
    }

    #[test]
    fn all_terms_must_match() {
        let query = Query::parse("re port").expect("有效查询");
        assert!(query.score("my report.txt").is_some());
        assert!(query.score("re.txt").is_none(), "缺少第二个词");
        assert!(query.score("report").is_some());
    }

    #[test]
    fn matching_ignores_case() {
        let query = Query::parse("README").expect("有效查询");
        assert!(query.score("readme.md").is_some());
        assert!(query.score("README.MD").is_some());
    }

    #[test]
    fn wildcards_match_the_whole_name() {
        let query = Query::parse("*.txt").expect("有效查询");
        assert!(query.score("a.txt").is_some());
        assert!(query.score("a.txt.exe").is_none(), "通配匹配整名，不是子串");
        assert!(query.score("notes.txt").is_some());

        let query = Query::parse("img??.png").expect("有效查询");
        assert!(query.score("img01.png").is_some());
        assert!(query.score("img1.png").is_none(), "?? 要求两个字符");
    }

    #[test]
    fn wildcard_matching_handles_star_backtracking() {
        assert!(glob_match("*a*b*", "xxaxxbxx"));
        assert!(glob_match("*a*b*", "ab"));
        assert!(!glob_match("*a*b*", "ba"));
        assert!(glob_match("*", "anything"));
        assert!(glob_match("a*", "a"));
        assert!(!glob_match("a?c", "ac"));
    }

    #[test]
    fn prefix_beats_boundary_beats_substring() {
        let query = Query::parse("report").expect("有效查询");
        let prefix = query.score("report.txt").expect("前缀命中");
        let boundary = query.score("my report.txt").expect("词边界命中");
        let substring = query.score("misreport.txt").expect("子串命中");
        assert!(prefix > boundary, "{prefix} 应当高于 {boundary}");
        assert!(boundary > substring, "{boundary} 应当高于 {substring}");
    }

    #[test]
    fn shorter_names_win_within_the_same_quality() {
        let query = Query::parse("txt").expect("有效查询");
        let short = query.score("a.txt").expect("命中");
        let long = query.score("very-long-file-name.txt").expect("命中");
        assert!(short > long, "同档命中时短名更靠前：{short} vs {long}");
    }

    #[test]
    fn fuzzy_is_off_by_default() {
        let query = Query::parse("rpt").expect("有效查询");
        assert!(!query.fuzzy());
        assert!(query.score("report.txt").is_none(), "默认只做子串匹配");
    }

    #[test]
    fn fuzzy_matches_subsequences_in_order() {
        let mut query = Query::parse("rpt").expect("有效查询");
        query.set_fuzzy(true);
        assert!(query.score("report.txt").is_some(), "r-p-t 按顺序出现");
        assert!(query.score("tpr.txt").is_none(), "顺序不对不算命中");
        assert!(query.score("readme.md").is_none(), "缺 t");

        // 中文字符按 `char` 比较：`工合` 是 `工程合同` 的子序列。
        let mut query = Query::parse("工合").expect("有效查询");
        query.set_fuzzy(true);
        assert!(query.score("工程合同.pdf").is_some());
    }

    #[test]
    fn fuzzy_needs_at_least_two_characters() {
        let mut query = Query::parse("r").expect("有效查询");
        query.set_fuzzy(true);
        assert!(query.score("report.txt").is_some(), "单字仍是子串命中");
        assert!(query.score("报表.txt").is_none(), "单字不放宽成子序列");
    }

    #[test]
    fn fuzzy_ranks_below_substring() {
        let mut fuzzy = Query::parse("rpt").expect("有效查询");
        fuzzy.set_fuzzy(true);
        let literal = Query::parse("port").expect("有效查询");
        // 同一个名字：子串命中的档位必须高于子序列命中。
        let fuzzy_score = fuzzy.score("report.txt").expect("模糊命中");
        let literal_score = literal.score("report.txt").expect("子串命中");
        assert!(
            literal_score > fuzzy_score,
            "子串 {literal_score} 应当高于模糊 {fuzzy_score}"
        );
    }

    #[test]
    fn fuzzy_does_not_change_wildcard_or_negation_shape() {
        let mut query = Query::parse("*.txt").expect("有效查询");
        query.set_fuzzy(true);
        assert!(query.score("a.txt").is_some());
        assert!(query.score("a.txt.exe").is_none(), "通配仍匹配整名");

        let mut query = Query::parse("!rpt").expect("有效查询");
        query.set_fuzzy(true);
        assert!(query.score("report.txt").is_none(), "取反跟着放宽");
        assert!(query.score("readme.md").is_some());
    }

    #[test]
    fn folded_scoring_matches_the_regular_path() {
        let query = Query::parse("Read Me").expect("有效查询");
        assert_eq!(
            query.score("ReadMe.TXT"),
            query.score_folded(&"ReadMe.TXT".to_lowercase()),
            "索引里的折叠串必须与现算小写得到同样的分数"
        );
    }

    #[test]
    fn terms_expose_plain_words_for_highlighting() {
        let query = Query::parse("re *.txt").expect("有效查询");
        let terms: Vec<&str> = query.terms().collect();
        assert_eq!(terms, vec!["re"], "通配词不参与高亮");
    }

    // ---- 借用自 ZSDesk 的布尔语法 ----

    fn candidate<'a>(name: &'a str, is_dir: bool, path: &'a str) -> Candidate<'a> {
        Candidate {
            name,
            folded_name: name,
            is_dir,
            path: Some(path),
            size: Some(12),
            modified: Some(FileTime(0)),
            empty_dir: None,
        }
    }

    #[test]
    fn ext_kind_path_group_and_negation_work_together() {
        let query = Query::parse_detailed(r#""e:\资料\" ext:pdf;docx <合同 | 图纸> !草稿"#)
            .expect("语法应当有效")
            .expect("非空查询");
        assert!(query
            .score_candidate(&candidate("工程合同.pdf", false, r"e:\资料\工程合同.pdf"))
            .is_some());
        assert!(
            query
                .score_candidate(&candidate("工程合同.pdf", false, r"e:\其他\工程合同.pdf"))
                .is_none(),
            "路径条件不该被别的目录命中"
        );
        assert!(
            query
                .score_candidate(&candidate("图纸草稿.docx", false, r"e:\资料\图纸草稿.docx"))
                .is_none(),
            "!草稿 应当排除"
        );
        assert!(
            query
                .score_candidate(&candidate("合同.pdf", true, r"e:\资料\合同.pdf"))
                .is_none(),
            "ext: 只认文件"
        );
    }

    /// 预筛只取"必然成立"的条件：读文件之前能安全地少读，不能少报。
    #[test]
    fn content_prefilter_takes_only_necessary_top_level_filters() {
        let query = Query::parse("报告 ext:pdf;docx size:>1k").expect("有效查询");
        let prefilter = query.content_prefilter();
        assert!(!prefilter.is_empty());
        assert!(prefilter.accepts_name("a.pdf"));
        assert!(prefilter.accepts_name("A.DOCX"), "扩展名比较不区分大小写");
        assert!(!prefilter.accepts_name("a.txt"));
        assert!(!prefilter.accepts_name("noext"), "没有扩展名的名字不会被 ext: 命中");
        assert!(prefilter.accepts_size(2048));
        assert!(!prefilter.accepts_size(512), "size:>1k 只留大于 1024 的");

        // OR / NOT 里的条件并不必然成立，不能拿来预筛。
        assert!(Query::parse("<ext:pdf | 报告>")
            .expect("有效查询")
            .content_prefilter()
            .is_empty());
        assert!(Query::parse("!ext:pdf")
            .expect("有效查询")
            .content_prefilter()
            .is_empty());
        // 通配符与普通词都不构成可下推的约束。
        assert!(Query::parse("ext:*")
            .expect("有效查询")
            .content_prefilter()
            .is_empty());
        assert!(Query::parse("报告")
            .expect("有效查询")
            .content_prefilter()
            .is_empty());

        // 多个条件同时出现按 AND 收紧：扩展名取交集，大小取更窄的区间。
        let narrowed = Query::parse("ext:pdf;docx ext:docx size:>1k size:<2k")
            .expect("有效查询")
            .content_prefilter();
        assert!(narrowed.accepts_name("a.docx"));
        assert!(!narrowed.accepts_name("a.pdf"), "两个 ext: 都要成立");
        assert!(narrowed.accepts_size(1500));
        assert!(!narrowed.accepts_size(4096));
    }

    #[test]
    fn file_and_folder_filters_narrow_by_kind() {
        let files = Query::parse("file: report").expect("有效查询");
        assert!(files
            .score_candidate(&candidate("report.txt", false, r"c:\report.txt"))
            .is_some());
        assert!(files
            .score_candidate(&candidate("report", true, r"c:\report"))
            .is_none());

        let folders = Query::parse("folder:").expect("有效查询");
        assert!(folders
            .score_candidate(&candidate("docs", true, r"c:\docs"))
            .is_some());
        assert!(folders
            .score_candidate(&candidate("docs.txt", false, r"c:\docs.txt"))
            .is_none());
    }

    #[test]
    fn size_and_date_filters_use_metadata() {
        let query = Query::parse("size:>1k").expect("有效查询");
        let mut item = candidate("a.bin", false, r"c:\a.bin");
        item.size = Some(2048);
        assert!(query.score_candidate(&item).is_some());
        item.size = Some(512);
        assert!(query.score_candidate(&item).is_none());
        item.size = None;
        assert!(query.score_candidate(&item).is_none(), "缺元数据时不猜");

        let query = Query::parse("date:<2024-06").expect("有效查询");
        let mut item = candidate("a.txt", false, r"c:\a.txt");
        item.modified = Some(FileTime(period("2024-05-31").expect("有效日期").0));
        assert!(query.score_candidate(&item).is_some());
        item.modified = Some(FileTime(period("2024-06-01").expect("有效日期").0));
        assert!(query.score_candidate(&item).is_none());
    }

    #[test]
    fn modification_filter_accepts_utc_clock_boundaries() {
        let range = Query::parse("date:>=2024-06-01T16:00:00Z date:<2024-06-02T16:00:00Z")
            .expect("有效的 UTC 日期区间");
        let mut item = candidate("readme.md", false, r"c:\readme.md");
        let midnight = period("2024-06-01").expect("有效日期").0;
        let start = midnight + 16 * 3600 * 10_000_000;
        item.modified = Some(FileTime(start - 1));
        assert!(range.score_candidate(&item).is_none());
        item.modified = Some(FileTime(start));
        assert!(range.score_candidate(&item).is_some());
        item.modified = Some(FileTime(start + 86_400 * 10_000_000));
        assert!(range.score_candidate(&item).is_none());
    }

    #[test]
    fn any_extension_matches_file_extensions_but_not_dotfiles_or_directories() {
        let query = Query::parse("ext:*").expect("有效查询");
        assert!(query.score("notes.md").is_some());
        assert!(query.score(".gitignore").is_none());
        assert!(query.score("readme").is_none());
        assert!(query.score_candidate(&candidate("docs.txt", true, r"c:\docs.txt")).is_none());
    }

    #[test]
    fn size_range_and_units_are_supported() {
        let query = Query::parse("size:1k..2m").expect("有效查询");
        let mut item = candidate("a.bin", false, r"c:\a.bin");
        item.size = Some(4096);
        assert!(query.score_candidate(&item).is_some());
        item.size = Some(3 * 1024 * 1024);
        assert!(query.score_candidate(&item).is_none());

        assert_eq!(size_value("10m"), Some(10 * 1024 * 1024));
        assert_eq!(size_value("2g"), Some(2 * 1024 * 1024 * 1024));
        assert_eq!(size_value("0"), Some(0));
        assert_eq!(size_value("10x"), None);
    }

    #[test]
    fn date_parsing_covers_day_month_and_year() {
        let day = period("2024-06-15").expect("有效日期");
        assert_eq!(
            day.1 - day.0,
            86_400 * 10_000_000,
            "一天正好 86400 秒"
        );

        let month = period("2024-02").expect("有效月份");
        assert_eq!(
            month.1 - month.0,
            29 * 86_400 * 10_000_000,
            "2024 年 2 月有 29 天"
        );

        let year = period("2024").expect("有效年份");
        assert_eq!(year.1 - year.0, 366 * 86_400 * 10_000_000, "2024 是闰年");
    }

    #[test]
    fn quoted_phrase_keeps_spaces() {
        let query = Query::parse(r#""annual report""#).expect("有效查询");
        assert!(query.score("annual report 2024.txt").is_some());
        assert!(
            query.score("annual-report.txt").is_none(),
            "引号内是整段命中"
        );

        let terms: Vec<&str> = query.terms().collect();
        assert_eq!(terms, vec!["annual report"]);
    }

    #[test]
    fn syntax_errors_are_reported_for_the_status_bar() {
        assert!(Query::parse_detailed("\"未闭合").is_err());
        assert!(Query::parse_detailed("<a | b").is_err(), "缺少 >");
        assert!(Query::parse_detailed("a > b").is_err(), "多余的 >");
        assert!(Query::parse_detailed("ext:").is_err());
        assert!(Query::parse_detailed("size:abc").is_err());
        assert!(Query::parse_detailed("date:2024-13").is_err());
        assert!(
            Query::parse_detailed("作者:张三").is_err(),
            "未支持的筛选器要报错"
        );
        assert!(Query::parse_detailed("| a").is_err());
    }

    // ---- 前缀修饰符：case: / nocase: / empty: / regex: ----

    #[test]
    fn case_prefix_switches_name_matching_to_exact_case() {
        let sensitive = Query::parse("case: README").expect("有效查询");
        assert!(sensitive.case_sensitive());
        assert!(sensitive.score("README.md").is_some());
        assert!(sensitive.score("readme.md").is_none(), "case: 后小写不该命中");
        assert!(sensitive.score("Readme.md").is_none());

        let insensitive = Query::parse("nocase: README").expect("有效查询");
        assert!(!insensitive.case_sensitive());
        assert!(insensitive.score("readme.md").is_some());
        assert!(insensitive.score("README.md").is_some());
    }

    #[test]
    fn case_prefix_is_removed_from_highlights() {
        let query = Query::parse("case: 报告 2024").expect("有效查询");
        let terms: Vec<&str> = query.terms().collect();
        assert_eq!(terms, vec!["报告", "2024"]);
    }

    #[test]
    fn case_prefix_also_governs_wildcards_and_fuzzy() {
        let wildcard = Query::parse("case: *.TXT").expect("有效查询");
        assert!(wildcard.score("A.TXT").is_some());
        assert!(wildcard.score("a.txt").is_none());

        let mut fuzzy = Query::parse("case: RPT").expect("有效查询");
        fuzzy.set_fuzzy(true);
        assert!(fuzzy.score("RePort.TXT").is_some(), "原始大小写子序列 R-P-T");
        assert!(fuzzy.score("report.txt").is_none(), "小写子序列不算");
    }

    #[test]
    fn duplicate_case_prefix_is_idempotent() {
        let query = Query::parse("case: case: README").expect("有效查询");
        assert!(query.case_sensitive());
        assert!(query.score("README.md").is_some());
    }

    #[test]
    fn case_and_nocase_conflict_reports_instead_of_picking_one() {
        let error = Query::parse_detailed("case: a nocase: b").expect_err("同一维度冲突要报错");
        assert_eq!(error.kind(), QueryErrorKind::Syntax);
        assert!(
            error.message().contains("不能同时出现"),
            "{}",
            error.message()
        );
    }

    #[test]
    fn case_prefix_is_rejected_under_negation_or_or_branches() {
        for text in [
            "a | case: b",
            "case: | b",
            "a case: | b",
            "!case: a",
            "<a | case: b>",
            "<!case: a>",
        ] {
            assert!(
                Query::parse_detailed(text).is_err(),
                "大小写开关不能取反，也不能只落在 `|` 的一侧：{text}"
            );
        }
        // 写在最前面的开关作用于整条查询，包括 `|` 的两侧。
        let global = Query::parse("case: a | b").expect("顶层开关是合法的");
        assert!(global.case_sensitive());
        // 功能区筛选会把整段输入包进 `< >`，所以分组里的开关也要接受（仍作用于整条查询）。
        let grouped = Query::parse("<case: a>").expect("分组里的开关作用于整条查询");
        assert!(grouped.case_sensitive());
        assert!(Query::parse_detailed("case:").is_err(), "只有开关没有条件要报错");
    }

    #[test]
    fn case_prefix_rejects_values() {
        assert!(Query::parse_detailed("case:on report").is_err());
        assert!(Query::parse_detailed("nocase:1 report").is_err());
    }

    #[test]
    fn case_prefix_does_not_change_filter_values() {
        // `case:` 只管名字词；ext: 的值仍然大小写不敏感。
        let query = Query::parse("case: PDF ext:pdf").expect("有效查询");
        let mut item = candidate("Report.PDF", false, r"c:\Report.PDF");
        item.folded_name = "report.pdf";
        assert!(query.score_candidate(&item).is_some());
        assert!(query.score("report.pdf").is_none(), "名字词仍按原始大小写");
    }

    #[test]
    fn empty_matches_empty_files_and_directories() {
        let query = Query::parse("empty:").expect("有效查询");

        let mut empty_file = candidate("zero.txt", false, r"c:\zero.txt");
        empty_file.size = Some(0);
        assert!(query.score_candidate(&empty_file).is_some());

        let mut full_file = candidate("data.txt", false, r"c:\data.txt");
        full_file.size = Some(1);
        assert!(query.score_candidate(&full_file).is_none());

        let mut unknown_file = candidate("data.txt", false, r"c:\data.txt");
        unknown_file.size = None;
        assert!(query.score_candidate(&unknown_file).is_none(), "缺元数据不猜");

        let mut empty_dir = candidate("empty", true, r"c:\empty");
        empty_dir.empty_dir = Some(true);
        assert!(query.score_candidate(&empty_dir).is_some());

        let mut full_dir = candidate("docs", true, r"c:\docs");
        full_dir.empty_dir = Some(false);
        assert!(query.score_candidate(&full_dir).is_none());

        let mut unknown_dir = candidate("docs", true, r"c:\docs");
        unknown_dir.empty_dir = None;
        assert!(query.score_candidate(&unknown_dir).is_none(), "索引答不了就不猜");

        let negated = Query::parse("!empty:").expect("有效查询");
        assert!(negated.score_candidate(&full_file).is_some());
        assert!(negated.score_candidate(&empty_file).is_none());
    }

    #[test]
    fn empty_is_an_ordinary_boolean_atom() {
        // 与普通词组合：AND 要求两项都成立。
        let query = Query::parse("empty: 报告").expect("有效查询");
        let mut report = candidate("报告.txt", false, r"c:\报告.txt");
        report.size = Some(0);
        assert!(query.score_candidate(&report).is_some());
        report.size = Some(3);
        assert!(query.score_candidate(&report).is_none());

        // 与 folder: 组合；`<empty: | folder:>` 里任一分支成立即可。
        let either = Query::parse("<empty: | folder:>").expect("有效查询");
        let mut empty_file = candidate("zero.txt", false, r"c:\zero.txt");
        empty_file.size = Some(0);
        assert!(either.score_candidate(&empty_file).is_some());
        assert!(either
            .score_candidate(&candidate("docs", true, r"c:\docs"))
            .is_some());
        assert!(either
            .score_candidate(&candidate("body.txt", false, r"c:\body.txt"))
            .is_none());
    }

    #[test]
    fn empty_rejects_values() {
        let error = Query::parse_detailed("empty:true").expect_err("empty: 不带值");
        assert!(error.message().contains("不带值"), "{}", error.message());
    }

    #[test]
    fn regex_filters_names_and_follows_the_case_modifier() {
        let query = Query::parse(r"regex:^report\d+\.txt$").expect("有效正则");
        assert!(query.score("report42.txt").is_some());
        assert!(query.score("Report42.txt").is_some(), "默认大小写不敏感");
        assert!(query.score("reportx.txt").is_none());
        // 关键字大小写不敏感；取反与分组都能用。
        let upper = Query::parse(r"REGEX:^report").expect("大写前缀也认");
        assert!(upper.score("report.txt").is_some());
        let negated = Query::parse("!regex:a.*").expect("取反有效");
        assert!(negated.score("notes.txt").is_some());
        assert!(negated.score("apple.txt").is_none());
        let grouped = Query::parse(r"<regex:^a | regex:\.pdf$>").expect("分组有效");
        assert!(grouped.score("alpha.txt").is_some());
        assert!(grouped.score("book.pdf").is_some());
        assert!(grouped.score("notes.txt").is_none());
        // 模式里的 `|` 是正则交替，不是查询的 OR；
        let alternation = Query::parse(r"regex:\.(png|jpg)$").expect("交替模式");
        assert!(alternation.score("cover.png").is_some());
        assert!(alternation.score("cover.pdf").is_none());
        let sensitive = Query::parse("case: regex:^Report").expect("区分大小写");
        assert!(sensitive.score("Report.txt").is_some());
        assert!(sensitive.score("report.txt").is_none());
        // 命中词不参与高亮（模式不是字面量片段）。
        assert_eq!(Query::parse("regex:^R").expect("有效").terms().count(), 0);
    }

    #[test]
    fn regex_reports_pattern_errors_instead_of_treating_them_as_plain_words() {
        let error = Query::parse_detailed("regex:(ab").expect_err("括号没闭合");
        assert!(error.message().contains("括号没有闭合"), "{}", error.message());
        let empty = Query::parse_detailed("regex:").expect_err("空模式");
        assert!(empty.message().contains("regex: 后面要写正则表达式"), "{}", empty.message());
        assert!(Query::parse_detailed("regex:a{3,2}").is_err());
    }

    #[test]
    fn path_filter_marks_the_query_as_needing_paths() {
        let plain = Query::parse("report").expect("有效查询");
        assert!(!plain.needs_path());

        let by_path = Query::parse("path:资料").expect("有效查询");
        assert!(by_path.needs_path());

        let excluded = Query::parse("!path:temp").expect("有效查询");
        assert!(excluded.needs_path(), "排除项同样需要路径");
    }

    #[test]
    fn negated_terms_are_not_highlighted() {
        let query = Query::parse("报告 !草稿").expect("有效查询");
        let terms: Vec<&str> = query.terms().collect();
        assert_eq!(terms, vec!["报告"], "! 后面的词不该高亮");
    }

    #[test]
    fn or_keeps_the_best_branch_score() {
        let query = Query::parse("<report | budget>").expect("有效查询");
        let report = query.score("report.txt").expect("命中");
        let budget = query.score("budget.txt").expect("命中");
        assert_eq!(report, budget, "同一档命中应当同分");
        assert!(query.score("notes.txt").is_none());
    }

    #[test]
    fn case_folded_path_matching_does_not_allocate_per_candidate() {
        assert!(contains_folded(r"C:\Users\张三\文档", "users\\张三"));
        assert!(!contains_folded(r"C:\Users", "文档"));
    }
}
