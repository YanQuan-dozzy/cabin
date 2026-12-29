//! 撤销栈与文件操作之间的翻译层：把动作折算成 `FileOp` / `UndoAction`。
//!
//! 从 `explorer::mod` 机械切出，行为不变。
use super::*;

/// 一组路径的公共父目录。同一个目录里选中的项永远满足；不满足就说明调用方给错了集合。
///
/// 撤销记录要同时支持"撤销"（删除副本 / 移回去）和"重做"（原样再做一次），
/// 所以复制也要记住源目录。
pub(super) fn common_parent(paths: &[PathBuf]) -> Option<PathBuf> {
    let parent = paths.first()?.parent()?.to_path_buf();
    paths
        .iter()
        .all(|path| path.parent() == Some(parent.as_path()))
        .then_some(parent)
}

/// 撤销要执行的操作：把 `action` 反着做一遍。
pub(super) fn inverse_op(action: &UndoAction) -> FileOp {
    match action {
        UndoAction::Rename { dir, from, to } => FileOp::Rename {
            item: EntryId::from_path(Arc::from(dir.join(to).as_path())),
            new_name: from.clone(),
        },
        UndoAction::RenameMany { dir, changes } => FileOp::RenameMany {
            dir: dir.clone(),
            changes: changes.iter().rev().map(naming::RenameChange::reversed).collect(),
        },
        UndoAction::CreateShortcuts { changes } => FileOp::ReplayShortcuts {
            changes: changes.clone(),
            redo: false,
        },
        UndoAction::Move { from, to, names } => FileOp::Move {
            items: names
                .iter()
                .map(|name| EntryId::from_path(Arc::from(to.join(name).as_path())))
                .collect(),
            dest: EntryId::from_path(Arc::from(from.as_path())),
            // 撤销 / 重做都按原样子执行：冲突时 Shell 静默覆盖，不再弹框打断撤销链。
            rename_on_collision: false,
        },
        // 撤销复制 = 删掉副本；进回收站，误删还能找回。
        UndoAction::Copy { to, names, .. } => FileOp::Delete {
            items: names
                .iter()
                .map(|name| EntryId::from_path(Arc::from(to.join(name).as_path())))
                .collect(),
            permanent: false,
        },
        // 撤销删除 = 从回收站按原路径找回（原路径就是记录下来的路径）。
        UndoAction::Delete { items } => FileOp::RestoreDeleted {
            items: items
                .iter()
                .map(|path| EntryId::from_path(Arc::from(path.as_path())))
                .collect(),
        },
        // 撤销新建 = 把刚建的目录移进回收站（里面的内容一起，误删还能找回）。
        UndoAction::CreateFolder { parent, name } => FileOp::Delete {
            items: vec![EntryId::from_path(Arc::from(parent.join(name).as_path()))],
            permanent: false,
        },
        UndoAction::Attributes { changes } => FileOp::SetAttributes {
            changes: changes.clone(),
            redo: false,
        },
        // 复合动作（移回项目 + 删空目录）单个 `FileOp` 表达不了，`run_undo` 会提前分流。
        UndoAction::MoveIntoNewFolder { .. } => {
            unreachable!("MoveIntoNewFolder 由 run_undo 的复合流程处理")
        }
    }
}

