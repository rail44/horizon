//! What the view's user does to the terminal: the keys, the input method,
//! a paste, the pointer and the wheel, turned into what the session's
//! terminal writes for the PTY (`session.rs`), and where in the frame a
//! point of the page is.

use std::rc::Rc;

use horizon_shell_runtime::terminal_links::url_from_lines;
use horizon_terminal_core::{
    KeyEventKind, TerminalKeyInput, TerminalMouseButton, TerminalMouseKind, TerminalMouseModifiers,
    TerminalMouseReport, TerminalScroll, TerminalSelectionKind, TerminalSelectionPoint,
};
use horizon_ui::blitz_traits::events::{
    BlitzImeEvent, BlitzKeyEvent, BlitzWheelDelta, BlitzWheelSource, DomEventData, MouseEventButton,
};
use horizon_ui::prevent_default;
use keyboard_types::{Key, NamedKey};
use termwiz::input::{KeyCode, Modifiers};

use super::{Input, State};

/// How far one line of a wheel that turns in lines moves, in CSS pixels.
const WHEEL_LINE: f64 = 20.;

/// How soon after a press another at the same cell is the same gesture.
const MULTI_CLICK_WITHIN: std::time::Duration = std::time::Duration::from_millis(400);

/// A key pressed: the session's terminal writes it for the PTY, unless the
/// input method is composing, whose the keys are then.
pub(super) fn key_down(state: &State, data: &DomEventData) {
    let DomEventData::KeyDown(key) = data else {
        return;
    };
    // While the input method composes, the keys are its own.
    if key.is_composing || !state.preedit.borrow().is_empty() {
        return;
    }
    let Some((code, text)) = key_code(key) else {
        return;
    };
    let made = match &key.key {
        Key::Character(made) => Some(made.to_string()),
        Key::Named(_) => None,
    };
    let kind = match key.is_auto_repeating {
        true => KeyEventKind::Repeat,
        false => KeyEventKind::Press,
    };
    state
        .session
        .key(key_input(key, code, kind, text), key.code.to_string(), made);
    // Not the document's Tab to the next element, nor its scroll.
    prevent_default();
}

/// A key released: the session's terminal writes it for the PTY.
pub(super) fn key_up(state: &State, data: &DomEventData) {
    let DomEventData::KeyUp(key) = data else {
        return;
    };
    if let Some((code, _)) = key_code(key) {
        state.session.key(
            key_input(key, code, KeyEventKind::Release, None),
            key.code.to_string(),
            None,
        );
    }
}

/// What the input method composes, and what it commits: a commit is text
/// with no key behind it.
pub(super) fn composed(state: &State, data: &DomEventData) {
    let DomEventData::Ime(ime) = data else {
        return;
    };
    match ime {
        BlitzImeEvent::Preedit(text, _) => *state.preedit.borrow_mut() = text.clone(),
        BlitzImeEvent::Commit(text) => {
            state.preedit.borrow_mut().clear();
            state.session.input(Input::Text(text.clone()));
        }
        _ => state.preedit.borrow_mut().clear(),
    }
    // What is being composed is drawn by the view, from its own state.
    state.session.redraw();
}

/// Text pasted: the session's terminal writes it for the PTY.
pub(super) fn pasted(state: &State, text: &str) {
    state.session.input(Input::Paste(text.to_string()));
}

