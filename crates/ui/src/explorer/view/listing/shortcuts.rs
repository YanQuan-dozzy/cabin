use super::*;

/// 集锦菜单项前面的勾。与搜索选项菜单同一套写法：原生也用勾表示当前项。
pub(in crate::explorer) fn gallery_menu_label(label: &str, checked: bool) -> String {
    let label = tr(label);
    if checked {
        format!("✓ {label}")
    } else {
        label.to_string()
    }
}

/// 数字键 1 的虚拟键码。原生的视图快捷键是 `Ctrl+Shift+1..8`，Reactor 的
/// `VirtualKey` 只给了字母与导航键常量，数字按 Win32 的 `VK_1` 起算。
pub(in crate::explorer) const VK_DIGIT_1: u32 = 0x31;
/// 原生视图快捷键的最后一档（8 = 内容视图）。
pub(in crate::explorer) const VK_DIGIT_8: u32 = 0x38;
pub(in crate::explorer) const VK_DIGIT_9: u32 = 0x39;

/// `Ctrl+Shift+数字` → 视图。顺序与原生「查看」菜单一致：
/// 1 超大图标 / 2 大图标 / 3 中图标 / 4 小图标 / 5 列表 / 6 详细信息 / 7 平铺 / 8 内容。
///
/// 只做键位到视图的纯映射：某个 profile 没有这个视图（Win11 的内容视图）由调用方
/// 用 `ViewMode::is_available` 过滤，这样映射表本身就是文档。
pub(in crate::explorer) fn view_mode_for_shortcut(
    key: VirtualKey,
    modifiers: InputModifiers,
) -> Option<ViewMode> {
    if !modifiers.contains(InputModifiers::CONTROL) || !modifiers.contains(InputModifiers::SHIFT) {
        return None;
    }
    let code = key.0;
    if !(VK_DIGIT_1..=VK_DIGIT_8).contains(&code) {
        return None;
    }
    ViewMode::ALL.get((code - VK_DIGIT_1) as usize).copied()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::explorer) enum TabSwitchShortcut {
    Next,
    Previous,
    At(usize),
}

impl TabSwitchShortcut {
    pub(in crate::explorer) fn target(self, active: usize, count: usize) -> Option<usize> {
        if active >= count {
            return None;
        }
        match self {
            Self::Next => Some((active + 1) % count),
            Self::Previous if active == 0 => Some(count - 1),
            Self::Previous => Some(active - 1),
            Self::At(index) => (index < count).then_some(index),
        }
    }
}

/// 数字键按标签当前的排列顺序定位，第九个标签仍用 Ctrl+9。
pub(in crate::explorer) fn tab_switch_shortcut(
    key: VirtualKey,
    modifiers: InputModifiers,
) -> Option<TabSwitchShortcut> {
    let ctrl = InputModifiers::CONTROL;
    let mut ctrl_shift = ctrl;
    ctrl_shift |= InputModifiers::SHIFT;
    match (key, modifiers) {
        (VirtualKey::TAB, held) if held == ctrl => Some(TabSwitchShortcut::Next),
        (VirtualKey::TAB, held) if held == ctrl_shift => Some(TabSwitchShortcut::Previous),
        (VirtualKey(code), held) if held == ctrl && (VK_DIGIT_1..=VK_DIGIT_9).contains(&code) => {
            Some(TabSwitchShortcut::At((code - VK_DIGIT_1) as usize))
        }
        _ => None,
    }
}

/// 数字小键盘的加号，主键区的加号使用不同的虚拟键码。
pub(in crate::explorer) const VK_NUMPAD_ADD: VirtualKey = VirtualKey(0x6B);