/// 重做要执行的操作：把 `action` 原样再做一遍。
pub(super) fn forward_op(action: &UndoAction) -> FileOp {
    match action {
        UndoAction::Rename { dir, from, to } => FileOp::Rename {
            item: EntryId::from_path(Arc::from(dir.join(from).as_path())),
            new_name: to.clone(),
        },
        UndoAction::RenameMany { dir, changes } => FileOp::RenameMany {
            dir: dir.clone(),
            changes: changes.clone(),
        },
        UndoAction::CreateShortcuts { changes } => FileOp::ReplayShortcuts {
            changes: changes.clone(),
            redo: true,
        },
        UndoAction::Move { from, to, names } => FileOp::Move {
            items: names
                .iter()
                .map(|name| EntryId::from_path(Arc::from(from.join(name).as_path())))
                .collect(),
            dest: EntryId::from_path(Arc::from(to.as_path())),
            rename_on_collision: false,
        },
        UndoAction::Copy { from, to, names } => FileOp::Copy {
            items: names
                .iter()
                .map(|name| EntryId::from_path(Arc::from(from.join(name).as_path())))
                .collect(),
            dest: EntryId::from_path(Arc::from(to.as_path())),
            rename_on_collision: false,
        },
        // 重做删除：撤销已经把项放回原路径，这里再删一次（仍进回收站，可再撤销）。
        UndoAction::Delete { items } => FileOp::Delete {
            items: items
                .iter()
                .map(|path| EntryId::from_path(Arc::from(path.as_path())))
                .collect(),
            permanent: false,
        },
        // 重做新建：撤销已把它移走，这里在原目录再建一个同名空目录。
        UndoAction::CreateFolder { parent, name } => FileOp::NewFolder {
            parent: EntryId::from_path(Arc::from(parent.as_path())),
            name: name.clone(),
        },
        UndoAction::Attributes { changes } => FileOp::SetAttributes {
            changes: changes.clone(),
            redo: true,
        },
        // 同 `inverse_op`：由 `redo_last` 的复合流程处理。
        UndoAction::MoveIntoNewFolder { .. } => {
            unreachable!("MoveIntoNewFolder 由 redo_last 的复合流程处理")
        }
    }
}

/// 重命名的撤销记录；只有本地路径可靠——虚拟位置改名后拿不到新的 `EntryId`。
pub(super) fn local_rename_undo(item: &EntryId, from: &str, to: &str) -> Option<UndoAction> {
    let dir = item.as_path()?.parent()?.to_path_buf();
    Some(UndoAction::Rename {
        dir,
        from: from.to_string(),
        to: to.to_string(),
    })
}

/// 启动 / 外部请求里的一个目标：打开 `dir`，并选中 `files` 里落在该目录的项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::explorer) struct LaunchTarget {
    pub dir: PathBuf,
    /// 要选中的文件（完整路径）。拖目录进来时为空。
    pub files: Vec<PathBuf>,
}

