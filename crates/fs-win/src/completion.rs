//! 地址栏输入补全：把草稿拆成「父目录 + 前缀」，列出匹配的子项。
//!
//! 对齐原生：在地址栏里敲路径时，下面会列出同级的匹配目录 / 文件；`Tab` 补全当前项。
//! 这里只做**本地文件系统**的补全（`std::fs`），虚拟位置（MTP / 压缩包）不参与——
//! 那些位置本来也没有可写的路径草稿。
//!
//! 只认绝对路径（盘符或 UNC）：地址栏的草稿是绝对路径，相对路径的补全基准应该跟着
//! 当前目录走，留给调用方先展开；在这里静默返回空表不会给出错误结果。

use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};

use cabin_core::ports::CancelToken;

const MAX_SNAPSHOT_NAMES: usize = 32_768;

/// 一条补全候选。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathCompletion {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// 同一父目录的名称快照。关闭地址栏或切到其他父目录后由调用方丢弃。
#[derive(Debug)]
pub struct CompletionSnapshot {
    parent: String,
    names: Vec<CompletionName>,
    first_file: usize,
}

/// 一次后台枚举的结果。超出快照预算时仅保留本次前缀的匹配项。
#[derive(Debug)]
pub enum CompletionScan {
    Snapshot(CompletionSnapshot),
    Prefix(Vec<PathCompletion>),
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CompletionName {
    // 排序字段按优先级排列：目录、忽略大小写的名称、原始名称。
    is_file: bool,
    folded: String,
    name: String,
}

impl CompletionName {
    fn read(item: std::fs::DirEntry) -> Option<Self> {
        let name = item.file_name().into_string().ok()?;
        let folded = fold_completion_name(&name);
        let is_file = !item.file_type().is_ok_and(|kind| kind.is_dir());
        Some(Self {
            is_file,
            folded,
            name,
        })
    }

    fn candidate(&self, parent: &Path) -> PathCompletion {
        PathCompletion {
            path: parent.join(&self.name),
            is_dir: !self.is_file,
        }
    }
}

impl CompletionSnapshot {
    /// 枚举一次，供同一父目录下的后续前缀复用。超大目录仍在本次枚举中完成匹配。
    pub fn scan(parent: String, prefix: &str, limit: usize, cancel: &CancelToken) -> CompletionScan {
        scan(parent, prefix, limit, MAX_SNAPSHOT_NAMES, cancel)
    }

    /// 已枚举的父目录，保留草稿的路径写法。
    pub fn parent(&self) -> &str {
        &self.parent
    }

