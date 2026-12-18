//! 正文搜索：系统索引结果的核对，以及索引未覆盖时的本地文本扫描。

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cabin_core::entry::{Entry, FileAttrs};
use cabin_core::folder_view::file_path_key;
use cabin_core::ports::{CancelToken, PortResult};
use cabin_search::{Query, SearchOptions, score_entry};

/// 本地扫描的单个文件上限。再大就不是"搜正文"而是"整盘读 IO"，还会拖慢取消响应。
///
/// 索引路径没有这个限制（Windows Search 自己抽正文）；只有回退扫描用它。
pub const MAX_CONTENT_FILE_BYTES: u64 = 8 * 1024 * 1024;

/// 每多少个目录项检查一次取消。
///
/// 取 8 而不是更大：每个命中都要读满一个最多 [`MAX_CONTENT_FILE_BYTES`] 的文件，
/// 间隔 64 意味着最坏要读完 512 MB 才响应一次 Esc。8 把最坏情况压到 64 MB，
/// 而 `is_cancelled` 只是一次原子读，对 IO 而言可以忽略。
const CANCEL_CHECK_INTERVAL: usize = 8;

/// 本地正文扫描的硬预算：文件数、累计读取字节、时长，三者取先到。
///
/// 为什么要有预算：索引没有可用命中时这条回退会真的遍历目录并逐个读文件，
/// 没有上限就等于把「搜索」变成"整盘读 IO"，用户按 Esc 之前谁也停不下来。
/// 预算耗尽后带着已扫到的结果返回，并让 UI 明确说"结果可能不完整"。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalScanBudget {
    /// 最多读多少个文件的内容（被扩展名 / 大小 / 占位符筛掉的项不计数）。
    pub files: usize,
    /// 累计读取字节上限。
    pub bytes: u64,
    /// 从开始扫描算起的时长上限。
    pub time: Duration,
}

/// 当前文件夹（含子目录）的回退预算。
///
/// UI 现在按设置里的档位算预算（`cabin_core::scan_budget`），这里保留一份
/// 「默认档」的基线：本模块的集成测试直接用它，`cabin-core` 的单测则断言
/// 默认档与这两个值相等——**改这里必须同步改 core 的档位表**。
pub const FOLDER_SCAN_BUDGET: LocalScanBudget = LocalScanBudget {
    files: 4_000,
    bytes: 96 * 1024 * 1024,
    time: Duration::from_secs(5),
};

/// 所有磁盘的回退预算：范围大得多，任意一遍都可能落在整卷上，只留一次抽样的量。
pub const ALL_DRIVES_SCAN_BUDGET: LocalScanBudget = LocalScanBudget {
    files: 800,
    bytes: 16 * 1024 * 1024,
    time: Duration::from_secs(2),
};

/// 本地正文扫描的结果。
#[derive(Debug)]
pub struct LocalContentScan {
    /// 命中短语的文件。
    pub paths: Vec<PathBuf>,
    /// 实际读过内容的文件数（不含被筛选 / 占位符挡住的项）。
    pub scanned: usize,
    /// 预算耗尽：只扫了前一段，结果可能不完整。
    pub truncated: bool,
}

/// 保留正文提供程序的结果顺序，按实际范围、显示选项和附加文件筛选确认可用命中。
pub fn content_search_entries(
    paths: Vec<PathBuf>,
    roots: &[PathBuf],
    recursive: bool,
    filter: Option<&Query>,
    options: &SearchOptions,
    cancel: &CancelToken,
) -> PortResult<Vec<Entry>> {
    let root_keys: Vec<_> = roots.iter().map(|root| PathBuf::from(file_path_key(root))).collect();
    let mut seen = HashSet::new();
    let mut hits = Vec::new();
    for path in paths {
        cancel.check()?;
        let (Some(parent), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) else {
            continue;
        };
        let parent_key = PathBuf::from(file_path_key(parent));
        if !root_keys.iter().any(|root| parent_key == *root || recursive && parent_key.starts_with(root))
            || seen.contains(&path)
        {
            continue;
        }
        let Ok(entry) = crate::read_entry(parent, name) else { continue };
        if entry.is_dir || !entry.attrs.is_visible(options.include_hidden, options.include_system) {
            continue;
        }
        if filter.is_none_or(|query| score_entry(query, &entry).is_some()) {
            // 路径身份保留大小写，避免吞掉启用大小写敏感的目录中的邻接文件。
            seen.insert(path);
            hits.push(entry);
        }
    }
    cancel.check()?;
    Ok(hits)
}