/// 把命令行 / 单实例转发过来的请求排成"打开哪些目录、各自选什么"。
///
/// 原生行为：传目录就直接打开；传文件就打开所在目录并选中它；`/select,<路径>`
/// 无论目标是文件还是目录，都打开它的**父目录**并选中它。
/// 不存在的路径直接丢掉，不让启动落到错误页。同一个目录出现多次只保留一份
/// （多个文件同目录时合成一个目标）。
pub(in crate::explorer) fn launch_plan(
    request: &cabin_core::cli::OpenRequest,
) -> Vec<LaunchTarget> {
    let mut targets: Vec<LaunchTarget> = Vec::new();
    for path in &request.paths {
        if path.is_dir() {
            if !targets.iter().any(|target| same_path(&target.dir, path)) {
                targets.push(LaunchTarget {
                    dir: path.clone(),
                    files: Vec::new(),
                });
            }
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let Some(parent) = path.parent() else {
            continue;
        };
        select_in(&mut targets, parent, path);
    }
    // `/select,` 的目标即使是目录也按"父目录 + 选中"处理：原生不会替用户进入它。
    for path in &request.select {
        let Some(parent) = path.parent() else {
            continue;
        };
        if path.is_dir() || path.is_file() {
            select_in(&mut targets, parent, path);
        }
    }
    targets
}

/// 把 `file` 记到 `parent` 对应的目标上；没有这个目标就新建一个。
fn select_in(targets: &mut Vec<LaunchTarget>, parent: &Path, file: &Path) {
    match targets
        .iter_mut()
        .find(|target| same_path(&target.dir, parent))
    {
        Some(target) => target.files.push(file.to_path_buf()),
        None => targets.push(LaunchTarget {
            dir: parent.to_path_buf(),
            files: vec![file.to_path_buf()],
        }),
    }
}

/// 命令行一次给出多个目标时怎么分：有标签条就全塞进当前窗口的各标签；没有标签条
/// 时当前窗口打开**第一个**，其余各开一个窗口（与原生资源管理器一致）。
///
/// 返回 `(当前窗口的目标, 需要另开窗口的目标)`。
pub(in crate::explorer) fn launch_window_targets(
    plan: &[LaunchTarget],
    tabs_visible: bool,
) -> (&[LaunchTarget], &[LaunchTarget]) {
    if tabs_visible || plan.len() <= 1 {
        (plan, &[])
    } else {
        (&plan[..1], &plan[1..])
    }
}

/// 把另开窗口的目标拼成一次独立的启动请求（窗口里照样带上待选文件）。
pub(in crate::explorer) fn launch_target_request(target: &LaunchTarget) -> cabin_core::cli::OpenRequest {
    cabin_core::cli::OpenRequest {
        paths: vec![target.dir.clone()],
        select: target.files.clone(),
    }
}

/// 命令行里的提示拼成一句状态栏文案。
pub(in crate::explorer) fn launch_issues_notice(
    issues: &[cabin_core::cli::LaunchIssue],
) -> Option<String> {
    use cabin_core::cli::LaunchIssue;
    if issues.is_empty() {
        return None;
    }
    let text = issues
        .iter()
        .map(|issue| match issue {
            LaunchIssue::UnknownSwitch(name) => {
                tr_args("命令行开关「{name}」无法识别，已忽略", &[("name", name)])
            }
            LaunchIssue::MissingArgument(name) => {
                tr_args("命令行开关「{name}」缺少路径，已忽略", &[("name", name)])
            }
            LaunchIssue::Unsupported(name) => tr_args(
                "命令行开关「{name}」暂不支持，已按普通参数处理",
                &[("name", name)],
            ),
        })
        .collect::<Vec<_>>()
        .join("；");
    Some(text)
}

/// 在已加载的目录项里找出这些文件的条目下标（按路径忽略大小写）。
///
/// 返回的顺序与 `files` 一致，找不到的跳过——加载期间文件可能已经被改名 / 删除。
pub(in crate::explorer) fn reveal_indices(entries: &[Arc<Entry>], files: &[PathBuf]) -> Vec<usize> {
    let mut indices = Vec::with_capacity(files.len());
    for file in files {
        let Some(index) = entries.iter().position(|entry| {
            entry
                .id
                .as_path()
                .is_some_and(|path| same_path(path, file))
        }) else {
            continue;
        };
        if !indices.contains(&index) {
            indices.push(index);
        }
    }
    indices
}

/// 删除到回收站的撤销记录。
///
/// 只对本地路径成立：虚拟位置（回收站自身、MTP、压缩包）删除后没有可回填的原路径，
/// 记一条只会让 `Ctrl+Z` 空跑并弹错。
pub(super) fn delete_undo(items: &[EntryId]) -> Option<UndoAction> {
    let paths: Vec<PathBuf> = items
        .iter()
        .filter_map(|item| item.as_path().map(Path::to_path_buf))
        .collect();
    if paths.len() != items.len() || paths.is_empty() {
        return None;
    }
    // 只有本地磁盘卷才有 `$Recycle.Bin`：网络共享 / 挂载点的删除在 Shell 那边可能直接
    // 永久删除，记一条"能还原"的撤销会让 Ctrl+Z 空跑并报错。
    if !paths.iter().all(|path| is_disk_path(path)) {
        return None;
    }
    Some(UndoAction::Delete { items: paths })
}

/// 路径是否落在本地磁盘卷上（`C:` 这类盘符根）。
fn is_disk_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_))
    )
}