    /// 在已排序的目录和文件名称中分别定位前缀，只构造需要展示的路径。
    pub fn complete(&self, prefix: &str, limit: usize) -> Vec<PathCompletion> {
        let folded = fold_completion_name(prefix);
        let folded = folded.as_str();
        let (directories, files) = self.names.split_at(self.first_file);
        [directories, files]
            .into_iter()
            .flat_map(|names| {
                let start = names.partition_point(|item| item.folded.as_str() < folded);
                names[start..]
                    .iter()
                    .take_while(move |item| item.folded.starts_with(folded))
            })
            .take(limit)
            .map(|item| item.candidate(Path::new(&self.parent)))
            .collect()
    }
}

fn fold_completion_name(name: &str) -> String {
    let folded = name.to_lowercase();
    // 大写 Σ 的小写结果随位置变化；统一这两个小写形态使折叠后的前缀仍能匹配。
    if folded.contains('ς') {
        folded.replace('ς', "σ")
    } else {
        folded
    }
}

/// 把草稿拆成 `(父目录, 前缀)`；不是可补全的绝对路径时返回 `None`。
///
/// - `C:\Win` → (`C:\`, `Win`)
/// - `C:\Windows\` → (`C:\Windows\`, ``)：列下一级
/// - `C:` → (`C:\`, ``)：与地址栏回车时把 `C:` 补成盘根一致
pub fn split_completion(draft: &str) -> Option<(String, String)> {
    if draft.is_empty() {
        return None;
    }
    // 与回车解析共用用户目录规则，避免候选指向进程工作目录。
    let expanded = if draft.starts_with("~\\") || draft.starts_with("~/") {
        cabin_core::breadcrumb::parse_input(draft)
    } else {
        None
    };
    let draft = expanded.as_deref().and_then(std::path::Path::to_str).unwrap_or(draft);
    // 相对路径不补：基准会变成进程 cwd，与地址栏语义不符。
    let bytes = draft.as_bytes();
    let drive_absolute = bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic();
    // `\\` 与 `//` 都是 UNC 写法（原生地址栏两种都吃），单反斜杠是当前盘根。
    let rooted = draft.starts_with('\\') || draft.starts_with("//");
    if !drive_absolute && !rooted {
        return None;
    }
    if draft.ends_with('\\') || draft.ends_with('/') {
        return Some((draft.to_string(), String::new()));
    }
    // 只有盘符：补成盘根（与 `submit_address` 同一条规则）。
    if bytes.len() == 2 && bytes[1] == b':' {
        return Some((format!("{draft}\\"), String::new()));
    }
    draft.rfind(['\\', '/']).map(|index| {
        (
            draft[..=index].to_string(),
            draft[index + 1..].to_string(),
        )
    })
}

/// 列出与草稿同级的匹配项：目录在前，其次按名称（忽略大小写），最多 `limit` 个。
pub fn complete_path(draft: &str, limit: usize) -> Vec<PathCompletion> {
    if limit == 0 {
        return Vec::new();
    }
    let Some((parent, prefix)) = split_completion(draft) else {
        return Vec::new();
    };
    match scan(parent, &prefix, limit, 0, &CancelToken::new()) {
        CompletionScan::Snapshot(snapshot) => snapshot.complete(&prefix, limit),
        CompletionScan::Prefix(items) => items,
    }
}

fn scan(
    parent: String,
    prefix: &str,
    limit: usize,
    max_names: usize,
    cancel: &CancelToken,
) -> CompletionScan {
    if cancel.is_cancelled() {
        return CompletionScan::Prefix(Vec::new());
    }
    let Ok(read) = std::fs::read_dir(&parent) else {
        return CompletionScan::Prefix(Vec::new());
    };
    let mut entries = read
        .take_while(|_| !cancel.is_cancelled())
        .filter_map(Result::ok)
        .filter_map(CompletionName::read);
    let mut names: Vec<_> = entries.by_ref().take(max_names + 1).collect();
    if cancel.is_cancelled() {
        return CompletionScan::Prefix(Vec::new());
    }
    if names.len() <= max_names {
        names.sort_unstable();
        let first_file = names.partition_point(|item| !item.is_file);
        return CompletionScan::Snapshot(CompletionSnapshot {
            parent,
            names,
            first_file,
        });
    }

    // 超过预算也要看完剩余名称，否则后半个目录中匹配的项永远不会出现在下拉里。
    let folded = fold_completion_name(prefix);
    let mut best = BinaryHeap::new();
    for item in names.into_iter().chain(entries) {
        if item.folded.starts_with(&folded) {
            best.push(item);
            if best.len() > limit {
                best.pop();
            }
        }
    }
    CompletionScan::Prefix(
        best.into_sorted_vec()
            .iter()
            .map(|item| item.candidate(Path::new(&parent)))
            .collect(),
    )
}

/// 输入框里的内联补全：完整文本 + 应选中的后缀长度。
///
/// 地址栏编辑时把剩余部分直接显示在框里并选中（原生 25H2/26H2 的地址栏补全形态），
/// 继续打字即替换、`Tab` / `→` 接受。`suffix` 是 UTF-16 单元数，与 `TextBox` 的
/// `SelectionLength` 同一单位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InlineCompletion {
    pub text: String,
    pub suffix: u32,
}

/// 从候选里挑第一条，算出「草稿 + 选中后缀」。
///
/// 只在前缀确实被延长时给结果：
/// - 草稿以分隔符结尾（在列下一级）不补——把第一个子项直接写进框里更像手滑。
/// - 前缀全是 ASCII 才补。中文 / 日文名要靠输入法组字，组字过程中改写输入框
///   会把候选词打断，宁可让下拉去列。
/// - 大小写不同也算补全：Windows 路径不区分大小写，`c:\win` 补成 `C:\Windows\`
///   正是用户要的（原生 `运行` 对话框同样这么做）。
pub fn inline_completion(draft: &str, candidates: &[PathCompletion]) -> Option<InlineCompletion> {
    if draft.is_empty() || draft.ends_with(['\\', '/']) {
        return None;
    }
    let (_, prefix) = split_completion(draft)?;
    if !prefix.is_ascii() {
        return None;
    }
    let entry = candidates.first()?;
    let text = completed_draft(draft, &entry.path, entry.is_dir);
    let typed = draft.encode_utf16().count();
    let total = text.encode_utf16().count();
    if total <= typed {
        return None;
    }
    // 草稿是 ASCII（上面已判），所以按字节切的边界一定落在字符边界上。
    if !text.get(..draft.len())?.eq_ignore_ascii_case(draft) {
        return None;
    }
    Some(InlineCompletion {
        text,
        suffix: (total - typed) as u32,
    })
}