/// 在 `roots` 范围内直接读文件做正文匹配，给 Windows Search 没有覆盖的目录兜底。
///
/// 为什么需要它：系统只索引配置过的位置（以及服务是否在跑）。在工程目录、临时目录
/// 这类未索引位置，`CONTAINS` 查询会成功返回 0 行，用户看到的就是「内容搜索没有结果」。
/// 索引仍然优先（快、支持 Office / PDF 等格式），只有索引没有可用命中时才走这条。
///
/// 编码按预览窗格同一套顺序解码（BOM → 严格 UTF-8 → 系统 ANSI），另外对非 UTF-8
/// 字节再按 CP936 试一次：中文 Windows 之外的 ACP 不是 936，但旧文件多半是 GBK。
/// 大小写不敏感；二进制（解出 NUL 或控制字节过多）与超过 [`MAX_CONTENT_FILE_BYTES`]
/// 的文件跳过；每个目录项都响应取消。
///
/// 三处刻意"先筛后读"，避免把整盘文件都读一遍（A 批 review 的 blocking）：
/// 1. `filter` 里顶层 AND 的 `ext:` / `size:` 在打开文件之前判断；
/// 2. 云端占位符与重解析点一律不读（读一次就是一次水合下载 / 穿透）；
/// 3. [`LocalScanBudget`] 三项任一先到就停，返回已扫结果并标记 `truncated`。
pub fn search_contents_locally(
    roots: &[PathBuf],
    recursive: bool,
    phrase: &str,
    filter: Option<&Query>,
    options: &SearchOptions,
    budget: LocalScanBudget,
    cancel: &CancelToken,
) -> PortResult<LocalContentScan> {
    let phrase = phrase.trim();
    let mut scan = LocalContentScan {
        paths: Vec::new(),
        scanned: 0,
        truncated: false,
    };
    if roots.is_empty() || phrase.is_empty() {
        return Ok(scan);
    }
    // 只取"必然成立"的条件；判断不了的名字（无扩展名 / 通配符写法）一律放行。
    let prefilter = filter.map(Query::content_prefilter).unwrap_or_default();
    let started = Instant::now();
    let mut bytes_read = 0u64;
    // `pending` 是栈，`pop()` 从尾部取。全盘范围的 roots 由调用方按「本地盘在前、
    // 映射网络盘在后」排好（见 `local_search_roots`），所以压栈时要反过来：预算有限时
    // 先把本地盘扫完，再轮到远程盘，不能让网络盘抢在本地盘前面。
    let mut pending: Vec<PathBuf> =
        roots.iter().rev().filter(|root| root.is_absolute()).cloned().collect();
    'scan: while let Some(dir) = pending.pop() {
        cancel.check()?;
        let Ok(items) = std::fs::read_dir(&dir) else {
            // 权限不足 / 枚举途中被删：跳过这棵子树，与名称遍历一致。
            continue;
        };
        for (index, item) in items.enumerate() {
            if index % CANCEL_CHECK_INTERVAL == 0 {
                cancel.check()?;
            }
            let Ok(item) = item else { continue };
            let Ok(meta) = item.metadata() else { continue };
            let attrs = FileAttrs(crate::metadata_attributes(&meta));
            if !attrs.is_visible(options.include_hidden, options.include_system) {
                continue;
            }
            if attrs.contains(FileAttrs::DIRECTORY) {
                // 不跟重解析点：目录联接 / 符号链接会成环，云端占位目录也不该展开。
                if recursive && !attrs.contains(FileAttrs::REPARSE_POINT) {
                    pending.push(item.path());
                }
                continue;
            }
            if meta.len() > MAX_CONTENT_FILE_BYTES || !prefilter.accepts_size(meta.len()) {
                continue;
            }
            // 非 UTF-8 文件名判断不了扩展名，放行交给后面的打分。
            if item
                .file_name()
                .to_str()
                .is_some_and(|name| !prefilter.accepts_name(name))
            {
                continue;
            }
            if skips_content_read(attrs) {
                continue;
            }
            if scan.scanned >= budget.files
                || bytes_read >= budget.bytes
                || started.elapsed() >= budget.time
            {
                scan.truncated = true;
                break 'scan;
            }
            let Ok(bytes) = read_capped(&item.path()) else { continue };
            scan.scanned += 1;
            bytes_read += bytes.len() as u64;
            if content_matches(&bytes, phrase) {
                scan.paths.push(item.path());
            }
        }
    }
    cancel.check()?;
    Ok(scan)
}

