//! A page driven by a test as a person drives it: the mouse and the keys
//! go through the document's own hit testing and dispatch, and a test
//! waits for what follows them as the page does, running its effects.

use blitz_traits::events::UiEventData;

use crate::app::App;

/// One step of the mouse at a point of the page: what a test drives the
/// document's hit testing and dispatch with.
#[derive(Clone, Copy, PartialEq)]
pub enum Pointer {
    /// A move with no button held.
    Move,
    /// The main button goes down.
    Down,
    /// A move with the main button held.
    Drag,
    /// The main button comes up.
    Up,
}

pub fn pointer(app: &App, x: f32, y: f32, step: Pointer) {
    pointer_with(app, x, y, step, false);
}

/// [`pointer`], with the secondary button in place of the main one where
/// `secondary`.
pub fn pointer_with(app: &App, x: f32, y: f32, step: Pointer, secondary: bool) {
    use blitz_traits::events::{
        BlitzPointerEvent, BlitzPointerId, MouseEventButton, MouseEventButtons, PointerCoords,
    };
    let (button, held) = match secondary {
        true => (MouseEventButton::Secondary, MouseEventButtons::Secondary),
        false => (MouseEventButton::Main, MouseEventButtons::Primary),
    };
    let event = |buttons| BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: x,
            page_y: y,
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
        },
        button,
        buttons,
        mods: Default::default(),
        details: Default::default(),
        element: Default::default(),
        active_pointers: Default::default(),
    };
    app.dispatch(match step {
        Pointer::Move => UiEventData::PointerMove(event(MouseEventButtons::None)),
        Pointer::Down => UiEventData::PointerDown(event(held)),
        Pointer::Drag => UiEventData::PointerMove(event(held)),
        Pointer::Up => UiEventData::PointerUp(event(MouseEventButtons::None)),
    });
}

/// A press and a release of the main button at a point of the page.
pub fn click_at(app: &App, x: f32, y: f32) {
    for step in [Pointer::Move, Pointer::Down, Pointer::Up] {
        pointer(app, x, y, step);
    }
}

/// A press and a release of the secondary button at a point of the page:
/// a right-click.
pub fn right_click_at(app: &App, x: f32, y: f32) {
    for step in [Pointer::Move, Pointer::Down, Pointer::Up] {
        pointer_with(app, x, y, step, true);
    }
}

/// The pointer moved to a point of the page: what the wheel then scrolls
/// is what is under it.
pub fn move_to(app: &App, x: f32, y: f32) {
    pointer(app, x, y, Pointer::Move);
}

/// The wheel turned by `delta` with the pointer at a point of the page.
pub fn wheel(app: &App, x: f32, y: f32, delta: blitz_traits::events::BlitzWheelDelta) {
    move_to(app, x, y);
    app.dispatch(UiEventData::Wheel(blitz_traits::events::BlitzWheelEvent {
        delta,
        phase: Default::default(),
        source: Default::default(),
        coords: blitz_traits::events::PointerCoords {
            page_x: x,
            page_y: y,
            screen_x: x,
            screen_y: y,
            client_x: x,
            client_y: y,
        },
        buttons: Default::default(),
        mods: Default::default(),
        element: Default::default(),
    }));
}

/// An element's box as laid out: x, y, width and height.
pub fn bounds(app: &App, node: blitz_dom::NodeId) -> (f32, f32, f32, f32) {
    let document = app.document();
    let document = document.borrow();
    let bounds = document.get_client_bounding_rect(node).expect("a box");
    (
        bounds.x as f32,
        bounds.y as f32,
        bounds.width as f32,
        bounds.height as f32,
    )
}

/// The middle of an element's box.
pub fn middle(app: &App, node: blitz_dom::NodeId) -> (f32, f32) {
    let (x, y, width, height) = bounds(app, node);
    (x + width / 2., y + height / 2.)
}

/// Selects text on the page as a drag over it would: from a byte of one
/// element's own lines of text to a byte of another's (or the same's).
pub fn select(app: &App, from: (crate::El, usize), to: (crate::El, usize)) {
    let document = app.document();
    (document.borrow_mut()).set_text_selection(from.0.0, from.1, to.0.0, to.1);
}

/// Whether `classes`, an element's `class` attribute, has the class a
/// sheet wrote as `class`: by that name, or by the name a CSS module gave
/// it (`class--` and the module's own mark).
pub fn has_class(classes: &str, class: &str) -> bool {
    classes.split_whitespace().any(|name| {
        name == class || (name.rsplit_once("--")).is_some_and(|(written, _)| written == class)
    })
}

