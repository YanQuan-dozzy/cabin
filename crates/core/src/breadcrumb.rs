//! 地址栏：路径 ↔ 面包屑。
//!
//! Explorer 的地址栏是「面包屑 + 可编辑输入框」两态。面包屑的切分必须按**路径分量**来做，
//! 不能按 `\\` 字符切——UNC 前缀、盘符根、长路径 `\\?\` 三种写法的分量规则都不一样。
//!
//! 这里只产出「每段显示什么、点了去哪儿」，不碰 Shell：虚拟位置（`shell:RecycleBinFolder`）
//! 没有文件系统路径，面包屑由调用方回退成单段显示。

use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    /// 显示文案。盘根写成「本地磁盘 (C:)」，与窗口标题保持一致。
    pub label: String,
    /// 点击后导航到的位置。
    pub path: PathBuf,
}

/// 把一个本地路径拆成面包屑。根永远在第一段。
pub fn breadcrumbs(path: &Path) -> Vec<Crumb> {
    if let Some(crumbs) = wsl_breadcrumbs(path) {
        return crumbs;
    }
    let mut crumbs: Vec<Crumb> = Vec::new();
    let mut current = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                // `C:` / `\\server\share` 都会进这里。盘符要带反斜杠才是根目录。
                current.push(prefix.as_os_str());
            }
            Component::RootDir => {
                current.push(Component::RootDir.as_os_str());
                let label = match crumbs.last() {
                    None => root_label(&current),
                    Some(_) => root_label(&current),
                };
                crumbs.push(Crumb {
                    label,
                    path: current.clone(),
                });
            }
            Component::Normal(segment) => {
                current.push(segment);
                crumbs.push(Crumb {
                    label: segment.to_string_lossy().into_owned(),
                    path: current.clone(),
                });
            }
            Component::CurDir => {}
            Component::ParentDir => {
                current.push("..");
            }
        }
    }

    // 盘符是 `C:` 形式（没有 RootDir 的裸驱动器相对路径）时，补一个「C:」段，
    // 否则面包屑会少一段、点不回去。
    if crumbs.is_empty() {
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            let raw = prefix.as_os_str().to_string_lossy().into_owned();
            crumbs.push(Crumb {
                label: raw.clone(),
                path: PathBuf::from(raw),
            });
        }
    }
    crumbs
}

/// WSL 命名空间的 UNC 服务器名：`wsl.localhost`（2004 之后）与 `wsl$`（老系统 / 别名）。
fn is_wsl_server(segment: &str) -> bool {
    segment.eq_ignore_ascii_case("wsl.localhost") || segment.eq_ignore_ascii_case("wsl$")
}

/// 把 WSL 的 UNC 路径拆成（服务器原文, 发行版, 更深层子段）；不是 WSL 路径返回 `None`。
///
/// 为什么按文本切而不是 `Path::components`：`\\wsl.localhost\Ubuntu` 对 `Path` 来说是
/// 「服务器 + 共享」的 UNC 根，切不出「Linux › Ubuntu」两段（实测 `parent()` 都是 `None`）。
fn wsl_parts(path: &Path) -> Option<(String, Option<String>, Vec<String>)> {
    let text = path.to_string_lossy();
    let rest = text
        .strip_prefix(r"\\")
        .or_else(|| text.strip_prefix("//"))?;
    let mut parts = rest.split(['\\', '/']).filter(|part| !part.is_empty());
    let server = parts.next()?;
    if !is_wsl_server(server) {
        return None;
    }
    let distro = parts.next().map(str::to_string);
    Some((
        server.to_string(),
        distro,
        parts.map(str::to_string).collect(),
    ))
}

/// 路径是否在 WSL 命名空间下（`\\wsl.localhost` / `\\wsl$` 及其子路径）。
pub fn is_wsl_path(path: &Path) -> bool {
    wsl_parts(path).is_some()
}

/// 路径是否就是 WSL 命名空间根（「Linux」节点本身，而非某个发行版）。
pub fn is_wsl_root(path: &Path) -> bool {
    wsl_parts(path).is_some_and(|(_, distro, _)| distro.is_none())
}

/// 去掉 Shell 在发行版名后附加的 WSL 服务器名，保留名称本身的括号。
pub fn wsl_distro_label(name: &str) -> &str {
    let text = name.trim_end();
    let suffix = text.strip_suffix(')').and_then(|s| s.rsplit_once('('))
        .or_else(|| text.strip_suffix('）').and_then(|s| s.rsplit_once('（')));
    match suffix {
        Some((label, host)) if !label.trim().is_empty() && is_wsl_root(Path::new(host.trim())) => {
            label.trim_end()
        }
        _ => name,
    }
}

/// WSL 路径所属的命名空间根（`\\wsl.localhost` 或 `\\wsl$`，沿用输入里的服务器写法）。
pub fn wsl_root(path: &Path) -> Option<PathBuf> {
    wsl_parts(path).map(|(server, _, _)| PathBuf::from(format!(r"\\{server}")))
}

