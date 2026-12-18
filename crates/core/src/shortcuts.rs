//! 快捷键表：**只列已经实现的键位**。
//!
//! 这张表是帮助对话框的唯一数据源，也是实现与文档之间的契约：界面上列出来的每一条都必须在
//! 资源管理器视图的键盘路由里真的接上了。新增快捷键时先改这里，再改实现。
//!
//! 标签页相关键位只在 Win11 profile 下有效（Win10 不显示标签条，`Ctrl+T` / `Ctrl+W` 会被忽略）。

use crate::i18n::tr;
use crate::view_mode::ThemeFamily;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShortcutGroup {
    File,
    Navigate,
    View,
    Tabs,
    Help,
}

impl ShortcutGroup {
    /// 帮助对话框里的分组顺序。
    pub const ALL: [Self; 5] = [
        Self::File,
        Self::Navigate,
        Self::View,
        Self::Tabs,
        Self::Help,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::File => tr("文件操作"),
            Self::Navigate => tr("导航"),
            Self::View => tr("视图与选择"),
            Self::Tabs => tr("标签页（Windows 11）"),
            Self::Help => tr("帮助"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub group: ShortcutGroup,
    /// 显示用的键位组合，例如 `Ctrl+Shift+N`。
    pub keys: &'static str,
    pub action: &'static str,
    /// 只在 Win11 profile 下有效（标签页）。
    pub win11_only: bool,
}

const fn key(group: ShortcutGroup, keys: &'static str, action: &'static str) -> Shortcut {
    Shortcut {
        group,
        keys,
        action,
        win11_only: false,
    }
}

const fn win11(group: ShortcutGroup, keys: &'static str, action: &'static str) -> Shortcut {
    Shortcut {
        group,
        keys,
        action,
        win11_only: true,
    }
}

/// 与资源管理器视图的键盘处理一一对应。
pub const SHORTCUTS: &[Shortcut] = &[
    // 文件操作
    key(ShortcutGroup::File, "Enter", "打开"),
    key(ShortcutGroup::File, "Alt+Enter", "属性"),
    key(ShortcutGroup::File, "Ctrl+Shift+Enter", "以管理员身份运行"),
    key(ShortcutGroup::File, "Ctrl+C", "复制"),
    key(ShortcutGroup::File, "Ctrl+X", "剪切"),
    key(ShortcutGroup::File, "Ctrl+V", "粘贴"),
    key(ShortcutGroup::File, "Ctrl+Shift+V", "粘贴快捷方式"),
    key(ShortcutGroup::File, "Ctrl+Shift+C", "复制路径"),
    key(ShortcutGroup::File, "Delete / Ctrl+D", "删除到回收站"),
    key(ShortcutGroup::File, "F2", "重命名"),
    key(ShortcutGroup::File, "Ctrl+Shift+N", "新建文件夹"),
    key(ShortcutGroup::File, "Ctrl+N", "打开新窗口"),
    // Win10 没有标签条，Ctrl+W 直接关窗口；Win11 关当前标签（只剩一个时关窗口）。
    key(ShortcutGroup::File, "Ctrl+W", "关闭窗口 / 当前标签页"),
    key(ShortcutGroup::File, "Ctrl+Z", "撤销"),
    key(ShortcutGroup::File, "Ctrl+Y", "重做"),
    key(ShortcutGroup::File, "Shift+F10 / 菜单键", "上下文菜单"),
    // 导航
    key(ShortcutGroup::Navigate, "Backspace", "后退"),
    key(ShortcutGroup::Navigate, "Alt+↑", "上一级"),
    key(ShortcutGroup::Navigate, "Alt+←", "后退"),
    key(ShortcutGroup::Navigate, "Alt+→", "前进"),
    key(ShortcutGroup::Navigate, "Ctrl+L", "编辑地址栏"),
    key(ShortcutGroup::Navigate, "Alt+D", "编辑地址栏"),
    key(ShortcutGroup::Navigate, "F4", "地址栏历史"),
    key(ShortcutGroup::Navigate, "Alt+↓", "地址栏历史"),
    key(ShortcutGroup::Navigate, "Ctrl+F", "搜索当前目录"),
    key(ShortcutGroup::Navigate, "F3", "搜索当前目录"),
    key(ShortcutGroup::Navigate, "Ctrl+E", "搜索当前目录"),
    key(ShortcutGroup::Navigate, "F5", "刷新"),
    key(ShortcutGroup::Navigate, "F6", "移动到下一个区域"),
    key(ShortcutGroup::Navigate, "Shift+F6", "移动到上一个区域"),
    // 视图与选择
    key(ShortcutGroup::View, "Ctrl+A", "全选"),
    key(ShortcutGroup::View, "Ctrl+小键盘加号", "自动调整详细信息列宽"),
    key(ShortcutGroup::View, "Ctrl+Shift+1", "超大图标"),
    key(ShortcutGroup::View, "Ctrl+Shift+2", "大图标"),
    key(ShortcutGroup::View, "Ctrl+Shift+3", "中图标"),
    key(ShortcutGroup::View, "Ctrl+Shift+4", "小图标"),
    key(ShortcutGroup::View, "Ctrl+Shift+5", "列表"),
    key(ShortcutGroup::View, "Ctrl+Shift+6", "详细信息"),
    key(ShortcutGroup::View, "Ctrl+Shift+7", "平铺"),
    key(ShortcutGroup::View, "Ctrl+Shift+8", "内容"),
    key(ShortcutGroup::View, "F11", "全屏"),
    key(ShortcutGroup::View, "Alt+P", "显示 / 隐藏预览窗格"),
    key(ShortcutGroup::View, "Alt+Shift+P", "显示 / 隐藏详细信息窗格"),
    key(ShortcutGroup::View, "↑ / ↓", "移动选中项"),
    key(ShortcutGroup::View, "Shift+↑ / ↓", "扩展选择"),
    key(ShortcutGroup::View, "Page Up / Page Down", "翻页"),
    key(ShortcutGroup::View, "Home / End", "跳到首项 / 末项"),
    // 标签页
    win11(ShortcutGroup::Tabs, "Ctrl+T", "新建标签页"),
    win11(ShortcutGroup::Tabs, "Ctrl+Shift+T", "重新打开关闭的标签页"),
    win11(ShortcutGroup::Tabs, "Ctrl+Tab", "切换到下一个标签页"),
    win11(ShortcutGroup::Tabs, "Ctrl+Shift+Tab", "切换到上一个标签页"),
    win11(ShortcutGroup::Tabs, "Ctrl+1…9", "切换到指定编号的标签页"),
    // 帮助
    key(ShortcutGroup::Help, "F1", "显示键盘快捷方式"),
    // 命令面板：`Ctrl+Shift+P` 在现有快捷键表里未占用，Win10 / Win11 通用。
    key(ShortcutGroup::Help, "Ctrl+Shift+P", "命令面板"),
];

/// 按 profile 过滤后可显示的快捷键。
pub fn visible(family: ThemeFamily) -> impl Iterator<Item = &'static Shortcut> {
    SHORTCUTS
        .iter()
        .filter(move |shortcut| !shortcut.win11_only || family.is_win11())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_group_has_entries() {
        for group in ShortcutGroup::ALL {
            assert!(
                SHORTCUTS.iter().any(|shortcut| shortcut.group == group),
                "{group:?} 没有任何快捷键"
            );
        }
    }

    #[test]
    fn entries_have_keys_and_actions() {
        for shortcut in SHORTCUTS {
            assert!(!shortcut.keys.trim().is_empty());
            assert!(!shortcut.action.trim().is_empty());
        }
    }

    #[test]
    fn tabs_are_hidden_on_win10() {
        let win10: Vec<&str> = visible(ThemeFamily::Win10).map(|shortcut| shortcut.keys).collect();
        assert!(!win10.contains(&"Ctrl+T"));
        assert!(!win10.contains(&"Ctrl+Shift+T"));
        // Ctrl+W 不属于标签页专属：Win10 原生直接关窗口。
        assert!(win10.contains(&"Ctrl+W"));
        // 非标签页的键位不能跟着消失
        assert!(win10.contains(&"Ctrl+C"));
    }

    #[test]
    fn tabs_are_visible_on_win11() {
        let win11: Vec<&str> = visible(ThemeFamily::Win11).map(|shortcut| shortcut.keys).collect();
        assert!(win11.contains(&"Ctrl+T"));
        assert!(win11.contains(&"Ctrl+W"));
        assert!(win11.contains(&"Ctrl+Shift+T"));
    }

    #[test]
    fn fullscreen_is_listed_for_both_families() {
        for family in [ThemeFamily::Win10, ThemeFamily::Win11] {
            assert!(
                visible(family).any(|shortcut| shortcut.keys == "F11"),
                "{family:?} 的帮助表里应当有 F11"
            );
        }
    }

    #[test]
    fn no_duplicate_keys_inside_a_group() {
        for (index, left) in SHORTCUTS.iter().enumerate() {
            for right in &SHORTCUTS[index + 1..] {
                assert!(
                    !(left.group == right.group && left.keys == right.keys),
                    "{} 里的 {} 重复了",
                    left.group.label(),
                    left.keys
                );
            }
        }
    }
}