/// The elements at or under `within` that have the class a sheet wrote as
/// `class` (as [`has_class`] matches it), in document order.
///
/// A test looks under the element of the view it checks -- the one the
/// view returned, a pane's, a sheet's -- and not over the whole page: a
/// class's name is its sheet's own, and any other view on the page may
/// write the same name.
pub fn find(app: &App, within: blitz_dom::NodeId, class: &str) -> Vec<blitz_dom::NodeId> {
    let document = app.document();
    let document = document.borrow();
    let mut found = Vec::new();
    let mut pending = vec![within];
    while let Some(id) = pending.pop() {
        let node = document.get_node(id).expect("a node of the page");
        let classes = node.attr(blitz_dom::local_name!("class"));
        if classes.is_some_and(|classes| has_class(classes, class)) {
            found.push(id);
        }
        pending.extend(node.children.iter().rev().copied());
    }
    found
}

/// The one element at or under `within` with the class `class`, as
/// [`find`] looks for it.
pub fn find_one(app: &App, within: blitz_dom::NodeId, class: &str) -> blitz_dom::NodeId {
    match find(app, within, class)[..] {
        [one] => one,
        ref found => panic!("{} elements of the class {class}, not one", found.len()),
    }
}

/// The words on the page: the text of everything in the body.
pub fn text(app: &App) -> String {
    let document = app.document();
    let document = document.borrow();
    let top = document.root_element();
    // A view drawn straight into the page (not in a body of its own):
    // everything outside the head, whose title is not words to show.
    let (in_body, elsewhere): (Vec<&blitz_dom::Node>, Vec<&blitz_dom::Node>) = (top
        .children
        .iter())
    .filter_map(|child| document.get_node(*child))
    .partition(|node| (node.element_data()).is_some_and(|element| &*element.name.local == "body"));
    let words = |nodes: &[&blitz_dom::Node]| -> String {
        nodes
            .iter()
            .map(|node| node.text_content())
            .collect::<Vec<_>>()
            .concat()
    };
    if in_body.is_empty() {
        words(&elsewhere)
    } else {
        words(&in_body)
    }
}

/// How long a test waits for what it expects before it fails.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(20);

