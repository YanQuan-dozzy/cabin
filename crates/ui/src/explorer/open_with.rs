//! 「打开方式」的推荐应用列表（条目右键菜单的子菜单）。
//!
//! 菜单是**全同步**构造的，而取列表要走 Shell STA，所以这里沿用打印命令的做法：
//! 选择变化时在后台问一次，把结果按"当前单选目标"缓存下来；菜单构造时直接用缓存。
//! 第一次右键某个文件时列表可能还没回来，这时菜单仍给原来那一条「打开方式」
//! （弹系统的选择框）——它同时也是列表末尾「选择其他应用…」的同一个命令。
//!
//! 结果回来时如果菜单正开着，就地把它换成子菜单：用户不该为了看到应用列表而
//! 关掉菜单再点一次。

use cabin_core::ports::{normalize_open_with, OpenWithApp};

use crate::menu::{MenuCommand, MenuRow};

use super::*;

/// 单个目标的推荐处理程序，以及它在后台的那次查询。
#[derive(Default)]
pub(super) struct OpenWithState {
    /// 列表对应的单选文件。选择一变就作废，避免把上一个文件的应用列表画到新文件上。
    target: Option<EntryId>,
    apps: Vec<OpenWithApp>,
    query: Option<ComponentTask>,
    /// 正在查询的扩展名：结果回来时按它写进缓存。
    pending: Option<String>,
    /// 按扩展名缓存的结果。方向键在同一个文件夹里连选十来个同类文件时，
    /// 每换一项都重新枚举一遍关联处理程序没有意义——列表只跟扩展名有关。
    cache: std::collections::HashMap<String, Vec<OpenWithApp>>,
}

impl ExplorerView {
    /// 需要应用列表的选择：**单选、本地文件**。
    ///
    /// 文件夹没有"用别的程序打开"，多选时系统只收一个文件，虚拟项没有稳定的扩展名——
    /// 三种情况都退回单项菜单（与原生一致）。
    fn open_with_target(&self) -> Option<(EntryId, String)> {
        let entry = self.core.single_selected()?;
        if entry.is_dir {
            return None;
        }
        let path = entry.id.as_path()?;
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        (!extension.is_empty()).then(|| (entry.id.clone(), extension))
    }

    /// 选择变化后重新取一次应用列表。在选择、内容变化统一的收口处调用。
    pub(super) fn sync_open_with_apps(&mut self, context: &ComponentContext<Self>) {
        let target = self.open_with_target();
        let state = &mut self.open_with_apps;
        let stale = state.query.as_ref().is_some_and(ComponentTask::is_rejected);
        if state.target == target.as_ref().map(|(id, _)| id.clone()) && !stale {
            return;
        }
        if let Some(query) = state.query.take() {
            query.cancel();
        }
        state.pending = None;
        state.target = target.as_ref().map(|(id, _)| id.clone());
        state.apps.clear();
        let Some((id, extension)) = target else { return };
        // 同一个扩展名已经问过：直接用上次的列表（关联处理程序只跟扩展名有关）。
        if let Some(cached) = state.cache.get(&extension) {
            state.apps.clone_from(cached);
            return;
        }
        let Some(host) = self.shell.clone() else { return };
        state.pending = Some(extension);
        let query_target = id.clone();
        state.query = Some(context.spawn_background(move |_| Msg::OpenWithApps {
            target: query_target,
            apps: host.open_with_apps(&id).unwrap_or_default(),
        }));
    }

