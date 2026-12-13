//! The events the host tells the plugin reached a node, as the layer's
//! own: each payload of `plugin.wit`'s `events` as the `blitz-traits`
//! event of that kind, with the name the host gave it.

use std::str::FromStr;

use blitz_traits::events::{
    BlitzDataTransfer, BlitzDragDataStoreMode, BlitzDragEvent, BlitzFocusEvent, BlitzImeEvent,
    BlitzInputEvent, BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, BlitzResizeEvent,
    BlitzScrollEvent, BlitzWheelDelta, BlitzWheelEvent, BlitzWheelPhase, BlitzWheelSource,
    DomEvent, DomEventData, EventDispatchSource, KeyState, MouseEventButton, MouseEventButtons,
    Point, PointerCoords, PointerDetails,
};
use blitz_traits::node_id::NodeId;
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};

use super::bindings::exports::horizon::ui::events::{
    Coords, DragEvent, EventData, ImeEvent, KeyEvent, KeyLocation, PointerEvent, ResizeEvent,
    ScrollEvent, WheelDelta, WheelEvent, WheelPhase, WheelSource,
};

fn key_event(event: &KeyEvent, state: KeyState) -> BlitzKeyEvent {
    let key = match (&event.named, &event.character) {
        (Some(named), _) => {
            NamedKey::from_str(named).map_or(Key::Named(NamedKey::Unidentified), Key::Named)
        }
        (None, Some(character)) => Key::Character(character.clone()),
        (None, None) => Key::Named(NamedKey::Unidentified),
    };
    BlitzKeyEvent {
        key,
        code: Code::from_str(&event.code).unwrap_or(Code::Unidentified),
        modifiers: Modifiers::from_bits_truncate(event.modifiers),
        location: match event.location {
            KeyLocation::Standard => Location::Standard,
            KeyLocation::Left => Location::Left,
            KeyLocation::Right => Location::Right,
            KeyLocation::Numpad => Location::Numpad,
        },
        is_auto_repeating: event.repeat,
        is_composing: event.composing,
        state,
        text: event.text.as_deref().map(Into::into),
    }
}

fn coords(at: &Coords) -> (PointerCoords, Point<f32>) {
    (
        PointerCoords {
            page_x: at.page_x,
            page_y: at.page_y,
            screen_x: at.screen_x,
            screen_y: at.screen_y,
            client_x: at.client_x,
            client_y: at.client_y,
        },
        Point {
            x: at.element_x,
            y: at.element_y,
        },
    )
}

fn button(number: u8) -> MouseEventButton {
    match number {
        1 => MouseEventButton::Auxiliary,
        2 => MouseEventButton::Secondary,
        3 => MouseEventButton::Fourth,
        4 => MouseEventButton::Fifth,
        _ => MouseEventButton::Main,
    }
}

fn pointer_event(event: &PointerEvent) -> BlitzPointerEvent {
    let (at, element) = coords(&event.at);
    BlitzPointerEvent {
        id: BlitzPointerId::from_i32(event.id).unwrap_or(BlitzPointerId::MOUSE),
        is_primary: event.primary,
        coords: at,
        button: button(event.button),
        buttons: MouseEventButtons::from_bits_truncate(event.buttons),
        mods: Modifiers::from_bits_truncate(event.modifiers),
        details: PointerDetails {
            pressure: event.pressure,
            tangential_pressure: event.tangential_pressure,
            tilt_x: event.tilt_x,
            tilt_y: event.tilt_y,
            twist: event.twist,
            altitude: event.altitude,
            azimuth: event.azimuth,
        },
        element,
        active_pointers: Default::default(),
    }
}

