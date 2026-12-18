//! Pointer capture keeps the tab gesture independent of Windows data transfer.

use super::{bindings as native, local, *};
use super::tab_drag_preview::TabDragPreview;

const DRAG_THRESHOLD_DIP: f32 = 4.0;
const VK_ESCAPE: i32 = 0x1b;

pub(crate) enum DropTarget {
    Outside(ScreenPoint),
    Reorder { anchor: IInspectable, before: bool },
}

pub(crate) struct TabDragHandlers {
    state: Rc<RefCell<Option<Gesture>>>,
    _pointer: Vec<PointerRegistration>,
}

impl TabDragHandlers {
    pub(crate) fn attach(
        tab: &native::TabView,
        complete: impl Fn(IInspectable, DropTarget) + 'static,
    ) -> windows_core::Result<Self> {
        let element = tab.cast::<native::UIElement>()?;
        let state = Rc::new(RefCell::new(None::<Gesture>));
        let mut pointer = Vec::with_capacity(5);

        let press_state = Rc::clone(&state);
        let press_tab = tab.clone();
        let press_element = element.clone();
        pointer.push(PointerRegistration::attach(
            &element,
            native::UIElement::PointerPressedEvent()?,
            move |args| {
                let Some(gesture) = start(&press_tab, &press_element, args) else { return };
                let previous = press_state.borrow_mut().replace(gesture);
                if let Some(previous) = previous {
                    previous.release_capture();
                }
            },
        )?);

        let move_state = Rc::clone(&state);
        let move_element = element.clone();
        pointer.push(PointerRegistration::attach(
            &element,
            native::UIElement::PointerMovedEvent()?,
            move |args| {
                let _ = moved(&move_state, &move_element, args);
            },
        )?);

        let release_state = Rc::clone(&state);
        let release_tab = tab.clone();
        let release_element = element.clone();
        pointer.push(PointerRegistration::attach(
            &element,
            native::UIElement::PointerReleasedEvent()?,
            move |args| {
                let Some(gesture) = released(&release_state, &release_element, args) else { return };
                let target = if escape_down() {
                    None
                } else {
                    drop_target(&release_tab, &release_element, args, &gesture)
                };
                gesture.release_capture();
                let _ = args.SetHandled(true);
                let item = gesture.item.clone();
                drop(gesture);
                if let Some(target) = target {
                    complete(item, target);
                }
            },
        )?);

        let lost_state = Rc::clone(&state);
        let lost_element = element.clone();
        pointer.push(PointerRegistration::attach(
            &element,
            native::UIElement::PointerCaptureLostEvent()?,
            move |args| {
                if let Ok(id) = args.GetCurrentPoint(&lost_element).and_then(|point| point.PointerId()) {
                    cancel_after_routing(&lost_state, id);
                }
            },
        )?);

        let canceled_state = Rc::clone(&state);
        let canceled_element = element.clone();
        pointer.push(PointerRegistration::attach(
            &element,
            native::UIElement::PointerCanceledEvent()?,
            move |args| {
                if let Ok(id) = args.GetCurrentPoint(&canceled_element).and_then(|point| point.PointerId()) {
                    cancel(&canceled_state, Some(id));
                }
            },
        )?);

        Ok(Self { state, _pointer: pointer })
    }
}

impl Drop for TabDragHandlers {
    fn drop(&mut self) {
        cancel(&self.state, None);
    }
}

struct PointerRegistration {
    element: native::UIElement,
    event: IInspectable,
    handler: windows_reference::IReference<native::PointerEventHandler>,
}

impl PointerRegistration {
    fn attach(
        element: &native::UIElement,
        event: IInspectable,
        callback: impl Fn(&native::PointerRoutedEventArgs) + 'static,
    ) -> windows_core::Result<Self> {
        let delegate = native::PointerEventHandler::new(local::handler(
            move |_, args: windows_core::InRef<'_, native::PointerRoutedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    callback(args);
                }
            },
        ));
        // ListViewItem and its template can mark a routed event handled first.
        // AddHandler takes an Object and unwraps IReference<PointerEventHandler>.
        let handler = windows_reference::IReference::from(delegate);
        element.AddPointerHandler(&event, &handler)?;
        Ok(Self { element: element.clone(), event, handler })
    }
}

#[cfg(feature = "test")]
pub fn verify_tab_drag_handler_boxing() {
    type BoxedHandler = windows_reference::IReference<native::PointerEventHandler>;
    // WinUI unboxes this parameter by its WinRT parameterized IID. A delegate's ABI
    // signature includes the delegate wrapper, unlike a plain COM interface signature.
    assert_eq!(
        BoxedHandler::IID,
        windows_core::GUID::from_u128(0xa136a7c3_b398_5438_95ce_2b47b9052db6)
    );
    let delegate = native::PointerEventHandler::new(|_, _| {});
    let object: IInspectable = BoxedHandler::from(delegate.clone()).into();
    let recovered = object
        .cast::<BoxedHandler>()
        .and_then(|handler| handler.Value())
        .expect("WinUI must be able to query and unbox the pointer handler");
    assert_eq!(recovered, delegate);
}

