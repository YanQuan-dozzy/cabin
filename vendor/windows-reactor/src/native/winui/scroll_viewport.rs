//! [cabin patch] Read scroll offsets on the UI thread and restore after XAML lays out the content.

use super::*;
use crate::reference::{ScrollViewportTracker, TrackedScrollViewport};

pub(super) struct ScrollViewportObservation {
    state: Rc<ViewportState>,
    work: UiCallback,
    _properties: Vec<PropertyChangedRevoker>,
    _layout: windows_core::EventRevoker,
}

struct ViewportState {
    viewer: native::IScrollViewer,
    element: native::IUIElement,
    framework: native::IFrameworkElement,
    tracker: Rc<TrackedScrollViewport>,
    binding: u64,
    queued: Cell<bool>,
    layout_epoch: Cell<u64>,
    requested_layout: Cell<Option<u64>>,
    range_confirmation: Cell<RangeConfirmation>,
    range: Cell<Option<([f64; 2], [f64; 2])>>,
    attempts: Cell<u8>,
}

type ViewportRange = ([f64; 2], [f64; 2]);

#[derive(Clone, Copy, Default)]
struct RangeConfirmation {
    observation: Option<(u64, ViewportRange)>,
    confirmed: bool,
    layouts: u8,
}

impl RangeConfirmation {
    fn observe(&mut self, epoch: u64, range: ViewportRange) -> bool {
        const MAX_LAYOUTS: u8 = 4;
        if self.observation.is_some_and(|(previous, _)| previous == epoch) {
            return self.confirmed && self.observation == Some((epoch, range));
        }
        self.layouts = self.layouts.saturating_add(1);
        self.confirmed = self.layouts >= MAX_LAYOUTS
            || self.observation.is_some_and(|(_, previous)| previous == range);
        self.observation = Some((epoch, range));
        self.confirmed
    }
}

impl ScrollViewportObservation {
    pub(super) fn new(viewer: &native::ScrollViewer, tracker: &ScrollViewportTracker) -> windows_core::Result<Self> {
        let tracker = tracker.state().clone();
        let binding = tracker.binding.get().wrapping_add(1);
        let state = Rc::new(ViewportState {
            viewer: viewer.cast()?,
            element: viewer.cast()?,
            framework: viewer.cast()?,
            tracker,
            binding,
            queued: Cell::new(false),
            layout_epoch: Cell::new(0),
            requested_layout: Cell::new(None),
            range_confirmation: Cell::new(RangeConfirmation::default()),
            range: Cell::new(None),
            attempts: Cell::new(0),
        });
        let dispatcher = native::DispatcherQueue::GetForCurrentThread()?;
        let layout = state.framework.LayoutUpdated(local::handler({
            let state = Rc::downgrade(&state);
            move |_, _| {
                if let Some(state) = state.upgrade() {
                    if state.is_current() && state.tracker.can_clamp.get() {
                        state.layout_epoch.set(state.layout_epoch.get().wrapping_add(1));
                    }
                    if state.tracker.pending.get().is_some() || state.tracker.latest.get().is_none() {
                        state.wake();
                    }
                }
            }
        }))?;
        let changed = native::DependencyPropertyChangedCallback::new(local::handler({
            let state = Rc::downgrade(&state);
            move |_, _| {
                if let Some(state) = state.upgrade() {
                    // Capture at the scroll event so switching tabs can read the latest offset
                    // even before the dispatcher runs the pending layout work.
                    state.sample();
                    if state.tracker.pending.get().is_some() {
                        state.wake();
                    }
                }
            }
        }));
        let object = viewer.cast::<native::DependencyObject>()?;
        let mut properties = Vec::new();
        for property in native::ScrollViewer::offset_properties()? {
            let token = object.RegisterPropertyChangedCallback(&property, &changed)?;
            properties.push(PropertyChangedRevoker { object: object.clone(), property, token });
        }
        let work = UiCallback::new(&dispatcher, {
            let state = Rc::downgrade(&state);
            move || {
                if let Some(state) = state.upgrade() {
                    state.queued.set(false);
                    if state.restore() {
                        state.wake();
                    }
                }
            }
        });
        let wake = {
            let state = Rc::downgrade(&state);
            let work = work.clone();
            Callback::new(move |()| {
                if let Some(state) = state.upgrade() {
                    if !state.queued.replace(true) && !matches!(work.try_wake(), Ok(true)) {
                        state.queued.set(false);
                    }
                }
            })
        };
        state.tracker.binding.set(binding);
        state.tracker.latest.set(None);
        state.tracker.wake.replace(Some(wake));
        state.wake();
        Ok(Self { state, work, _properties: properties, _layout: layout })
    }
}

