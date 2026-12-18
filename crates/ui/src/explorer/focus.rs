//! 窗口内的区域焦点循环。
use super::*;

const VK_F6: VirtualKey = VirtualKey(0x75);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FocusRegion {
    Address,
    Search,
    Navigation,
    Files,
}

impl FocusRegion {
    pub(super) fn next(current: Option<Self>, backwards: bool, nav_visible: bool) -> Self {
        use FocusRegion::*;
        let regions: &[Self] = if nav_visible {
            &[Address, Search, Navigation, Files]
        } else {
            &[Address, Search, Files]
        };
        let Some(index) = regions.iter().position(|region| Some(*region) == current) else {
            return Address;
        };
        let step = if backwards { regions.len() - 1 } else { 1 };
        regions[(index + step) % regions.len()]
    }
}

pub(super) fn focus_cycle_direction(key: VirtualKey, modifiers: InputModifiers) -> Option<bool> {
    match (key, modifiers) {
        (VK_F6, InputModifiers::NONE) => Some(false),
        (VK_F6, InputModifiers::SHIFT) => Some(true),
        _ => None,
    }
}

pub(super) fn file_pane_action_shortcut(key: VirtualKey, modifiers: InputModifiers) -> bool {
    match key {
        VK_F2 | VirtualKey::DELETE | VK_APPS => true,
        VK_F10 => modifiers.contains(InputModifiers::SHIFT),
        VirtualKey::C | VirtualKey::X | VirtualKey::V => modifiers.contains(InputModifiers::CONTROL),
        VirtualKey::D => modifiers == InputModifiers::CONTROL,
        _ => false,
    }
}

#[derive(Default)]
pub(super) struct FocusArea {
    pub(super) current: Rc<Cell<Option<FocusRegion>>>,
    pub(super) tabs_focused: Rc<Cell<bool>>,
    pub(super) navigation: ElementRef<Border>,
    pub(super) navigation_rows: RefCell<HashMap<String, ElementRef<Border>>>,
    pub(super) this_pc_focused: Rc<RefCell<Option<EntryId>>>,
    pub(super) this_pc_rows: RefCell<HashMap<EntryId, ElementRef<Border>>>,
    pub(super) this_pc_first: RefCell<Option<EntryId>>,
    files: ElementRef<Border>,
}

impl FocusArea {
    pub(super) fn track(&self, border: Border, region: FocusRegion) -> Border {
        let got = Rc::clone(&self.current);
        let lost = Rc::clone(&self.current);
        // 区域边界接收冒泡事件，点击或 Tab 聚焦任意子控件也能更新 F6 的起点。
        border
            .on_got_focus(Callback::new(move |_: FocusEventInfo| got.set(Some(region))))
            .on_lost_focus(Callback::new(move |_: FocusEventInfo| {
                if lost.get() == Some(region) {
                    lost.set(None);
                }
            }))
    }

    pub(super) fn files_target(&self, border: Border) -> Border {
        border
            .automation_name(tr("文件区域"))
            .is_tab_stop(true)
            .use_system_focus_visuals(true)
            .element_ref(&self.files)
    }
}

impl ExplorerView {
    pub(super) fn cycle_focus(&mut self, backwards: bool, context: &ComponentContext<Self>) {
        if self.dialog.is_some() || self.menu.is_some() || self.backstage {
            return;
        }
        let current = self.focus_area.current.get();
        let nav_visible = self.core.settings.nav_pane;
        match FocusRegion::next(current, backwards, nav_visible) {
            FocusRegion::Address if self.address_editing => self.focus_address_editor(0, context),
            FocusRegion::Address => self.begin_address_edit(context),
            FocusRegion::Search => self.focus_search_editor(0, context),
            FocusRegion::Navigation => {
                let _ = self.focus_area.navigation.request_keyboard_focus();
            }
            FocusRegion::Files => {
                if !self.focus_this_pc_item() {
                    let _ = self.focus_area.files.request_keyboard_focus();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_cycle_wraps_in_both_directions_and_skips_hidden_navigation() {
        use FocusRegion::*;
        for regions in [
            &[Address, Search, Navigation, Files][..],
            &[Address, Search, Files],
        ] {
            let nav_visible = regions.contains(&Navigation);
            for (i, &region) in regions.iter().enumerate() {
                assert_eq!(
                    FocusRegion::next(Some(region), false, nav_visible),
                    regions[(i + 1) % regions.len()]
                );
                assert_eq!(
                    FocusRegion::next(Some(region), true, nav_visible),
                    regions[(i + regions.len() - 1) % regions.len()]
                );
            }
            assert_eq!(FocusRegion::next(None, false, nav_visible), Address);
            assert_eq!(FocusRegion::next(None, true, nav_visible), Address);
        }
        assert_eq!(FocusRegion::next(Some(Navigation), false, false), Address);
    }

    #[test]
    fn focus_cycle_only_claims_f6_and_shift_f6() {
        assert_eq!(focus_cycle_direction(VK_F6, InputModifiers::NONE), Some(false));
        assert_eq!(focus_cycle_direction(VK_F6, InputModifiers::SHIFT), Some(true));
        for mut modifiers in [InputModifiers::CONTROL, InputModifiers::ALT, InputModifiers::WINDOWS] {
            assert_eq!(focus_cycle_direction(VK_F6, modifiers), None);
            modifiers |= InputModifiers::SHIFT;
            assert_eq!(focus_cycle_direction(VK_F6, modifiers), None);
        }
        assert_eq!(focus_cycle_direction(VirtualKey::TAB, InputModifiers::NONE), None);
    }

    #[test]
    fn navigation_focus_reserves_file_pane_actions_but_allows_window_navigation() {
        let ctrl = InputModifiers::CONTROL;
        let none = InputModifiers::NONE;
        assert!(file_pane_action_shortcut(VirtualKey::DELETE, none));
        assert!(file_pane_action_shortcut(VirtualKey::D, ctrl));
        assert!(file_pane_action_shortcut(VK_F2, none));
        assert!(file_pane_action_shortcut(VK_F10, InputModifiers::SHIFT));
        assert!(!file_pane_action_shortcut(VirtualKey::D, InputModifiers::ALT));
        assert!(!file_pane_action_shortcut(VirtualKey::L, ctrl));
        assert!(!file_pane_action_shortcut(VK_F5, none));
        assert!(!file_pane_action_shortcut(VirtualKey::ENTER, none));
    }
}