impl Drop for PointerRegistration {
    fn drop(&mut self) {
        let _ = self.element.RemovePointerHandler(&self.event, &self.handler);
    }
}

#[derive(Clone)]
struct Gesture {
    item: IInspectable,
    element: native::UIElement,
    pointer: native::Pointer,
    id: u32,
    identity: Rc<()>,
    pressed_at: native::Point,
    feedback: Option<Rc<DragFeedback>>,
}

impl Gesture {
    fn has_capture(&self) -> bool {
        self.element.has_pointer_capture(self.id)
    }

    fn release_capture(&self) {
        if self.feedback.is_some() {
            let _ = self.element.ReleasePointerCapture(&self.pointer);
        }
    }
}

struct DragFeedback {
    preview: Option<TabDragPreview>,
    _escape: Option<windows_core::EventRevoker>,
}

impl DragFeedback {
    fn new(
        state: &Rc<RefCell<Option<Gesture>>>,
        element: &native::UIElement,
        item: &IInspectable,
    ) -> Self {
        let root = element
            .XamlRoot()
            .and_then(|root| root.Content())
            .unwrap_or_else(|_| element.clone());
        let state = Rc::downgrade(state);
        // Subscribe at the root while capture is held so Escape also works from an editor.
        let escape = root.PreviewKeyDown(local::handler(
            move |_, args: windows_core::InRef<'_, native::KeyRoutedEventArgs>| {
                let (Some(args), Some(state)) = (args.as_ref(), state.upgrade()) else {
                    return;
                };
                if args.Key().ok() == Some(native::VirtualKey::Escape) && cancel(&state, None) {
                    let _ = args.SetHandled(true);
                }
            },
        )).ok();
        let preview = screen_point().and_then(|point| {
            let title = tab_title(item).unwrap_or_default();
            TabDragPreview::new(&title, point).ok()
        });
        Self { preview, _escape: escape }
    }

    fn move_preview(&self) {
        if let (Some(preview), Some(point)) = (&self.preview, screen_point()) {
            preview.move_to(point);
        }
    }
}

fn start(
    tab: &native::TabView,
    element: &native::UIElement,
    args: &native::PointerRoutedEventArgs,
) -> Option<Gesture> {
    let point = args.GetCurrentPoint(element).ok()?;
    if !point.Properties().ok()?.IsLeftButtonPressed().ok()? {
        return None;
    }
    let origin = args.cast::<native::IRoutedEventArgs>().ok()?.OriginalSource().ok()?;
    let (item, tab_element, _) = tab_at_pointer(tab, args)?;
    // The close button still owns its entire press, including its child icon.
    let item_node = item.cast::<native::DependencyObject>().ok()?;
    if !contains_press(&item_node, &origin) {
        return None;
    }
    Some(Gesture {
        item,
        element: tab_element,
        pointer: args.Pointer().ok()?,
        id: point.PointerId().ok()?,
        identity: Rc::new(()),
        pressed_at: point.Position().ok()?,
        feedback: None,
    })
}

fn contains_press(element: &native::DependencyObject, origin: &IInspectable) -> bool {
    if element.cast::<native::ButtonBase>().is_ok() {
        return false;
    }
    if element.cast::<IInspectable>().is_ok_and(|value| &value == origin) {
        return true;
    }
    let Ok(count) = native::VisualTreeHelper::GetChildrenCount(element) else {
        return false;
    };
    (0..count).any(|index| {
        native::VisualTreeHelper::GetChild(element, index)
            .is_ok_and(|child| contains_press(&child, origin))
    })
}

fn moved(
    state: &Rc<RefCell<Option<Gesture>>>,
    element: &native::UIElement,
    args: &native::PointerRoutedEventArgs,
) -> windows_core::Result<()> {
    let point = args.GetCurrentPoint(element)?;
    let id = point.PointerId()?;
    let Some(gesture) = state.borrow().as_ref().filter(|g| g.id == id).cloned() else {
        return Ok(());
    };
    if escape_down() || !point.Properties()?.IsLeftButtonPressed()? {
        cancel(state, Some(id));
        return Ok(());
    }
    if let Some(feedback) = &gesture.feedback {
        feedback.move_preview();
    } else {
        let point = point.Position()?;
        if (point.x - gesture.pressed_at.x).abs() < DRAG_THRESHOLD_DIP
            && (point.y - gesture.pressed_at.y).abs() < DRAG_THRESHOLD_DIP
        {
            return Ok(());
        }
        // The item may already own capture for WinUI's pressed state.
        if !gesture.element.CapturePointer(&gesture.pointer)? && !gesture.has_capture() {
            cancel(state, Some(id));
            return Ok(());
        }
        // Construct the native preview outside the borrow because showing it can dispatch events.
        let feedback = Rc::new(DragFeedback::new(state, element, &gesture.item));
        let stored = {
            let mut state = state.borrow_mut();
            if let Some(current) = state
                .as_mut()
                .filter(|current| Rc::ptr_eq(&current.identity, &gesture.identity))
            {
                current.feedback = Some(Rc::clone(&feedback));
                true
            } else {
                false
            }
        };
        if !stored {
            let _ = gesture.element.ReleasePointerCapture(&gesture.pointer);
        }
    }
    args.SetHandled(true)
}