    /// Win10 功能区「打开」的点击：单选本地文件时弹出应用列表菜单。
    ///
    /// 原生 Win10 的功能区「打开」是下拉菜单（推荐应用 + 搜索 Microsoft Store + 选择其他应用），
    /// 这里只在 [`Self::open_with_target`] 成立时弹；文件夹、多选、虚拟项与无扩展名的文件
    /// 没有可推荐的应用列表，仍按原来的「打开」直接执行，行为与改动前一致。
    pub(super) fn open_with_menu(&mut self, context: &ComponentContext<Self>) {
        let Some((_, extension)) = self.open_with_target() else {
            self.update(Msg::OpenSelected, context);
            return;
        };
        // 列表还在后台查时先只有两个系统入口（与右键菜单第一次右键时的退路一致），
        // 下一次点开应用就在。
        let choice = match cabin_shell_win::open_with_menu(self.hwnd, &self.open_with_apps.apps) {
            Ok(choice) => choice,
            Err(error) => {
                self.notice = Some(tr_args(
                    "打开应用列表失败：{error}",
                    &[("error", &error.to_string())],
                ));
                return;
            }
        };
        match choice {
            Some(cabin_shell_win::OpenWithChoice::App(index)) => {
                let Some(handler) = self
                    .open_with_apps
                    .apps
                    .get(index)
                    .map(|app| app.handler.clone())
                else {
                    return;
                };
                self.open_with_app(handler, context);
            }
            Some(cabin_shell_win::OpenWithChoice::StoreSearch) => {
                // 拉起商店走 `ShellExecuteW`，与其它「打开设置」一样放后台，失败只提示不打断。
                context.spawn_background(move |_| {
                    match cabin_shell_win::open_with_store_search(&extension) {
                        Ok(()) => Msg::Noop,
                        Err(error) => Msg::Notice(tr_args(
                            "打开 Microsoft Store 失败：{error}",
                            &[("error", &error.to_string())],
                        )),
                    }
                });
            }
            Some(cabin_shell_win::OpenWithChoice::ChooseOther) => self.open_with(context),
            None => {}
        }
    }

    /// 后台结果回来：缓存下来；菜单开着且目标没变时就地换成子菜单。
    pub(super) fn accept_open_with_apps(&mut self, target: EntryId, apps: Vec<OpenWithApp>) {
        if self.open_with_apps.target.as_ref() != Some(&target) {
            return;
        }
        self.open_with_apps.query = None;
        self.open_with_apps.apps = normalize_open_with(apps);
        if let Some(extension) = self.open_with_apps.pending.take() {
            // 空列表也缓存：没有推荐处理程序的文件类型不必每次重新问一遍。
            self.open_with_apps
                .cache
                .insert(extension, self.open_with_apps.apps.clone());
        }
        let row = self.open_with_menu_row();
        if let Some(menu) = &mut self.menu {
            for existing in &mut menu.rows {
                let MenuRow::Item(item) = existing else { continue };
                let placeholder = item.command == Some(MenuCommand::OpenWith);
                let submenu = item.command.is_none() && item.label == tr("打开方式");
                if placeholder || submenu {
                    *existing = row;
                    break;
                }
            }
        }
    }

    /// 条目菜单里的「打开方式」：有应用列表时是子菜单，否则是原来那一条命令。
    pub(in crate::explorer) fn open_with_menu_row(&self) -> MenuRow {
        open_with_row(&self.open_with_apps.apps)
    }

    /// 用选中的处理程序打开当前单选文件。
    ///
    /// 处理程序可能在菜单打开后被卸载或改了关联，这时退回系统的应用选择框——
    /// 用户要的是"打开"，不是一句错误。
    pub(super) fn open_with_app(
        &mut self,
        handler: String,
        context: &ComponentContext<Self>,
    ) {
        let Some(entry) = self.core.single_selected() else {
            self.notice = Some(tr("「打开方式」一次只处理一个文件").to_string());
            return;
        };
        let id = entry.id.clone();
        let Some(host) = self.shell.clone() else {
            self.notice = Some(tr("Shell 线程不可用，无法打开文件").to_string());
            return;
        };
        self.notice = None;
        context.spawn_background(move |_| {
            let result = host.open_with_app(&id, &handler).unwrap_or(false);
            Msg::OpenWithAppDone { id, handler, result }
        });
    }

    /// 指定的处理程序不可用：清掉列表（下次重新枚举），并打开系统的应用选择框。
    pub(super) fn finish_open_with_app(
        &mut self,
        id: EntryId,
        handler: String,
        opened: bool,
        context: &ComponentContext<Self>,
    ) {
        if opened {
            return;
        }
        self.open_with_apps.apps.retain(|app| app.handler != handler);
        if self.open_with_apps.apps.is_empty() {
            self.notice = Some(tr("系统里已没有这个应用，请重新选择打开方式").to_string());
            self.open_with_apps.target = None;
        }
        // 关联被改过：再弹一次系统的应用选择框，让用户换一个程序。
        let single_matches = self
            .core
            .single_selected()
            .is_some_and(|entry| entry.id == id);
        if single_matches {
            self.open_with(context);
        }
    }
}

