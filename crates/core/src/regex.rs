//! 查询的 `regex:模式` 与批量重命名的「使用正则表达式」共用：一个够用的小型正则引擎
//! （不引第三方依赖）。
//!
//! 支持的字集刻意只覆盖筛选 / 改文件名真正会用到的部分：字面量、`.`、`*` / `+` / `?`、
//! `{m}` / `{m,}` / `{m,n}`、`(...)` 捕获组 / `(?:...)` 非捕获组、`|`、`[...]` / `[^...]` 与
//! 字符范围、`\d \D \w \W \s \S` 与反斜杠转义、`^` / `$` 锚点。匹配语义是「在名字里找一段
//! 命中」，想匹配整个名字就自己写 `^...$`——与常见 grep / 编辑器一致，不替用户隐式加锚点。
//! 布尔匹配走 [`Regex::is_match`] 的状态集合模拟；替换走 [`Regex::replace_all`] 的
//! 捕获线程模拟（同一套 NFA，只多记各捕获组的槽位）。
//!
//! 为什么用 Thompson NFA 而不是回溯：回溯引擎在 `(a*)*b` 一类输入上会指数爆炸，
//! 而搜索是对每个候选名字都跑一次，卡死的是界面线程。NFA 状态集合每读一个字符
//! 至多走一遍程序，复杂度稳定在 `O(文本长 × 程序长)`。
//!
//! 大小写：查询级的 `case:` / `nocase:` 由调用方决定——不敏感时调用方传折叠过的名字，
//! 编译时把模式里的字面量与字符类一起折成小写；敏感时两边都保持原样。

/// 编译后的正则程序长度上限。查询输入本身限 512 字符，这里防的是 `a{400}` 一类
/// 展开式把程序撑爆；超过就明确报错，而不是悄悄截断语义。
const MAX_PROGRAM: usize = 8192;
/// 单次 `{m,n}` 允许的最大重复次数。
const MAX_REPEAT: u32 = 256;

/// 编译失败的原因。`message` 直接作为 `QueryError` 的静态文案（也进 i18n 词典）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegexError(&'static str);

impl RegexError {
    pub fn message(self) -> &'static str {
        self.0
    }
}

impl std::fmt::Display for RegexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for RegexError {}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CharClass {
    negated: bool,
    /// 已展开成闭区间（含单字符区间 `(c, c)`）的字符集合。
    ranges: Vec<(char, char)>,
}

impl CharClass {
    fn matches(&self, ch: char) -> bool {
        let hit = self.ranges.iter().any(|&(low, high)| ch >= low && ch <= high);
        hit != self.negated
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Inst {
    Char(char),
    Any,
    Class(CharClass),
    /// 只在文本开头成立。
    Start,
    /// 只在文本末尾成立。
    End,
    /// 零宽词边界：`false` 对应 `\b`（前后词性不同），`true` 对应 `\B`（相同）。
    /// 词性与 `\w` 共用同一套 ASCII 字母数字与下划线。
    WordBoundary(bool),
    /// 优先走 `0`，失败再走 `1`；只影响命中路径的选择，不影响布尔结果。
    Split(usize, usize),
    Jmp(usize),
    /// 记录捕获组边界（槽位 0/1 是整段命中，2/3 是第 1 组……）。布尔匹配把它当空指令。
    Save(usize),
    Match,
}

/// 编译后的正则。克隆后可在多个查询副本之间共享（都是值类型）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Regex {
    program: Vec<Inst>,
    /// 捕获组数量（不含整段命中的 0 号组）。
    groups: usize,
    case_insensitive: bool,
}

#[derive(Clone, Debug)]
enum Node {
    Empty,
    Inst(Inst),
    Concat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat {
        node: Box<Node>,
        min: u32,
        max: Option<u32>,
    },
    /// 捕获组包装；`index` 从 1 开始（0 号组由编译入口整段包住）。
    Group {
        index: usize,
        node: Box<Node>,
    },
}

impl Regex {
    /// 编译模式。`case_insensitive` 为真时模式与（调用方传入的）文本都按小写比较。
    pub fn compile(pattern: &str, case_insensitive: bool) -> Result<Self, RegexError> {
        if pattern.is_empty() {
            return Err(RegexError("regex: 后面要写正则表达式"));
        }
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            at: 0,
            case_insensitive,
            groups: 0,
        };
        let node = parser.parse()?;
        let groups = parser.groups;
        let mut compiler = Compiler {
            program: Vec::new(),
        };
        // 0 号组包住整段模式：替换展开 `$0` 和后续捕获组共用同一套槽位。
        compiler.emit(Inst::Save(0))?;
        compiler.compile(&node)?;
        compiler.emit(Inst::Save(1))?;
        compiler.emit(Inst::Match)?;
        Ok(Self {
            program: compiler.program,
            groups,
            case_insensitive,
        })
    }