/// 读文件之前要跳过的条目。
///
/// 云端占位符（仅联机 / 读时水合）读一下就会替用户下载整个文件；重解析点（符号链接 /
/// 联接）会读到别处去，两者都不该成为"正文搜索"的副作用。
fn skips_content_read(attrs: FileAttrs) -> bool {
    attrs.is_cloud_placeholder() || attrs.contains(FileAttrs::REPARSE_POINT)
}

fn read_capped(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::new();
    // 多读 1 字节只用于发现「枚举后文件又长大」，正常文件不会多读。
    file.take(MAX_CONTENT_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    bytes.truncate(MAX_CONTENT_FILE_BYTES as usize);
    Ok(bytes)
}

/// 一段文件字节是否包含 `phrase`（大小写不敏感）。
fn content_matches(bytes: &[u8], phrase: &str) -> bool {
    if bytes.is_empty() || !looks_textual(bytes) {
        return false;
    }
    // 常见情况是带 BOM 之外的合法 UTF-8（源码 / 日志 / 大多数文本）：直接借用原字节
    // 比对，不再为整份内容分配一个 String——回退扫描的预算是几十 MB，这一项是纯拷贝。
    const UTF8_BOM: &[u8] = &[0xEF, 0xBB, 0xBF];
    const UTF16_LE_BOM: &[u8] = &[0xFF, 0xFE];
    const UTF16_BE_BOM: &[u8] = &[0xFE, 0xFF];
    if !bytes.starts_with(UTF8_BOM)
        && !bytes.starts_with(UTF16_LE_BOM)
        && !bytes.starts_with(UTF16_BE_BOM)
    {
        if let Ok(text) = std::str::from_utf8(bytes) {
            // `looks_textual` 已保证无 NUL（非 UTF-16 路径）。
            return text_matches(text, phrase);
        }
    }
    let (text, encoding) = crate::preview::decode_text(bytes);
    if text.contains('\0') {
        return false;
    }
    if text_matches(&text, phrase) {
        return true;
    }
    // `decode_text` 在非 UTF-8 上按系统 ACP 解；中文 Windows 之外 ACP 不是 936，
    // 这里再按 GBK 解一次。只在"确实不是 UTF-8、也没有 UTF-16 BOM"时才多花这一次。
    // ACP 本来就是 936 时不再重试：同一份字节按同一个代码页解第二遍，结果必然相同。
    if encoding == crate::preview::TextEncoding::System
        && crate::preview::system_codepage() != 936
        && std::str::from_utf8(bytes).is_err()
    {
        if let Some(gbk) = crate::preview::decode_with_codepage(bytes, 936) {
            return !gbk.contains('\0') && text_matches(&gbk, phrase);
        }
    }
    false
}

/// 大小写不敏感的包含判断。逐字节折叠会让中文不受影响，非 ASCII 走 Unicode 折叠。
fn text_matches(text: &str, phrase: &str) -> bool {
    if text.is_ascii() && phrase.is_ascii() {
        // 纯 ASCII 直接在字节上做大小写不敏感查找，不复制整份内容的小写副本。
        return ascii_contains_ignore_case(text.as_bytes(), phrase.as_bytes());
    }
    // 非 ASCII 文本（中文 / 日文等）通常本来就没有大小写：先按原样比一次，
    // 命中就不必为整段内容分配两份小写串。
    if text.contains(phrase) {
        return true;
    }
    let text_changes = text.chars().any(changes_when_lowercased);
    let phrase_changes = phrase.chars().any(changes_when_lowercased);
    if !text_changes && !phrase_changes {
        // 两边折叠都是原样：上面已经确认不包含，不必再复制一遍整份内容。
        return false;
    }
    if !text_changes {
        return text.contains(&phrase.to_lowercase());
    }
    let folded = text.to_lowercase();
    if !phrase_changes {
        return folded.contains(phrase);
    }
    folded.contains(&phrase.to_lowercase())
}

/// 这个字符转小写后是否与自身不同（含一个字符折成多个的情况）。
fn changes_when_lowercased(ch: char) -> bool {
    let mut lower = ch.to_lowercase();
    lower.next() != Some(ch) || lower.next().is_some()
}

/// 纯 ASCII 的大小写不敏感包含查找：逐字节折叠比较，零分配。
fn ascii_contains_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }
    let first = needle[0].to_ascii_lowercase();
    let last_start = haystack.len() - needle.len();
    let mut start = 0;
    while start <= last_start {
        let Some(offset) = haystack[start..=last_start]
            .iter()
            .position(|byte| byte.to_ascii_lowercase() == first)
        else {
            return false;
        };
        let at = start + offset;
        if haystack[at..at + needle.len()].eq_ignore_ascii_case(needle) {
            return true;
        }
        start = at + 1;
    }
    false
}

