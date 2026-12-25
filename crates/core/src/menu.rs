//! 系统右键菜单项的纯数据表示。
//!
//! Shell 侧把 `IContextMenu::QueryContextMenu` 建出来的菜单走一遍，填成这里的树；
//! UI 侧只做「树 → `MenuRow`」的映射。放在 core 是为了让「丢弃空项 / 合并分隔线 /
//! id 回放」这些规则能单测，不必依赖 Windows。

use crate::i18n::{Lang, tr, tr_in};
use crate::ports::IconBitmap;
use crate::settings::MenuItemId;

/// 命令号基准。`QueryContextMenu` 从 1 开始编号，`InvokeCommand` 要减回去。
pub const COMMAND_FIRST: u32 = 1;

/// 系统菜单项的种类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellEntryKind {
    /// 可执行项。
    Item,
    /// 分隔线。
    Separator,
    /// 子菜单，内容递归。
    Submenu(Vec<ShellEntry>),
}

/// 一条系统菜单项的快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellEntry {
    /// `QueryContextMenu` 分配的 id；分隔线与子菜单自身为 0。
    pub id: u32,
    /// 菜单文案。owner-draw 项取不到时为空白。
    pub text: String,
    pub kind: ShellEntryKind,
    /// 是否可用。Win32 菜单里置灰（`MF_GRAYED` / `MF_DISABLED`）的项照原样保留位置，
    /// 自绘菜单要同样画成不可点——比如剪贴板空时的扩展项。
    pub enabled: bool,
    /// 扩展自己挂在菜单项上的位图（`MIIM_BITMAP` / `SetMenuItemBitmaps`）。
    ///
    /// owner-draw 扩展在 `WM_DRAWITEM` 里现画，快照拿不到它们的图标；这里只保留
    /// 通过菜单位图接口提供的那些，取不到时保持 `None`。
    pub icon: Option<IconBitmap>,
}

impl ShellEntry {
    /// 一项可执行菜单项。
    pub fn item(id: u32, text: impl Into<String>) -> Self {
        Self { id, text: text.into(), kind: ShellEntryKind::Item, enabled: true, icon: None }
    }

    /// 一项可执行菜单项，带可用状态。
    pub fn item_with_state(id: u32, text: impl Into<String>, enabled: bool) -> Self {
        Self { id, text: text.into(), kind: ShellEntryKind::Item, enabled, icon: None }
    }

    /// 分隔线。
    pub fn separator() -> Self {
        Self { id: 0, text: String::new(), kind: ShellEntryKind::Separator, enabled: true, icon: None }
    }

    /// 子菜单。`text` 是子菜单标题（原生菜单里它自己不带命令号）。
    pub fn submenu(text: impl Into<String>, children: Vec<ShellEntry>) -> Self {
        Self { id: 0, text: text.into(), kind: ShellEntryKind::Submenu(children), enabled: true, icon: None }
    }
}

/// 系统 / 第三方扩展项的隐藏键：去掉首尾空白与结尾省略号，再转小写。
///
/// 设置里保存的就是这个键（`Settings::menu_hidden_extensions`）。不经过界面语言翻译：
/// 系统项的文案来自 Shell（跟系统语言走，不跟界面语言走），同一个扩展在切界面语言后
/// 仍应保持隐藏。
pub fn visibility_key(text: &str) -> String {
    text.trim()
        .trim_end_matches(['.', '…', ' '])
        .trim()
        .to_lowercase()
}

impl ShellEntry {
    /// 去掉被用户隐藏的系统项，并收拢露出来的相邻 / 首尾分隔线。
    ///
    /// 顶层项与子菜单都按显示文案匹配；子菜单被整项隐藏时连同子项一起丢掉，
    /// 子菜单里只有部分子项被隐藏时保留子菜单外壳。入参应是 `sanitize` 后的条目。
    pub fn filter_hidden(entries: Vec<ShellEntry>, hidden: &std::collections::BTreeSet<String>) -> Vec<ShellEntry> {
        if hidden.is_empty() {
            return entries;
        }
        let mut out: Vec<ShellEntry> = Vec::with_capacity(entries.len());
        for entry in entries {
            let kind_is_separator = matches!(entry.kind, ShellEntryKind::Separator);
            if !kind_is_separator && hidden.contains(&visibility_key(&entry.text)) {
                continue;
            }
            match entry.kind {
                ShellEntryKind::Submenu(children) => {
                    let children = Self::filter_hidden(children, hidden);
                    if children.is_empty() {
                        continue;
                    }
                    out.push(ShellEntry {
                        kind: ShellEntryKind::Submenu(children),
                        ..entry
                    });
                }
                _ => out.push(entry),
            }
        }
        Self::collapse_separators(out)
    }