impl Drop for ScrollViewportObservation {
    fn drop(&mut self) {
        if self.state.tracker.binding.get() == self.state.binding {
            self.state.tracker.wake.borrow_mut().take();
        }
        self.work.clone().cancel();
    }
}

impl ViewportState {
    fn is_current(&self) -> bool {
        self.tracker.active.get() && self.tracker.binding.get() == self.binding
    }

    fn wake(&self) {
        if self.is_current() {
            if let Some(wake) = self.tracker.wake.borrow().as_ref() {
                wake.call(());
            }
        }
    }

    fn sample(&self) {
        if self.is_current() {
            if let Ok(offset) = self.viewer.offsets() {
                self.tracker.latest.set(Some(offset));
            }
        }
    }

    fn request_layout(&self, epoch: u64) {
        if self.requested_layout.replace(Some(epoch)) != Some(epoch) {
            let _ = self.element.invalidate_measure();
        }
    }

    fn restore(&self) -> bool {
        if !self.is_current() || !self.framework.IsLoaded().unwrap_or(false) {
            return false;
        }
        let Ok((offset, size, limit)) = self.viewer.viewport() else { return false };
        if !size.into_iter().all(|value| value.is_finite() && value > 0.0)
            || !limit.into_iter().all(|value| value.is_finite() && value >= 0.0)
        {
            return false;
        }
        self.tracker.latest.set(Some(offset));
        let Some(wanted) = self.tracker.pending.get() else { return false };
        // A directory enumeration or restarted search can replace the current extent
        // entirely. Positive offsets apply only to the final result set.
        let layout_epoch = self.layout_epoch.get();
        if wanted != [0.0; 2] {
            if !self.tracker.can_clamp.get() {
                return false;
            }
            if layout_epoch == 0 {
                // A completed query can republish the same partial entries and leave the
                // visual tree unchanged. Ask XAML to measure before accepting its range.
                self.request_layout(layout_epoch);
                return false;
            }
        }
        let target = [wanted[0].clamp(0.0, limit[0]), wanted[1].clamp(0.0, limit[1])];
        let range_changed = self.range.replace(Some((size, limit))) != Some((size, limit));
        if range_changed {
            self.attempts.set(0);
        }
        if target != wanted {
            let mut confirmation = self.range_confirmation.get();
            let confirmed = confirmation.observe(layout_epoch, (size, limit));
            self.range_confirmation.set(confirmation);
            if !confirmed {
                // Dispatcher callbacks alone cannot distinguish an unchanged intermediate
                // extent from a real short list. Require another native layout observation.
                self.request_layout(layout_epoch);
                return false;
            }
        }
        let x = ((offset[0] - target[0]).abs() > 0.5).then_some(target[0]);
        let y = ((offset[1] - target[1]).abs() > 0.5).then_some(target[1]);
        if x.is_none() && y.is_none() {
            self.tracker.pending.set(None);
            return false;
        }
        let attempts = self.attempts.get();
        if attempts >= 3 {
            self.tracker.pending.set(None);
            return false;
        }
        self.attempts.set(attempts + 1);
        let _ = self.viewer.change_view_without_animation(x, y);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::RangeConfirmation;

    #[test]
    fn dispatcher_retries_cannot_confirm_a_virtual_extent_without_another_layout() {
        let viewport = [400.0, 600.0];
        let initial = (viewport, [0.0, 0.0]);
        let measured = (viewport, [0.0, 280.0]);
        let mut confirmation = RangeConfirmation::default();
        assert!(!confirmation.observe(1, initial));
        assert!(!confirmation.observe(1, initial));
        assert!(!confirmation.observe(2, measured));
        assert!(confirmation.observe(3, measured));
    }
}