    /// 模式里的捕获组数量（不含整段命中的 0 号组）。
    pub fn group_count(&self) -> usize {
        self.groups
    }

    /// 判断一个字符是否被单条消费指令接受；大小写不敏感时折叠**输入字符**。
    ///
    /// 查询调用方也会传折叠后的名字，再折一次幂等；替换需要保留原始名字的大小写，
    /// 所以匹配统一在这里折，而不是要求调用方改文本。
    fn inst_matches(&self, inst: &Inst, ch: char) -> bool {
        let ch = if self.case_insensitive { fold_char(ch) } else { ch };
        match inst {
            Inst::Char(expected) => *expected == ch,
            Inst::Any => true,
            Inst::Class(class) => class.matches(ch),
            _ => false,
        }
    }

    /// 文本里是否存在一段被模式命中的子串。
    pub fn is_match(&self, text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        let states = self.program.len();
        let mut current: Vec<usize> = Vec::with_capacity(16);
        let mut next: Vec<usize> = Vec::with_capacity(16);
        let mut stack: Vec<usize> = Vec::with_capacity(32);
        let mut seen = vec![0u32; states];
        let mut generation = 1u32;

        self.add_thread(
            0,
            0,
            &chars,
            &mut current,
            &mut stack,
            &mut seen,
            generation,
        );
        if self.accepts(&current) {
            return true;
        }
        for (pos, &ch) in chars.iter().enumerate() {
            generation = generation.wrapping_add(1);
            next.clear();
            for &pc in &current {
                if self.inst_matches(&self.program[pc], ch) {
                    self.add_thread(
                        pc + 1,
                        pos + 1,
                        &chars,
                        &mut next,
                        &mut stack,
                        &mut seen,
                        generation,
                    );
                }
            }
            // 无锚点时，每个位置都可能是命中起点：每读一个字符就补注入一次初始状态。
            // `^` 只在 pos == 0 成立，由 `Start` 指令自己挡住其余位置。
            self.add_thread(0, pos + 1, &chars, &mut next, &mut stack, &mut seen, generation);
            if self.accepts(&next) {
                return true;
            }
            std::mem::swap(&mut current, &mut next);
        }
        false
    }

