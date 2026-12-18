//! 键入定位（type-ahead）：在列表里敲字符，跳到名字以该前缀开头的项。
//!
//! 语义对齐原生 Explorer：
//!
//! - 连续敲入的字符拼成一个前缀，两次按键间隔超过 [`TYPE_AHEAD_TIMEOUT`] 就重新开始；
//! - 全是同一个字符时（`ddd`）在匹配项之间**循环**——这是"按 d 跳下一个 d 开头"的用法；
//! - 空白的、控制字符不参与（`Ctrl+C` 那种组合键不该被当成输入）；
//! - 只在当前排序顺序里找，命中即选中；滚动可见由视图负责。
//!
//! 时间由调用方传入：这样"超时后重新开始"能用单测钉住，不必真的等一秒。

use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::entry::Entry;

/// 两次按键之间超过这个间隔，前缀就结束。原生的间隔约 1 秒。
pub const TYPE_AHEAD_TIMEOUT: Duration = Duration::from_millis(1000);

/// 键入定位的缓冲区。
#[derive(Debug, Default)]
pub struct TypeAhead {
    buffer: String,
    at: Option<Instant>,
}

impl TypeAhead {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn buffer(&self) -> &str {
        &self.buffer
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// 敲入一个字符，返回更新后的前缀。
    ///
    /// 控制字符（含 `\t`、`\r`、`Ctrl+字母` 产生的 `0x01..0x1f`）返回 `None`：
    /// 它们要么是快捷键，要么是导航键，不该进前缀。
    pub fn push(&mut self, ch: char, now: Instant) -> Option<&str> {
        // 控制字符是快捷键；前缀开头的空白也没意义（原生同样忽略），
        // 否则按一下空格就让后面的输入永远匹配不到。
        if ch.is_control() || (ch.is_whitespace() && self.buffer.is_empty()) {
            return None;
        }
        if self.expired(now) {
            self.buffer.clear();
        }
        self.buffer.push(ch);
        self.at = Some(now);
        Some(&self.buffer)
    }

    /// 退格：删掉最后一个字符。前缀空了就返回 `false`（调用方该走别的语义）。
    ///
    /// 超时后调用等同于清空——原生此时也已经把前缀忘了。
    pub fn backspace(&mut self, now: Instant) -> bool {
        if self.expired(now) {
            self.clear();
            return false;
        }
        self.buffer.pop();
        self.at = Some(now);
        !self.buffer.is_empty()
    }

    pub fn clear(&mut self) {
        self.buffer.clear();
        self.at = None;
    }

    pub fn expired(&self, now: Instant) -> bool {
        self.at
            .is_some_and(|at| now.saturating_duration_since(at) >= TYPE_AHEAD_TIMEOUT)
    }

