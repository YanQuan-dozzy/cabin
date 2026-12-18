use super::*;

/// 自己那部分的编号 → 选择。视图 / 排序 / 分组是按区间编的，逐个算回去。
///
/// 视图编号是在 `available_for(family)` 的结果里按下标发的，回查也必须用同一个 family
/// （Win11 少「内容」一项，按 Win10 的表去查会错位）。
pub(crate) fn own_choice(
    command: u32,
    family: cabin_core::view_mode::ThemeFamily,
    in_recycle_bin: bool,
) -> BackgroundMenuChoice {
    let view_modes = ViewMode::available_for(family);
    if (OWN_VIEW_FIRST..OWN_SORT_FIRST).contains(&command) {
        let index = (command - OWN_VIEW_FIRST) as usize;
        // 按当前观感的档位表回查；26300 起两族都是 8 档，索引上限与 Win10 一致。
        if let Some(mode) = view_modes.get(index).copied() {
            return BackgroundMenuChoice::View(mode);
        }
    }
    use cabin_core::sort::SortKey;
    let kind = background_kind(in_recycle_bin);
    for (first, keys, grouping) in [
        (OWN_SORT_FIRST, SortKey::menu_keys(kind), false),
        (OWN_GROUP_FIRST, SortKey::group_keys(kind), true),
        (OWN_SORT_MORE, SortKey::more_keys(kind, false), false),
        (OWN_GROUP_MORE, SortKey::more_keys(kind, true), true),
    ] {
        if let Some(key) = command.checked_sub(first).and_then(|index| keys.get(index as usize)) {
            return if grouping { BackgroundMenuChoice::Group(Some(*key)) } else { BackgroundMenuChoice::Sort(*key) };
        }
    }
    BackgroundMenuChoice::Cancelled
}

/// 让 Shell 执行某个命令（背景菜单里除「属性」以外的项）。
pub(crate) fn invoke(menu: &IContextMenu, owner: HWND, idcmd: usize, point: POINT) -> PortResult<()> {
    let mut invoke = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        // 不带这个标志时 `ptInvoke` 会被接收方忽略：依赖右键坐标的扩展项（「在此处打开
        // 终端」类、按位置决定插入点的实现）只能拿到窗口中心，落点就错了。
        fMask: CMIC_MASK_PTINVOKE,
        hwnd: owner,
        lpVerb: PCSTR(idcmd as *const u8),
        lpParameters: PCSTR::null(),
        lpDirectory: PCSTR::null(),
        nShow: SW_SHOWNORMAL.0,
        dwHotKey: 0,
        hIcon: Default::default(),
        lpTitle: PCSTR::null(),
        lpVerbW: Default::default(),
        lpParametersW: Default::default(),
        lpDirectoryW: Default::default(),
        lpTitleW: Default::default(),
        ptInvoke: point,
    };
    // SAFETY: 结构体前缀与 `CMINVOKECOMMANDINFO` 一致，按基类型传指针是文档写法。
    unsafe {
        menu.InvokeCommand(&mut invoke as *mut _ as *const CMINVOKECOMMANDINFO)
            .map_err(com::map_error)?;
    }
    Ok(())
}