/// 构造「打开方式」这一行。
///
/// 没有应用列表时退回单条命令（弹系统的应用选择框）——与列表末尾的
/// 「选择其他应用…」是同一条命令，因此两种情况的行为是连续的。
fn open_with_row(apps: &[OpenWithApp]) -> MenuRow {
    if apps.is_empty() {
        return MenuRow::item("打开方式", MenuCommand::OpenWith);
    }
    let mut rows: Vec<MenuRow> = apps
        .iter()
        .map(|app| {
            let row = MenuRow::item(
                app.name.clone(),
                MenuCommand::OpenWithApp {
                    handler: app.handler.clone(),
                },
            );
            // 原生应用列表每行带该应用的图标；取不到图标（icon 为 None）就保持纯文字。
            match &app.icon {
                Some(icon) => row.image(CachedIcon::new(icon.clone()).png),
                None => row,
            }
        })
        .collect();
    rows.push(MenuRow::separator());
    rows.push(MenuRow::item("选择其他应用…", MenuCommand::OpenWith));
    MenuRow::submenu("打开方式", rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, handler: &str) -> OpenWithApp {
        OpenWithApp {
            name: name.to_string(),
            handler: handler.to_string(),
            icon: None,
        }
    }

    /// 没有推荐应用时保持单条命令：这条命令原本就在，不能因为新列表为空而消失。
    #[test]
    fn empty_list_keeps_the_plain_open_with_command() {
        let row = open_with_row(&[]);
        let MenuRow::Item(item) = row else { panic!("应当是菜单项") };
        assert_eq!(item.command, Some(MenuCommand::OpenWith));
        assert!(item.children.is_empty());
    }

    /// 有应用时是子菜单：先列应用，再一条分隔线，最后是「选择其他应用…」。
    #[test]
    fn apps_become_a_submenu_ending_with_the_picker() {
        let apps = [app("记事本", "notepad.exe"), app("写字板", "write.exe")];
        let row = open_with_row(&apps);
        let MenuRow::Item(item) = row else { panic!("应当是子菜单") };
        assert_eq!(item.command, None, "子菜单本身不再挂命令");
        assert_eq!(item.children.len(), 4);
        assert_eq!(
            item.children[0],
            MenuRow::item(
                "记事本",
                MenuCommand::OpenWithApp {
                    handler: "notepad.exe".into()
                }
            )
        );
        assert_eq!(item.children[1], MenuRow::item(
            "写字板",
            MenuCommand::OpenWithApp {
                handler: "write.exe".into()
            }
        ));
        assert_eq!(item.children[2], MenuRow::separator());
        // 末尾的入口与列表为空时是同一个命令：系统应用选择框。
        let MenuRow::Item(last) = &item.children[3] else { panic!("应当是菜单项") };
        assert_eq!(last.command, Some(MenuCommand::OpenWith));
    }

    /// 应用带图标时每一行挂对应 PNG；没有图标的应用保持无图，不能与相邻行串图。
    #[test]
    fn app_icons_are_attached_per_row() {
        let icon = cabin_core::ports::IconBitmap {
            width: 1,
            height: 1,
            pixels: vec![10, 20, 30, 255],
        };
        let apps = [
            OpenWithApp {
                name: "带图标".to_string(),
                handler: "with.exe".to_string(),
                icon: Some(icon),
            },
            app("无图标", "without.exe"),
        ];
        let row = open_with_row(&apps);
        let MenuRow::Item(item) = row else { panic!("应当是子菜单") };
        let MenuRow::Item(first) = &item.children[0] else { panic!("应当是应用行") };
        let MenuRow::Item(second) = &item.children[1] else { panic!("应当是应用行") };
        assert!(first.image.is_some(), "带图标的处理程序应当挂位图");
        assert!(second.image.is_none(), "取不到图标的处理程序不能借上一行的图");
    }
}