/// 图标视图里要由 `handle_key` 接管的键。
///
/// 方向键 / Page / Home / End 交给自绘网格的导航（`grouped_icon_focus_target` /
/// `vertical_focus_step`），这里只收其余快捷键。
pub(in crate::explorer) fn grid_shortcut(key: VirtualKey, modifiers: InputModifiers) -> bool {
    let ctrl = modifiers.contains(InputModifiers::CONTROL);
    let shift = modifiers.contains(InputModifiers::SHIFT);
    let alt = modifiers.contains(InputModifiers::ALT);
    match key {
        VirtualKey::ENTER
        | VirtualKey::DELETE
        | VK_F1
        | VK_F2
        | VK_F3
        | VK_F4
        | VK_F5
        | VK_F11
        | VK_APPS => true,
        // Shift+F10 与菜单键同效（原生的「键盘唤起上下文菜单」）。
        // 裸 F10 不接管：原生它是把焦点交给功能区 / 菜单栏，这里没有对应物。
        VK_F10 if shift => true,
        VirtualKey::P if alt && !ctrl && !modifiers.contains(InputModifiers::WINDOWS) => true,
        VirtualKey::LEFT | VirtualKey::RIGHT | VirtualKey::UP if alt => true,
        // Alt+↓：原生地址栏位置历史的下拉（与地址栏右端下箭头同效）。
        VirtualKey::DOWN if alt => true,
        // Alt+D：与 Ctrl+L 同效，原生也认这个组合。
        VirtualKey::D if alt => true,
        VirtualKey::D | VK_NUMPAD_ADD if modifiers == InputModifiers::CONTROL => true,
        VirtualKey::BACK if modifiers == InputModifiers::NONE => true,
        VirtualKey::C | VirtualKey::X | VirtualKey::V | VirtualKey::L | VirtualKey::T
        | VirtualKey::W | VirtualKey::Z | VirtualKey::Y | VirtualKey::F | VirtualKey::N
        | VirtualKey::E
            if ctrl =>
        {
            true
        }
        VirtualKey::N if ctrl && shift => true,
        // Ctrl+Shift+1..8 切视图。放在最后：`Ctrl+Shift+N` 仍先命中上面的分支。
        VirtualKey(code) if ctrl && shift && (VK_DIGIT_1..=VK_DIGIT_8).contains(&code) => true,
        _ => false,
    }
}

/// 窗口级快捷键：焦点在命令栏 / Ribbon / 状态栏上也要生效的键。
///
/// 0.108 没有窗口级加速器（`KeyboardAccelerator` 也只覆盖少数按键），这里靠根节点的
/// 隧道式 `PreviewKeyDown` 兜住。Enter 不在其中：焦点在按钮上时它应当激活该按钮，
/// 而不是打开列表里的文件。
pub(in crate::explorer) fn window_shortcut(key: VirtualKey, modifiers: InputModifiers) -> bool {
    key != VirtualKey::ENTER && grid_shortcut(key, modifiers)
}

/// 状态栏右侧的视图切换按钮；当前视图带 1px 蓝色边框（与截图一致）。
///
/// 用自绘 `Border + FontIcon` 而不是 `Button`：固定 20px 的 `Button` 在
/// 0.108 里内容会被测成 0，只剩一个空框。
pub(in crate::explorer) fn status_toggle(
    name: &str,
    glyph: &str,
    active: bool,
    on_press: Option<Callback<PointerEventInfo>>,
    tokens: &cabin_ui_kit::Tokens,
) -> View {
    let button = Border::new()
        .width(tokens.status_toggle_size)
        .height(tokens.status_toggle_size)
        .automation_name(tr(name))
        .border_brush(color(if active {
            tokens.palette.focus
        } else {
            cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
        }))
        .border_thickness(Thickness::uniform(tokens.hairline_width))
        .background(color(if active && !tokens.high_contrast {
            if tokens.family.is_win11() { tokens.palette.nav_selected } else { tokens.palette.row_selected }
        } else {
            cabin_ui_kit::Rgba::argb(0, 0, 0, 0)
        }))
        .corner_radius(CornerRadius::uniform(tokens.corner_radius))
        .content(
            FontIcon::new()
                .glyph(glyph)
                .font_size(tokens.font_size_ui + 2.0)
                .foreground(color(if on_press.is_some() {
                    tokens.palette.text_secondary
                } else {
                    tokens.palette.text_disabled
                }))
                .horizontal_alignment(HorizontalAlignment::Center)
                .vertical_alignment(VerticalAlignment::Center),
        );
    match on_press {
        Some(on_press) => button.on_pointer_pressed(on_press).into(),
        None => button.into(),
    }
}