fn wheel_event(event: &WheelEvent) -> BlitzWheelEvent {
    let (at, element) = coords(&event.at);
    BlitzWheelEvent {
        delta: match event.delta {
            WheelDelta::Lines((x, y)) => BlitzWheelDelta::Lines(x, y),
            WheelDelta::Pixels((x, y)) => BlitzWheelDelta::Pixels(x, y),
        },
        phase: match event.phase {
            WheelPhase::Started => BlitzWheelPhase::Started,
            WheelPhase::Moved => BlitzWheelPhase::Moved,
            WheelPhase::Ended => BlitzWheelPhase::Ended,
            WheelPhase::Cancelled => BlitzWheelPhase::Cancelled,
        },
        source: match event.source {
            WheelSource::Unknown => BlitzWheelSource::Unknown,
            WheelSource::Wheel => BlitzWheelSource::Wheel,
            WheelSource::Finger => BlitzWheelSource::Finger,
            WheelSource::Momentum => BlitzWheelSource::Momentum,
        },
        coords: at,
        buttons: MouseEventButtons::from_bits_truncate(event.buttons),
        mods: Modifiers::from_bits_truncate(event.modifiers),
        element,
    }
}

/// A drag as far as its event may read it: what is carried is readable
/// at the drop only, as on the web.
fn drag_event(event: &DragEvent, drop: bool) -> BlitzDragEvent {
    let (at, element) = coords(&event.at);
    let mut carried = BlitzDataTransfer::new();
    for format in &event.types {
        match (event.strings.iter()).find(|(given, _)| given == format) {
            Some((_, data)) => carried.set_data_unchecked(format, data.clone()),
            None if format != "Files" => carried.add_unfetched(format),
            None => {}
        }
    }
    for file in &event.files {
        carried.add_file(file.into());
    }
    carried.set_mode(match drop {
        true => BlitzDragDataStoreMode::ReadOnly,
        false => BlitzDragDataStoreMode::Protected,
    });
    let mut made = BlitzDragEvent::new(at, carried);
    made.element = element;
    made.mods = Modifiers::from_bits_truncate(event.modifiers);
    made.button = button(event.button);
    made.buttons = MouseEventButtons::from_bits_truncate(event.buttons);
    made
}

fn scroll_event(scroll: &ScrollEvent) -> BlitzScrollEvent {
    BlitzScrollEvent {
        scroll_top: scroll.top,
        scroll_left: scroll.left,
        scroll_width: scroll.width,
        scroll_height: scroll.height,
        client_width: scroll.client_width,
        client_height: scroll.client_height,
    }
}

fn resize_event(resize: &ResizeEvent) -> BlitzResizeEvent {
    BlitzResizeEvent {
        border_box_width: resize.border_width,
        border_box_height: resize.border_height,
        content_box_width: resize.content_width,
        content_box_height: resize.content_height,
    }
}

fn ime_event(ime: &ImeEvent) -> BlitzImeEvent {
    match ime {
        ImeEvent::Enabled => BlitzImeEvent::Enabled,
        ImeEvent::Preedit((text, cursor)) => BlitzImeEvent::Preedit(
            text.clone(),
            cursor.map(|(start, end)| (start as usize, end as usize)),
        ),
        ImeEvent::Commit(text) => BlitzImeEvent::Commit(text.clone()),
        ImeEvent::DeleteSurrounding((before, after)) => BlitzImeEvent::DeleteSurrounding {
            before_bytes: *before as usize,
            after_bytes: *after as usize,
        },
        ImeEvent::Disabled => BlitzImeEvent::Disabled,
    }
}

