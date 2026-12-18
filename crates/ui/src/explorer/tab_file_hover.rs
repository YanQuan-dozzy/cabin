//! 在文件拖放过程中切换标签，实际落点仍由文件区处理。
use super::*;
use std::time::Duration;

const TAB_HOVER_DELAY: Duration = Duration::from_millis(600);

#[derive(Default)]
struct HoveredTab {
    tab: Option<TabId>,
    revision: u64,
}

impl HoveredTab {
    fn change(&mut self, tab: &TabId, inside: bool) -> Option<u64> {
        // 新标签的 DragEnter 可能先于旧标签的 DragLeave 到达。
        if inside == (self.tab.as_ref() == Some(tab)) {
            return None;
        }
        self.tab = inside.then(|| tab.clone());
        self.revision = self.revision.wrapping_add(1);
        Some(self.revision)
    }

    fn clear(&mut self) {
        self.tab = None;
        self.revision = self.revision.wrapping_add(1);
    }
}

#[derive(Default)]
pub(super) struct TabFileHover {
    target: Rc<RefCell<HoveredTab>>,
    timer: Option<ComponentTimer>,
}

impl TabFileHover {
    pub(super) fn callback(&self, tab: TabId, sender: LocalSender<Msg>) -> Callback<bool> {
        let target = Rc::clone(&self.target);
        Callback::new(move |inside| {
            // 先记录放开或移开的事件，已经排队的定时器也能看见最新悬停状态。
            let revision = target.borrow_mut().change(&tab, inside);
            if let Some(revision) = revision {
                let _ = sender.send(Msg::TabFileHoverChanged(revision));
            }
        })
    }

    pub(super) fn clear(&mut self) {
        self.target.borrow_mut().clear();
        self.timer = None;
    }
}

impl ExplorerView {
    pub(super) fn update_tab_file_hover(&mut self, revision: u64, context: &ComponentContext<Self>) {
        if self.tab_file_hover.target.borrow().revision != revision {
            return;
        }
        self.tab_file_hover.timer = self.hovered_tab_index(revision).map(|_| {
            context.set_timeout(TAB_HOVER_DELAY, Msg::ActivateHoveredTab(revision))
        });
    }

    pub(super) fn activate_hovered_tab(&mut self, revision: u64, context: &ComponentContext<Self>) {
        if let Some(index) = self.hovered_tab_index(revision) {
            self.select_tab(index, context);
        }
    }

    fn hovered_tab_index(&self, revision: u64) -> Option<usize> {
        if !self.tabs_visible() || self.dialog.is_some() || self.menu.is_some() || self.backstage {
            return None;
        }
        let target = self.tab_file_hover.target.borrow();
        if target.revision != revision {
            return None;
        }
        let tab = target.tab.as_ref()?;
        let index = self.core.tabs.tabs().iter().position(|candidate| &candidate.id == tab)?;
        (self.active_tab_index() != Some(index)).then_some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changing_tab_or_leaving_rejects_stale_file_hover() {
        let mut tabs = cabin_core::TabManager::new();
        let first = tabs.open(EntryId::ThisPc, "首个标签");
        let second = tabs.open(EntryId::ThisPc, "第二个标签");
        let mut hover = HoveredTab::default();

        let first_revision = hover.change(&first, true).expect("首次悬停");
        assert_eq!(hover.change(&first, true), None);
        let second_revision = hover.change(&second, true).expect("悬停转到第二个标签");
        assert_ne!(first_revision, second_revision);
        assert_eq!(hover.change(&first, false), None);
        assert_eq!(hover.tab.as_ref(), Some(&second));

        let left_revision = hover.change(&second, false).expect("移开");
        assert_ne!(second_revision, left_revision);
        assert_eq!(hover.tab, None);
        let reentered = hover.change(&second, true).expect("再次悬停");
        assert_ne!(second_revision, reentered);
        hover.clear();
        assert_ne!(hover.revision, reentered);
        assert_eq!(hover.tab, None);
    }
}
