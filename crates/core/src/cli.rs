//! 命令行参数。
//!
//! 只做「参数 → 语义」的转换，不碰互斥体 / 窗口：单实例转发在 `cabin-shell-win`，
//! 入口只负责把两边接起来。放在 core 是为了能用纯单测钉住这些规则。
//!
//! 开关与资源管理器对齐（大小写不敏感，`/` 引导）：
//! - `/select,<路径>`：打开它所在目录并选中它（目录也是「选中」，不是「进入」）；
//! - `/n`、`/separate`、`-n`、`--new-window`：开新窗口，不转发给已有实例；
//! - `/e`：原生默认「用资源管理器打开」，本程序没有第二种模式，等价于无操作；
//! - `/root,` 只忽略开关、路径照常打开；`/idlist,` 是二进制 PIDL，命令行里无法表达。
//!
//! 认不出 / 写不完整的开关不再静默吞掉：记进 [`LaunchOptions::issues`]，入口开窗后
//! 在状态栏说明（release 没有控制台，用户看不到 `eprintln`）。

use std::ffi::OsString;
use std::path::PathBuf;

/// 一次启动请求。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaunchOptions {
    /// 要打开的目录（按命令行顺序）。为空时按会话恢复 / 默认位置打开。
    pub paths: Vec<PathBuf>,
    /// `/select,<路径>` 的目标：打开所在目录并选中它们。
    pub select: Vec<PathBuf>,
    /// `--new-window` / `-n` / `/n` / `/separate`：即使已有实例也开新窗口，不转发。
    pub new_window: bool,
    /// 无法照原样执行的写法。入口负责翻译成提示，不在这里拼文案（那时还没定语言）。
    pub issues: Vec<LaunchIssue>,
}

/// 命令行里无法照原样执行的写法。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LaunchIssue {
    /// 完全不认识的开关，例如 `/wat`、`--wat`。
    UnknownSwitch(String),
    /// 认识但缺参数，例如 `/select,` 后面什么都没有。
    MissingArgument(String),
    /// 能理解、这次不实现：忽略开关本身，参数按普通路径处理。
    Unsupported(String),
}

/// 一次「打开这些位置」的请求。命令行与单实例转发共用，避免两边各有各的规则。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenRequest {
    /// 要打开的目录，按命令行顺序。
    pub paths: Vec<PathBuf>,
    /// 打开所在目录并选中的目标。
    pub select: Vec<PathBuf>,
}

impl LaunchOptions {
    /// 转发 / 起窗时只关心「打开什么」，开关与提示留在本进程。
    pub fn request(&self) -> OpenRequest {
        OpenRequest {
            paths: self.paths.clone(),
            select: self.select.clone(),
        }
    }
}

/// 解析命令行（不含程序名）。
///
/// 规则与 Explorer 对齐：
/// - `/select,` / `/root,` 这类开关大小写不敏感，路径可以带引号；
/// - `--new-window` / `-n` / `/n` / `/separate` 是开关，可出现在任意位置；
/// - 其它以 `-` 或 `/` 开头的参数视为开关：不认识的记一条提示，不当路径；
/// - 其余参数按顺序当作目录；相对路径原样保留，由入口按当前目录转绝对。
pub fn parse(args: impl IntoIterator<Item = OsString>) -> LaunchOptions {
    let args: Vec<OsString> = args.into_iter().collect();
    let mut options = LaunchOptions::default();
    let mut index = 0;
    while index < args.len() {
        let text = args[index].to_string_lossy().into_owned();
        index += 1;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == "--new-window"
            || trimmed == "-n"
            || is_switch(trimmed, "/n")
            || is_switch(trimmed, "/separate")
        {
            options.new_window = true;
            continue;
        }
        // `/e` 是原生的「用资源管理器打开」：没有第二种模式，认了但什么也不用做。
        if is_switch(trimmed, "/e") {
            continue;
        }
        if let Some(rest) = switch_rest(trimmed, "/select,") {
            // `explorer /select, "C:\x"` 在 cmd 里会拆成两个参数：留了空格也认。
            let mut target = rest.trim().to_owned();
            if target.is_empty() && index < args.len() {
                target = args[index].to_string_lossy().trim().to_owned();
                index += 1;
            }
            let target = unquote(target.trim());
            if target.is_empty() {
                options
                    .issues
                    .push(LaunchIssue::MissingArgument("/select,".to_string()));
            } else {
                options.select.push(PathBuf::from(target));
            }
            continue;
        }
        if let Some(rest) = switch_rest(trimmed, "/root,") {
            // 根级视图没有实现，但路径本身是有意义的：按普通目录打开，并说明开关被忽略。
            options
                .issues
                .push(LaunchIssue::Unsupported("/root,".to_string()));
            push_path(&mut options.paths, rest);
            continue;
        }
        if switch_rest(trimmed, "/idlist,").is_some() || is_switch(trimmed, "/idlist") {
            options
                .issues
                .push(LaunchIssue::Unsupported("/idlist,".to_string()));
            continue;
        }
        if trimmed.starts_with('/') || (trimmed.starts_with('-') && trimmed.len() > 1) {
            // 不能把 `-foo` / `/foo` 当目录去枚举：记一条提示，让用户知道它没生效。
            options
                .issues
                .push(LaunchIssue::UnknownSwitch(trimmed.to_string()));
            continue;
        }
        push_path(&mut options.paths, trimmed);
    }
    options
}