/// 撤销 / 重做前检查会被 Shell 静默覆盖的目标项。
///
/// 为什么必须挡：`IFileOperation` 带 `FOF_NOCONFIRMATION` 且没有 `FOF_RENAMEONCOLLISION`
/// 时默认**覆盖**——撤销删除会冲掉用户新建的同名文件，撤销移动会把文件移回时压在
/// 原目录里新的同名项目上，重做移动 / 复制也会压在目标目录里的同名项目上。
/// 有冲突时由 UI 弹「替换 / 跳过」确认框（`DialogKind::RestoreConflict`），
/// 这里只负责把冲突项找出来。
///
/// `redo` 为真表示这次是重做（把动作原样再做一遍），冲突落在目标目录（`to`）；
/// 撤销时相反：删除看原路径，移动看 `from`——文件要移回的就是那里。
pub(super) fn replay_conflicts(action: &UndoAction, redo: bool) -> Vec<PathBuf> {
    match (action, redo) {
        (UndoAction::Delete { items }, false) => {
            items.iter().filter(|path| path.exists()).cloned().collect()
        }
        (UndoAction::Move { from, names, .. }, false) => occupied_in(from, names),
        (UndoAction::Move { to, names, .. } | UndoAction::Copy { to, names, .. }, true) => {
            occupied_in(to, names)
        }
        _ => Vec::new(),
    }
}

/// `dir` 下这些名字里已经被占用的完整路径。
fn occupied_in(dir: &Path, names: &[String]) -> Vec<PathBuf> {
    names
        .iter()
        .map(|name| dir.join(name))
        .filter(|path| path.exists())
        .collect()
}

/// 一条动作涉及多少项：冲突框里的「总数」，决定「跳过」之后还剩几项。
pub(super) fn replay_count(action: &UndoAction) -> usize {
    match action {
        UndoAction::Delete { items } => items.len(),
        UndoAction::Move { names, .. } | UndoAction::Copy { names, .. } => names.len(),
        _ => 0,
    }
}

/// 撤销复制 / 移动时要删掉的名字：默认就是源名，但「保留两者」会让 Shell 改名
/// （`报告.docx` → `报告 (2).docx`），照原名写的撤销记录会去删一个不存在的项。
///
/// 做法是操作前后各枚举一次目标目录，用差集认出真正新建的项，再按源名对回去。
/// 对不上就返回 `None`——认不准宁可不记撤销，也不能记一条会删错项的记录。
pub(super) fn resolve_collision_names(
    before: &[String],
    after: &[String],
    sources: &[String],
) -> Option<Vec<String>> {
    // 差集里的东西才是这次操作新建的；同名的老项不会被误认成副本。
    let mut fresh: Vec<&String> = after
        .iter()
        .filter(|name| !before.iter().any(|old| old.eq_ignore_ascii_case(name)))
        .collect();
    let mut names = Vec::with_capacity(sources.len());
    for source in sources {
        // 原名优先（没有冲突的项），否则找 `名字 (n).ext`。
        let found = fresh
            .iter()
            .position(|name| name.eq_ignore_ascii_case(source))
            .or_else(|| {
                fresh
                    .iter()
                    .position(|name| is_collision_variant(source, name))
            })?;
        names.push(fresh.remove(found).clone());
    }
    Some(names)
}

/// `candidate` 是不是 `source` 被 Shell 改名后的样子（`名字 (2).ext`）。
pub(super) fn is_collision_variant(source: &str, candidate: &str) -> bool {
    let (stem, ext) = split_name(source);
    if stem.is_empty() {
        return false;
    }
    // 大小写不敏感：Shell 在 FAT / 网络盘上可能改动大小写。
    let lowered = candidate.to_lowercase();
    let stem = stem.to_lowercase();
    let ext = ext.to_lowercase();
    let Some(rest) = lowered.strip_prefix(&stem) else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(&ext) else {
        return false;
    };
    let rest = rest.trim();
    rest.len() > 2
        && rest.starts_with('(')
        && rest.ends_with(')')
        && rest[1..rest.len() - 1].chars().all(|c| c.is_ascii_digit())
}

/// 原生 `Ctrl+Shift+Enter` 只对能直接执行的程序和快捷方式生效。
///
/// 与「应用程序工具」同一份可执行类型表（含 `.ps1` / `.vbs` / `.js` 等脚本），另加
/// `.lnk` 快捷方式；给一个 `.txt` 提权在原生里也没有入口：`runas` 只会得到一句错误，
/// 不如在状态栏说清楚。
pub(super) fn is_admin_runnable(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if cabin_core::folder_kind::is_application_name(name) {
        return true;
    }
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty() && extension.eq_ignore_ascii_case("lnk")
    })
}