/// `Tab` 补全后的草稿。
///
/// 规则与原生一致：草稿只有盘符（`C:`）时先补成盘根（这时第一个候选是根下的子项，
/// 直接跳过去会把用户带进子目录）；目录补尾部反斜杠，文件保持原样。
pub fn completed_draft(draft: &str, chosen: &std::path::Path, is_dir: bool) -> String {
    let bytes = draft.as_bytes();
    if bytes.len() == 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return format!("{draft}\\");
    }
    let mut text = chosen.to_string_lossy().into_owned();
    if is_dir && !text.ends_with('\\') {
        text.push('\\');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cabin-complete-{tag}-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("建立临时目录");
        dir
    }

    #[test]
    fn completed_draft_handles_drive_separator_and_files() {
        use std::path::Path;
        // 只有盘符时，Tab 先补成盘根，而不是跳进第一个子目录。
        assert_eq!(
            completed_draft("C:", Path::new(r"C:\Windows"), true),
            "C:\\"
        );
        assert_eq!(
            completed_draft(r"C:\Win", Path::new(r"C:\Windows"), true),
            r"C:\Windows\"
        );
        // 文件不加反斜杠。
        assert_eq!(
            completed_draft(r"C:\Win", Path::new(r"C:\win.ini"), false),
            r"C:\win.ini"
        );
        // 已经带尾部反斜杠的不重复加。
        assert_eq!(
            completed_draft(r"C:\Windows\S", Path::new(r"C:\Windows\System32"), true),
            r"C:\Windows\System32\"
        );
    }

    #[test]
    fn inline_completion_selects_the_extension_of_the_first_candidate() {
        use std::path::Path;
        let dir = |path: &str| PathCompletion {
            path: Path::new(path).to_path_buf(),
            is_dir: true,
        };
        let file = |path: &str| PathCompletion {
            path: Path::new(path).to_path_buf(),
            is_dir: false,
        };

        let inline = inline_completion(r"C:\Win", &[dir(r"C:\Windows")]).expect("目录补全");
        assert_eq!(inline.text, r"C:\Windows\");
        // 选中的是从草稿末尾起的 `dows\`（6 个 UTF-16 单元）。
        assert_eq!(inline.suffix, r"dows\".encode_utf16().count() as u32);

        // 大小写差异也算补全：Windows 路径不区分大小写。
        let inline = inline_completion(r"c:\win", &[dir(r"C:\Windows")]).expect("大小写补全");
        assert_eq!(inline.text, r"C:\Windows\");

        // 文件不加尾部反斜杠，只补完名字。
        let inline = inline_completion(r"C:\win.", &[file(r"C:\win.ini")]).expect("文件补全");
        assert_eq!(inline.text, r"C:\win.ini");

        // 草稿只有盘符时补成盘根（与 `Tab` 的规则一致）。
        let inline = inline_completion("C:", &[dir(r"C:\Windows")]).expect("盘符补全");
        assert_eq!(inline.text, "C:\\");
        assert_eq!(inline.suffix, 1);
    }

    #[test]
    fn inline_completion_stays_out_of_the_way_in_ambiguous_cases() {
        use std::path::Path;
        let candidate = PathCompletion {
            path: Path::new(r"C:\Windows").to_path_buf(),
            is_dir: true,
        };
        // 以分隔符结尾是在列下一级，不替用户选第一个。
        assert_eq!(inline_completion(r"C:\", std::slice::from_ref(&candidate)), None);
        // 候选没有延长草稿（名字已经完整）时不留空选区。
        let same = PathCompletion {
            path: Path::new(r"C:\win.ini").to_path_buf(),
            is_dir: false,
        };
        assert_eq!(inline_completion(r"C:\win.ini", &[same]), None);
        // 前缀含中文时不接管输入框：输入法组字期间改写文本会打断候选。
        assert_eq!(inline_completion(r"C:\文档", std::slice::from_ref(&candidate)), None);
        // 相对路径 / 没有候选也都不补。
        assert_eq!(inline_completion("Win", std::slice::from_ref(&candidate)), None);
        assert_eq!(inline_completion(r"C:\Win", &[]), None);
    }

    #[test]
    fn tilde_completions_use_the_profile_directory() {
        let profile = std::env::var("USERPROFILE").expect("用户目录");
        assert_eq!(split_completion(r"~\App"), Some((format!("{profile}\\"), "App".into())));
        assert_eq!(split_completion("~/"), Some((format!("{profile}\\"), String::new())));
        assert_eq!(split_completion(r"~name\x"), None);
    }

    #[test]
    fn split_handles_drive_roots_and_trailing_separators() {
        assert_eq!(
            split_completion(r"C:\Win"),
            Some((r"C:\".to_string(), "Win".to_string()))
        );
        assert_eq!(
            split_completion(r"C:\Windows\"),
            Some((r"C:\Windows\".to_string(), String::new()))
        );
        assert_eq!(
            split_completion("C:"),
            Some(("C:\\".to_string(), String::new()))
        );
        assert_eq!(
            split_completion(r"\\server\share\Wi"),
            Some((r"\\server\share\".to_string(), "Wi".to_string()))
        );
        // 正斜杠的 UNC 写法与反斜杠等价（原生地址栏两种都接受）。
        assert_eq!(
            split_completion("//server"),
            Some(("//".to_string(), "server".to_string()))
        );
        assert_eq!(
            split_completion("//server/"),
            Some(("//server/".to_string(), String::new()))
        );
        // 相对路径 / 空输入不补。
        assert_eq!(split_completion("folder\\x"), None);
        assert_eq!(split_completion(""), None);
        assert_eq!(split_completion("C:relative"), None);
    }

    #[test]
    fn completion_lists_directories_first_and_ignores_case() {
        let dir = scratch("match");
        for name in ["Windows", "win32", "Docs"] {
            std::fs::create_dir(dir.join(name)).unwrap();
        }
        std::fs::write(dir.join("win.ini"), b"x").unwrap();
        std::fs::write(dir.join("readme.txt"), b"x").unwrap();

        let draft = format!(r"{}\wi", dir.to_string_lossy());
        let found: Vec<PathBuf> = complete_path(&draft, 8)
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        // 两个目录在前（大小写不敏感且按名字排），文件在后。
        assert_eq!(
            found,
            vec![dir.join("win32"), dir.join("Windows"), dir.join("win.ini")]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_prefix_lists_children_and_respects_limit() {
        let dir = scratch("limit");
        for index in 0..6 {
            std::fs::create_dir(dir.join(format!("d{index}"))).unwrap();
        }
        let draft = format!("{}\\", dir.to_string_lossy());
        let found = complete_path(&draft, 4);
        assert_eq!(found.len(), 4);
        assert!(found.iter().all(|entry| entry.is_dir));
        // 目录不存在的父路径返回空表，而不是报错。
        let missing = format!("{}\\missing\\x", dir.to_string_lossy());
        assert!(complete_path(&missing, 4).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn snapshot_refilters_without_reading_and_new_scan_picks_up_changes() {
        let dir = scratch("snapshot");
        std::fs::create_dir(dir.join("Windows")).unwrap();
        std::fs::write(dir.join("win.ini"), b"x").unwrap();
        let parent = format!("{}\\", dir.display());
        let cancel = CancelToken::new();
        let CompletionScan::Snapshot(snapshot) =
            CompletionSnapshot::scan(parent.clone(), "w", 4, &cancel)
        else {
            panic!("小目录应保留名称快照");
        };

        std::fs::create_dir(dir.join("WIN32")).unwrap();
        let cached = snapshot.complete("WI", 4);
        assert_eq!(
            cached.into_iter().map(|entry| entry.path).collect::<Vec<_>>(),
            vec![dir.join("Windows"), dir.join("win.ini")]
        );
        let CompletionScan::Snapshot(refreshed) =
            CompletionSnapshot::scan(parent, "w", 4, &cancel)
        else {
            panic!("小目录应保留名称快照");
        };
        assert_eq!(refreshed.complete("win", 1)[0].path, dir.join("WIN32"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_directory_keeps_top_matches_across_entire_enumeration() {
        let dir = scratch("oversized");
        for name in ["item-b", "item-a", "unrelated", "item-z"] {
            std::fs::create_dir(dir.join(name)).unwrap();
        }
        std::fs::write(dir.join("item-0"), b"x").unwrap();
        let CompletionScan::Prefix(items) = scan(
            format!("{}\\", dir.display()),
            "ITEM-",
            2,
            1,
            &CancelToken::new(),
        ) else {
            panic!("超出预算应只返回前缀匹配项");
        };
        assert_eq!(
            items.into_iter().map(|entry| entry.path).collect::<Vec<_>>(),
            vec![dir.join("item-a"), dir.join("item-b")]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn case_folding_preserves_unicode_prefixes() {
        assert!(fold_completion_name("ΟΣΤ").starts_with(&fold_completion_name("ΟΣ")));
    }
}