    /// 整理枚举结果：丢掉没有文案的项与空子菜单，合并相邻分隔线，去掉首尾分隔线。
    ///
    /// owner-draw 扩展在 `GetCommandString` 也拿不到文案时只能跳过——画一行空白比少一项
    /// 更难用。空子菜单同样丢掉：原生菜单里它点了什么也不会发生。
    ///
    /// 顺带把 Win32 菜单文案里的快捷键标记清掉（`&F`、`&&`、`(&W)`）。自绘菜单不画下划线，
    /// 原样显示就会变成「新建(&W)」「Open Git &GUI here」这种噪音。
    pub fn sanitize(entries: Vec<ShellEntry>) -> Vec<ShellEntry> {
        let mut out: Vec<ShellEntry> = Vec::with_capacity(entries.len());
        for mut entry in entries {
            entry.text = strip_mnemonics(&entry.text);
            match entry.kind {
                ShellEntryKind::Separator => out.push(ShellEntry::separator()),
                ShellEntryKind::Submenu(children) => {
                    let children = Self::sanitize(children);
                    if children.is_empty() {
                        continue;
                    }
                    out.push(ShellEntry {
                        id: 0,
                        text: entry.text,
                        kind: ShellEntryKind::Submenu(children),
                        enabled: entry.enabled,
                        icon: entry.icon,
                    });
                }
                ShellEntryKind::Item => {
                    if entry.text.trim().is_empty() {
                        continue;
                    }
                    out.push(entry);
                }
            }
        }
        Self::collapse_separators(out)
    }

    /// 去掉与宿主自绘菜单重名的顶层系统项，并收拢因此暴露出来的相邻 / 首尾分隔线。
    ///
    /// 宿主已经画了「新建 / 属性 / 在终端中打开…」，Win32 背景菜单里也有同义项；一步模式
    /// 整段拼进来就会像截图里那样出现两个「新建」。按显示文案比较（`host_labels` 是宿主
    /// 行已翻译后的文案），命中就把整项连同子菜单丢掉，剩下的才是第三方扩展和宿主没做的项。
    /// 输入应是 `sanitize` 后的条目：这里不再二次剥离 `&`，否则字面 `A&B` 会被吃成 `AB`。
    pub fn drop_duplicate_labels(entries: Vec<ShellEntry>, host_labels: &[String]) -> Vec<ShellEntry> {
        let host: Vec<String> = host_labels
            .iter()
            .map(|label| label_key(label, false))
            .filter(|key| !key.is_empty())
            .collect();
        let kept = entries
            .into_iter()
            .filter(|entry| match &entry.kind {
                ShellEntryKind::Separator => true,
                _ => {
                    let key = label_key(&entry.text, true);
                    key.is_empty() || !host.contains(&key)
                }
            })
            .collect();
        Self::collapse_separators(kept)
    }

    /// 分隔线收拢：去掉开头、连续重复与结尾的分隔线，其他项保持原顺序。
    fn collapse_separators(entries: Vec<ShellEntry>) -> Vec<ShellEntry> {
        let mut out: Vec<ShellEntry> = Vec::with_capacity(entries.len());
        for entry in entries {
            if matches!(entry.kind, ShellEntryKind::Separator) {
                if out.is_empty() {
                    continue;
                }
                if matches!(out.last().map(|last| &last.kind), Some(ShellEntryKind::Separator)) {
                    continue;
                }
            }
            out.push(entry);
        }
        if matches!(out.last().map(|last| &last.kind), Some(ShellEntryKind::Separator)) {
            out.pop();
        }
        out
    }

    /// 一项可执行命令的 id 与文案，按前序展开（子菜单标题不参与）。
    ///
    /// 给「菜单树拼装」的断言用：同一份枚举结果在自绘菜单里应当给出同样的顺序。
    pub fn flatten(entries: &[ShellEntry]) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        for entry in entries {
            match &entry.kind {
                ShellEntryKind::Item => out.push((entry.id, entry.text.clone())),
                ShellEntryKind::Separator => {}
                ShellEntryKind::Submenu(children) => out.extend(Self::flatten(children)),
            }
        }
        out
    }
}

