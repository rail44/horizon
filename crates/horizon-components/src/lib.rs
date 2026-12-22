//! What views are made of: a chip, an icon (one with a badge on its
//! corner too), a button and a menu button, a
//! card, an alert dialog, a field's box, the controls a view places (a
//! slider, a select, a switch, a color picker), and the way back through the links a
//! pane followed. A control is built over a signal of
//! the value it edits, and tells whoever placed it when a person changed
//! it.
//!
//! How a view is drawn to match: it reaches for a component here first
//! (a button, a field, a picker, a menu button, a select, an alert, a
//! dialog) and for the classes kept here ([`CARD`], [`LIST_ROW`],
//! [`ROW_SELECTED`], [`LINK`], [`FLOATING`]); a bare `button`, field or code is drawn as
//! these have it by the theme's own sheet. A view's own sheet says where
//! things sit and how large, and takes its colors by their role
//! (`crates/horizon-theme-css/variables.txt` says what each is for). What
//! is put in a container -- the sheet over the workspace, a [`Dialog`], a
//! floating surface -- draws no frame or ground of its own.
//!
//! The controls' structure, behaviour and keys follow the Dioxus components
//! (<https://github.com/DioxusLabs/components>, MIT or Apache-2.0), which
//! are themselves after Radix; they are written over this shell's own
//! layer, and drawn in the theme's variables.

use std::cell::RefCell;
use std::rc::Rc;

use horizon_ui::blitz_traits::events::DomEventData;
use horizon_ui::keys::Key;
use horizon_ui::{Accessor, Callback, Component, El, capture_pointer, effect, el, prevent_default};

mod alert;
mod button;
mod card;
mod chip;
mod color;
mod dialog;
mod field;
mod floating;
mod gallery;
mod icon;
mod image;
mod link;
mod list_row;
pub mod markdown;
mod menu;
mod navigation;
mod notice;
mod picker;
mod select;
mod selection;
mod slider;
mod switch;
mod time;

pub use alert::AlertDialog;
pub use button::{Button, ButtonKind, ButtonSize, Press};
pub use card::{CARD, CARD_SENT};
pub use chip::{Chip, Tone};
pub use color::{ColorPicker, hex, parse_hex};
pub use dialog::Dialog;
pub use field::{Field, Prompt, Rows};
pub use floating::FLOATING;
pub use gallery::gallery;
pub use icon::{Badge, BadgedIcon, Dot, GivenIcon, Icon};
pub use image::image_over;
pub use link::LINK;
pub use list_row::{LIST_ROW, ROW_SELECTED};
pub use menu::{ContextMenu, MenuButton, MenuItem, MenuLabel};
pub use navigation::Navigation;
pub use notice::{Notice, NoticeTone};
pub use picker::{Picker, PickerList, PickerRow, stepped};
pub use select::Select;
pub use selection::{
    move_keys, remembered_selection, remembered_selection_with_search, selected_key,
};
pub use slider::{Range, Slider};
pub use switch::Switch;
pub use time::{Clock, age, age_sentence, epoch_ms, now_ms};

/// Hears where the pointer is, on the page.
type Moved = Rc<dyn Fn(f32, f32)>;
/// A drag in progress: what hears its moves, and what hears where its
/// button came up.
type Held = (Moved, Option<Moved>);

/// Does `left` as the keys leave: `has_keys` (an element's
/// [`El::has_focus_within`]) was true and is now false.
pub fn when_keys_leave(has_keys: Accessor<bool>, left: impl Fn() + 'static) {
    effect(move |was: Option<bool>| {
        let now = has_keys.get();
        if was == Some(true) && !now {
            left();
        }
        now
    });
}

/// A key's effect that scrolls `scroll` by `lines` of the body's text, or
/// `pages` of its box's.
pub fn scroll_by(
    scroll: El,
    size: Accessor<Option<(f64, f64)>>,
    lines: f64,
    pages: f64,
) -> impl Fn() {
    // A line is three lines of the body's text, and a page most of the box.
    const A_LINE: f64 = 26. * 3.;
    const A_PAGE: f64 = 0.8;
    move || {
        let height = size.get_untracked().map_or(0., |(_, height)| height);
        scroll.scroll_by(0., lines * A_LINE + pages * height * A_PAGE);
    }
}

