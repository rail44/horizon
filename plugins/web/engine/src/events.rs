//! What the host tells, as the document's events; and where the document
//! has text being edited.

use blitz_dom::BaseDocument;
use blitz_traits::events::{
    BlitzImeEvent, BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, BlitzWheelDelta,
    BlitzWheelEvent, BlitzWheelSource, KeyState, MouseEventButton, MouseEventButtons,
    PointerCoords, UiEvent, UiEventData,
};
use blitz_traits::time::Timestamp;
use horizon_drawing::{Ime, PointerKind, ToProgram, Turned};
use keyboard_types::{Code, Location, Modifiers};

/// A point of the element, in a document scrolled by `scroll`.
fn coords(x: f32, y: f32, scroll: (f64, f64)) -> PointerCoords {
    PointerCoords {
        page_x: x + scroll.0 as f32,
        page_y: y + scroll.1 as f32,
        screen_x: x,
        screen_y: y,
        client_x: x,
        client_y: y,
    }
}

/// `message` as the document's event, if it is one.
pub fn of(message: ToProgram, scroll: (f64, f64), now: Timestamp) -> Option<UiEvent> {
    let data = match message {
        ToProgram::Pointer(pointer) => {
            let event = BlitzPointerEvent {
                id: BlitzPointerId::MOUSE,
                is_primary: true,
                coords: coords(pointer.x, pointer.y, scroll),
                button: match pointer.button {
                    1 => MouseEventButton::Auxiliary,
                    2 => MouseEventButton::Secondary,
                    3 => MouseEventButton::Fourth,
                    4 => MouseEventButton::Fifth,
                    _ => MouseEventButton::Main,
                },
                buttons: MouseEventButtons::from_bits_truncate(pointer.buttons),
                mods: Modifiers::from_bits_truncate(pointer.modifiers),
                details: Default::default(),
                element: Default::default(),
                active_pointers: Default::default(),
            };
            match pointer.kind {
                PointerKind::Move => UiEventData::PointerMove(event),
                PointerKind::Down => UiEventData::PointerDown(event),
                PointerKind::Up => UiEventData::PointerUp(event),
                PointerKind::Cancel => UiEventData::PointerCancel(event),
                PointerKind::Leave => UiEventData::PointerLeave(event),
            }
        }
        ToProgram::Wheel(wheel) => UiEventData::Wheel(BlitzWheelEvent {
            delta: match wheel.by {
                Turned::Lines(x, y) => BlitzWheelDelta::Lines(x, y),
                Turned::Pixels(x, y) => BlitzWheelDelta::Pixels(x, y),
            },
            phase: Default::default(),
            source: match wheel.momentum {
                true => BlitzWheelSource::Momentum,
                false => BlitzWheelSource::Unknown,
            },
            coords: coords(wheel.x, wheel.y, scroll),
            buttons: Default::default(),
            mods: Modifiers::from_bits_truncate(wheel.modifiers),
            element: Default::default(),
        }),
        ToProgram::Key(key) => {
            let event = BlitzKeyEvent {
                key: key.key.parse().ok()?,
                code: key.code.parse().unwrap_or(Code::Unidentified),
                modifiers: Modifiers::from_bits_truncate(key.modifiers),
                location: Location::Standard,
                is_auto_repeating: key.repeat,
                is_composing: false,
                state: match key.down {
                    true => KeyState::Pressed,
                    false => KeyState::Released,
                },
                text: key.text.map(Into::<smol_str::SmolStr>::into),
            };
            match key.down {
                true => UiEventData::KeyDown(event),
                false => UiEventData::KeyUp(event),
            }
        }
        ToProgram::Ime(ime) => UiEventData::Ime(match ime {
            Ime::Enabled => BlitzImeEvent::Enabled,
            Ime::Preedit(text, caret) => BlitzImeEvent::Preedit(text, caret),
            Ime::Commit(text) => BlitzImeEvent::Commit(text),
            Ime::DeleteSurrounding { before, after } => BlitzImeEvent::DeleteSurrounding {
                before_bytes: before,
                after_bytes: after,
            },
            Ime::Disabled => BlitzImeEvent::Disabled,
        }),
        ToProgram::Paste(text) => UiEventData::Paste(text),
        // (Blitz has no word for a window without the desktop's focus.)
        ToProgram::Painted | ToProgram::Focus(_) | ToProgram::Shown { .. } | ToProgram::Told(_) => {
            return None;
        }
    };
    Some(UiEvent::new(data, now))
}

/// Where the text being edited is, in CSS pixels of the element: Blitz
/// tells its shell where a field is as it takes the focus, and not where
/// the caret goes after.
pub fn edited_at(document: &BaseDocument, scale: f32) -> Option<[f32; 4]> {
    let id = document.get_focussed_node_id()?;
    let node = document.get_node(id)?;
    let input = node.element_data()?.text_input_data()?;
    let area = input.editor.cursor_geometry(1.)?;
    let field = document.get_client_bounding_rect(id)?;
    let layout = node.final_layout();
    let (scroll_x, scroll_y) = match input.is_multiline {
        true => (0., input.scroll_offset),
        false => (input.scroll_offset, 0.),
    };
    let pixels = |length: f64| (length / f64::from(scale)) as f32;
    Some([
        field.x as f32 + layout.border.left + layout.padding.left + pixels(area.x0) - scroll_x,
        field.y as f32 + layout.border.top + layout.padding.top + pixels(area.y0) - scroll_y,
        pixels(area.x1 - area.x0),
        pixels(area.y1 - area.y0),
    ])
}