/// 去掉 Win32 菜单文案里的快捷键标记，得到自绘菜单可显示的文字。
///
/// - `(&X)` 这类括号后缀整段去掉：「新建(&W)」→「新建」，和宿主自己那行一致；
/// - 单个 `&` 是下一个字符的下划线标记，去掉：「Open Git &GUI here」→「Open Git GUI here」；
/// - `&&` 是字面 `&`，折成一个保留下来。
pub fn strip_mnemonics(raw: &str) -> String {
    let chars: Vec<char> = raw.trim().chars().collect();
    let mut out = String::with_capacity(raw.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '(' && chars.get(index + 1) == Some(&'&') {
            if let Some(&mnemonic) = chars.get(index + 2) {
                if mnemonic != '&' && mnemonic != ')' && chars.get(index + 3) == Some(&')') {
                    index += 4;
                    continue;
                }
            }
        }
        if ch == '&' {
            if chars.get(index + 1) == Some(&'&') {
                out.push('&');
                index += 2;
            } else {
                index += 1;
            }
            continue;
        }
        out.push(ch);
        index += 1;
    }
    out.trim().to_string()
}

/// 比较重名用的键：可选先查当前语言译文（系统项是系统语言的原文），再去掉结尾省略号
/// 与大小写差异——宿主写「自定义文件夹…」，Shell 常见「自定义文件夹...」。
fn label_key(text: &str, translate: bool) -> String {
    let text = if translate { crate::i18n::tr(text) } else { text };
    text.trim()
        .trim_end_matches(['.', '…', ' '])
        .trim()
        .to_lowercase()
}

/// 菜单 id → `InvokeCommand` 的 `lpVerb` 低位。低于基准的 id 不是 Shell 项。
pub fn command_index(id: u32, first: u32) -> Option<usize> {
    id.checked_sub(first).map(|index| index as usize)
}

/// 经典 Win32 菜单的面板来源：条目菜单与文件夹背景菜单的内置项集合不同。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuSurface {
    Item,
    Background,
}

/// 经典 Win32 菜单的隐藏过滤条件。
///
/// 菜单样式选 Win10（以及 `Shift+右键` / 「显示更多选项」等系统菜单）时，Shell 直接从注册表
/// 建 HMENU；这里把「自定义菜单」里勾掉的隐藏内置项与「其他应用的功能」隐藏清单换算成
/// 显示文案键与规范谓词，供 `shell-win` 在 `TrackPopupMenuEx` 前从菜单里删掉对应项。
/// 只影响 Cabin 自己弹出的菜单，不改注册表，因此不会连带改掉资源管理器。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClassicMenuFilter {
    labels: std::collections::BTreeSet<String>,
    prefixes: std::collections::BTreeSet<String>,
    verbs: Vec<&'static str>,
}

impl ClassicMenuFilter {
    /// 按当前设置与菜单来源构造过滤条件。
    pub fn from_settings(settings: &crate::Settings, surface: MenuSurface) -> Self {
        let mut filter = Self::default();
        let ids: Vec<MenuItemId> = match surface {
            MenuSurface::Item => MenuItemId::ITEM_ALL
                .into_iter()
                .filter(|id| settings.menu_item_hidden(*id))
                .collect(),
            // 背景菜单的条目里也有「在终端中打开」，它挂在条目的内置项分组下，同样跟随隐藏。
            MenuSurface::Background => MenuItemId::BACKGROUND_ALL
                .into_iter()
                .chain([MenuItemId::OpenTerminal])
                .filter(|id| settings.menu_item_hidden(*id))
                .collect(),
        };
        filter.hide_items(ids);
        for key in &settings.menu_hidden_extensions {
            let key = visibility_key(&strip_mnemonics(key));
            if !key.is_empty() {
                filter.labels.insert(key);
            }
        }
        filter
    }