    /// 把文本里所有不重叠的命中替换成 `replacement`。
    ///
    /// 替换串支持 `$0`（整段命中）、`$1`–`$9`（捕获组，未参与匹配的组为空）、`$$`（字面 `$`）；
    /// 其它 `$` 写法保留原样。没有命中时返回 `None`；有命中但结果和原文相同仍返回 `Some`，
    /// 由调用方决定「无变化」怎么标。空命中按位置前进一个字符，和常见替换语义一致。
    pub fn replace_all(&self, text: &str, replacement: &str) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        let mut offsets: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        offsets.push(text.len());
        let mut out = String::with_capacity(text.len());
        let mut last = 0usize;
        let mut search_from = 0usize;
        let mut found = false;
        while let Some(groups) = self.find_captures(&chars, search_from) {
            found = true;
            let (start, end) = groups[0].expect("0 号组总能匹配");
            let start_byte = offsets[start];
            let end_byte = offsets[end];
            out.push_str(&text[last..start_byte]);
            let mut template = replacement.chars().peekable();
            while let Some(ch) = template.next() {
                if ch != '$' {
                    out.push(ch);
                    continue;
                }
                match template.peek().copied() {
                    Some('$') => {
                        template.next();
                        out.push('$');
                    }
                    Some(digit) if digit.is_ascii_digit() => {
                        template.next();
                        let index = (digit as u8 - b'0') as usize;
                        if index < groups.len() {
                            if let Some((group_start, group_end)) = groups[index] {
                                out.push_str(&text[offsets[group_start]..offsets[group_end]]);
                            }
                        } else {
                            out.push('$');
                            out.push(digit);
                        }
                    }
                    _ => out.push('$'),
                }
            }
            last = end_byte;
            if end == start {
                if start >= chars.len() {
                    break;
                }
                search_from = start + 1;
            } else {
                search_from = end;
            }
        }
        if !found {
            return None;
        }
        out.push_str(&text[last..]);
        Some(out)
    }

    /// 在字符序列里从 `from` 开始找最左优先的匹配，返回各捕获组的字符区间。
    ///
    /// 这是带槽位的 Thompson 模拟：同一位置的线程按优先级排队（先压分支后压的会先弹出），
    /// 听到 `Match` 就记下结果并丢掉比它低优先级的线程，比它高优先级的线程继续向后
    /// 扩展（贪婪循环因此拿到更长的命中）。每个状态每轮只保留最高优先级的那条槽位表。
    fn find_captures(
        &self,
        chars: &[char],
        from: usize,
    ) -> Option<Vec<Option<(usize, usize)>>> {
        const UNSET: usize = usize::MAX;
        let len = chars.len();
        if from > len {
            return None;
        }
        let slot_count = (self.groups + 1) * 2;
        let mut current: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut next: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut best: Option<Vec<usize>> = None;
        let mut seen = vec![0u32; self.program.len()];
        let mut generation = 0u32;
        let mut stack: Vec<(usize, Vec<usize>)> = Vec::new();
        let mut pos = from;
        loop {
            if best.is_none() {
                // 新起点排在已有线程之后：左端更靠前的线程始终优先。
                let start_slots = vec![UNSET; slot_count];
                generation = generation.wrapping_add(1);
                self.capture_add_thread(
                    0,
                    start_slots,
                    pos,
                    chars,
                    &mut current,
                    &mut seen,
                    generation,
                    &mut stack,
                );
            }
            next.clear();
            generation = generation.wrapping_add(1);
            let threads = std::mem::take(&mut current);
            for (pc, mut slots) in threads {
                if matches!(self.program.get(pc), Some(Inst::Match)) {
                    if slots.len() > 1 {
                        slots[1] = pos;
                    }
                    best = Some(slots);
                    // 后面的线程优先级更低，命中被它抢先；丢掉。
                    break;
                }
                if pos < len && self.inst_matches(&self.program[pc], chars[pos]) {
                    self.capture_add_thread(
                        pc + 1,
                        slots,
                        pos + 1,
                        chars,
                        &mut next,
                        &mut seen,
                        generation,
                        &mut stack,
                    );
                }
            }
            if pos == len {
                break;
            }
            if best.is_some() && next.is_empty() {
                break;
            }
            std::mem::swap(&mut current, &mut next);
            if current.is_empty() && best.is_some() {
                break;
            }
            pos += 1;
        }
        let slots = best?;
        let mut groups = Vec::with_capacity(self.groups + 1);
        for group in 0..=self.groups {
            let start = slots.get(group * 2).copied().unwrap_or(UNSET);
            let end = slots.get(group * 2 + 1).copied().unwrap_or(UNSET);
            if start == UNSET || end == UNSET {
                groups.push(None);
            } else {
                groups.push(Some((start, end)));
            }
        }
        Some(groups)
    }

    /// 捕获模拟的 ε 闭包：把保存槽位与分叉压成消费指令或 `Match`，按优先级顺序追加到 `out`。
    #[allow(clippy::too_many_arguments)]
    fn capture_add_thread(
        &self,
        start: usize,
        start_slots: Vec<usize>,
        pos: usize,
        chars: &[char],
        out: &mut Vec<(usize, Vec<usize>)>,
        seen: &mut [u32],
        generation: u32,
        stack: &mut Vec<(usize, Vec<usize>)>,
    ) {
        let len = chars.len();
        stack.clear();
        stack.push((start, start_slots));
        while let Some((pc, mut slots)) = stack.pop() {
            if pc >= self.program.len() || seen[pc] == generation {
                continue;
            }
            seen[pc] = generation;
            match &self.program[pc] {
                Inst::Split(first, second) => {
                    stack.push((*second, slots.clone()));
                    stack.push((*first, slots));
                }
                Inst::Jmp(target) => stack.push((*target, slots)),
                Inst::Save(slot) => {
                    if let Some(cell) = slots.get_mut(*slot) {
                        *cell = pos;
                    }
                    stack.push((pc + 1, slots));
                }
                Inst::Start => {
                    if pos == 0 {
                        stack.push((pc + 1, slots));
                    }
                }
                Inst::End => {
                    if pos == len {
                        stack.push((pc + 1, slots));
                    }
                }
                Inst::WordBoundary(negated) => {
                    if boundary_matches(chars, pos, *negated) {
                        stack.push((pc + 1, slots));
                    }
                }
                _ => out.push((pc, slots)),
            }
        }
    }

    fn accepts(&self, states: &[usize]) -> bool {
        states
            .iter()
            .any(|&pc| matches!(self.program.get(pc), Some(Inst::Match)))
    }

    /// 从 `start` 出发做 epsilon 闭包（Split / Jmp / 锚点），把真正消费字符或 `Match`
    /// 的状态放进 `out`。同一轮里同一个状态只进一次，避免菱形程序重复展开。
    #[allow(clippy::too_many_arguments)]
    fn add_thread(
        &self,
        start: usize,
        pos: usize,
        chars: &[char],
        out: &mut Vec<usize>,
        stack: &mut Vec<usize>,
        seen: &mut [u32],
        generation: u32,
    ) {
        let len = chars.len();
        stack.clear();
        stack.push(start);
        while let Some(pc) = stack.pop() {
            if pc >= self.program.len() || seen[pc] == generation {
                continue;
            }
            seen[pc] = generation;
            match &self.program[pc] {
                Inst::Split(first, second) => {
                    // 先压 `second` 再压 `first`，弹出顺序是 `first` 优先（匹配优先分支）。
                    stack.push(*second);
                    stack.push(*first);
                }
                Inst::Jmp(target) => stack.push(*target),
                Inst::Save(_) => stack.push(pc + 1),
                Inst::Start => {
                    if pos == 0 {
                        stack.push(pc + 1);
                    }
                }
                Inst::End => {
                    if pos == len {
                        stack.push(pc + 1);
                    }
                }
                Inst::WordBoundary(negated) => {
                    if boundary_matches(chars, pos, *negated) {
                        stack.push(pc + 1);
                    }
                }
                _ => out.push(pc),
            }
        }
    }
}