/// 拆成（主干，扩展名，含点）。没有扩展名时后半段为空。
pub(super) fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name, ""),
    }
}

/// 把复制 / 移动动作里的名字换成实际落盘的名字。
pub(super) fn with_names(action: &UndoAction, names: Vec<String>) -> UndoAction {
    match action {
        UndoAction::Copy { from, to, .. } => UndoAction::Copy {
            from: from.clone(),
            to: to.clone(),
            names,
        },
        UndoAction::Move { from, to, .. } => UndoAction::Move {
            from: from.clone(),
            to: to.clone(),
            names,
        },
        other => other.clone(),
    }
}

/// 动作里记录的目标名字（撤销记录里那批）。
pub(super) fn undo_names(action: &UndoAction) -> Vec<String> {
    match action {
        UndoAction::Copy { names, .. } | UndoAction::Move { names, .. } => names.clone(),
        _ => Vec::new(),
    }
}

/// 目标目录当前的文件名。枚举失败返回 `None`——此时不能做差集，
/// 否则会把原本就在目录里的同名项当成新副本记进撤销记录。
pub(super) fn folder_names(host: &ShellHost, dir: &EntryId) -> Option<Vec<String>> {
    host.enum_folder(dir, &CancelToken::new())
        .ok()
        .map(|entries| entries.iter().map(|entry| entry.name().to_string()).collect())
}

/// 操作完成后修正撤销记录里的名字；认不准就返回 `None`（宁可不记）。
pub(super) fn reconcile_undo(
    host: &ShellHost,
    dest: &EntryId,
    before: &[String],
    undo: Option<UndoAction>,
) -> Option<UndoAction> {
    let action = undo?;
    let after = folder_names(host, dest)?;
    let sources = undo_names(&action);
    let names = resolve_collision_names(before, &after, &sources)?;
    Some(with_names(&action, names))
}

/// 撤销 / 重做时选了「跳过」：把冲突项从动作里摘掉，只处理剩下的。
///
/// 返回值同时用于执行与另一侧的历史记录——沿用原动作会去碰那些**从未被处理**的路径
/// （那里放的是用户自己的同名文件）。
pub(super) fn without_conflicts(action: &UndoAction, conflicts: &[PathBuf]) -> UndoAction {
    match action {
        UndoAction::Delete { items } => UndoAction::Delete {
            items: items
                .iter()
                .filter(|path| !conflicts.contains(path))
                .cloned()
                .collect(),
        },
        UndoAction::Move { from, to, names } => UndoAction::Move {
            from: from.clone(),
            to: to.clone(),
            names: kept_names(from, to, names, conflicts),
        },
        UndoAction::Copy { from, to, names } => UndoAction::Copy {
            from: from.clone(),
            to: to.clone(),
            names: kept_names(from, to, names, conflicts),
        },
        other => other.clone(),
    }
}

/// 名字两端都对一遍：撤销查 `from`，重做查 `to`，同一个动作只可能在一端有冲突。
fn kept_names(from: &Path, to: &Path, names: &[String], conflicts: &[PathBuf]) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            !conflicts.iter().any(|path| {
                same_path(path, &from.join(name.as_str())) || same_path(path, &to.join(name.as_str()))
            })
        })
        .cloned()
        .collect()
}

/// 粘贴操作的撤销记录。虚拟位置或拿不到文件名时返回 `None`——宁可不记，
/// 也不能记一条撤错项的记录。
pub(super) fn paste_undo(content: &ClipboardContent, dest: &EntryId) -> Option<UndoAction> {
    let dest_path = dest.as_path()?.to_path_buf();
    let sources: Vec<PathBuf> = content
        .items
        .iter()
        .filter_map(|id| id.as_path().map(Path::to_path_buf))
        .collect();
    if sources.len() != content.items.len() {
        return None;
    }
    let names: Vec<String> = sources
        .iter()
        .filter_map(|path| path.file_name()?.to_str().map(ToOwned::to_owned))
        .collect();
    if names.len() != sources.len() {
        return None;
    }
    match content.mode {
        ClipMode::Cut => {
            let from = common_parent(&sources)?;
            Some(UndoAction::Move {
                from,
                to: dest_path,
                names,
            })
        }
        ClipMode::Copy => Some(UndoAction::Copy {
            from: common_parent(&sources)?,
            to: dest_path,
            names,
        }),
    }
}