/// WSL 路径在资源管理器里显示成 `Linux › 发行版 › …`，不是 `\\wsl.localhost\发行版`。
///
/// 根段显示「Linux」是 Shell 命名空间的显示名（与导航窗格节点同名），点击回到发行版列表：
/// 那是个 Shell 位置而不是文件系统目录，所以根的目标不带发行版。
fn wsl_breadcrumbs(path: &Path) -> Option<Vec<Crumb>> {
    let (server, distro, rest) = wsl_parts(path)?;
    let mut crumbs = vec![Crumb {
        label: crate::i18n::tr("Linux").to_string(),
        path: PathBuf::from(format!(r"\\{server}")),
    }];
    let Some(distro) = distro else {
        return Some(crumbs);
    };
    let mut current = PathBuf::from(format!(r"\\{server}\{distro}"));
    crumbs.push(Crumb {
        label: distro,
        path: current.clone(),
    });
    for segment in rest {
        current.push(&segment);
        crumbs.push(Crumb {
            label: segment,
            path: current.clone(),
        });
    }
    Some(crumbs)
}

fn root_label(root: &Path) -> String {
    let text = root.to_string_lossy();
    if text.starts_with("\\\\") {
        // UNC 根：`\\server\share` 已经是完整的一段，不再重复显示
        return text.trim_end_matches('\\').to_string();
    }
    // `C:\` → `本地磁盘 (C:)`
    let drive = text.trim_end_matches('\\');
    if drive.len() == 2 && drive.ends_with(':') {
        format!("本地磁盘 ({drive})")
    } else {
        drive.to_string()
    }
}

/// 地址栏输入 → 目标路径。
///
/// 只处理「看起来是本地路径」的输入：去引号（资源管理器复制出来的路径带引号）、
/// 展开 `%VAR%`、把 `/` 归一成 `\`。`shell:` / `ftp:` 这类交给 Shell 解析，
/// 返回 `None` 让上层去问 `ShellPort::resolve`。
pub fn parse_input(input: &str) -> Option<PathBuf> {
    let text = input.trim();
    let text = text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or(text)
        .trim();
    if text.is_empty() {
        return None;
    }
    // 有 scheme 的（shell:、ftp:、http:…）不是本地路径
    if let Some(colon) = text.find(':') {
        let head = &text[..colon];
        if head.len() > 1 && head.chars().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
    }
    // 只认首段完整的 ~，保留 ~name、~$临时文件和路径中间的波浪号。
    if let Some(rest) = text.strip_prefix('~').filter(|rest| rest.is_empty() || rest.starts_with(['\\', '/'])) {
        if let Some(mut home) = std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()) {
            // 拼接后缀，避免 PathBuf::push 把以反斜杠开头的后缀当作盘根。
            home.push(expand_env(rest).replace('/', "\\"));
            return Some(PathBuf::from(home));
        }
    }
    Some(PathBuf::from(expand_env(text).replace('/', "\\")))
}