/// A button pressed in the view: a link to follow, a selection to begin,
/// or a report to a program that asked for the mouse.
pub(super) fn pointer_down(state: &Rc<State>, data: &DomEventData) {
    let DomEventData::PointerDown(pointer) = data else {
        return;
    };
    // (A right-click is the pane's context menu's, not the program's.)
    if pointer.button == MouseEventButton::Secondary {
        return;
    }
    let point = cell_at(state, pointer.element.x as f64, pointer.element.y as f64);
    let button = button(pointer.button);
    // A link clicked with Ctrl held (Cmd on macOS) is followed, and the
    // press goes no further: not to the program, not into a selection.
    if button == TerminalMouseButton::Left && follows_link(&pointer.mods) {
        let link = link_at(state, pointer.element.x, pointer.element.y);
        if let (Some(link), Some(open)) = (link, state.open_link.clone()) {
            open(&link);
            return;
        }
    }
    // A program that asked for the mouse gets it, unless Shift keeps the
    // press for a selection.
    let selects = !state.mouse_reporting() || pointer.mods.shift();
    if !selects {
        state.dragging.set(Some(false));
        state.reporting.set(Some(button));
        state.session.input(Input::Mouse(TerminalMouseReport {
            kind: TerminalMouseKind::Press,
            button,
            point,
            modifiers: mouse_modifiers(&pointer.mods),
        }));
        drag(state, mouse_modifiers(&pointer.mods));
        return;
    }
    // The middle button pastes the primary selection.
    if button == TerminalMouseButton::Middle {
        crate::primary::request_paste();
    }
    if button != TerminalMouseButton::Left {
        return;
    }
    state.dragging.set(Some(true));
    // A second press at the same cell soon after the first selects by
    // word, and a third by line.
    let now = std::time::Instant::now();
    let presses = match state.clicked.get() {
        Some((at, cell, presses))
            if cell == point && now.duration_since(at) < MULTI_CLICK_WITHIN =>
        {
            presses.saturating_add(1)
        }
        _ => 1,
    };
    state.clicked.set(Some((now, point, presses)));
    state.session.select(
        point,
        match presses {
            1 => TerminalSelectionKind::Simple,
            2 => TerminalSelectionKind::Word,
            _ => TerminalSelectionKind::Line,
        },
    );
    drag(state, mouse_modifiers(&pointer.mods));
}

/// The wheel turned over the view: the history's, moved by it, or the
/// program's, told of it.
pub(super) fn wheel(state: &State, data: &DomEventData) {
    let DomEventData::Wheel(wheel) = data else {
        return;
    };
    let line_height = state.row.get();
    if state.has_history() {
        // The history is the terminal's own to scroll: by the distance
        // the wheel turned, a part of a row too.
        state.wheel.set(0.);
        let rows = match wheel.delta {
            BlitzWheelDelta::Lines(_, lines) => lines * WHEEL_LINE / line_height,
            BlitzWheelDelta::Pixels(_, pixels) => pixels / line_height,
        };
        scroll_back(state, rows as f32);
        prevent_default();
        return;
    }
    // The wheel is the program's (or the peer's). A scroll carrying on
    // after the fingers lift is not told to it: it would go on moving by
    // what it was sent while it worked through it.
    if wheel.source == BlitzWheelSource::Momentum {
        prevent_default();
        return;
    }
    // Whole rows are told to it.
    // A program that asked for the mouse is told of each notch once, and
    // moves by what it chooses to; one that is sent arrow keys for the
    // wheel moves a row for each, three to the notch.
    let to_a_notch = match state.mouse_reporting() {
        true => 1.,
        false => 3.,
    };
    let turned = match wheel.delta {
        BlitzWheelDelta::Lines(_, lines) => lines * to_a_notch,
        BlitzWheelDelta::Pixels(_, pixels) => pixels / line_height,
    };
    let turned = state.wheel.get() + turned;
    let lines = turned.trunc();
    state.wheel.set(turned - lines);
    if lines != 0. {
        state.session.input(Input::Scroll(TerminalScroll {
            lines: lines as i32,
            point: cell_at(state, wheel.element.x as f64, wheel.element.y as f64),
        }));
    }
    prevent_default();
}

/// A key in the core's vocabulary, with what the platform said of it.
fn key_input(
    key: &BlitzKeyEvent,
    code: KeyCode,
    kind: KeyEventKind,
    text: Option<String>,
) -> TerminalKeyInput {
    TerminalKeyInput {
        key: code,
        modifiers: modifiers(key),
        kind,
        text,
    }
}