fn released(
    state: &RefCell<Option<Gesture>>,
    element: &native::UIElement,
    args: &native::PointerRoutedEventArgs,
) -> Option<Gesture> {
    let point = args.GetCurrentPoint(element).ok()?;
    let id = point.PointerId().ok()?;
    if point.Properties().ok()?.IsLeftButtonPressed().ok()? {
        return None;
    }
    let mut state = state.borrow_mut();
    if state.as_ref()?.id != id {
        return None;
    }
    state.take().filter(|gesture| gesture.feedback.is_some())
}

fn cancel(state: &RefCell<Option<Gesture>>, pointer_id: Option<u32>) -> bool {
    let gesture = {
        let mut state = state.borrow_mut();
        if pointer_id.is_some_and(|id| state.as_ref().is_some_and(|g| g.id != id)) {
            return false;
        }
        state.take()
    };
    if let Some(gesture) = gesture {
        gesture.release_capture();
        gesture.feedback.is_some()
    } else {
        false
    }
}

fn cancel_after_routing(state: &Rc<RefCell<Option<Gesture>>>, id: u32) {
    let identity = state
        .borrow()
        .as_ref()
        .filter(|gesture| gesture.id == id)
        .map(|gesture| Rc::clone(&gesture.identity));
    let (Some(identity), Ok(dispatcher)) = (identity, native::DispatcherQueue::GetForCurrentThread()) else {
        return;
    };
    let state = Rc::downgrade(state);
    // ListViewItem may release capture before its PointerReleased bubbles to the TabView.
    let handler = native::DispatcherQueueHandler::new(local::task(move || {
        let Some(state) = state.upgrade() else { return };
        let gesture = state
            .borrow()
            .as_ref()
            .filter(|gesture| Rc::ptr_eq(&gesture.identity, &identity))
            .cloned();
        if gesture.is_some_and(|gesture| !gesture.has_capture()) {
            cancel(&state, Some(id));
        }
    }));
    let _ = dispatcher.TryEnqueueWithPriority(native::DispatcherQueuePriority::Normal, &handler);
}

fn drop_target(
    tab: &native::TabView,
    element: &native::UIElement,
    args: &native::PointerRoutedEventArgs,
    gesture: &Gesture,
) -> Option<DropTarget> {
    let mut index = 0;
    if !tab.TabItems().ok()?.IndexOf(&gesture.item, &mut index).ok()? {
        return None;
    }
    let local = args.GetCurrentPoint(element).ok()?.Position().ok()?;
    let frame = element.cast::<native::IFrameworkElement>().ok()?;
    if contains(local, frame.ActualWidth().ok()?, frame.ActualHeight().ok()?) {
        let (anchor, _, before) = tab_at_pointer(tab, args)?;
        return (anchor != gesture.item).then_some(DropTarget::Reorder { anchor, before });
    }
    screen_point().map(DropTarget::Outside)
}

fn tab_at_pointer(
    tab: &native::TabView,
    args: &native::PointerRoutedEventArgs,
) -> Option<(IInspectable, native::UIElement, bool)> {
    tab.TabItems().ok()?.into_iter().find_map(|item| {
        let element = item.cast::<native::UIElement>().ok()?;
        let frame = item.cast::<native::IFrameworkElement>().ok()?;
        let local = args.GetCurrentPoint(&element).ok()?.Position().ok()?;
        let width = frame.ActualWidth().ok()?;
        let height = frame.ActualHeight().ok()?;
        contains(local, width, height).then_some((item, element, f64::from(local.x) < width * 0.5))
    })
}

fn contains(point: native::Point, width: f64, height: f64) -> bool {
    (0.0..width).contains(&f64::from(point.x)) && (0.0..height).contains(&f64::from(point.y))
}

fn escape_down() -> bool {
    unsafe { native::GetAsyncKeyState(VK_ESCAPE) < 0 }
}

fn screen_point() -> Option<ScreenPoint> {
    let mut point = native::POINT::default();
    // Physical coordinates remain accurate under capture on a monitor with different DPI.
    unsafe { native::GetPhysicalCursorPos(&mut point) }
        .as_bool()
        .then_some(ScreenPoint::new(point.x, point.y))
}

fn tab_title(item: &IInspectable) -> Option<String> {
    let property = native::TabViewItem::HeaderProperty().ok()?;
    let value = item.cast::<native::IDependencyObject>().ok()?.GetValue(&property).ok()?;
    let text = value.cast::<windows_reference::IReference<HSTRING>>().ok()?.Value().ok()?;
    Some(text.to_string_lossy())
}