/// 把一个参数按「目录」收下；空串（`""`）与只有引号的情况直接跳过。
fn push_path(paths: &mut Vec<PathBuf>, text: &str) {
    let path = unquote(text.trim());
    if !path.is_empty() {
        paths.push(PathBuf::from(path));
    }
}

/// 与 `text` 是否正好等于 `switch`（忽略 ASCII 大小写）。
fn is_switch(text: &str, switch: &str) -> bool {
    text.len() == switch.len() && text.eq_ignore_ascii_case(switch)
}

/// `text` 以 `prefix` 开头（忽略 ASCII 大小写）时返回剩余部分。
///
/// 自己写而不用 `str::strip_prefix`：开关的大小写不敏感，且只能按字节切在
/// ASCII 前缀边界上，非 ASCII 路径不会被切坏。
fn switch_rest<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}

/// 去掉成对的英文双引号。shell 通常已经剥掉，程序化传参时可能留下。
fn unquote(text: &str) -> &str {
    text.strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(text)
}

/// 把地址栏里的「裸程序名 + 参数」拆开：第一个词必须是不带目录的裸名字
/// （不含 `\`、`/`、`:`），后面剩下的整段原样当参数交给 ShellExecute。
///
/// 返回 `None` 表示这不是裸程序调用（带路径 / 盘符的输入应当继续按路径处理）。
/// 支持 `"程序" 参数` 的引号写法；参数里的引号保持原样，由 Shell 解释。
pub fn split_bare_command(input: &str) -> Option<(&str, &str)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (program, rest) = match trimmed.strip_prefix('"') {
        Some(after) => {
            let end = after.find('"')?;
            (&after[..end], after[end + 1..].trim())
        }
        None => match trimmed.find(char::is_whitespace) {
            Some(index) => (&trimmed[..index], trimmed[index..].trim()),
            None => (trimmed, ""),
        },
    };
    if program.is_empty() || program.contains(['\\', '/', ':']) {
        return None;
    }
    Some((program, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn no_arguments_means_default_location() {
        assert_eq!(parse(args(&[])), LaunchOptions::default());
    }

    #[test]
    fn directories_keep_command_line_order() {
        let options = parse(args(&[r"C:\Windows", r"D:\资料"]));
        assert_eq!(
            options.paths,
            vec![PathBuf::from(r"C:\Windows"), PathBuf::from(r"D:\资料")]
        );
        assert!(!options.new_window);
        assert!(options.issues.is_empty());
    }

    #[test]
    fn new_window_flag_is_position_independent() {
        let leading = parse(args(&["--new-window", r"C:\Windows"]));
        let trailing = parse(args(&[r"C:\Windows", "--new-window"]));
        assert!(leading.new_window && trailing.new_window);
        assert_eq!(leading.paths, trailing.paths);
        assert!(parse(args(&["-n"])).new_window);
        // 资源管理器自己的写法：大小写不敏感。
        assert!(parse(args(&["/N"])).new_window);
        assert!(parse(args(&["/separate"])).new_window);
    }

    #[test]
    fn explorer_open_switch_is_accepted_as_a_noop() {
        let options = parse(args(&["/e", "/E", r"C:\Windows"]));
        assert_eq!(options.paths, vec![PathBuf::from(r"C:\Windows")]);
        assert!(options.issues.is_empty());
    }

    #[test]
    fn unknown_switches_are_reported_instead_of_treated_as_paths() {
        let options = parse(args(&["--wat", r"C:\Windows"]));
        assert_eq!(options.paths, vec![PathBuf::from(r"C:\Windows")]);
        assert!(!options.new_window);
        assert_eq!(
            options.issues,
            vec![LaunchIssue::UnknownSwitch("--wat".to_string())]
        );
        // 斜杠开关同样是开关，不能拿去做目录枚举。
        assert_eq!(
            parse(args(&["/wat"])).issues,
            vec![LaunchIssue::UnknownSwitch("/wat".to_string())]
        );
    }

    #[test]
    fn select_switch_collects_targets_in_order_and_is_case_insensitive() {
        let options = parse(args(&[
            r"/SELECT,D:\资料\a.txt",
            "/select,",
            r#""D:\资料\b.txt""#,
        ]));
        assert!(options.paths.is_empty());
        assert_eq!(
            options.select,
            vec![
                PathBuf::from(r"D:\资料\a.txt"),
                PathBuf::from(r"D:\资料\b.txt")
            ]
        );
        assert!(options.issues.is_empty());
    }

    #[test]
    fn select_without_a_path_reports_a_hint() {
        let options = parse(args(&["/select,"]));
        assert!(options.select.is_empty());
        assert_eq!(
            options.issues,
            vec![LaunchIssue::MissingArgument("/select,".to_string())]
        );
    }

    #[test]
    fn select_survives_a_space_after_the_comma() {
        // `explorer /select, "C:\x"`：cmd 拆成两个参数，第二个不当目录打开。
        let options = parse(args(&["/select,", r"C:\x\y.txt"]));
        assert!(options.paths.is_empty());
        assert_eq!(options.select, vec![PathBuf::from(r"C:\x\y.txt")]);
    }

    #[test]
    fn select_keeps_the_selection_apart_from_opened_directories() {
        let options = parse(args(&[r"D:\资料", r"/select,D:\资料\a.txt"]));
        assert_eq!(options.paths, vec![PathBuf::from(r"D:\资料")]);
        assert_eq!(options.select, vec![PathBuf::from(r"D:\资料\a.txt")]);
    }

    #[test]
    fn root_switch_is_reported_but_its_path_is_still_opened() {
        let options = parse(args(&[r"/root,C:\Windows"]));
        assert_eq!(options.paths, vec![PathBuf::from(r"C:\Windows")]);
        assert_eq!(
            options.issues,
            vec![LaunchIssue::Unsupported("/root,".to_string())]
        );
    }

    #[test]
    fn idlist_is_reported_and_never_treated_as_a_path() {
        let options = parse(args(&["/idlist,ABC123"]));
        assert!(options.paths.is_empty());
        assert!(options.select.is_empty());
        assert_eq!(
            options.issues,
            vec![LaunchIssue::Unsupported("/idlist,".to_string())]
        );
    }

    #[test]
    fn bare_program_command_splits_name_and_arguments() {
        assert_eq!(split_bare_command("cmd /k"), Some(("cmd", "/k")));
        assert_eq!(split_bare_command("  notepad  "), Some(("notepad", "")));
        assert_eq!(
            split_bare_command("notepad \"C:\\我的 文件.txt\""),
            Some(("notepad", "\"C:\\我的 文件.txt\""))
        );
        assert_eq!(split_bare_command("\"cmd\" /c dir"), Some(("cmd", "/c dir")));
        // 带路径 / 盘符的输入仍按路径处理，不能拿整段去启动程序。
        assert_eq!(split_bare_command(r"C:\Windows\notepad.exe"), None);
        assert_eq!(split_bare_command("tools/run.exe"), None);
        assert_eq!(split_bare_command(""), None);
        assert_eq!(split_bare_command("\"unterminated"), None);
    }

    #[test]
    fn request_carries_both_lists_for_forwarding() {
        let options = parse(args(&[r"D:\资料", r"/select,D:\资料\a.txt"]));
        assert_eq!(options.request(), OpenRequest {
            paths: vec![PathBuf::from(r"D:\资料")],
            select: vec![PathBuf::from(r"D:\资料\a.txt")],
        });
    }
}