fn expand_env(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let name = &after[..end];
                match std::env::var_os(name) {
                    Some(value) => out.push_str(&value.to_string_lossy()),
                    // 未定义的变量原样保留：用户可能真有个名字带 % 的文件夹
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    // `~` 展开读 `USERPROFILE`，路径分段也按 Windows 反斜杠语义，Linux CI 上不成立。
    #[cfg(windows)]
    #[test]
    fn tilde_expands_only_as_the_first_complete_segment() {
        let home = PathBuf::from(std::env::var_os("USERPROFILE").expect("用户目录"));
        assert_eq!(parse_input("~"), Some(home.clone()));
        assert_eq!(parse_input(r#""~/AppData""#), Some(home.join("AppData")));
        assert_eq!(parse_input(r"~\资料"), Some(home.join("资料")));
        for name in ["~user", "~$draft", r"sub\~\docs"] {
            assert_eq!(parse_input(name), Some(PathBuf::from(name)));
        }
    }

    // 盘符 / UNC / WSL 的拆分依赖 `std::path` 的 Windows 语义，Linux 上 `\` 只是普通字符。
    #[cfg(windows)]
    #[test]
    fn drive_path_splits_into_root_then_segments() {
        let crumbs = breadcrumbs(Path::new(r"C:\Users\user\Documents"));
        let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_str()).collect();
        assert_eq!(labels, ["本地磁盘 (C:)", "Users", "user", "Documents"]);
        assert_eq!(crumbs[0].path, PathBuf::from(r"C:\"));
        assert_eq!(crumbs[3].path, PathBuf::from(r"C:\Users\user\Documents"));
    }

    #[cfg(windows)]
    #[test]
    fn trailing_separator_does_not_add_empty_crumb() {
        let crumbs = breadcrumbs(Path::new(r"C:\Windows\"));
        assert_eq!(crumbs.len(), 2);
        assert_eq!(crumbs[1].label, "Windows");
    }

    #[cfg(windows)]
    #[test]
    fn unc_path_keeps_share_in_root_crumb() {
        let crumbs = breadcrumbs(Path::new(r"\\server\share\dir"));
        assert_eq!(crumbs.len(), 2);
        assert_eq!(crumbs[0].label, r"\\server\share");
        assert_eq!(crumbs[1].label, "dir");
    }

    #[cfg(windows)]
    #[test]
    fn root_only_path_has_single_crumb() {
        let crumbs = breadcrumbs(Path::new(r"C:\"));
        assert_eq!(crumbs.len(), 1);
        assert_eq!(crumbs[0].label, "本地磁盘 (C:)");
    }

    #[test]
    fn wsl_distro_labels_only_drop_a_trailing_wsl_host() {
        assert_eq!(wsl_distro_label(r"Ubuntu (\\wsl.localhost)"), "Ubuntu");
        assert_eq!(wsl_distro_label(r"Debian (Dev) (\\WSL$)"), "Debian (Dev)");
        assert_eq!(wsl_distro_label(r"Ubuntu（\\WSL.LOCALHOST）"), "Ubuntu");
        for name in ["Ubuntu-24.04", "Debian (Dev)", r"test (\\wsl.localhost2)", r"test (\\server)"] {
            assert_eq!(wsl_distro_label(name), name);
        }
    }

    #[cfg(windows)]
    #[test]
    fn wsl_paths_start_with_the_linux_node() {
        // 与原生一致：`\\wsl.localhost\Ubuntu` 显示成「Linux › Ubuntu」，根段点回去的
        // 是发行版列表（`\\wsl.localhost`），不是某个目录。
        let crumbs = breadcrumbs(Path::new(r"\\wsl.localhost\Ubuntu"));
        let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_str()).collect();
        assert_eq!(labels, ["Linux", "Ubuntu"]);
        assert_eq!(crumbs[0].path, PathBuf::from(r"\\wsl.localhost"));
        assert_eq!(crumbs[1].path, PathBuf::from(r"\\wsl.localhost\Ubuntu"));

        let crumbs = breadcrumbs(Path::new(r"\\wsl.localhost\Ubuntu\etc\hosts"));
        let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_str()).collect();
        assert_eq!(labels, ["Linux", "Ubuntu", "etc", "hosts"]);
        assert_eq!(
            crumbs[3].path,
            PathBuf::from(r"\\wsl.localhost\Ubuntu\etc\hosts")
        );
    }

    #[test]
    fn wsl_root_is_linux_under_both_names() {
        for path in [r"\\wsl.localhost", r"\\wsl.localhost\", r"\\wsl$", r"\\WSL$\"] {
            let crumbs = breadcrumbs(Path::new(path));
            assert_eq!(crumbs.len(), 1, "{path} 只应有一段");
            assert_eq!(crumbs[0].label, "Linux");
            assert!(is_wsl_root(Path::new(path)));
            assert!(is_wsl_path(Path::new(path)));
        }
        let crumbs = breadcrumbs(Path::new(r"\\wsl$\Ubuntu\home"));
        let labels: Vec<&str> = crumbs.iter().map(|crumb| crumb.label.as_str()).collect();
        assert_eq!(labels, ["Linux", "Ubuntu", "home"]);
        assert_eq!(crumbs[0].path, PathBuf::from(r"\\wsl$"));
        assert_eq!(crumbs[1].path, PathBuf::from(r"\\wsl$\Ubuntu"));
        assert!(!is_wsl_root(Path::new(r"\\wsl$\Ubuntu")));
        assert_eq!(
            wsl_root(Path::new(r"\\wsl$\Ubuntu\home")),
            Some(PathBuf::from(r"\\wsl$"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn wsl_detection_ignores_lookalike_hosts() {
        for path in [r"\\wsl.localhost2\Ubuntu", r"\\server\wsl$", r"C:\wsl.localhost\x"] {
            assert!(!is_wsl_path(Path::new(path)), "{path} 不是 WSL 路径");
        }
        // 普通 UNC 的分段规则不跟着变。
        let crumbs = breadcrumbs(Path::new(r"\\wsl.localhost2\share\dir"));
        assert_eq!(crumbs[0].label, r"\\wsl.localhost2\share");
    }

    #[test]
    fn parse_input_strips_quotes_and_normalizes_slashes() {
        assert_eq!(
            parse_input(r#"  "C:/Users/user"  "#),
            Some(PathBuf::from(r"C:\Users\user"))
        );
        assert_eq!(parse_input("   "), None);
        assert_eq!(parse_input("shell:RecycleBinFolder"), None);
        assert_eq!(parse_input("https://example.com"), None);
    }

    #[test]
    fn parse_input_expands_environment_variables() {
        let profile = std::env::var_os("USERPROFILE");
        if let Some(profile) = profile {
            let parsed = parse_input("%USERPROFILE%\\Desktop").unwrap();
            assert!(parsed.starts_with(PathBuf::from(profile)));
        }
        // 未定义变量保持原样，不乱删
        assert_eq!(
            parse_input("%CABIN_NOT_DEFINED_9f3a%\\x"),
            Some(PathBuf::from("%CABIN_NOT_DEFINED_9f3a%\\x"))
        );
    }
}