/// The keys that scroll a document `scroll`, measured by `size`: j/k and
/// the arrows a few lines, and space, PageDown and PageUp a page.
pub fn scroll_keys(scroll: El, size: Accessor<Option<(f64, f64)>>) -> Vec<Key> {
    vec![
        Key::group("j/k", "scroll")
            .bind("j", scroll_by(scroll, size, 1., 0.))
            .bind("k", scroll_by(scroll, size, -1., 0.))
            .bind("down", scroll_by(scroll, size, 1., 0.))
            .bind("up", scroll_by(scroll, size, -1., 0.)),
        Key::group("space", "a page")
            .bind("space", scroll_by(scroll, size, 0., 1.))
            .bind("pagedown", scroll_by(scroll, size, 0., 1.))
            .bind("pageup", scroll_by(scroll, size, 0., -1.)),
    ]
}

/// The keys back out of a document: h, Backspace and Left all run `back`.
pub fn back_keys(back: impl Fn() + 'static) -> Key {
    let back: Rc<dyn Fn()> = Rc::new(back);
    Key::group("h", "back")
        .bind("h", {
            let back = back.clone();
            move || back()
        })
        .bind("backspace", {
            let back = back.clone();
            move || back()
        })
        .bind("left", move || back())
}

/// The way back out of a document: a small button saying `Back`.
pub struct BackButton {
    /// Told of a press.
    pub on_press: Callback<()>,
}

impl Component for BackButton {
    fn view(self) -> El {
        Button {
            label: "Back".into(),
            size: ButtonSize::Small,
            on_press: Some(self.on_press),
            ..Default::default()
        }
        .view()
    }
}

/// A document's front-matter fields, each as a muted chip saying
/// `key value`.
pub fn field_chips(fields: Accessor<Vec<(String, String)>>) -> El {
    el("div").children(fields.map_keyed(|item| {
        let (key, value) = &item.get();
        Chip {
            tone: Tone::Muted.into(),
            text: format!("{key} {value}").into(),
        }
        .view()
    }))
}

/// What follows the pointer while a button pressed on an element is held:
/// a thumb being dragged, text being selected. The press captures the
/// pointer for the element (`capture_pointer`), so the moves that follow
/// and the release arrive at the element wherever the pointer is.
#[derive(Clone)]
pub struct Drag {
    element: El,
    held: Rc<RefCell<Option<Held>>>,
}

impl Drag {
    /// Drags begun on `element`: its pointer moves and releases drive the
    /// one in progress.
    pub fn on(element: El) -> Self {
        let held = Rc::<RefCell<Option<Held>>>::default();
        let (moving, ending) = (held.clone(), held.clone());
        element
            .on("pointermove", move |event| {
                let DomEventData::PointerMove(pointer) = &event.data else {
                    return;
                };
                let moved = moving.borrow().clone();
                if let Some((moved, _)) = moved {
                    moved(pointer.page_x(), pointer.page_y());
                }
            })
            .on("pointerup", move |event| {
                let held = ending.borrow_mut().take();
                let (Some((_, Some(ended))), DomEventData::PointerUp(pointer)) =
                    (held, &event.data)
                else {
                    return;
                };
                ended(pointer.page_x(), pointer.page_y());
            });
        Self { element, held }
    }

    /// A press on the element begins a drag: `moved` hears where the
    /// pointer is, on the page, from the press until the button comes up.
    /// The press keeps the focus where it was and gives the element the
    /// keys.
    pub fn press(&self, moved: impl Fn(f32, f32) + Clone + 'static) {
        let drag = self.clone();
        let element = self.element;
        element.on("pointerdown", move |event| {
            let DomEventData::PointerDown(pointer) = &event.data else {
                return;
            };
            moved(pointer.page_x(), pointer.page_y());
            drag.begin(moved.clone());
            prevent_default();
            element.focus();
        });
    }

    /// From the element's press: `moved` hears where the pointer is, on
    /// the page, until the button comes up.
    pub fn begin(&self, moved: impl Fn(f32, f32) + 'static) {
        *self.held.borrow_mut() = Some((Rc::new(moved), None));
        capture_pointer(self.element);
    }

    /// [`begin`](Self::begin), and `ended` hears where the button came
    /// up.
    pub fn begin_until(
        &self,
        moved: impl Fn(f32, f32) + 'static,
        ended: impl Fn(f32, f32) + 'static,
    ) {
        *self.held.borrow_mut() = Some((Rc::new(moved), Some(Rc::new(ended))));
        capture_pointer(self.element);
    }
}