struct Parser {
    chars: Vec<char>,
    at: usize,
    case_insensitive: bool,
    /// 已分配的捕获组编号（从 1 开始）。
    groups: usize,
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.at += 1;
        Some(ch)
    }

    fn parse(&mut self) -> Result<Node, RegexError> {
        let node = self.alternation()?;
        if self.at < self.chars.len() {
            // 只可能是多余的 `)`。
            return Err(RegexError("正则表达式有误：括号没有配对"));
        }
        Ok(node)
    }

    fn alternation(&mut self) -> Result<Node, RegexError> {
        let mut branches = vec![self.concat()?];
        while self.peek() == Some('|') {
            self.at += 1;
            branches.push(self.concat()?);
        }
        Ok(if branches.len() == 1 {
            branches.pop().expect("至少一支")
        } else {
            Node::Alt(branches)
        })
    }

    fn concat(&mut self) -> Result<Node, RegexError> {
        let mut items = Vec::new();
        loop {
            match self.peek() {
                None | Some('|') | Some(')') => break,
                _ => items.push(self.repeat()?),
            }
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().expect("一项"),
            _ => Node::Concat(items),
        })
    }

    fn repeat(&mut self) -> Result<Node, RegexError> {
        let mut node = self.atom()?;
        loop {
            let (min, max) = match self.peek() {
                Some('*') => {
                    self.at += 1;
                    (0, None)
                }
                Some('+') => {
                    self.at += 1;
                    (1, None)
                }
                Some('?') => {
                    self.at += 1;
                    (0, Some(1))
                }
                Some('{') => match self.counted_repeat()? {
                    Some(range) => range,
                    // 不是合法量词写法（如 `a{x}`）：按字面量花括号处理，不留半个量词。
                    None => break,
                },
                _ => break,
            };
            if matches!(node, Node::Empty | Node::Inst(Inst::Start | Inst::End | Inst::WordBoundary(_))) {
                return Err(RegexError("正则表达式有误：量词前没有可重复的字符"));
            }
            // 允许 `a*?` / `a+?` 这类非贪婪写法：布尔匹配不需要区分贪婪与否，吞掉后缀。
            if self.peek() == Some('?') {
                self.at += 1;
            }
            node = Node::Repeat {
                node: Box::new(node),
                min,
                max,
            };
        }
        Ok(node)
    }

    /// 解析 `{m}` / `{m,}` / `{m,n}`。`None` 表示这不是量词（调用方按字面量处理排列）。
    fn counted_repeat(&mut self) -> Result<Option<(u32, Option<u32>)>, RegexError> {
        let save = self.at;
        self.at += 1; // `{`
        let min = match self.decimal() {
            Some(value) => value,
            None => {
                self.at = save;
                return Ok(None);
            }
        };
        let max = match self.peek() {
            Some('}') => {
                self.at += 1;
                Some(min)
            }
            Some(',') => {
                self.at += 1;
                if self.peek() == Some('}') {
                    self.at += 1;
                    None
                } else {
                    let Some(upper) = self.decimal() else {
                        self.at = save;
                        return Ok(None);
                    };
                    if self.peek() != Some('}') {
                        self.at = save;
                        return Ok(None);
                    }
                    self.at += 1;
                    if upper < min {
                        return Err(RegexError("正则表达式有误：重复次数的上限小于下限"));
                    }
                    Some(upper)
                }
            }
            _ => {
                self.at = save;
                return Ok(None);
            }
        };
        if max.is_some_and(|upper| upper > MAX_REPEAT) || min > MAX_REPEAT {
            return Err(RegexError("正则表达式过于复杂"));
        }
        Ok(Some((min, max)))
    }

    fn decimal(&mut self) -> Option<u32> {
        let start = self.at;
        let mut value: u32 = 0;
        while let Some(ch) = self.peek() {
            let Some(digit) = ch.to_digit(10) else { break };
            value = value.saturating_mul(10).saturating_add(digit);
            self.at += 1;
        }
        (self.at > start).then_some(value)
    }

    fn atom(&mut self) -> Result<Node, RegexError> {
        let Some(ch) = self.bump() else {
            return Ok(Node::Empty);
        };
        match ch {
            '(' => {
                // `(?:...)` 只分组不捕获；其余 `(...)` 按左括号顺序分配捕获组编号。
                let non_capturing = if self.peek() == Some('?')
                    && self.chars.get(self.at + 1) == Some(&':')
                {
                    self.at += 2;
                    true
                } else {
                    false
                };
                let index = if non_capturing {
                    None
                } else {
                    self.groups += 1;
                    Some(self.groups)
                };
                let inner = self.alternation()?;
                if self.bump() != Some(')') {
                    return Err(RegexError("正则表达式有误：括号没有闭合"));
                }
                Ok(match index {
                    Some(index) => Node::Group {
                        index,
                        node: Box::new(inner),
                    },
                    None => inner,
                })
            }
            '[' => self.char_class(),
            '.' => Ok(Node::Inst(Inst::Any)),
            '^' => Ok(Node::Inst(Inst::Start)),
            '$' => Ok(Node::Inst(Inst::End)),
            '\\' => self.escape_node(),
            '*' | '+' | '?' => Err(RegexError("正则表达式有误：量词前没有可重复的字符")),
            ')' => Err(RegexError("正则表达式有误：括号没有配对")),
            '{' => {
                // 不是量词位置的 `{` 当字面量；让 `repeat` 里的解析统一处理量词。
                self.at -= 1;
                match self.counted_repeat()? {
                    Some(_) => {
                        // 单独的量词没有被 `repeat` 挂在原子后面，属于写法错误。
                        Err(RegexError("正则表达式有误：量词前没有可重复的字符"))
                    }
                    None => {
                        self.at += 1;
                        Ok(self.literal('{'))
                    }
                }
            }
            other => Ok(self.literal(other)),
        }
    }

    fn literal(&self, ch: char) -> Node {
        if self.case_insensitive {
            let lowered: Vec<char> = ch.to_lowercase().collect();
            if lowered.len() == 1 {
                return Node::Inst(Inst::Char(lowered[0]));
            }
            return Node::Concat(
                lowered
                    .into_iter()
                    .map(|lower| Node::Inst(Inst::Char(lower)))
                    .collect(),
            );
        }
        Node::Inst(Inst::Char(ch))
    }

    fn escape_node(&mut self) -> Result<Node, RegexError> {
        let Some(ch) = self.bump() else {
            return Err(RegexError("正则表达式有误：反斜杠后面缺少字符"));
        };
        match ch {
            'd' => Ok(Node::Inst(Inst::Class(CharClass {
                negated: false,
                ranges: vec![('0', '9')],
            }))),
            'D' => Ok(Node::Inst(Inst::Class(CharClass {
                negated: true,
                ranges: vec![('0', '9')],
            }))),
            'w' => Ok(Node::Inst(Inst::Class(CharClass {
                negated: false,
                ranges: word_ranges(),
            }))),
            'W' => Ok(Node::Inst(Inst::Class(CharClass {
                negated: true,
                ranges: word_ranges(),
            }))),
            's' => Ok(Node::Inst(Inst::Class(CharClass {
                negated: false,
                ranges: space_ranges(),
            }))),
            'S' => Ok(Node::Inst(Inst::Class(CharClass {
                negated: true,
                ranges: space_ranges(),
            }))),
            'b' => Ok(Node::Inst(Inst::WordBoundary(false))),
            'B' => Ok(Node::Inst(Inst::WordBoundary(true))),
            'n' => Ok(self.literal('\n')),
            'r' => Ok(self.literal('\r')),
            't' => Ok(self.literal('\t')),
            other => Ok(self.literal(other)),
        }
    }

    fn char_class(&mut self) -> Result<Node, RegexError> {
        let negated = if self.peek() == Some('^') {
            self.at += 1;
            true
        } else {
            false
        };
        let mut ranges: Vec<(char, char)> = Vec::new();
        let mut first = true;
        loop {
            let Some(ch) = self.bump() else {
                return Err(RegexError("正则表达式有误：方括号没有闭合"));
            };
            if ch == ']' && !first {
                break;
            }
            first = false;
            if ch == '\\' {
                let Some(escaped) = self.bump() else {
                    return Err(RegexError("正则表达式有误：反斜杠后面缺少字符"));
                };
                match escaped {
                    'd' => ranges.push(('0', '9')),
                    'w' => ranges.extend(word_ranges()),
                    's' => ranges.extend(space_ranges()),
                    'n' => ranges.push(('\n', '\n')),
                    'r' => ranges.push(('\r', '\r')),
                    't' => ranges.push(('\t', '\t')),
                    other => ranges.extend(self.class_literal(other)),
                }
                continue;
            }
            // 范围：`a-z`。`-` 在末尾或紧跟 `]` 时按字面量。
            if self.peek() == Some('-') && self.chars.get(self.at + 1).is_some_and(|next| *next != ']') {
                self.at += 1;
                let Some(end) = self.bump() else {
                    return Err(RegexError("正则表达式有误：方括号没有闭合"));
                };
                let end = if end == '\\' {
                    self.bump()
                        .ok_or(RegexError("正则表达式有误：反斜杠后面缺少字符"))?
                } else {
                    end
                };
                let (start_low, end_low) = self.fold_range(ch, end)?;
                if start_low > end_low {
                    return Err(RegexError("正则表达式有误：字符范围起止颠倒"));
                }
                ranges.push((start_low, end_low));
                ranges.extend(self.class_literal(ch));
                ranges.extend(self.class_literal(end));
            } else {
                ranges.extend(self.class_literal(ch));
            }
        }
        Ok(Node::Inst(Inst::Class(CharClass { negated, ranges })))
    }

    fn fold_range(&self, start: char, end: char) -> Result<(char, char), RegexError> {
        if !self.case_insensitive {
            return Ok((start, end));
        }
        let fold = |ch: char| -> char {
            let lowered: Vec<char> = ch.to_lowercase().collect();
            if lowered.len() == 1 {
                lowered[0]
            } else {
                ch
            }
        };
        Ok((fold(start), fold(end)))
    }

    /// 字符类里的一个字面量：大小写不敏感时同时收原字符与小写形式，范围判断就不会漏。
    fn class_literal(&self, ch: char) -> Vec<(char, char)> {
        if !self.case_insensitive {
            return vec![(ch, ch)];
        }
        let mut out = vec![(ch, ch)];
        for lower in ch.to_lowercase() {
            if lower != ch {
                out.push((lower, lower));
            }
        }
        out
    }
}