fn modifiers(key: &BlitzKeyEvent) -> Modifiers {
    let mut modifiers = Modifiers::NONE;
    if key.modifiers.shift() {
        modifiers |= Modifiers::SHIFT;
    }
    if key.modifiers.ctrl() {
        modifiers |= Modifiers::CTRL;
    }
    if key.modifiers.alt() {
        modifiers |= Modifiers::ALT;
    }
    if key.modifiers.meta() {
        modifiers |= Modifiers::SUPER;
    }
    modifiers
}

/// The key a key event is, in the core's vocabulary, and the text it made.
fn key_code(key: &BlitzKeyEvent) -> Option<(KeyCode, Option<String>)> {
    let named = |code| Some((code, None));
    match &key.key {
        Key::Character(text) => {
            let mut characters = text.chars();
            let character = characters.next()?;
            if characters.next().is_some() {
                return None;
            }
            // A chord's key is the letter, not what Shift made of it.
            let chord = key.modifiers.ctrl() || key.modifiers.alt();
            let character = match chord {
                true => character.to_ascii_lowercase(),
                false => character,
            };
            Some((KeyCode::Char(character), (!chord).then(|| text.to_string())))
        }
        Key::Named(key) => match key {
            NamedKey::Enter => named(KeyCode::Enter),
            NamedKey::Tab => named(KeyCode::Tab),
            NamedKey::Backspace => named(KeyCode::Backspace),
            NamedKey::Escape => named(KeyCode::Escape),
            NamedKey::Delete => named(KeyCode::Delete),
            NamedKey::Insert => named(KeyCode::Insert),
            NamedKey::ArrowLeft => named(KeyCode::LeftArrow),
            NamedKey::ArrowRight => named(KeyCode::RightArrow),
            NamedKey::ArrowUp => named(KeyCode::UpArrow),
            NamedKey::ArrowDown => named(KeyCode::DownArrow),
            NamedKey::Home => named(KeyCode::Home),
            NamedKey::End => named(KeyCode::End),
            NamedKey::PageUp => named(KeyCode::PageUp),
            NamedKey::PageDown => named(KeyCode::PageDown),
            NamedKey::F1 => named(KeyCode::Function(1)),
            NamedKey::F2 => named(KeyCode::Function(2)),
            NamedKey::F3 => named(KeyCode::Function(3)),
            NamedKey::F4 => named(KeyCode::Function(4)),
            NamedKey::F5 => named(KeyCode::Function(5)),
            NamedKey::F6 => named(KeyCode::Function(6)),
            NamedKey::F7 => named(KeyCode::Function(7)),
            NamedKey::F8 => named(KeyCode::Function(8)),
            NamedKey::F9 => named(KeyCode::Function(9)),
            NamedKey::F10 => named(KeyCode::Function(10)),
            NamedKey::F11 => named(KeyCode::Function(11)),
            NamedKey::F12 => named(KeyCode::Function(12)),
            _ => None,
        },
    }
}

/// The cell under a point of the view's box.
fn cell_at(state: &State, x: f64, y: f64) -> TerminalSelectionPoint {
    let (width, columns, rows) = state.cells.get();
    TerminalSelectionPoint {
        row: (row_at(state, y).max(0.) as usize).min(rows.saturating_sub(1)),
        col: ((x / width).max(0.) as usize).min(columns.saturating_sub(1)),
    }
}

/// The cell under a point of the page, the nearest of the screen's for a
/// point outside the view's box.
fn cell_on_page(state: &State, x: f32, y: f32) -> TerminalSelectionPoint {
    let (left, top) = state.origin.get();
    cell_at(state, x as f64 - left, y as f64 - top)
}

/// The row of the frame a point `y` CSS pixels down the box is in, as a
/// part of a row: the view back in the history is into its top row
/// (`docs/terminal-scrollback-design.md` §3.4).
fn row_at(state: &State, y: f64) -> f64 {
    let into = match state.back_in_history() {
        true => state.into.get() as f64,
        false => 0.,
    };
    y / state.row.get() + into
}