    /// 前缀是不是"同一个字符重复"（`d` / `dd` / `ddd`）。
    ///
    /// 这种输入在同名前缀里循环，而不是每次都从当前项重新找——否则按住一个字母
    /// 永远停在第一条。
    pub fn repeats_one(&self) -> bool {
        let mut chars = self.buffer.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        chars.all(|ch| ch == first)
    }
}

/// 从 `from` 开始（含）找名字以前缀开头的项，找不到就绕回开头。
///
/// 大小写不敏感，但**不分配内存**：逐字符 `to_lowercase` 比较，中文与带变音符的名字
/// 也按字符边界对齐（不用 `to_lowercase()` 整串，避免每次按键为每个条目分配一份）。
pub fn find_prefix(entries: &[Arc<Entry>], prefix: &str, from: usize) -> Option<usize> {
    if entries.is_empty() || prefix.is_empty() {
        return None;
    }
    let start = from % entries.len();
    (0..entries.len())
        .map(|offset| (start + offset) % entries.len())
        .find(|index| starts_with_ignore_case(entries[*index].name(), prefix))
}

/// `name` 是否以 `prefix` 开头（忽略大小写，逐字符比较）。
fn starts_with_ignore_case(name: &str, prefix: &str) -> bool {
    let mut name_chars = name.chars();
    for want in prefix.chars() {
        let Some(got) = name_chars.next() else {
            return false;
        };
        if got.to_lowercase().ne(want.to_lowercase()) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{Entry, FileAttrs};
    use crate::id::EntryId;
    use std::sync::Arc;

    fn entry(name: &str) -> Arc<Entry> {
        Arc::new(Entry::new(
            EntryId::from_path(std::path::PathBuf::from(format!("C:/{name}"))),
            name,
            Arc::new(EntryId::ThisPc),
            FileAttrs::default(),
        ))
    }

    #[test]
    fn prefix_match_wraps_and_ignores_case() {
        let entries = [entry("alpha.txt"), entry("Beta.txt"), entry("beta2.txt")];
        assert_eq!(find_prefix(&entries, "b", 0), Some(1));
        assert_eq!(find_prefix(&entries, "BE", 0), Some(1));
        // 起点是"含"的：从 beta2 开始找 b 就是它自己。
        assert_eq!(find_prefix(&entries, "b", 2), Some(2));
        // 越界起始位置绕回开头（循环语义要靠这个）。
        assert_eq!(find_prefix(&entries, "b", 3), Some(1));
        assert_eq!(find_prefix(&entries, "beta2", 0), Some(2));
        assert_eq!(find_prefix(&entries, "zzz", 0), None);
        assert_eq!(find_prefix(&entries, "", 0), None);
        assert_eq!(find_prefix(&[], "a", 0), None);
    }

    #[test]
    fn multi_byte_names_match_by_char_boundary() {
        let entries = [entry("报告.docx"), entry("照片.png")];
        assert_eq!(find_prefix(&entries, "报告", 0), Some(0));
        assert_eq!(find_prefix(&entries, "照", 0), Some(1));
        // 只敲半个字（前缀比名字长）不能算命中。
        assert_eq!(find_prefix(&entries, "报告书", 0), None);
    }

    #[test]
    fn repeated_single_character_is_detected() {
        let mut state = TypeAhead::new();
        let now = Instant::now();
        assert!(!state.repeats_one(), "空前缀不算重复");
        state.push('d', now);
        assert!(state.repeats_one(), "单个字符就是重复");
        state.push('d', now);
        assert!(state.repeats_one());
        state.push('o', now);
        assert!(!state.repeats_one(), "dd o 之后是普通前缀");
    }

    #[test]
    fn typing_after_the_timeout_starts_a_new_prefix() {
        let mut state = TypeAhead::new();
        let start = Instant::now();
        assert_eq!(state.push('d', start), Some("d"));
        assert_eq!(state.push('o', start), Some("do"));
        // 刚好在阈值上就已经过期（>=）。
        let later = start + TYPE_AHEAD_TIMEOUT;
        assert_eq!(state.push('c', later), Some("c"));
        assert_eq!(state.buffer(), "c");
    }

    #[test]
    fn control_characters_are_ignored() {
        let mut state = TypeAhead::new();
        let now = Instant::now();
        assert_eq!(state.push('\u{3}', now), None, "Ctrl+C 不该进前缀");
        assert_eq!(state.push('\t', now), None);
        assert_eq!(state.push(' ', now), None, "前缀开头的空格不进缓冲区");
        assert!(state.is_empty());
    }

    #[test]
    fn backspace_shortens_and_expires() {
        let mut state = TypeAhead::new();
        let now = Instant::now();
        state.push('a', now);
        state.push('b', now);
        assert!(state.backspace(now));
        assert_eq!(state.buffer(), "a");
        assert!(!state.backspace(now), "删到空之后没有前缀可用");
        assert!(state.is_empty());

        // 超时后退格等同清空：原生也已经忘了。
        state.push('x', now);
        assert!(!state.backspace(now + TYPE_AHEAD_TIMEOUT));
        assert!(state.is_empty());
    }
}
