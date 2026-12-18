use super::*;

pub(super) fn ribbon_left_press(
    sender: &LocalSender<Msg>,
    on_left: impl Fn() -> Msg + 'static,
) -> Callback<PointerEventInfo> {
    let sender = sender.clone();
    Callback::new(move |info: PointerEventInfo| {
        if info.is_left_button_pressed && !info.is_right_button_pressed {
            let _ = sender.send(on_left());
        }
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::explorer) enum PointerButton {
    Left,
    Right,
}

#[derive(Clone, Default)]
pub(super) struct PointerClick(Rc<Cell<Option<(u32, PointerButton)>>>);

impl PointerClick {
    pub(super) fn press(&self, info: PointerEventInfo) -> Option<PointerButton> {
        let button = if info.is_right_button_pressed {
            Some(PointerButton::Right)
        } else if info.is_left_button_pressed {
            Some(PointerButton::Left)
        } else {
            None
        };
        self.0.set(button.map(|button| (info.pointer_id, button)));
        button
    }

    pub(super) fn release(&self, info: PointerEventInfo) -> Option<PointerButton> {
        let (pointer, button) = self.0.get()?;
        let is_pressed = match button {
            PointerButton::Left => info.is_left_button_pressed,
            PointerButton::Right => info.is_right_button_pressed,
        };
        if pointer != info.pointer_id || is_pressed {
            return None;
        }
        self.cancel();
        Some(button)
    }

    pub(super) fn cancel(&self) {
        self.0.set(None);
    }
}

/// 菜单在触发它的鼠标按钮松开后弹出，避免那次松开落进新打开的菜单。
pub(in crate::explorer) fn with_pointer_click(
    border: Border,
    on_click: impl Fn(PointerButton) + 'static,
) -> Border {
    let click = PointerClick::default();
    let press = click.clone();
    let release = click.clone();
    cancel_pointer_click(
        border
            .on_pointer_pressed(move |info| {
                let _ = press.press(info);
            })
            .on_pointer_released(move |info| {
                if let Some(button) = release.release(info) {
                    on_click(button);
                }
            })
            .on_pointer_exited({
                let click = click.clone();
                move |_| click.cancel()
            }),
        click,
    )
}

pub(super) fn cancel_pointer_click(border: Border, click: PointerClick) -> Border {
    let canceled = click.clone();
    border
        .on_pointer_capture_lost(move || click.cancel())
        .on_pointer_canceled(move || canceled.cancel())
}