/// 二进制筛子：`decode_text` 的 ANSI 兜底几乎什么都能"解码成功"，
/// 靠 NUL 和过多控制字节把图片 / 压缩包挡在外面。
fn looks_textual(bytes: &[u8]) -> bool {
    // 带 BOM 的 UTF-16 文本本来一半是 `00`；解码后还会再查一次 NUL。
    if bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return true;
    }
    if bytes.contains(&0) {
        return false;
    }
    let mut control = 0usize;
    for &byte in bytes {
        if byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r' | 0x0c) {
            control += 1;
        }
    }
    // 允许极少量控制字节（旧格式尾巴），超过 1% 按二进制处理。
    control * 100 <= bytes.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cabin-content-{}-{}-{tag}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        fs::create_dir_all(&dir).expect("建临时目录");
        dir
    }

    fn names(hits: &[PathBuf]) -> Vec<String> {
        let mut names: Vec<_> = hits
            .iter()
            .filter_map(|path| path.file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// 无筛选、当前文件夹预算的一次扫描。
    fn scan(roots: &[PathBuf], recursive: bool, phrase: &str) -> LocalContentScan {
        search_contents_locally(
            roots,
            recursive,
            phrase,
            None,
            &SearchOptions::default(),
            FOLDER_SCAN_BUDGET,
            &CancelToken::new(),
        )
        .expect("本地扫描")
    }

    /// 带筛选与自定义预算的一次扫描（非递归）。
    fn scan_with(
        roots: &[PathBuf],
        phrase: &str,
        filter: Option<&Query>,
        budget: LocalScanBudget,
    ) -> LocalContentScan {
        search_contents_locally(
            roots,
            false,
            phrase,
            filter,
            &SearchOptions::default(),
            budget,
            &CancelToken::new(),
        )
        .expect("本地扫描")
    }

    #[test]
    fn matches_text_case_insensitively_and_skips_other_files() {
        let dir = scratch("utf8");
        fs::write(dir.join("hit.txt"), "会议记录：项目结论见附件").expect("写命中文件");
        fs::write(dir.join("miss.txt"), "会议记录：预算讨论").expect("写未命中文件");
        fs::write(dir.join("UPPER.txt"), "The Project Conclusion Is Here").expect("写英文文件");
        let hits = scan(std::slice::from_ref(&dir), false, "项目结论");
        assert_eq!(names(&hits.paths), vec!["hit.txt"]);
        assert!(!hits.truncated && hits.scanned == 3, "三个文本文件都应读过");
        let hits = scan(std::slice::from_ref(&dir), false, "project conclusion");
        assert_eq!(names(&hits.paths), vec!["UPPER.txt"], "大小写不敏感");
        let _ = fs::remove_dir_all(&dir);
    }

    /// 非 ASCII 先按原样 `contains`，命中就跳过两次 `to_lowercase` 分配；
    /// 需要大小写折叠时仍要给出与原先一致的结果。
    #[test]
    fn non_ascii_match_checks_the_exact_text_first() {
        assert!(text_matches("项目结论", "项目结论"));
        assert!(text_matches("ÄPFEL", "äpfel"), "非 ASCII 大小写仍要折叠");
        assert!(!text_matches("项目结论", "预算"));
    }

    /// 纯 ASCII 的大小写不敏感查找：首字节 / 尾段边界都不能漏或越界。
    #[test]
    fn ascii_case_insensitive_search_handles_edges() {
        assert!(ascii_contains_ignore_case(b"Hello World", b"world"));
        assert!(ascii_contains_ignore_case(b"aaab", b"AAB"));
        assert!(ascii_contains_ignore_case(b"xxABCxx", b"abc"));
        assert!(ascii_contains_ignore_case(b"abc", b""));
        assert!(ascii_contains_ignore_case(b"abc", b"ABC"));
        assert!(!ascii_contains_ignore_case(b"abc", b"abcd"));
        assert!(!ascii_contains_ignore_case(b"abc", b"d"));
        assert!(!ascii_contains_ignore_case(b"abcabcab", b"abcx"));
        assert!(!ascii_contains_ignore_case(b"aaa", b"AAAA"));
    }

    /// 带 UTF-8 BOM 的文件走解码分支，内容匹配与无 BOM 时一致。
    #[test]
    fn utf8_bom_files_still_match_content() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("Project Conclusion".as_bytes());
        assert!(content_matches(&bytes, "project conclusion"));
        assert!(!content_matches(&bytes, "结论"));
        assert!(!content_matches(&bytes, "budget"));
    }

    #[test]
    fn decodes_utf16_and_gbk_text() {
        let dir = scratch("encodings");
        let utf16: Vec<u8> = std::iter::once(0xFF)
            .chain(std::iter::once(0xFE))
            .chain("结论在这里".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        fs::write(dir.join("le.txt"), &utf16).expect("写 UTF-16 LE");
        let utf16: Vec<u8> = std::iter::once(0xFE)
            .chain(std::iter::once(0xFF))
            .chain("结论在这里".encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        fs::write(dir.join("be.txt"), &utf16).expect("写 UTF-16 BE");
        // “项目结论”的 CP936 字节；测试机 ACP 不是 936 时走第二次 GBK 尝试。
        fs::write(dir.join("gbk.txt"), [0xcf, 0xee, 0xc4, 0xbf, 0xbd, 0xe1, 0xc2, 0xdb])
            .expect("写 GBK");
        let hits = scan(std::slice::from_ref(&dir), false, "项目结论");
        assert_eq!(names(&hits.paths), vec!["gbk.txt"]);
        let hits = scan(std::slice::from_ref(&dir), false, "结论在这里");
        assert_eq!(names(&hits.paths), vec!["be.txt", "le.txt"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_binary_and_oversized_files() {
        let dir = scratch("binary");
        // 含 NUL 的"文本"按二进制跳过，不能因为字节恰好包含关键词就命中。
        // 「项目结论」的 UTF-8 字节直接转义：字节串字面量里不能出现非 ASCII 字符。
        fs::write(
            dir.join("binary.bin"),
            b"\x00\x01\xe9\xa1\xb9\xe7\x9b\xae\xe7\xbb\x93\xe8\xae\xba\x00\x02",
        )
        .expect("写二进制");
        // 大小只由 metadata 判断，不用真的写 8 MB 内容。
        let oversized = fs::File::create(dir.join("huge.txt")).expect("建大文件");
        oversized.set_len(MAX_CONTENT_FILE_BYTES + 1).expect("设长度");
        let hits = scan(std::slice::from_ref(&dir), false, "项目结论");
        assert!(
            hits.paths.is_empty(),
            "二进制与超大文件都应跳过，实际 {:?}",
            hits.paths
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn recursive_scope_is_respected() {
        let dir = scratch("recursive");
        fs::create_dir_all(dir.join("sub")).expect("建子目录");
        fs::write(dir.join("top.txt"), "项目结论").expect("写顶层文件");
        fs::write(dir.join("sub").join("deep.txt"), "项目结论").expect("写子目录文件");
        let root_only = scan(std::slice::from_ref(&dir), false, "项目结论");
        assert_eq!(names(&root_only.paths), vec!["top.txt"]);
        let recursive = scan(std::slice::from_ref(&dir), true, "项目结论");
        assert_eq!(names(&recursive.paths), vec!["deep.txt", "top.txt"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// 全盘范围的 roots 是「本地盘在前、映射网络盘在后」，预算只够扫一个根时
    /// 必须先扫本地盘：栈按相反顺序压入，`pop()` 才会先取到第一个根。
    #[test]
    fn the_first_root_is_scanned_before_later_roots() {
        let local = scratch("order-local");
        let remote = scratch("order-remote");
        fs::write(local.join("local.txt"), "项目结论").expect("写本地盘命中文件");
        fs::write(remote.join("remote.txt"), "项目结论").expect("写远程盘命中文件");
        let hits = scan_with(
            &[local.clone(), remote.clone()],
            "项目结论",
            None,
            LocalScanBudget {
                files: 1,
                bytes: u64::MAX,
                time: Duration::from_secs(30),
            },
        );
        assert_eq!(
            names(&hits.paths),
            vec!["local.txt"],
            "只读一个文件时，第一个根（本地盘）必须优先"
        );
        assert!(hits.truncated, "后面的根还没扫，必须标记不完整");
        let _ = fs::remove_dir_all(&local);
        let _ = fs::remove_dir_all(&remote);
    }

    /// 预算耗尽就停：已扫到的照样返回，并打上 truncated，UI 据此提示"结果可能不完整"。
    #[test]
    fn budget_stops_the_scan_and_reports_truncation() {
        let dir = scratch("budget");
        for index in 0..4 {
            fs::write(dir.join(format!("hit{index}.txt")), "项目结论").expect("写命中文件");
        }
        let roots = std::slice::from_ref(&dir);

        // 文件数先到：只读一个文件，剩下的流程立刻停下。
        let hits = scan_with(
            roots,
            "项目结论",
            None,
            LocalScanBudget {
                files: 1,
                bytes: u64::MAX,
                time: Duration::from_secs(30),
            },
        );
        assert_eq!(hits.scanned, 1, "预算是一，只能读一个");
        assert!(hits.truncated, "还有文件没读，必须标记不完整");
        assert_eq!(hits.paths.len(), 1, "已扫到的命中要留下");

        // 字节数先到：读完第一个文件后预算已满。
        let hits = scan_with(
            roots,
            "项目结论",
            None,
            LocalScanBudget {
                files: 100,
                bytes: 1,
                time: Duration::from_secs(30),
            },
        );
        assert_eq!(hits.scanned, 1);
        assert!(hits.truncated);

        // 时长先到：零时长预算下不再读任何文件。
        let hits = scan_with(
            roots,
            "项目结论",
            None,
            LocalScanBudget {
                files: 100,
                bytes: u64::MAX,
                time: Duration::ZERO,
            },
        );
        assert_eq!(hits.scanned, 0);
        assert!(hits.truncated);
        assert!(hits.paths.is_empty());

        // 预算足够时不该误报截断。
        let hits = scan_with(roots, "项目结论", None, FOLDER_SCAN_BUDGET);
        assert_eq!(hits.scanned, 4);
        assert!(!hits.truncated);
        let _ = fs::remove_dir_all(&dir);
    }

    /// `ext:` / `size:` 必须在读文件之前生效：被排掉的文件不占预算、也不产生 IO。
    #[test]
    fn extension_and_size_filters_are_applied_before_reading() {
        // 只允许读一个文件：扩展名 / 大小能先筛掉，才轮得到唯一该读的那个。
        let budget = LocalScanBudget {
            files: 1,
            bytes: u64::MAX,
            time: Duration::from_secs(30),
        };

        let by_ext = scratch("prefilter-ext");
        for index in 0..8 {
            fs::write(by_ext.join(format!("log{index}.log")), "项目结论").expect("写命中日志");
        }
        fs::write(by_ext.join("hit.txt"), "项目结论").expect("写命中文本");
        let filter = Query::parse("ext:txt").expect("有效查询");
        let hits = scan_with(
            std::slice::from_ref(&by_ext),
            "项目结论",
            Some(&filter),
            budget,
        );
        assert_eq!(names(&hits.paths), vec!["hit.txt"]);
        assert_eq!(hits.scanned, 1, "8 个 .log 不该占用唯一的读名额");
        assert!(!hits.truncated, "筛完之后没有剩余候选，不算截断");

        let by_size = scratch("prefilter-size");
        for index in 0..8 {
            let big = fs::File::create(by_size.join(format!("big{index}.txt"))).expect("建大文件");
            big.set_len(1024 * 1024).expect("设长度");
        }
        fs::write(by_size.join("small.txt"), "项目结论").expect("写命中文本");
        let filter = Query::parse("size:<1k").expect("有效查询");
        let hits = scan_with(
            std::slice::from_ref(&by_size),
            "项目结论",
            Some(&filter),
            budget,
        );
        assert_eq!(names(&hits.paths), vec!["small.txt"]);
        assert_eq!(hits.scanned, 1, "超限文件在读之前就排掉");
        assert!(!hits.truncated);

        let _ = fs::remove_dir_all(&by_ext);
        let _ = fs::remove_dir_all(&by_size);
    }

    /// 云占位符与重解析点不读：读一次就是一次水合下载 / 穿透。
    #[test]
    fn cloud_placeholders_and_reparse_points_skip_the_read() {
        assert!(skips_content_read(FileAttrs::OFFLINE));
        assert!(skips_content_read(FileAttrs::RECALL_ON_DATA_ACCESS));
        assert!(skips_content_read(FileAttrs::REPARSE_POINT));
        assert!(skips_content_read(
            FileAttrs::OFFLINE | FileAttrs::RECALL_ON_DATA_ACCESS
        ));
        assert!(!skips_content_read(FileAttrs::ARCHIVE));
        assert!(!skips_content_read(FileAttrs::default()));
    }

    #[test]
    fn a_cancelled_token_stops_the_scan() {
        let dir = scratch("cancel");
        fs::write(dir.join("hit.txt"), "项目结论").expect("写命中文件");
        let cancel = CancelToken::new();
        cancel.cancel();
        assert_eq!(
            search_contents_locally(
                std::slice::from_ref(&dir),
                true,
                "项目结论",
                None,
                &SearchOptions::default(),
                FOLDER_SCAN_BUDGET,
                &cancel,
            )
            .unwrap_err(),
            cabin_core::ports::PortError::Cancelled
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