/// 匹配时对输入字符的大小写折叠。现有模式编译按首字符折叠，两边保持一致。
fn fold_char(ch: char) -> char {
    ch.to_lowercase().next().unwrap_or(ch)
}

/// 位置 `pos` 是否满足词边界指令（`negated` 为 true 表示 `\B`）。
///
/// 前后判断用与 `\w` 同一套 ASCII 字母数字与下划线：`\bfoo\b` 不会在 `中foo` 里命中，
/// 因为汉字不属于 `\w`（大小写不敏感也只折叠 ASCII，不影响这里的词性）。
fn boundary_matches(chars: &[char], pos: usize, negated: bool) -> bool {
    let word = |index: usize| {
        chars
            .get(index)
            .is_some_and(|&ch| ch.is_ascii_alphanumeric() || ch == '_')
    };
    let before = pos > 0 && word(pos - 1);
    let after = word(pos);
    (before != after) != negated
}

fn word_ranges() -> Vec<(char, char)> {
    vec![('0', '9'), ('A', 'Z'), ('a', 'z'), ('_', '_')]
}

fn space_ranges() -> Vec<(char, char)> {
    vec![('\t', '\r'), (' ', ' ')]
}

struct Compiler {
    program: Vec<Inst>,
}

impl Compiler {
    fn emit(&mut self, inst: Inst) -> Result<usize, RegexError> {
        if self.program.len() >= MAX_PROGRAM {
            return Err(RegexError("正则表达式过于复杂"));
        }
        let at = self.program.len();
        self.program.push(inst);
        Ok(at)
    }