    /// 网络根由宿主实现视图命令，也没有可写入的文件目录。只保留提供程序附加的命令。
    pub fn network_background_exclusions() -> Self {
        let mut filter = Self::default();
        filter.hide_items(MenuItemId::BACKGROUND_ALL.into_iter().chain([MenuItemId::OpenTerminal]));
        filter.verbs.extend(["refresh", "paste", "pastelink", "undo", "newfolder"]);
        filter
    }

    /// 「网络」节点是固定的命名空间根。导航、驱动器和属性由宿主处理，保留系统固定及扩展项。
    pub fn network_navigation_exclusions() -> Self {
        use MenuItemId::*;
        let mut filter = Self::default();
        filter.hide_items([Open, OpenInNewTab, OpenInNewWindow, Properties, Cut, Copy, Delete, Rename]);
        for label in ["展开", "折叠", "映射网络驱动器", "断开网络驱动器的连接", "断开网络驱动器连接"] {
            filter.add_label(label);
        }
        filter.verbs.extend([
            "opennewwindow", "opennewtab", "explore", "mapnetworkdrive", "disconnectnetworkdrive",
            "connect", "disconnect",
        ]);
        filter
    }

    fn hide_items(&mut self, ids: impl IntoIterator<Item = MenuItemId>) {
        for id in ids {
            for label in id_labels(id) {
                self.add_label(label);
            }
            for prefix in id_prefixes(id) {
                self.add_prefix(prefix);
            }
            self.verbs.extend(id_verbs(id));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.labels.is_empty() && self.prefixes.is_empty() && self.verbs.is_empty()
    }

    /// 系统菜单项文案（含 `&` 助记符）是否命中隐藏清单。
    pub fn hides_label(&self, raw_label: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let key = visibility_key(&strip_mnemonics(raw_label));
        if key.is_empty() {
            return false;
        }
        self.labels.contains(&key)
            || self.prefixes.iter().any(|prefix| key.starts_with(prefix))
    }

    /// Shell 规范谓词（如 `delete` / `properties`）是否命中隐藏内置项。
    pub fn hides_verb(&self, verb: &str) -> bool {
        self.verbs
            .iter()
            .any(|hidden| verb.eq_ignore_ascii_case(hidden))
    }

    fn add_label(&mut self, text: &str) {
        self.insert_label(text);
        self.insert_label(tr_in(Lang::English, text));
        self.insert_label(tr(text));
    }

    fn insert_label(&mut self, text: &str) {
        let key = visibility_key(&strip_mnemonics(text));
        if !key.is_empty() {
            self.labels.insert(key);
        }
    }

    fn add_prefix(&mut self, text: &str) {
        self.insert_prefix(text);
        self.insert_prefix(tr_in(Lang::English, text));
    }

    fn insert_prefix(&mut self, text: &str) {
        let key = visibility_key(&strip_mnemonics(text));
        if !key.is_empty() {
            self.prefixes.insert(key);
        }
    }
}

/// 内置项在经典菜单里可能出现的显示文案（中文原文 + 常见别名；英文由词典补）。
fn id_labels(id: MenuItemId) -> &'static [&'static str] {
    use MenuItemId::*;
    match id {
        Cut => &["剪切"],
        Copy => &["复制"],
        Rename => &["重命名"],
        Share => &["共享", "授予访问权限"],
        Delete => &["删除"],
        RestoreRecycle => &["还原", "还原选定的项目", "还原所有项目", "还原（回收站）"],
        Open => &["打开"],
        OpenInNewTab => &["在新标签页中打开"],
        OpenInNewWindow => &["在新窗口中打开"],
        OpenWith => &["打开方式"],
        Extract => &["解压", "全部提取", "解压到", "extract all", "extract to"],
        OpenShortcutTarget => &["打开目标文件位置"],
        OpenLocation => &["打开文件位置"],
        PinSelected => &[
            "固定到快速访问",
            "固定到“快速访问”",
            "从快速访问取消固定",
            "从“快速访问”取消固定",
            "pin to quick access",
            "unpin from quick access",
        ],
        Favorite => &["收藏夹", "添加到收藏夹", "从收藏夹中移除"],
        PinToStart => &[
            "固定到「开始」菜单",
            "固定到“开始”屏幕",
            "固定到“开始”菜单",
            "从“开始”屏幕取消固定",
            "从「开始」菜单取消固定",
        ],
        CloudKeep => &["始终保留在此设备上"],
        CloudFree => &["释放空间"],
        Transfer => &["移动到", "复制到"],
        CreateShortcut => &["创建快捷方式"],
        Print => &["打印"],
        SendTo => &["发送到"],
        OpenTerminal => &["在终端中打开", "在 Windows 终端中打开", "open in terminal"],
        Compress => &["压缩", "压缩到", "压缩为 ZIP 文件"],
        CopyPath => &["复制路径", "复制文件地址"],
        Properties => &["属性"],
        BackgroundView => &["查看"],
        BackgroundSort => &["排序方式"],
        BackgroundGroup => &["分组依据"],
        BackgroundRefresh => &["刷新"],
        BackgroundPaste => &["粘贴"],
        BackgroundPasteShortcut => &["粘贴快捷方式"],
        BackgroundUndo => &["撤销"],
        BackgroundNew => &["新建"],
        FolderProperties => &["属性"],
        FolderCustomize => &["自定义文件夹", "自定义此文件夹", "customize this folder", "customize folder"],
    }
}

