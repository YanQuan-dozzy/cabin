//! File drag observation on native tab headers.

use super::{bindings as native, local, *};

pub(crate) struct TabFileHoverHandlers {
    element: native::IUIElement,
    _events: [windows_core::EventRevoker; 4],
}

impl TabFileHoverHandlers {
    pub(crate) fn attach(
        item: &native::TabViewItem,
        notify: impl Fn(bool) + 'static,
    ) -> windows_core::Result<Self> {
        let element = item.cast::<native::IUIElement>()?;
        let state = Rc::new(Hover {
            inside: Cell::new(false),
            leave_pending: Cell::new(false),
            notify,
        });
        let enter = Rc::clone(&state);
        let over = Rc::clone(&state);
        let leave = Rc::clone(&state);
        let events = [
            element.DragEnter(local::handler(
                move |_, args: Ref<'_, native::DragEventArgs>| enter.over(args),
            ))?,
            element.DragOver(local::handler(
                move |_, args: Ref<'_, native::DragEventArgs>| over.over(args),
            ))?,
            element.DragLeave(local::handler(move |_, _| leave.schedule_leave()))?,
            element.Drop(local::handler(move |_, args: Ref<'_, native::DragEventArgs>| {
                if let Some(args) = args.as_ref() {
                    let _ = args.SetAcceptedOperation(native::DataPackageOperation::None);
                }
                state.leave_pending.set(false);
                state.set_inside(false);
            }))?,
        ];
        element.SetAllowDrop(true)?;
        Ok(Self { element, _events: events })
    }
}

impl Drop for TabFileHoverHandlers {
    fn drop(&mut self) {
        let _ = self.element.SetAllowDrop(false);
    }
}

struct Hover<F> {
    inside: Cell<bool>,
    leave_pending: Cell<bool>,
    notify: F,
}

impl<F: Fn(bool) + 'static> Hover<F> {
    fn over(&self, args: Ref<'_, native::DragEventArgs>) {
        self.leave_pending.set(false);
        let Some(args) = args.as_ref() else {
            self.set_inside(false);
            return;
        };
        // Classify the same format that the destination list can extract.
        let storage = args.DataView().and_then(|data| data.ContainsStorageItems()).unwrap_or(false);
        // Dropping on the header must never claim the operation. The destination list
        // will apply its own drop policy after the user moves the drag there.
        let _ = args.SetAcceptedOperation(native::DataPackageOperation::None);
        self.set_inside(storage);
    }

    fn set_inside(&self, inside: bool) {
        if self.inside.replace(inside) != inside {
            (self.notify)(inside);
        }
    }

    fn schedule_leave(self: &Rc<Self>) {
        if !self.inside.get() || self.leave_pending.replace(true) {
            return;
        }
        let state = Rc::downgrade(self);
        // Crossing a template child can raise Leave and then Enter on the same
        // tab. Wait for both routed events before cancelling the dwell.
        let handler = native::DispatcherQueueHandler::new(local::task(move || {
            if let Some(state) = state.upgrade() {
                state.finish_leave();
            }
        }));
        let queued = native::DispatcherQueue::GetForCurrentThread().and_then(|queue| {
            queue.TryEnqueueWithPriority(native::DispatcherQueuePriority::Normal, &handler)
        });
        if !queued.unwrap_or(false) {
            self.finish_leave();
        }
    }

    fn finish_leave(&self) {
        if self.leave_pending.replace(false) {
            self.set_inside(false);
        }
    }
}