/// Settles the page with `settle` until `met`, failing with `what` and
/// what `shown` says after [`PATIENCE`].
fn wait(what: &str, mut met: impl FnMut() -> bool, settle: impl Fn(), shown: impl Fn() -> String) {
    let started = std::time::Instant::now();
    loop {
        settle();
        if met() {
            return;
        }
        assert!(started.elapsed() < PATIENCE, "no {what} in:\n{}", shown());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// The page painted into pixels on the CPU, as the window paints it at
/// the document's viewport: its size in display pixels, and its scale.
#[cfg(feature = "paint")]
pub fn paint(app: &App) -> Picture {
    paint_with::<anyrender_vello_cpu::VelloCpuImageRenderer>(app)
}

/// [`paint`] with a renderer `R` of its own: one on the GPU paints as the
/// window does where that differs (a terminal's rows kept in a texture).
#[cfg(feature = "paint")]
pub fn paint_with<R: anyrender::ImageRenderer>(app: &App) -> Picture {
    let (width, height) = app.document().borrow().viewport().window_size;
    paint_on(app, &mut R::new(width, height))
}

/// [`paint`] with `renderer`, which keeps what it kept from its paints
/// before, as the window's does. It is as large as the viewport.
#[cfg(feature = "paint")]
pub fn paint_on<R: anyrender::ImageRenderer>(app: &App, renderer: &mut R) -> Picture {
    let document = app.document();
    let (width, height, scale) = {
        let document = document.borrow();
        let viewport = document.viewport();
        let (width, height) = viewport.window_size;
        (width, height, viewport.scale_f64())
    };
    let mut pixels = Vec::new();
    renderer.render_to_vec(
        |scene| {
            let mut document = document.borrow_mut();
            blitz_paint::paint_scene(scene, &mut document, scale, width, height, 0, 0)
        },
        &mut pixels,
    );
    Picture {
        width,
        height,
        pixels,
    }
}

/// A page painted ([`paint`]): RGBA, a row of display pixels after another.
#[cfg(feature = "paint")]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[cfg(feature = "paint")]
impl Picture {
    /// The color at a display pixel.
    pub fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let at = (y * self.width as usize + x) * 4;
        [self.pixels[at], self.pixels[at + 1], self.pixels[at + 2]]
    }

    /// Each pixel's color, a row after another.
    pub fn colors(&self) -> Vec<[u8; 3]> {
        (self.pixels.as_chunks::<4>().0.iter())
            .map(|[red, green, blue, _]| [*red, *green, *blue])
            .collect()
    }

    /// The picture as a PPM file at `path`, for a person to look at.
    pub fn write_ppm(&self, path: impl AsRef<std::path::Path>) {
        let mut picture = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        for [red, green, blue, _] in self.pixels.as_chunks::<4>().0 {
            picture.extend_from_slice(&[*red, *green, *blue]);
        }
        std::fs::write(path, picture).expect("the picture written");
    }
}

/// Runs `app`'s effects and resolves it.
pub fn settle(app: &App) {
    app.run_effects();
    app.resolve();
}

/// Waits for `met` on `app`'s page, settling it ([`settle`]) as it waits.
pub fn until(app: &App, what: &str, met: impl FnMut() -> bool) {
    wait(what, met, || settle(app), || text(app));
}

/// A key pressed as a keyboard presses it, with `modifiers` held, and the
/// page settled after ([`settle`]).
pub fn key_with(app: &App, key: keyboard_types::Key, modifiers: keyboard_types::Modifiers) {
    press(app, key, modifiers);
    settle(app);
}

/// A key pressed as a keyboard presses it, with `modifiers` held: a
/// character key types its character unless a modifier but Shift is held.
fn press(app: &App, key: keyboard_types::Key, modifiers: keyboard_types::Modifiers) {
    use blitz_traits::events::{BlitzKeyEvent, KeyState};
    use keyboard_types::{Key, Modifiers};
    let typing = modifiers.is_empty() || modifiers == Modifiers::SHIFT;
    let text = match &key {
        Key::Character(text) if typing => Some(text.as_str().into()),
        _ => None,
    };
    app.dispatch(UiEventData::KeyDown(BlitzKeyEvent {
        text,
        key,
        code: keyboard_types::Code::Unidentified,
        modifiers,
        location: keyboard_types::Location::Standard,
        is_auto_repeating: false,
        is_composing: false,
        state: KeyState::Pressed,
    }));
}

/// A key pressed alone, the page settled after; a capital, or a sign a
/// US keyboard types with Shift, with Shift, as a keyboard types it.
pub fn key(app: &App, key: keyboard_types::Key) {
    key_with(app, key.clone(), alone(&key));
}

/// The modifiers a keyboard holds for `key` pressed alone.
fn alone(key: &keyboard_types::Key) -> keyboard_types::Modifiers {
    let shifted = matches!(&key, keyboard_types::Key::Character(text)
        if text.chars().any(|c| c.is_uppercase() || "~!@#$%^&*()_+{}|:\"<>?".contains(c)));
    match shifted {
        true => keyboard_types::Modifiers::SHIFT,
        false => keyboard_types::Modifiers::default(),
    }
}

/// A view opened in a test, driven as a person drives it. A test's own
/// opened view implements [`Self::app`] (and [`Self::shown`], when what it
/// shows is not the page's words), and has the rest.
pub trait Driven {
    /// The page the view is on.
    fn app(&self) -> &App;

    /// What the view shows, for a failure to say.
    fn shown(&self) -> String {
        text(self.app())
    }

    /// The page's effects run and the page laid out ([`settle`]).
    fn settle(&self) {
        settle(self.app());
    }

    /// An element's box ([`bounds`]).
    fn bounds(&self, node: blitz_dom::NodeId) -> (f32, f32, f32, f32) {
        bounds(self.app(), node)
    }

    /// The middle of an element's box ([`middle`]).
    fn middle(&self, node: blitz_dom::NodeId) -> (f32, f32) {
        middle(self.app(), node)
    }

    /// Text as an input method commits it into the field with the focus,
    /// and the page settled.
    fn commit(&self, text: &str) {
        (self.app()).dispatch(UiEventData::Ime(
            blitz_traits::events::BlitzImeEvent::Commit(text.to_string()),
        ));
        self.settle();
    }

    /// Settles the page ([`settle`]) until `met`, failing with `what` and
    /// what `shown` says if that does not come in time.
    fn until_with(&self, what: &str, met: impl FnMut() -> bool, shown: impl Fn() -> String) {
        wait(what, met, || self.settle(), shown);
    }

    /// Settles the page ([`settle`]) until `met`, failing with `what` and
    /// what is shown if that does not come in time.
    fn until(&self, what: &str, met: impl FnMut() -> bool) {
        self.until_with(what, met, || self.shown());
    }

    /// A key pressed alone, as a keyboard presses it ([`key`]).
    fn key(&self, pressed: keyboard_types::Key) {
        let modifiers = alone(&pressed);
        self.key_with(pressed, modifiers);
    }

    /// A key pressed with `modifiers` held ([`key_with`]).
    fn key_with(&self, key: keyboard_types::Key, modifiers: keyboard_types::Modifiers) {
        press(self.app(), key, modifiers);
        self.settle();
    }

    /// One character typed.
    fn character(&self, character: &str) {
        self.key(keyboard_types::Key::Character(character.into()));
    }

    /// Each character of `text` typed in turn.
    fn type_text(&self, text: &str) {
        for character in text.chars() {
            self.character(&character.to_string());
        }
    }

    /// The text of the element `node`.
    fn text_of(&self, node: blitz_dom::NodeId) -> String {
        let document = self.app().document();
        let document = document.borrow();
        let node = document.get_node(node).expect("the node is on the page");
        node.text_content()
    }
}