/// 文案带动态后缀的项（撤销描述、解压到目标目录等）按前缀匹配。
fn id_prefixes(id: MenuItemId) -> &'static [&'static str] {
    use MenuItemId::*;
    match id {
        Extract => &["解压到", "全部提取"],
        BackgroundUndo => &["撤销"],
        Compress => &["压缩到"],
        _ => &[],
    }
}

/// 内置项在 Shell 经典菜单里的规范谓词（`IContextMenu::GetCommandString`）。
fn id_verbs(id: MenuItemId) -> &'static [&'static str] {
    use MenuItemId::*;
    match id {
        Cut => &["cut"],
        Copy => &["copy"],
        Rename => &["rename"],
        Delete => &["delete"],
        Open => &["open"],
        OpenWith => &["openas", "openwith"],
        Properties | FolderProperties => &["properties", "windows.properties"],
        CopyPath => &["copyaspath", "windows.copyaspath"],
        Print => &["print", "printto"],
        OpenTerminal => &["openterminalhere", "windowsterminalopenhere"],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_drops_blank_items_and_keeps_order() {
        let entries = vec![
            ShellEntry::item(1, "打开"),
            ShellEntry::item(2, "   "),
            ShellEntry::item(3, "复制"),
        ];
        let flat = ShellEntry::flatten(&ShellEntry::sanitize(entries));
        assert_eq!(flat, vec![(1, "打开".to_string()), (3, "复制".to_string())]);
    }

    #[test]
    fn sanitize_collapses_and_trims_separators() {
        let entries = vec![
            ShellEntry::separator(),
            ShellEntry::item(1, "打开"),
            ShellEntry::separator(),
            ShellEntry::separator(),
            ShellEntry::item(2, "复制"),
            ShellEntry::separator(),
        ];
        let out = ShellEntry::sanitize(entries);
        assert_eq!(out.len(), 3);
        assert_eq!(ShellEntry::flatten(&out).len(), 2);
    }

    #[test]
    fn sanitize_keeps_nested_submenus_and_drops_empty_ones() {
        let entries = vec![
            ShellEntry::submenu("打开方式", vec![ShellEntry::item(7, "画图"), ShellEntry::item(8, "")]),
            ShellEntry::submenu("空菜单", vec![ShellEntry::item(9, "")]),
            ShellEntry::item(10, "属性"),
        ];
        let out = ShellEntry::sanitize(entries);
        assert_eq!(out.len(), 2, "空子菜单应当被丢掉");
        assert_eq!(ShellEntry::flatten(&out), vec![(7, "画图".to_string()), (10, "属性".to_string())]);
        assert!(matches!(&out[0].kind, ShellEntryKind::Submenu(children) if children.len() == 1));
    }

    #[test]
    fn sanitize_strips_mnemonics_and_keeps_literal_ampersand() {
        let entries = vec![
            ShellEntry::item(1, "在终端中打开(&T)"),
            ShellEntry::item(2, "Open Git &GUI here"),
            ShellEntry::item(3, "Open Git Ba&sh here"),
            ShellEntry::item(4, "新建(&W)"),
            ShellEntry::submenu("排序方式(&O)", vec![ShellEntry::item(5, "名称(&N)")]),
            ShellEntry::item(6, "A&&B"),
            ShellEntry::item_with_state(7, "扩展(&E)", false),
        ];
        let out = ShellEntry::sanitize(entries);
        let flat = ShellEntry::flatten(&out);
        assert_eq!(flat, vec![
            (1, "在终端中打开".to_string()),
            (2, "Open Git GUI here".to_string()),
            (3, "Open Git Bash here".to_string()),
            (4, "新建".to_string()),
            (5, "名称".to_string()),
            (6, "A&B".to_string()),
            (7, "扩展".to_string()),
        ]);
        assert!(out[5].enabled, "可用项保持可用");
        assert!(!out[6].enabled, "Win32 置灰项的禁用态要保留");
        assert!(matches!(&out[4].kind, ShellEntryKind::Submenu(_) if out[4].text == "排序方式"));
    }

    #[test]
    fn drop_duplicate_labels_removes_host_items_and_collapses_separators() {
        let entries = ShellEntry::sanitize(vec![
            ShellEntry::separator(),
            ShellEntry::item(1, "在终端中打开(&T)"),
            ShellEntry::item(2, "Open Git &GUI here"),
            ShellEntry::item(3, "Open Git Ba&sh here"),
            ShellEntry::separator(),
            ShellEntry::submenu("新建(&W)", vec![ShellEntry::item(4, "文件夹(&F)")]),
            ShellEntry::separator(),
            ShellEntry::item(5, "属性(&R)"),
            ShellEntry::separator(),
        ]);
        let host = vec![
            "在终端中打开".to_string(),
            "新建".to_string(),
            "属性".to_string(),
        ];
        let out = ShellEntry::drop_duplicate_labels(entries, &host);
        assert_eq!(
            ShellEntry::flatten(&out),
            vec![
                (2, "Open Git GUI here".to_string()),
                (3, "Open Git Bash here".to_string()),
            ],
        );
        assert_eq!(out.len(), 2, "被重名项隔开的分隔线应当收拢掉");
    }

    #[test]
    fn drop_duplicate_labels_matches_ellipsis_variants() {
        let entries = ShellEntry::sanitize(vec![
            ShellEntry::item(1, "自定义文件夹(&F)..."),
            ShellEntry::item(2, "自定义菜单(&M)…"),
        ]);
        let host = vec!["自定义文件夹…".to_string()];
        let out = ShellEntry::drop_duplicate_labels(entries, &host);
        assert_eq!(ShellEntry::flatten(&out), vec![(2, "自定义菜单…".to_string())]);
    }

    #[test]
    fn filter_hidden_removes_items_submenus_and_collapses_separators() {
        let entries = ShellEntry::sanitize(vec![
            ShellEntry::separator(),
            ShellEntry::item(1, "Open Git GUI here"),
            ShellEntry::separator(),
            ShellEntry::submenu("WinRAR", vec![
                ShellEntry::item(2, "添加到压缩文件…"),
                ShellEntry::item(3, "解压到当前文件夹"),
            ]),
            ShellEntry::separator(),
            ShellEntry::item(4, "属性"),
            ShellEntry::separator(),
        ]);
        let hidden: std::collections::BTreeSet<String> =
            ["winrar", "属性", "open git gui here"]
                .into_iter()
                .map(str::to_string)
                .collect();
        let out = ShellEntry::filter_hidden(entries, &hidden);
        assert!(out.is_empty(), "全隐藏后不应留下分隔线：{out:?}");

        // 只隐藏子菜单里的一个子项：外壳保留，分隔线清理照旧。
        let entries = ShellEntry::sanitize(vec![ShellEntry::submenu(
            "7-Zip",
            vec![
                ShellEntry::item(1, "解压到当前文件夹"),
                ShellEntry::item(2, "解压到 <名字>\\"),
                ShellEntry::item(3, "添加到压缩包…"),
            ],
        )]);
        let hidden: std::collections::BTreeSet<String> =
            ["解压到当前文件夹".to_string()].into_iter().collect();
        let out = ShellEntry::filter_hidden(entries, &hidden);
        assert_eq!(
            ShellEntry::flatten(&out),
            vec![
                (2, "解压到 <名字>\\".to_string()),
                (3, "添加到压缩包…".to_string()),
            ]
        );
        assert!(matches!(&out[0].kind, ShellEntryKind::Submenu(children) if children.len() == 2));
    }

    #[test]
    fn visibility_key_normalizes_ellipsis_case_and_spaces() {
        assert_eq!(visibility_key("  自定义文件夹... "), "自定义文件夹");
        assert_eq!(visibility_key("自定义菜单…"), "自定义菜单");
        assert_eq!(visibility_key("WinRAR"), "winrar");
        assert_eq!(visibility_key("WinRAR"), visibility_key("winrar "));
    }

    #[test]
    fn command_index_subtracts_the_base_and_rejects_own_items() {
        assert_eq!(command_index(COMMAND_FIRST, COMMAND_FIRST), Some(0));
        assert_eq!(command_index(COMMAND_FIRST + 12, COMMAND_FIRST), Some(12));
        assert_eq!(command_index(0, COMMAND_FIRST), None, "自己那部分的编号不该回放给 Shell");
        assert_eq!(command_index(5, 100), None);
    }

    /// 菜单位图是扩展通过 HMENU 提供的快照数据；整理文案 / 子菜单时不能把它丢掉。
    #[test]
    fn sanitize_keeps_menu_bitmaps_on_items_and_submenus() {
        let icon = Some(IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![1, 2, 3, 4],
        });
        let mut item = ShellEntry::item(5, "Add to archive(&A)...");
        item.icon = icon.clone();
        let mut submenu = ShellEntry::submenu("WPS(&W)", vec![item]);
        submenu.icon = icon.clone();
        let out = ShellEntry::sanitize(vec![submenu]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].icon, icon);
        assert_eq!(out[0].text, "WPS");
        let ShellEntryKind::Submenu(children) = &out[0].kind else {
            panic!("应当保留子菜单");
        };
        assert_eq!(children[0].icon, icon, "子项位图也要跟着快照");
        assert_eq!(children[0].text, "Add to archive...");
    }

    #[test]
    fn classic_filter_hides_builtins_by_label_and_verb_without_crossing_surfaces() {
        let mut settings = crate::Settings::default();
        settings.set_menu_item_hidden(MenuItemId::Properties, true);
        settings.set_menu_item_hidden(MenuItemId::Open, true);
        let item = ClassicMenuFilter::from_settings(&settings, MenuSurface::Item);
        assert!(item.hides_label("属性(&R)"));
        assert!(item.hides_verb("properties"));
        assert!(item.hides_verb("windows.properties"));
        assert!(item.hides_label("打开(&O)"));
        assert!(item.hides_verb("open"));
        assert!(!item.hides_label("打开方式(&E)"), "打开方式必须单独隐藏");
        assert!(!item.hides_verb("openas"));

        let background = ClassicMenuFilter::from_settings(&settings, MenuSurface::Background);
        assert!(!background.hides_label("属性"), "背景的「属性」是 FolderProperties 单独开关");
        assert!(!background.hides_verb("properties"));
    }

    #[test]
    fn classic_filter_handles_dynamic_labels_extensions_and_english() {
        let mut settings = crate::Settings::default();
        settings.set_menu_item_hidden(MenuItemId::BackgroundUndo, true);
        settings.set_menu_item_hidden(MenuItemId::Extract, true);
        settings.menu_hidden_extensions.insert("winrar".to_string());
        let item = ClassicMenuFilter::from_settings(&settings, MenuSurface::Item);
        assert!(item.hides_label("全部提取(&A)..."));
        assert!(item.hides_label("解压到「样例」"));
        assert!(item.hides_label("WinRAR(&R)"), "扩展隐藏按归一化文案匹配");
        assert!(!item.is_empty());

        let background = ClassicMenuFilter::from_settings(&settings, MenuSurface::Background);
        assert!(background.hides_label("撤销 删除(&U)"), "动态撤销描述按前缀匹配");
        assert!(background.hides_label("WinRAR(&R)"));
        assert!(!background.hides_label("全部提取"), "解压项只属于条目菜单");
        assert!(background.hides_label("撤销"));

        let mut settings = crate::Settings::default();
        settings.set_menu_item_hidden(MenuItemId::Delete, true);
        let english = ClassicMenuFilter::from_settings(&settings, MenuSurface::Item);
        assert!(english.hides_label("Delete(&D)"), "系统英文菜单也要能命中");
        assert!(english.hides_label("删除(&D)"));
        assert!(english.hides_verb("delete"));
        assert!(ClassicMenuFilter::default().is_empty());
    }
}