/// 「移动到 / 复制到」的撤销记录。移动仍要求所有源在同一目录（与粘贴一致）。
pub(super) fn transfer_undo(mode: ClipMode, sources: &[EntryId], dest: &EntryId) -> Option<UndoAction> {
    let to = dest.as_path()?.to_path_buf();
    let paths: Vec<PathBuf> = sources
        .iter()
        .filter_map(|id| id.as_path().map(Path::to_path_buf))
        .collect();
    if paths.len() != sources.len() {
        return None;
    }
    let names: Vec<String> = paths
        .iter()
        .filter_map(|path| path.file_name()?.to_str().map(ToOwned::to_owned))
        .collect();
    if names.len() != paths.len() {
        return None;
    }
    match mode {
        ClipMode::Copy => Some(UndoAction::Copy {
            from: common_parent(&paths)?,
            to,
            names,
        }),
        ClipMode::Cut => {
            let from = common_parent(&paths)?;
            Some(UndoAction::Move { from, to, names })
        }
    }
}

// —— 同名冲突预检 ——

/// 源项里哪些与目标目录中已有项同名（Windows 语义：忽略大小写）。
///
/// 本地目标无法检查时返回错误，因为随后的 Shell 操作可能提权并覆盖同名项。
pub(super) fn transfer_conflicts(
    items: &[EntryId],
    dest: &EntryId,
) -> std::io::Result<Vec<String>> {
    if cabin_shell_win::use_shell_conflict_dialog(items, dest) {
        // Shell 提供程序可能使用不同的显示名和实际落地名。此时由系统确认冲突。
        return Ok(Vec::new());
    }
    let Some(dir) = dest.as_path() else {
        return Ok(Vec::new());
    };
    let source_names: Vec<&str> = items
        .iter()
        // 源就在目标目录里（剪切后在原地粘贴）：Shell 是空操作，不该弹覆盖框。
        .filter(|item| !is_inside(item, dest))
        .filter_map(|item| item.as_path())
        .filter_map(|path| path.file_name())
        .filter_map(|name| name.to_str())
        .collect();
    if source_names.is_empty() {
        return Ok(Vec::new());
    }
    // 逐个探测比枚举大目录便宜；不跟随符号链接，失效的链接也会占名。
    let mut conflicts = Vec::new();
    for name in source_names {
        match dir.join(name).symlink_metadata() {
            Ok(_) => conflicts.push(name.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(conflicts)
}

/// 源项是否在冲突名单里（按文件名，忽略大小写）。
pub(super) fn item_conflicts(item: &EntryId, conflicts: &[String]) -> bool {
    let Some(name) = item
        .as_path()
        .and_then(|path| path.file_name())
        .and_then(|name| name.to_str())
    else {
        return false;
    };
    conflicts
        .iter()
        .any(|conflict| conflict.to_lowercase() == name.to_lowercase())
}

/// 原目录复制没有可替换的目标。强制保留副本，并让撤销按实际新增的文件名记账。
pub(super) fn preserve_copy_source(mode: ClipMode, items: &[EntryId], dest: &EntryId) -> bool {
    mode == ClipMode::Copy && items.iter().any(|item| is_inside(item, dest))
}

/// 源项是否直接位于 `dest` 下。
pub(super) fn is_inside(item: &EntryId, dest: &EntryId) -> bool {
    match (item.as_path().and_then(Path::parent), dest.as_path()) {
        (Some(parent), Some(dest)) => {
            cabin_core::folder_view::file_path_key(parent) == cabin_core::folder_view::file_path_key(dest)
        }
        _ => false,
    }
}


// —— 小部件 ——