/// Moves the view `rows` rows further back into the history, or fewer for
/// a negative count, part of a row too: the session's terminal's viewport
/// goes back the whole rows, and the part of a row is kept here
/// (`docs/terminal-scrollback-design.md` §3.1).
fn scroll_back(state: &State, rows: f32) {
    let now = state.session.back() as f32 - state.into.get();
    let wanted = (now + rows).max(0.);
    let whole = wanted.ceil();
    let reached = state.session.scroll_back_to(whole as usize) as f32;
    // At the top of the history there is no part of a row further.
    state.into.set(match reached < whole {
        true => 0.,
        false => whole - wanted,
    });
    // The view moved: nothing comes from the daemon for it.
    state.session.redraw();
}

/// Follows the pointer from a press in the view until its button comes
/// up, wherever on the page it goes: the selection's other end, or for a
/// press that was the program's the drag and the release reported to it
/// with `modifiers`, the press's.
fn drag(state: &Rc<State>, modifiers: TerminalMouseModifiers) {
    let (moved, lifted) = (state.clone(), state.clone());
    state.drag.begin_until(
        move |x, y| {
            let point = cell_on_page(&moved, x, y);
            match moved.dragging.get() {
                Some(true) => {
                    moved.session.extend_selection(point);
                }
                Some(false) => {
                    let Some(button) = moved.reporting.get() else {
                        return;
                    };
                    (moved.session).input(Input::Mouse(TerminalMouseReport {
                        kind: TerminalMouseKind::Drag,
                        button,
                        point,
                        modifiers,
                    }));
                }
                None => {}
            }
        },
        move |x, y| {
            let (dragged, held) = (lifted.dragging.take(), lifted.reporting.take());
            if let (Some(false), Some(button)) = (dragged, held) {
                (lifted.session).input(Input::Mouse(TerminalMouseReport {
                    kind: TerminalMouseKind::Release,
                    button,
                    point: cell_on_page(&lifted, x, y),
                    modifiers,
                }));
            }
        },
    );
}

/// The link at a point of the view's box, in the rows it is showing: the
/// live screen's, or the history's while it is scrolled back.
fn link_at(state: &State, x: f32, y: f32) -> Option<String> {
    let (cell_width, ..) = state.cells.get();
    let column = (x as f64 / cell_width).max(0.) as usize;
    let row = row_at(state, y as f64).max(0.) as usize;
    let frame = state.frame.borrow();
    let frame = frame.as_ref()?;
    match (row.checked_sub(frame.lines.len()), &frame.below) {
        // The row under the viewport, part of which shows at the bottom.
        (Some(0), Some(below)) => url_from_lines(std::slice::from_ref(below), 0, column),
        _ => url_from_lines(&frame.lines, row, column),
    }
}

fn button(button: MouseEventButton) -> TerminalMouseButton {
    match button {
        MouseEventButton::Auxiliary => TerminalMouseButton::Middle,
        MouseEventButton::Secondary => TerminalMouseButton::Right,
        _ => TerminalMouseButton::Left,
    }
}

/// Whether a press with `modifiers` held follows the link under it: Cmd
/// on macOS, Ctrl elsewhere, the split the built-in chords make
/// (`src/workspace/keymap.rs`). Not Super off macOS: the desktop takes
/// Super with the pointer for itself (GNOME moves the window with it).
fn follows_link(modifiers: &keyboard_types::Modifiers) -> bool {
    if cfg!(target_os = "macos") {
        modifiers.meta()
    } else {
        modifiers.ctrl()
    }
}

fn mouse_modifiers(modifiers: &keyboard_types::Modifiers) -> TerminalMouseModifiers {
    TerminalMouseModifiers {
        shift: modifiers.shift(),
        alt: modifiers.alt(),
        control: modifiers.ctrl(),
    }
}