/// The data of the pointer or mouse event `name`, if the layer has that
/// event here.
fn pointer_data(name: &str, event: &PointerEvent) -> Option<DomEventData> {
    let pointer = pointer_event(event);
    Some(match name {
        "pointermove" => DomEventData::PointerMove(pointer),
        "pointerdown" => DomEventData::PointerDown(pointer),
        "pointerup" => DomEventData::PointerUp(pointer),
        "pointercancel" => DomEventData::PointerCancel(pointer),
        "gotpointercapture" => DomEventData::GotPointerCapture(pointer),
        "lostpointercapture" => DomEventData::LostPointerCapture(pointer),
        "pointerenter" => DomEventData::PointerEnter(pointer),
        "pointerleave" => DomEventData::PointerLeave(pointer),
        "pointerover" => DomEventData::PointerOver(pointer),
        "pointerout" => DomEventData::PointerOut(pointer),
        "mousemove" => DomEventData::MouseMove(pointer),
        "mousedown" => DomEventData::MouseDown(pointer),
        "mouseup" => DomEventData::MouseUp(pointer),
        "mouseenter" => DomEventData::MouseEnter(pointer),
        "mouseleave" => DomEventData::MouseLeave(pointer),
        "mouseover" => DomEventData::MouseOver(pointer),
        "mouseout" => DomEventData::MouseOut(pointer),
        "touchstart" => DomEventData::TouchStart(pointer),
        "touchmove" => DomEventData::TouchMove(pointer),
        "touchend" => DomEventData::TouchEnd(pointer),
        "touchcancel" => DomEventData::TouchCancel(pointer),
        "click" => DomEventData::Click(pointer),
        "dblclick" => DomEventData::DoubleClick(pointer),
        "contextmenu" => DomEventData::ContextMenu(pointer),
        _ => return None,
    })
}

/// The data of the drag event `name`, if the layer has that event here.
fn drag_data(name: &str, event: &DragEvent) -> Option<DomEventData> {
    let drag = drag_event(event, name == "drop");
    Some(match name {
        "dragenter" => DomEventData::DragEnter(drag),
        "dragover" => DomEventData::DragOver(drag),
        "dragleave" => DomEventData::DragLeave(drag),
        "drop" => DomEventData::Drop(drag),
        _ => return None,
    })
}

/// The event `name` with all of its payload, if the layer has that event
/// here.
pub(super) fn dom_event(name: &str, target: NodeId, data: &EventData) -> Option<DomEvent> {
    let data = match (name, data) {
        ("keydown", EventData::Key(key)) => {
            DomEventData::KeyDown(key_event(key, KeyState::Pressed))
        }
        ("keyup", EventData::Key(key)) => DomEventData::KeyUp(key_event(key, KeyState::Released)),
        ("keypress", EventData::Key(key)) => {
            DomEventData::KeyPress(key_event(key, KeyState::Pressed))
        }
        ("input", EventData::Input(value)) => DomEventData::Input(BlitzInputEvent {
            value: value.clone(),
        }),
        ("focus", EventData::Focus) => DomEventData::Focus(BlitzFocusEvent),
        ("blur", EventData::Focus) => DomEventData::Blur(BlitzFocusEvent),
        ("focusin", EventData::Focus) => DomEventData::FocusIn(BlitzFocusEvent),
        ("focusout", EventData::Focus) => DomEventData::FocusOut(BlitzFocusEvent),
        ("wheel", EventData::Wheel(wheel)) => DomEventData::Wheel(wheel_event(wheel)),
        ("scroll", EventData::Scroll(scroll)) => DomEventData::Scroll(scroll_event(scroll)),
        ("scrollend", EventData::Scroll(scroll)) => DomEventData::ScrollEnd(scroll_event(scroll)),
        ("resize", EventData::Resize(resize)) => DomEventData::Resize(resize_event(resize)),
        ("composition", EventData::Ime(ime)) => DomEventData::Ime(ime_event(ime)),
        (_, EventData::Drag(drag)) => drag_data(name, drag)?,
        (_, EventData::Keybinding(selector)) => {
            DomEventData::AppleStandardKeybinding(selector.as_str().into())
        }
        (_, EventData::Pointer(pointer)) => pointer_data(name, pointer)?,
        _ => return None,
    };
    Some(DomEvent::new(
        target,
        data,
        EventDispatchSource::Input,
        blitz_traits::time::Timestamp::ZERO,
    ))
}
