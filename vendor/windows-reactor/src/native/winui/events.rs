use super::*;

// [cabin patch] Drop 可能已不含按键位。每条 UI 线程同时只有一个 OLE 手势，
// 进入 / 悬停时记录按钮，在异步读取 StorageItems 之前消费。
thread_local! {
    static RIGHT_FILE_DRAG: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn right_file_drag(args: &native::DragEventArgs, entering: bool, dropping: bool) -> Result<bool, WinUiError> {
    const RIGHT: u32 = 32;
    const LEFT: u32 = 8;
    let keys = args.Modifiers()?;
    // SAFETY: 仅采样物理右键。跨线程 OLE 源的修饰键有时不带按键位。
    let right = keys & RIGHT != 0 || unsafe { native::GetAsyncKeyState(0x02) < 0 };
    Ok(RIGHT_FILE_DRAG.with(|last| {
        // 最后一次 DragOver 可能已经松键，不能抹掉右拖，否则会误执行默认移动。
        // 新进入或明确的左拖必须断开上一次取消手势的状态。
        let active = right || (!entering && last.get() && keys & LEFT == 0);
        last.set(!dropping && active);
        active
    }))
}

impl WinUiAdapter {
    pub(super) fn dispatch<T: EventArg>(
        event: &Rc<RefCell<NativeValueEvent<T>>>,
        event_queue: &Rc<NativeEventQueue>,
        object: ObjectId,
        event_id: EventId,
        observation: Option<Observation>,
        value: T::Native,
    ) {
        let queued = event.borrow().handler(value).map(|handler| QueuedEvent {
            object,
            event: event_id,
            handler,
        });
        event_queue.queue(observation, queued);
    }

    pub(super) fn drag_kind(
        args: Ref<native::DragEventArgs>,
        policy: &Rc<RefCell<Option<Rc<DragDropPolicy>>>>,
        entering: bool,
    ) -> Result<DragKind, WinUiError> {
        let args = args.unwrap();
        let data = args.DataView()?;
        let policy = policy.borrow();
        let kind = Self::data_drag_kind(&data)?;
        let right = kind == DragKind::StorageItems && policy.as_ref().is_some_and(|p| p.file_shortcuts.is_some())
            && right_file_drag(args, entering, false)?;
        let shortcut = !right && Self::shortcut_requested(args, policy.as_deref(), kind)?;
        if Self::reject_drag(args, &data, policy.as_deref(), shortcut || right)? {
            args.DragUIOverride()?.SetIsCaptionVisible(false)?;
            return Ok(DragKind::Unsupported);
        }
        let action = Self::drop_action(args, policy.as_deref(), kind, shortcut, right)?;
        args.SetAcceptedOperation(action.as_ref().map_or(native::DataPackageOperation::None, |action| {
            Self::native_drag_operation(action.operation)
        }))?;
        let ui = args.DragUIOverride()?;
        if let Some(caption) = action.as_ref().and_then(|action| action.caption.as_deref()) {
            ui.SetCaption(caption)?;
            ui.SetIsCaptionVisible(true)?;
        } else {
            ui.SetIsCaptionVisible(false)?;
        }
        Ok(if action.is_some() { kind } else { DragKind::Unsupported })
    }

    fn data_drag_kind(data: &native::DataPackageView) -> Result<DragKind, WinUiError> {
        Ok(if data.ContainsStorageItems()? {
            DragKind::StorageItems
        } else if data.Contains("Text")? {
            DragKind::Text
        } else {
            DragKind::Unsupported
        })
    }

    fn shortcut_requested(
        args: &native::DragEventArgs,
        policy: Option<&DragDropPolicy>,
        kind: DragKind,
    ) -> Result<bool, WinUiError> {
        if kind != DragKind::StorageItems || policy.and_then(|policy| policy.file_shortcuts).is_none() {
            return Ok(false);
        }
        const SHIFT: u32 = 1;
        const CONTROL: u32 = 2;
        const ALT: u32 = 4;
        let keys = args.Modifiers()?;
        Ok(keys & ALT != 0 || keys & (SHIFT | CONTROL) == (SHIFT | CONTROL))
    }

    fn drop_action(
        args: &native::DragEventArgs,
        policy: Option<&DragDropPolicy>,
        kind: DragKind,
        shortcut: bool,
        right: bool,
    ) -> Result<Option<DragDropAction>, WinUiError> {
        let Some(action) = policy.and_then(|policy| policy.action(kind)) else {
            return Ok(None);
        };
        if right {
            // 菜单稍后才执行。此时报告 Move 可能使来源在用户取消之前删除原件。
            let allowed = args.AllowedOperations()?;
            let operation = if allowed.contains(native::DataPackageOperation::Copy) {
                DragDropOperation::Copy
            } else if allowed.contains(native::DataPackageOperation::Link)
                && policy.and_then(|p| p.file_shortcuts) == Some(true)
            {
                DragDropOperation::Link
            } else {
                return Ok(None);
            };
            return Ok(Some(DragDropAction::new(operation).caption("选择操作")));
        }
        if shortcut {
            // 来源不允许 Link 时拒绝，这一手势不能悄悄变成复制或移动。
            if policy.and_then(|policy| policy.file_shortcuts) != Some(true)
                || !args.AllowedOperations()?.contains(native::DataPackageOperation::Link)
            {
                return Ok(None);
            }
            return Ok(Some(DragDropAction::new(DragDropOperation::Link).caption("创建快捷方式")));
        }
        Ok(Some(action.clone()))
    }

    fn reject_drag(
        args: &native::DragEventArgs,
        data: &native::DataPackageView,
        policy: Option<&DragDropPolicy>,
        shortcut: bool,
    ) -> Result<bool, WinUiError> {
        let Some((name, value)) = policy.and_then(|policy| policy.rejected_data_property.as_ref())
        else {
            return Ok(false);
        };
        // 具体落点（例如子目录）优先于背景，外层不能改写已经接受或拒绝的操作。
        args.SetHandled(true)?;
        if !shortcut && data.StringProperty(name).is_ok_and(|source| {
            source
                .to_string_lossy()
                .split('\0')
                .any(|item| item == value.as_ref())
        }) {
            args.SetAcceptedOperation(native::DataPackageOperation::None)?;
            return Ok(true);
        }
        Ok(false)
    }

    pub(super) fn dispatch_dropped_data(
        event: &Rc<RefCell<NativeDroppedDataEvent>>,
        event_queue: &Rc<NativeEventQueue>,
        object: ObjectId,
        event_id: EventId,
        observation: Option<Observation>,
        args: Ref<native::DragEventArgs>,
        policy: &Rc<RefCell<Option<Rc<DragDropPolicy>>>>,
    ) -> Result<(), WinUiError> {
        let args = args.unwrap();
        let data = args.DataView()?;
        let policy = policy.borrow();
        let kind = Self::data_drag_kind(&data)?;
        // 修饰键随 Drop 事件读取，不能等 StorageItems 的异步回调再读。
        let right = kind == DragKind::StorageItems && policy.as_ref().is_some_and(|p| p.file_shortcuts.is_some())
            && right_file_drag(args, false, true)?;
        let shortcut = !right && Self::shortcut_requested(args, policy.as_deref(), kind)?;
        if Self::reject_drag(args, &data, policy.as_deref(), shortcut || right)? {
            return Ok(());
        }
        let action = Self::drop_action(args, policy.as_deref(), kind, shortcut, right)?;
        let Some(action) = action else {
            args.SetAcceptedOperation(native::DataPackageOperation::None)?;
            Self::dispatch(
                event,
                event_queue,
                object,
                event_id,
                observation,
                DroppedData::Unsupported,
            );
            return Ok(());
        };
        args.SetAcceptedOperation(Self::native_drag_operation(action.operation))?;
        let deferral = args.GetDeferral()?;
        let subscription = event.borrow().subscription.clone();
        let result = Arc::new(Mutex::new(None::<windows_core::Result<DroppedData>>));
        let result_for_handler = Arc::clone(&result);
        let event_queue = Rc::clone(event_queue);
        let deferral_for_handler = deferral.clone();
        let callback = UiCallback::once(move || {
            // The drag source owns the data and can fail or disconnect before it is read.
            let value = result_for_handler
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .unwrap_or(DroppedData::Unsupported);
            if let Some(subscription) = subscription {
                event_queue.queue(
                    observation,
                    Some(QueuedEvent {
                        object,
                        event: event_id,
                        handler: subscription.handler(value),
                    }),
                );
            }
            _ = deferral_for_handler.Complete();
        })?;
        match kind {
            DragKind::StorageItems => {
                let right_operations = if right {
                    let allowed = args.AllowedOperations()?;
                    Some((
                        allowed.contains(native::DataPackageOperation::Copy),
                        allowed.contains(native::DataPackageOperation::Move),
                        allowed.contains(native::DataPackageOperation::Link)
                            && policy.as_ref().and_then(|p| p.file_shortcuts) == Some(true),
                    ))
                } else {
                    None
                };
                let operation = data.GetStorageItemsAsync()?;
                let completion = callback.clone();
                let completion_deferral = deferral.clone();
                if let Err(error) = operation.when(move |items| {
                    let value = items.and_then(|items| {
                        let mut dropped = Vec::with_capacity(items.Size()? as usize);
                        for index in 0..items.Size()? {
                            let item = items.GetAt(index)?;
                            dropped.push(DroppedStorageItem {
                                name: item.Name()?,
                                path: item.Path()?,
                            });
                        }
                        Ok(if let Some((copy, move_items, link)) = right_operations {
                            DroppedData::RightDragItems { items: dropped, copy, move_items, link }
                        } else if shortcut {
                            DroppedData::ShortcutItems(dropped)
                        } else {
                            DroppedData::StorageItems(dropped)
                        })
                    });
                    *result.lock().unwrap() = Some(value);
                    if !matches!(completion.try_wake(), Ok(true)) {
                        _ = completion_deferral.Complete();
                    }
                }) {
                    callback.cancel();
                    deferral.Complete()?;
                    return Err(error.into());
                }
            }
            DragKind::Text => {
                let operation = data.GetTextAsync()?;
                let completion = callback.clone();
                let completion_deferral = deferral.clone();
                if let Err(error) = operation.when(move |value| {
                    *result.lock().unwrap() =
                        Some(value.map(|value| DroppedData::Text(value.to_string_lossy())));
                    if !matches!(completion.try_wake(), Ok(true)) {
                        _ = completion_deferral.Complete();
                    }
                }) {
                    callback.cancel();
                    deferral.Complete()?;
                    return Err(error.into());
                }
            }
            DragKind::Unsupported => unreachable!(),
        }
        Ok(())
    }

    fn native_drag_operation(value: DragDropOperation) -> native::DataPackageOperation {
        match value {
            DragDropOperation::Copy => native::DataPackageOperation::Copy,
            DragDropOperation::Move => native::DataPackageOperation::Move,
            DragDropOperation::Link => native::DataPackageOperation::Link,
        }
    }

    pub(super) fn handle_selection_changed(
        event: &Rc<RefCell<NativeSelectionEvent>>,
        event_queue: &Rc<NativeEventQueue>,
        object: ObjectId,
        event_id: EventId,
        selected: windows_core::Result<IInspectable>,
        payload_property: PropertyId,
    ) {
        let selected = match selected {
            Ok(selected) => Some(selected),
            Err(error) if error.code().is_ok() => None,
            Err(error) => panic!("{error:?}"),
        };
        let selected_object = selected
            .as_ref()
            .and_then(|selected| event_queue.item_object(object, selected));
        let observation = Observation::SetSelection {
            object,
            selected: match (&selected, selected_object) {
                (_, Some(item)) => ObservedSelection::Item(item),
                (Some(_), None) => ObservedSelection::Untracked,
                (None, None) => ObservedSelection::Cleared,
            },
        };
        if !event_queue.reports(object, event_id) {
            return;
        }
        let value = selected.as_ref().and_then(|selected| {
            GeneratedHandle::selection_payload(payload_property, selected).unwrap()
        });
        let handler = event.borrow().handler(SelectionChange {
            item: selected_object,
            value,
        });
        event_queue.queue(
            Some(observation),
            handler.map(|handler| QueuedEvent {
                object,
                event: event_id,
                handler,
            }),
        );
    }

    pub(super) fn pointer_event_info(
        object: ObjectId,
        element: &native::UIElement,
        args: Ref<native::PointerRoutedEventArgs>,
        capture_on_press: Option<bool>,
        release_capture: bool,
        focus_on_release: bool,
        pending_focus_states: &Rc<RefCell<HashMap<ObjectId, ElementFocusState>>>,
    ) -> Result<PointerEventInfo, WinUiError> {
        let args = args.unwrap();
        let local = args.GetCurrentPoint(element)?;
        let local_position = local.Position()?;
        let window = args.GetCurrentPoint(None::<&native::UIElement>)?;
        let window_position = window.Position()?;
        let properties = local.Properties()?;
        let pointer_id = local.PointerId()?;
        let pointer = args.Pointer()?;
        let capture_succeeded = if capture_on_press == Some(true) {
            Some(element.CapturePointer(&pointer)?)
        } else {
            capture_on_press.map(|_| false)
        };
        let is_captured = element.has_pointer_capture(pointer_id);
        if release_capture {
            element.ReleasePointerCapture(&pointer)?;
        }

        if focus_on_release {
            let element = element.clone();
            let pending_focus_states = Rc::clone(pending_focus_states);
            let handler = native::DispatcherQueueHandler::new(local::task(move || {
                pending_focus_states
                    .borrow_mut()
                    .insert(object, ElementFocusState::Pointer);
                if !element.Focus(native::FocusState::Pointer).unwrap() {
                    pending_focus_states.borrow_mut().remove(&object);
                    return;
                }
                let cleanup_states = Rc::clone(&pending_focus_states);
                let cleanup = native::DispatcherQueueHandler::new(local::task(move || {
                    cleanup_states.borrow_mut().remove(&object);
                }));
                // The dispatcher rejects work only once it is shutting down.
                if !native::DispatcherQueue::GetForCurrentThread()
                    .unwrap()
                    .TryEnqueueWithPriority(native::DispatcherQueuePriority::Low, &cleanup)
                    .unwrap()
                {
                    pending_focus_states.borrow_mut().remove(&object);
                }
            }));
            // The focus request is dropped if the dispatcher is shutting down.
            native::DispatcherQueue::GetForCurrentThread()?
                .TryEnqueueWithPriority(native::DispatcherQueuePriority::Normal, &handler)?;
        }
        Ok(PointerEventInfo {
            x: f64::from(local_position.x),
            y: f64::from(local_position.y),
            window_x: f64::from(window_position.x),
            window_y: f64::from(window_position.y),
            pointer_id,
            modifiers: Self::input_modifiers_from_virtual_keys(args.KeyModifiers()?),
            capture_succeeded,
            is_captured,
            is_left_button_pressed: properties.IsLeftButtonPressed()?,
            is_right_button_pressed: properties.IsRightButtonPressed()?,
            is_middle_button_pressed: properties.IsMiddleButtonPressed()?,
        })
    }

    pub(super) fn wheel_event_info(args: &native::PointerRoutedEventArgs) -> Result<WheelEventInfo, WinUiError> {
        let properties = args.GetCurrentPoint(None::<&native::UIElement>)?.Properties()?;
        Ok(WheelEventInfo {
            delta: properties.MouseWheelDelta()?,
            horizontal: properties.IsHorizontalMouseWheel()?,
            modifiers: Self::input_modifiers_from_virtual_keys(args.KeyModifiers()?),
        })
    }

    fn input_modifiers() -> Result<InputModifiers, WinUiError> {
        let mut keys = [0u8; 256];
        if !unsafe { native::GetKeyboardState(keys.as_mut_ptr()) }.as_bool() {
            return Err(windows_core::Error::from_thread().into());
        }
        let mut modifiers = InputModifiers::NONE;
        if keys[0x10] & 0x80 != 0 {
            modifiers |= InputModifiers::SHIFT;
        }
        if keys[0x11] & 0x80 != 0 {
            modifiers |= InputModifiers::CONTROL;
        }
        if keys[0x12] & 0x80 != 0 {
            modifiers |= InputModifiers::ALT;
        }
        if keys[0x5b] & 0x80 != 0 || keys[0x5c] & 0x80 != 0 {
            modifiers |= InputModifiers::WINDOWS;
        }
        Ok(modifiers)
    }

    fn physical_key_status(value: native::CorePhysicalKeyStatus) -> PhysicalKeyStatus {
        PhysicalKeyStatus {
            repeat_count: value.repeat_count,
            scan_code: value.scan_code,
            is_extended: value.is_extended_key,
            is_menu_down: value.is_menu_key_down,
            was_down: value.was_key_down,
            is_released: value.is_key_released,
        }
    }

    pub(super) fn input_modifiers_from_virtual_keys(
        value: native::VirtualKeyModifiers,
    ) -> InputModifiers {
        let mut modifiers = InputModifiers::NONE;
        if value.contains(native::VirtualKeyModifiers::Shift) {
            modifiers |= InputModifiers::SHIFT;
        }
        if value.contains(native::VirtualKeyModifiers::Control) {
            modifiers |= InputModifiers::CONTROL;
        }
        if value.contains(native::VirtualKeyModifiers::Menu) {
            modifiers |= InputModifiers::ALT;
        }
        if value.contains(native::VirtualKeyModifiers::Windows) {
            modifiers |= InputModifiers::WINDOWS;
        }
        modifiers
    }

    pub(super) fn key_event_info(
        args: &native::KeyRoutedEventArgs,
    ) -> Result<KeyEventInfo, WinUiError> {
        Ok(KeyEventInfo {
            key: VirtualKey(args.Key()?.0 as u32),
            original_key: VirtualKey(args.OriginalKey()?.0 as u32),
            status: Self::physical_key_status(args.KeyStatus()?),
            modifiers: Self::input_modifiers()?,
        })
    }

    pub(super) fn character_event_info(
        args: &native::CharacterReceivedRoutedEventArgs,
    ) -> Result<CharacterEventInfo, WinUiError> {
        Ok(CharacterEventInfo {
            character: args.Character()?,
            status: Self::physical_key_status(args.KeyStatus()?),
            modifiers: Self::input_modifiers()?,
        })
    }

    pub(super) fn focus_event_info(
        object: ObjectId,
        element: &native::UIElement,
        args: Ref<native::RoutedEventArgs>,
        got_focus: bool,
        pending_focus_states: &Rc<RefCell<HashMap<ObjectId, ElementFocusState>>>,
    ) -> Result<FocusEventInfo, WinUiError> {
        let args = args.unwrap();
        let original = args.OriginalSource()?;
        let element_identity: &windows_core::IUnknown = element.into();
        let original_identity: &windows_core::IUnknown = (&original).into();
        let is_direct = element_identity == original_identity;
        let state = if got_focus {
            pending_focus_states.borrow_mut().remove(&object).unwrap_or(
                match element.FocusState()? {
                    native::FocusState::Pointer => ElementFocusState::Pointer,
                    native::FocusState::Keyboard => ElementFocusState::Keyboard,
                    native::FocusState::Programmatic => ElementFocusState::Programmatic,
                    _ => ElementFocusState::Unfocused,
                },
            )
        } else {
            ElementFocusState::Unfocused
        };
        Ok(FocusEventInfo { state, is_direct })
    }

    /// Records a native change Reactor caused through its own write, without a callback.
    pub(super) fn record(event_queue: &Rc<NativeEventQueue>, observation: Observation) {
        event_queue.push(NativeEvent::Record(observation));
    }

    pub(super) fn set_events(
        &mut self,
        object: ObjectId,
        set: &[Event],
        clear: &[EventId],
    ) -> Result<(), WinUiError> {
        let context = EventContext {
            event_queue: &self.event_queue,
            pending_focus_states: &self.pending_focus_states,
        };
        match self
            .handles
            .get_mut(&object)
            .ok_or(WinUiError::MissingObject(object))?
        {
            Handle::Generated(value) => {
                return value
                    .set_events(object, set, clear, context)
                    .unwrap_or(Err(WinUiError::InvalidObject(object)));
            }
            Handle::TreeView(value) => {
                let mut native_event = value.item_invoked.borrow_mut();
                if clear.contains(&EventId::ItemInvoked) {
                    native_event.set(None);
                }
                for event in set {
                    match (event.id, &event.value) {
                        (EventId::ItemInvoked, EventValue::String(callback)) => {
                            native_event.set(Some(callback.clone()));
                        }
                        _ => return Err(WinUiError::InvalidEvent(object, event.id)),
                    }
                }
            }
            _ => return Err(WinUiError::InvalidObject(object)),
        }
        Ok(())
    }
}