    fn compile(&mut self, node: &Node) -> Result<(), RegexError> {
        match node {
            Node::Empty => Ok(()),
            Node::Inst(inst) => {
                self.emit(inst.clone())?;
                Ok(())
            }
            Node::Concat(items) => {
                for item in items {
                    self.compile(item)?;
                }
                Ok(())
            }
            Node::Alt(branches) => {
                let mut jumps = Vec::new();
                for (index, branch) in branches.iter().enumerate() {
                    let last = index + 1 == branches.len();
                    if last {
                        self.compile(branch)?;
                        break;
                    }
                    let split = self.emit(Inst::Split(0, 0))?;
                    let first = self.program.len();
                    self.compile(branch)?;
                    let jump = self.emit(Inst::Jmp(0))?;
                    jumps.push(jump);
                    let next_branch = self.program.len();
                    self.program[split] = Inst::Split(first, next_branch);
                }
                let end = self.program.len();
                for jump in jumps {
                    self.program[jump] = Inst::Jmp(end);
                }
                Ok(())
            }
            Node::Group { index, node } => {
                self.emit(Inst::Save(index * 2))?;
                self.compile(node)?;
                self.emit(Inst::Save(index * 2 + 1))?;
                Ok(())
            }
            Node::Repeat { node, min, max } => {
                // 固定次数部分直接展开 `min` 份。
                for _ in 0..*min {
                    self.compile(node)?;
                }
                match max {
                    None => {
                        // `node*`：先 Split 进循环体或跳出，循环体末尾 Jmp 回 Split。
                        let split = self.emit(Inst::Split(0, 0))?;
                        let body = self.program.len();
                        self.compile(node)?;
                        self.emit(Inst::Jmp(split))?;
                        let after = self.program.len();
                        self.program[split] = Inst::Split(body, after);
                        Ok(())
                    }
                    Some(max) => {
                        // 剩余的每个可选副本：Split 进这一份，走完直接落到下一份。
                        for _ in *min..*max {
                            let split = self.emit(Inst::Split(0, 0))?;
                            let body = self.program.len();
                            self.compile(node)?;
                            let after = self.program.len();
                            self.program[split] = Inst::Split(body, after);
                        }
                        Ok(())
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(pattern: &str, text: &str) -> bool {
        Regex::compile(pattern, false)
            .unwrap_or_else(|error| panic!("模式 {pattern:?} 应能编译：{error}"))
            .is_match(text)
    }

    fn fold(pattern: &str, text: &str) -> bool {
        let lowered: String = text.to_lowercase();
        Regex::compile(pattern, true)
            .unwrap_or_else(|error| panic!("模式 {pattern:?} 应能编译：{error}"))
            .is_match(&lowered)
    }

    #[test]
    fn literals_are_found_as_substrings() {
        assert!(yes("report", "my report.txt"));
        assert!(yes("report", "report.txt"));
        assert!(!yes("report", "repor.txt"));
        assert!(yes("a\\.b", "a.b"));
        assert!(!yes("a\\.b", "axb"), "转义后的点号是字面量");
        assert!(yes("a.b", "axb"), "未转义的点号匹配任意一个字符");
        assert!(Regex::compile("", false).is_err(), "空模式要明确报错");
    }

    #[test]
    fn dot_and_anchors() {
        assert!(yes("^report\\d+\\.txt$", "report42.txt"));
        assert!(!yes("^report\\d+\\.txt$", "xreport42.txt"));
        assert!(!yes("^report\\d+\\.txt$", "report42.txt.bak"));
        assert!(yes(".", "a"));
        assert!(!yes("^.$", "ab"));
        assert!(yes("^$", ""));
    }

    #[test]
    fn word_boundaries_are_zero_width_and_follow_ascii_word_class() {
        assert!(yes("\\breport\\b", "my report.txt"));
        assert!(!yes("\\breport\\b", "reports.txt"));
        assert!(!yes("\\breport\\b", "myreport.txt"));
        assert!(yes("\\Bfoo", "barfoo.txt"), "词中间的 \\B 成立");
        assert!(!yes("\\Bfoo", "foo.txt"), "名字开头是词边界，\\B 不成立");
        // 词性按 ASCII 的 `\w` 判定（与字符类共用）：汉字算非词字符，所以它和字母之间是边界；
        // 汉字自身两侧都不是词字符，`\b中` 不成立。
        assert!(yes("\\bfoo\\b", "中foo"));
        assert!(yes("\\bfoo\\b", "中 foo"), "空白同样构成词边界");
        assert!(!yes("\\b中", "中"), "零宽断言不消费字符，只能按 \\w 的词性判定");
        assert!(yes("^\\w+\\b", "word"));
        assert!(yes("\\b\\d{4}\\b", "cabin-2026.log"));
        // 捕获与替换路径同样支持零宽断言（不能只在 is_match 里生效）。
        let regex = Regex::compile("\\bfoo\\b", false).expect("有效模式");
        assert_eq!(
            regex.replace_all("foo foobar foo", "X").as_deref(),
            Some("X foobar X")
        );
        assert!(Regex::compile("\\b+", false).is_err(), "零宽断言不能带量词");
    }

    #[test]
    fn quantifiers() {
        assert!(yes("ab*c", "ac"));
        assert!(yes("ab*c", "abbbc"));
        assert!(yes("ab+c", "abbbc"));
        assert!(!yes("ab+c", "ac"));
        assert!(yes("ab?c", "ac"));
        assert!(yes("ab?c", "abc"));
        assert!(yes("^a{3}$", "aaa"));
        assert!(!yes("^a{3}$", "aa"));
        assert!(yes("^a{2,}$", "aaaa"));
        assert!(!yes("^a{2,}$", "a"));
        assert!(yes("^a{2,3}$", "aa"));
        assert!(yes("^a{2,3}$", "aaa"));
        assert!(!yes("^a{2,3}$", "aaaa"));
        assert!(yes("^a*?b$", "aaab"), "非贪婪写法按同一语义接受");
        assert!(yes("^a{1,2}b$", "aab"));
    }

    #[test]
    fn groups_and_alternation() {
        assert!(yes("^(report|budget)\\.\\w+$", "report.pdf"));
        assert!(yes("^(report|budget)\\.\\w+$", "budget.xlsx"));
        assert!(!yes("^(report|budget)\\.\\w+$", "other.pdf"));
        assert!(yes("(?:foo|bar)baz", "barbaz"));
        assert!(yes("a(b(c|d))e", "abde"));
        assert!(yes("^x(a|b)*y$", "xababy"));
        assert!(!yes("^x(a|b)*y$", "xabzy"));
    }

    #[test]
    fn character_classes() {
        assert!(yes("[abc]d", "bd"));
        assert!(!yes("[abc]d", "dd"));
        assert!(yes("[^abc]d", "xd"));
        assert!(!yes("[^abc]d", "ad"));
        assert!(yes("^[a-z0-9_-]+$", "log_file-2026"));
        assert!(!yes("^[a-z0-9_-]+$", "Log_file"));
        assert!(yes("\\d+\\.\\d+", "v1.25"));
        assert!(yes("\\w+", "名字_a"));
        assert!(yes("\\s", "a b"));
        assert!(!yes("\\S+$", "a b c "), "尾部空格让整串不是非空白");
    }

    #[test]
    fn case_folding_applies_to_literals_and_classes() {
        assert!(fold("^REPORT.*\\.TXT$", "report2026.txt"));
        assert!(fold("^[A-Z]+$", "report"));
        assert!(!fold("^[A-Z]+$", "report1"));
        // 大小写敏感时保持原样。
        assert!(!yes("^REPORT", "report"));
    }

    #[test]
    fn invalid_patterns_report_specific_errors() {
        let error = |pattern: &str| {
            Regex::compile(pattern, false)
                .expect_err("应当编译失败")
                .message()
        };
        assert!(error("(ab").contains("括号没有闭合"));
        assert!(error("ab)").contains("括号没有配对"));
        assert!(error("[ab").contains("方括号没有闭合"));
        assert!(error("*ab").contains("量词前"));
        assert!(error("a{3,2}").contains("上限小于下限"));
        assert!(error("a{999}").contains("过于复杂"));
        assert!(error("ab\\").contains("反斜杠"));
        assert!(error("\\b+").contains("量词前"));
        assert!(error("[z-a]").contains("起止颠倒"));
    }

    #[test]
    fn pathological_patterns_do_not_backtrack() {
        // 经典灾难性回溯输入；NFA 模拟应在毫秒级结束。
        let regex = Regex::compile("^(a*)*b$", false).expect("有效模式");
        assert!(!regex.is_match(&"a".repeat(64)));
        assert!(regex.is_match(&format!("{}b", "a".repeat(64))));
    }

    #[test]
    fn replace_all_expands_whole_match_and_capture_groups() {
        let regex = Regex::compile(r"^report_(\d+)\.txt$", false).expect("有效正则");
        assert_eq!(regex.group_count(), 1);
        assert_eq!(
            regex.replace_all("report_42.txt", "photo_$1.txt").as_deref(),
            Some("photo_42.txt")
        );
        assert_eq!(
            regex.replace_all("report_42.txt", "[$0]").as_deref(),
            Some("[report_42.txt]"),
            "$0 是整段命中"
        );
        // 多处替换、未参与匹配的交替组为空、$$ 为字面美元符。
        let regex = Regex::compile("(a)|(b)", false).expect("有效正则");
        assert_eq!(
            regex.replace_all("abxba", "<$1$2>").as_deref(),
            Some("<a><b>x<b><a>")
        );
        let dollars = Regex::compile("a", false).expect("有效正则");
        assert_eq!(dollars.replace_all("a", "$$$0").as_deref(), Some("$a"));
        // 不存在的组号保留原样，不静默吞掉；没有命中返回 None。
        assert_eq!(dollars.replace_all("a", "$9").as_deref(), Some("$9"));
        assert_eq!(dollars.replace_all("bbb", "x"), None);
        // 结果与原文相同仍返回 Some，让上层标「无变化」。
        assert_eq!(dollars.replace_all("a", "a").as_deref(), Some("a"));
    }

    #[test]
    fn replace_all_handles_case_folding_empty_matches_and_multibyte() {
        let loose = Regex::compile("^img_(\\d+)$", true).expect("有效正则");
        assert_eq!(
            loose.replace_all("IMG_007", "pic_$1").as_deref(),
            Some("pic_007"),
            "不敏感匹配也要按原名取捕获组"
        );
        // `a*` 在 `ba` 上依次匹配空串、`a`、末尾空串，与常见正则替换一致。
        let star = Regex::compile("a*", false).expect("有效正则");
        assert_eq!(star.replace_all("ba", "X").as_deref(), Some("XbXX"));
        // 多字节名字的捕获与替换按字符边界切片，不会切坏 UTF-8。
        let chinese = Regex::compile("(照片)(\\d+)", false).expect("有效正则");
        assert_eq!(
            chinese.replace_all("照片2026-备份", "$1_$2").as_deref(),
            Some("照片_2026-备份")
        );
        // 锚点不会因为从中间开始搜索而误命中。
        let anchored = Regex::compile("^a", false).expect("有效正则");
        assert_eq!(anchored.replace_all("ba", "x"), None);
    }
}
