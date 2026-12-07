//! The layer as a view built into a wasm plugin has it: the same `El`
//! and `Page`, over the host's document instead of one of its own.
//!
//! A plugin has no document. Building and changing an element is a call
//! to the host, which does it in its own document, in the place it gave
//! the plugin; reading the layout is a call too, answered while the host
//! runs the plugin's work after a layout or after an event. Signals,
//! effects and handlers are the plugin's own: the host tells it an event
//! reached a node it listens at, and when to run its effects.
//!
//! A view's code is the same on both sides (`plugin.wit` is the whole
//! vocabulary). What a view cannot have here is what does not cross: a
//! paint widget, the input method for an element that is not a field,
//! pastes of text and the clipboard, the page's selection.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::marker::PhantomData;
use std::rc::Rc;
use std::str::FromStr;

use any_spawner::Executor;
use blitz_traits::events::{
    BlitzDataTransfer, BlitzDragDataStoreMode, BlitzDragEvent, BlitzFocusEvent, BlitzImeEvent,
    BlitzInputEvent, BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, BlitzResizeEvent,
    BlitzScrollEvent, BlitzWheelDelta, BlitzWheelEvent, BlitzWheelPhase, BlitzWheelSource,
    DomEvent, DomEventData, EventDispatchSource, KeyState, MouseEventButton, MouseEventButtons,
    Point, PointerCoords, PointerDetails,
};
use blitz_traits::node_id::NodeId;
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};
use reactive_graph::effect::Effect;
use reactive_graph::owner::{Owner, on_cleanup};
use reactive_graph::signal::signal;
use reactive_graph::traits::{Get, Set};

use crate::class::Classes;
use crate::component::Component;
use crate::image_paste::{EVENT as PASTE_IMAGE, PastedImage};
use crate::list::Children;
use crate::reactive::{Accessor, Setter};
use crate::value::{ClassList, Given, Value};

#[doc(hidden)]
pub mod bindings {
    wit_bindgen::generate!({
        path: "wit",
        world: "view",
        pub_export_macro: true,
        export_macro_name: "export_events",
        // (What a view is told is compared with what it was told.)
        additional_derives: [PartialEq],
    });
}

/// The host's `finder` (`horizon:ui/finder`): its listing holds a stream,
/// which a record of the view's own bindings cannot (they derive
/// `PartialEq`), so the interface is generated from a world of its own.
#[doc(hidden)]
pub mod finder_bindings {
    wit_bindgen::generate!({
        path: "wit",
        world: "finder-imports",
    });
}

/// The files under a session's directory, as the shell lists them: the
/// directory it started the session in, and the files under it in batches,
/// then how the listing ended.
pub use finder_bindings::horizon::ui::finder;

use bindings::exports::horizon::ui::events::{
    Coords, DragEvent, EventData, Handled, ImeEvent, KeyEvent, KeyLocation, PointerEvent,
    ResizeEvent, ScrollEvent, WheelDelta, WheelEvent, WheelPhase, WheelSource,
};
use bindings::horizon::ui::document as host;

thread_local! {
    /// The sheets the host has been given, by id.
    static ADOPTED: RefCell<HashSet<&'static str>> = RefCell::default();
}

/// The classes between spaces, their sheets given to the host first.
fn named(classes: &impl Classes) -> String {
    let mut named = String::new();
    classes.each(&mut |class, sheet| {
        if let Some(sheet) = sheet
            && ADOPTED.with(|adopted| adopted.borrow_mut().insert(sheet.id))
        {
            host::adopt_sheet(sheet.id, sheet.css);
        }
        if !named.is_empty() {
            named.push(' ');
        }
        named.push_str(class);
    });
    named
}

type Handler = Rc<dyn Fn(&DomEvent)>;
/// The handlers at a node, by whether they hear an event on its way in.
type Handlers = HashMap<(NodeId, bool), Vec<(&'static str, Handler)>>;
/// What takes an image pasted at a node.
type ImageHandler = Rc<dyn Fn(&PastedImage)>;
/// What takes an image pasted at each node, in its order.
type ImageHandlers = HashMap<NodeId, Vec<ImageHandler>>;
/// Work done after every layout, under the id it is taken back out by.
type LayoutWork = (u64, Box<dyn FnMut(&Page)>);
type DispatchedWork = Box<dyn FnOnce(&Page)>;

/// What the layer keeps on the plugin's side.
#[derive(Default)]
struct Kept {
    handlers: RefCell<Handlers>,
    /// What takes an image pasted at each node.
    pasted_images: RefCell<ImageHandlers>,
    laid_out: RefCell<Vec<LayoutWork>>,
    retired: RefCell<HashSet<u64>>,
    dispatched: RefCell<Vec<DispatchedWork>>,
    next_id: Cell<u64>,
    /// What the plugin's work is made under, for as long as it is loaded:
    /// what its handlers and tasks make.
    owner: RefCell<Option<Owner>>,
    /// What each view mounted was made under, by its root.
    mounts: RefCell<HashMap<u64, Owner>>,
    /// What the view last put over the workspace was made under.
    over: RefCell<Option<Owner>>,
    /// The fields text is typed into among the nodes the plugin made: the
    /// document that knows what a node is is the host's.
    text_fields: RefCell<HashSet<NodeId>>,
}

thread_local! {
    static KEPT: Kept = Kept::default();
    static PREVENTED: Cell<bool> = const { Cell::new(false) };
    static STOPPED: Cell<bool> = const { Cell::new(false) };
}

/// From a handler: the document does not do what it would have done with
/// the event itself.
pub fn prevent_default() {
    PREVENTED.set(true);
}

/// From a handler: the event goes to no element further out.
pub fn stop_propagation() {
    STOPPED.set(true);
}

/// From a pointer's handler (its press): the pointer's moves and its
/// release go to `element` until its button comes up, wherever the
/// pointer is.
pub fn capture_pointer(element: El) {
    host::capture_pointer(id(element));
}

/// An element being built: a node of the host's document already.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct El(pub NodeId);

fn id(element: El) -> u64 {
    element.0.as_u64()
}

fn node(number: u64) -> NodeId {
    NodeId::from_u64(number)
}

pub fn el(tag: &str) -> El {
    let made = node(host::create_element(tag));
    if matches!(tag, "input" | "textarea") {
        KEPT.with(|kept| kept.text_fields.borrow_mut().insert(made));
    }
    El(made)
}

/// An element of SVG (`svg`, and what is drawn inside it): as a browser's
/// `createElementNS`, where [`el`] is its `createElement`, whose elements
/// are HTML's whatever their name.
pub fn svg(tag: &str) -> El {
    El(node(host::create_element_ns(
        "http://www.w3.org/2000/svg",
        tag,
    )))
}

/// Whether `node` is a field text is typed into, where a key that is a
/// character is typed rather than pressed.
pub fn is_text_field(node: NodeId) -> bool {
    KEPT.with(|kept| kept.text_fields.borrow().contains(&node))
}

/// Takes a node out for good, and with it the handlers kept for what
/// went.
fn drop_node(dropped: NodeId) {
    let gone = host::remove(dropped.as_u64());
    KEPT.with(|kept| {
        let mut handlers = kept.handlers.borrow_mut();
        let mut text_fields = kept.text_fields.borrow_mut();
        for gone in gone {
            handlers.remove(&(node(gone), false));
            handlers.remove(&(node(gone), true));
            text_fields.remove(&node(gone));
            kept.pasted_images.borrow_mut().remove(&node(gone));
        }
    });
}

impl El {
    /// An attribute, as it is or following what gives it.
    pub fn attr(self, attribute: &str, value: impl Value<String>) -> Self {
        self.following(attribute, value, host::set_attribute)
    }

    /// Adds classes to the element's: a CSS module's (whose sheet comes
    /// into the document with it), or the page's own by name.
    ///
    /// Classes that follow what gives them are taken off and put on as
    /// that changes, beside the ones the element has otherwise.
    pub fn class(self, classes: impl Value<ClassList>) -> Self {
        match classes.value() {
            Given::Fixed(classes) => host::change_classes(id(self), "", &named(&classes)),
            Given::Read(read) => {
                Effect::new(move |earlier: Option<String>| {
                    let now = named(&read());
                    host::change_classes(id(self), earlier.as_deref().unwrap_or(""), &now);
                    now
                });
            }
        }
        self
    }

    /// One property of the element's own style, as it is or following
    /// what gives it.
    pub fn style(self, property: &str, value: impl Value<String>) -> Self {
        self.following(property, value, host::set_style)
    }

    /// Sets the string the host keeps under `name` on the element -- an
    /// attribute or a style property -- as it is or following what gives
    /// it.
    fn following(
        self,
        name: &str,
        value: impl Value<String>,
        set: impl Fn(u64, &str, &str) + 'static,
    ) -> Self {
        match value.value() {
            Given::Fixed(value) => set(id(self), name, &value),
            Given::Read(read) => {
                let name = name.to_string();
                Effect::new(move |_| set(id(self), &name, &read()));
            }
        }
        self
    }

    /// Puts a component's element at the end of this one's.
    pub fn child(self, child: impl Component) -> Self {
        let child = child.view();
        host::append(id(self), id(child));
        self
    }

    /// Puts children at the end of this element's, in order: components
    /// built once, or children that follow a list ([`Accessor::map_keyed`](crate::Accessor::map_keyed)).
    pub fn children(self, children: impl Children) -> Self {
        children.put(self);
        self
    }

    /// A text node at the end of the element's children, as it is or
    /// following what gives it.
    pub fn text(self, text: impl Value<String>) -> Self {
        match text.value() {
            Given::Fixed(text) => host::append(id(self), host::create_text(&text)),
            Given::Read(read) => {
                let text_node = host::create_text("");
                host::append(id(self), text_node);
                Effect::new(move |_| host::set_text(text_node, &read()));
            }
        }
        self
    }

    /// Scrolls a scrolling element to a place in its content.
    pub fn scroll_to(self, x: f64, y: f64) -> Self {
        host::scroll_to(id(self), x, y);
        self
    }

    /// Scrolls a scrolling element by an amount.
    pub fn scroll_by(self, x: f64, y: f64) -> Self {
        host::scroll_by(id(self), x, y);
        self
    }

    /// Scrolls what the element is inside, as little as it takes, for it
    /// to be in view (`scrollIntoView`, nearest), once the document is next
    /// laid out.
    pub fn scroll_into_view(self) -> Self {
        host::scroll_into_view(id(self));
        self
    }

    /// Replaces what a text field holds.
    pub fn set_value(self, text: &str) -> Self {
        host::set_value(id(self), text);
        self
    }

    /// Takes the element out of where it is, whole, to be put somewhere
    /// else.
    pub fn detach(self) -> Self {
        host::detach(id(self));
        self
    }

    /// Takes the element out for good, with everything inside it.
    pub fn remove(self) {
        drop_node(self.0);
    }

    fn listen(self, event: &'static str, capture: bool, handler: Handler) -> Self {
        KEPT.with(|kept| {
            let mut handlers = kept.handlers.borrow_mut();
            let at = handlers.entry((self.0, capture)).or_default();
            // The host is told once for each event at a node.
            if !at.iter().any(|(known, _)| *known == event) {
                host::listen(id(self), event, capture);
            }
            at.push((event, handler));
        });
        self
    }

    /// Runs `handler` for the DOM event `event` that reaches this element.
    pub fn on(self, event: &'static str, handler: impl Fn(&DomEvent) + 'static) -> Self {
        self.listen(event, false, Rc::new(handler))
    }

    /// Runs `handler` for the DOM event `event` on its way in to an
    /// element inside this one, before that element's own handlers.
    pub fn on_capture(self, event: &'static str, handler: impl Fn(&DomEvent) + 'static) -> Self {
        self.listen(event, true, Rc::new(handler))
    }

    /// Runs `handler` with an image pasted while this element or something
    /// inside it has the focus. The host asks the clipboard for an image
    /// in place of its text there, and hands it to this element alone.
    pub fn on_paste_image(self, handler: impl Fn(&PastedImage) + 'static) -> Self {
        let first = KEPT.with(|kept| {
            let mut pasted_images = kept.pasted_images.borrow_mut();
            let at = pasted_images.entry(self.0).or_default();
            at.push(Rc::new(handler));
            at.len() == 1
        });
        // (The host is told once for each node.)
        if first {
            host::listen(id(self), PASTE_IMAGE, false);
        }
        self
    }

    /// A child that is there while `shown` says so, built by `view` each
    /// time it appears.
    pub fn when<C: Component + 'static>(
        self,
        shown: impl Fn() -> bool + 'static,
        view: impl Fn() -> C + 'static,
    ) -> Self {
        let shown = Accessor::from(move || if shown() { vec![()] } else { Vec::new() });
        self.children(shown.map_keyed(move |_| view().view()))
    }

    /// Moves keyboard focus here once the document is next laid out.
    pub fn focus(self) -> Self {
        host::focus(id(self), false);
        self
    }

    /// [`focus`](Self::focus) for the first thing inside this element that
    /// takes focus.
    pub fn focus_within(self) -> Self {
        host::focus(id(self), true);
        self
    }

    /// The element's size as laid out, width and height, following it as
    /// it changes (`ResizeObserver`): nothing before it is laid out. What
    /// changes as it does is laid out again before the frame is painted.
    pub fn size(self) -> Accessor<Option<(f64, f64)>> {
        state(host::size(id(self)))
    }

    /// How far the element is scrolled down and how far it can be, as
    /// laid out, following it as it changes: given as [`El::size`] is.
    pub fn scrolled(self) -> Accessor<Option<(f64, f64)>> {
        state(host::scrolled(id(self)))
    }

    /// How many lines a text field's text takes, wrapped ones counted,
    /// following it as it changes: given as [`El::size`] is.
    pub fn lines(self) -> Accessor<Option<u32>> {
        state(host::lines(id(self)))
    }

    /// Whether the focus is on the element itself (`:focus`), as the
    /// focus events say.
    pub fn has_focus(self) -> Accessor<bool> {
        let (on, set_on) = crate::reactive::signal(false);
        self.on("focusout", move |_| set_on.set(false))
            .on("focusin", move |event| set_on.set(event.target == self.0));
        on
    }

    /// Whether the focus is on the element or inside it (`:focus-within`),
    /// as the focus events say: it follows the focus as it moves, from a
    /// press or from code.
    pub fn has_focus_within(self) -> Accessor<bool> {
        let (within, set_within) = crate::reactive::signal(false);
        // (Moved inside, the focus leaves and comes back in turn.)
        self.on("focusout", move |_| set_within.set(false))
            .on("focusin", move |_| set_within.set(true));
        within
    }
}

/// Elements that follow a list (of those [`Accessor::map_keyed`] made,
/// which are kept; others are made anew each time), put just before a
/// marker of the list's place among its parent's children, whatever else
/// the parent holds. An element no longer in the list is let go of.
impl Children for Accessor<Vec<El>> {
    fn put(self, parent: El) {
        let marker = host::create_comment("each");
        host::append(id(parent), marker);
        self.follow(move |ran| {
            let numbers = |elements: &[El]| -> Vec<u64> {
                elements.iter().map(|element| id(*element)).collect()
            };
            let (order, built) = (numbers(&ran.order), numbers(&ran.built));
            for gone in ran.gone {
                drop_node(gone.0);
            }
            if ran.moved || !order.ends_with(&built) {
                host::insert_before(marker, &order);
            } else if !built.is_empty() {
                host::insert_before(marker, &built);
            }
        });
    }
}

/// A box on the page, in CSS pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The page as it was last laid out, to ask things of: the host's, while
/// it runs this plugin's work after a layout or after an event.
pub struct Page<'a>(PhantomData<&'a ()>);

impl Page<'_> {
    /// Where an element's box is on the page.
    pub fn bounds(&self, element: El) -> Option<Bounds> {
        host::bounds_of(id(element)).map(|bounds| Bounds {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
        })
    }

    /// The plugin's elements drawn at a point of the page, innermost
    /// first.
    pub fn under(&self, x: f32, y: f32) -> Vec<El> {
        (host::under(x, y).into_iter())
            .map(|under| El(node(under)))
            .collect()
    }

    /// Whether the keys go to this element.
    pub fn has_focus(&self, element: El) -> bool {
        host::has_focus(id(element))
    }

    /// Whether the keys go to this element or to something inside it.
    pub fn has_focus_within(&self, element: El) -> bool {
        host::has_focus_within(id(element))
    }

    /// An element's attribute, as it is set now; `None` where it is not.
    pub fn attribute(&self, element: El, name: &str) -> Option<String> {
        host::attribute(id(element), name)
    }

    /// Whether `element` is `ancestor` or inside it.
    pub fn contains(&self, ancestor: El, element: El) -> bool {
        host::contains(id(ancestor), id(element))
    }
}

/// The text selected on the page outside any field, as far as it is in
/// the plugin's own elements, following it as it changes: for each
/// element whose own lines of text the selection covers part of, that
/// text and the bytes of it covered.
pub fn selection() -> Accessor<Vec<Selected>> {
    state(host::selection())
}

pub use bindings::horizon::ui::document::Selected;

impl Selected {
    /// The element.
    pub fn element(&self) -> El {
        El(node(self.node))
    }
}

/// Runs `work` after every layout from now on, for as long as what it was
/// made under does.
pub fn each_layout(work: impl FnMut(&Page) + 'static) {
    KEPT.with(|kept| {
        let id = kept.next_id.get();
        kept.next_id.set(id + 1);
        kept.laid_out.borrow_mut().push((id, Box::new(work)));
        if Owner::current().is_some() {
            on_cleanup(move || {
                KEPT.with(|kept| {
                    kept.retired.borrow_mut().insert(id);
                });
            });
        }
    });
    // (Said each time some is added: the host calls for it from then.)
    host::layout_work(true);
}

/// Asks `work`'s questions of the page as soon as the event being handled
/// has been dispatched, before any effect runs.
pub fn dispatched(work: impl FnOnce(&Page) + 'static) {
    KEPT.with(|kept| kept.dispatched.borrow_mut().push(Box::new(work)));
}

/// From [`each_layout`] work: the document is laid out again before it is
/// painted.
pub fn relayout() {
    host::relayout();
}

// -- what the host calls ----------------------------------------------------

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
fn event(name: &str, target: NodeId, data: &EventData) -> Option<DomEvent> {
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
        ("resize", EventData::Resize(resize)) => DomEventData::Resize(resize_event(resize)),
        ("composition", EventData::Ime(ime)) => DomEventData::Ime(ime_event(ime)),
        (_, EventData::Drag(drag)) => drag_data(name, drag)?,
        (_, EventData::Keybinding(selector)) => {
            DomEventData::AppleStandardKeybinding(selector.as_str().into())
        }
        (_, EventData::Pointer(pointer)) => pointer_data(name, pointer)?,
        _ => return None,
    };
    Some(DomEvent::new(target, data, EventDispatchSource::Input))
}

/// Builds the view `view` makes, under an owner that is the plugin's for
/// as long as it is loaded.
pub fn mount(view: impl FnOnce() -> Option<El>) -> Option<u64> {
    let _ = Executor::init_local_custom_executor(Effects);
    // (The plugin's owner, made as its first view is: what its handlers
    // make is its.)
    let plugin = KEPT.with(|kept| {
        (kept.owner.borrow_mut())
            .get_or_insert_with(|| {
                let owner = Owner::new();
                owner.set();
                owner
            })
            .clone()
    });
    let owner = plugin.child();
    let root = owner.with(view).map(id);
    match root {
        Some(root) => KEPT.with(|kept| _ = kept.mounts.borrow_mut().insert(root, owner)),
        None => owner.cleanup(),
    }
    root
}

/// Lets go of the view whose root is `root`, with all it made.
pub fn unmount(root: u64) {
    let owner = KEPT.with(|kept| kept.mounts.borrow_mut().remove(&root));
    if let Some(owner) = owner {
        owner.cleanup();
    }
}

/// Runs the handlers at `node` for an event the host says reached it.
pub fn handle(at: u64, target: u64, name: &str, capture: bool, data: &EventData) -> Handled {
    // Cloned out: a handler may add handlers (a row made in it).
    let handlers: Vec<Handler> = KEPT.with(|kept| {
        (kept
            .handlers
            .borrow()
            .get(&(node(at), capture))
            .into_iter()
            .flatten())
        .filter(|(event, _)| *event == name)
        .map(|(_, handler)| handler.clone())
        .collect()
    });
    if let Some(event) = event(name, node(target), data) {
        for handler in handlers {
            handler(&event);
        }
    }
    // The host's own event, not one of the document's: what takes a pasted
    // image at the node hears it, and there is no DOM event to make.
    if let EventData::PasteImage(image) = data {
        let image = PastedImage {
            mime_type: image.mime_type.clone(),
            bytes: image.bytes.clone(),
        };
        let handlers: Vec<ImageHandler> = KEPT.with(|kept| {
            (kept
                .pasted_images
                .borrow()
                .get(&node(at))
                .into_iter()
                .flatten())
            .cloned()
            .collect()
        });
        for handler in handlers {
            handler(&image);
        }
    }
    Handled {
        prevent_default: PREVENTED.replace(false),
        stop_propagation: STOPPED.replace(false),
        asks_page: KEPT.with(|kept| !kept.dispatched.borrow().is_empty()),
    }
}

/// Carries out the command `name` the element `at` declares.
pub fn command(at: u64, name: &str) -> bool {
    crate::commands::run(El(node(at)), name)
}

/// Runs what handlers left to ask the page.
pub fn after_dispatch() {
    let work = KEPT.with(|kept| std::mem::take(&mut *kept.dispatched.borrow_mut()));
    let page = Page(PhantomData);
    for work in work {
        work(&page);
    }
}

/// Runs the work that follows a layout.
pub fn after_layout() {
    // Taken out while it runs: work may register more, or retire some.
    let mut work = KEPT.with(|kept| {
        let mut work = std::mem::take(&mut *kept.laid_out.borrow_mut());
        work.retain(|(id, _)| !kept.retired.borrow_mut().remove(id));
        work
    });
    let page = Page(PhantomData);
    for (_, work) in &mut work {
        work(&page);
    }
    KEPT.with(|kept| {
        work.append(&mut kept.laid_out.borrow_mut());
        *kept.laid_out.borrow_mut() = work;
    });
}

/// Runs the effects of the signals written since the last call: what the
/// host calls (`events.run-effects`), when the document may be changed.
/// A view does not; it writes signals.
pub fn run_effects() {
    Executor::poll_local();
}

/// One of the futures the signals' library runs its effects as.
struct Running {
    future: RefCell<Option<Task>>,
    /// It was woken (or has not run yet) and has not been polled since.
    ready: std::sync::atomic::AtomicBool,
}

// SAFETY: a plugin has one thread; the library asks for a waker that could
// be sent to another, and none is.
unsafe impl Send for Running {}
unsafe impl Sync for Running {}

impl std::task::Wake for Running {
    fn wake(self: std::sync::Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &std::sync::Arc<Self>) {
        use std::sync::atomic::Ordering;
        if !self.ready.swap(true, Ordering::Relaxed) {
            READY.with(|ready| ready.borrow_mut().push(self.clone()));
            effects_wait();
        }
    }
}

thread_local! {
    /// The effects that wait to be run.
    static READY: RefCell<Vec<std::sync::Arc<Running>>> = const { RefCell::new(Vec::new()) };
    /// The host has been told some wait, and has not run them since.
    static TOLD: Cell<bool> = const { Cell::new(false) };
}

/// Tells the host effects wait, once for all that do until it runs them.
fn effects_wait() {
    if !TOLD.replace(true) {
        host::effects_wait();
    }
}

/// What the signals' library runs effects on: they wait until the host
/// asks for them ([`run_effects`]), and the host is told when the first
/// one waits. So an effect runs only where the document may be changed,
/// whoever wrote the signal it read and wherever.
struct Effects;

impl Effects {
    fn waits(future: Task) {
        let running = std::sync::Arc::new(Running {
            future: RefCell::new(Some(future)),
            ready: std::sync::atomic::AtomicBool::new(false),
        });
        std::task::Wake::wake(running);
    }
}

impl any_spawner::CustomExecutor for Effects {
    fn spawn(&self, future: any_spawner::PinnedFuture<()>) {
        Self::waits(future);
    }

    fn spawn_local(&self, future: any_spawner::PinnedLocalFuture<()>) {
        Self::waits(future);
    }

    fn poll_local(&self) {
        use std::sync::atomic::Ordering;
        // Until none waits: an effect may write what another reads.
        loop {
            let ready = READY.with(|ready| std::mem::take(&mut *ready.borrow_mut()));
            if ready.is_empty() {
                break;
            }
            for running in ready {
                running.ready.store(false, Ordering::Relaxed);
                // (Taken out while it is polled: polling it may wake it.)
                let Some(mut future) = running.future.borrow_mut().take() else {
                    continue;
                };
                let waker = std::task::Waker::from(running.clone());
                let mut context = std::task::Context::from_waker(&waker);
                if future.as_mut().poll(&mut context).is_pending() {
                    *running.future.borrow_mut() = Some(future);
                }
            }
        }
        TOLD.set(false);
    }
}

/// Hands a URL to the desktop.
pub fn open_url(url: &str) {
    bindings::horizon::ui::desktop::open_url(url);
}

/// A value as WAVE text, the form the host keeps a pane's state in: the
/// plugin macro writes it for a pane's `State`.
pub trait Wave {
    fn wave(&self, into: &mut String);
}

/// The state of one of the plugin's views of a pane, which says which:
/// the plugin macro writes it for each view's `State`.
pub trait Shown: Wave {
    /// The view's name among the plugin's: its module's, kebab-case.
    const VIEW: &'static str;
}

impl Wave for String {
    fn wave(&self, into: &mut String) {
        into.push_str(&wave_string(self));
    }
}

impl Wave for bool {
    fn wave(&self, into: &mut String) {
        into.push_str(if *self { "true" } else { "false" });
    }
}

macro_rules! wave_as_written {
    ($($number:ty),*) => {
        $(
            impl Wave for $number {
                fn wave(&self, into: &mut String) {
                    into.push_str(&self.to_string());
                }
            }
        )*
    };
}

wave_as_written!(u8, u16, u32, u64, i8, i16, i32, i64, f32, f64);

impl<T: Wave> Wave for Option<T> {
    fn wave(&self, into: &mut String) {
        match self {
            Some(value) => {
                into.push_str("some(");
                value.wave(into);
                into.push(')');
            }
            None => into.push_str("none"),
        }
    }
}

impl<T: Wave> Wave for Vec<T> {
    fn wave(&self, into: &mut String) {
        into.push('[');
        for (index, value) in self.iter().enumerate() {
            if index > 0 {
                into.push_str(", ");
            }
            value.wave(into);
        }
        into.push(']');
    }
}

/// Mounts the view a pane's `mount` makes on the state the pane kept (the
/// plugin macro's): the state as a signal, which goes back to the host as
/// it is written, and the title the view says, to the host as it changes.
#[doc(hidden)]
pub fn mount_pane<S>(
    kept: Option<S>,
    make: impl FnOnce(Accessor<Option<S>>, Setter<Option<S>>) -> El,
) -> u64
where
    S: Wave + 'static,
{
    mount(move || {
        let root = ViewRoot::provided();
        let (state, set_state) = crate::reactive::signal(kept);
        let mounted = make(state, set_state);
        let view = id(mounted);
        root.0.store(view, std::sync::atomic::Ordering::Relaxed);
        // (Not as it starts: the host mounted it on that.)
        Effect::new(move |was: Option<Option<String>>| {
            let now = state.with(|state| {
                state.as_ref().map(|state| {
                    let mut written = String::new();
                    state.wave(&mut written);
                    written
                })
            });
            if let (Some(was), Some(written)) = (&was, &now)
                && was.as_ref() != Some(written)
            {
                bindings::horizon::ui::pane::set_state(view, written);
            }
            now
        });
        Some(mounted)
    })
    .unwrap_or_default()
}

/// [`mount_pane`] for a pane that keeps no state.
#[doc(hidden)]
pub fn mount_stateless(make: impl FnOnce() -> El) -> u64 {
    mount(move || {
        let root = ViewRoot::provided();
        let mounted = make();
        root.0
            .store(id(mounted), std::sync::atomic::Ordering::Relaxed);
        Some(mounted)
    })
    .unwrap_or_default()
}

/// The root of the view of a pane being made, for what is made under it:
/// which view asks, when it asks the host something of itself.
#[derive(Clone)]
struct ViewRoot(std::sync::Arc<std::sync::atomic::AtomicU64>);

impl ViewRoot {
    /// One for the view about to be made, under the owner it is made
    /// under; its root is said once it is made.
    fn provided() -> Self {
        let root = Self(Default::default());
        reactive_graph::owner::provide_context(root.clone());
        root
    }

    /// The root of the view whose work this is, if it is one's.
    fn asking() -> Option<u64> {
        let root = reactive_graph::owner::use_context::<Self>()?;
        Some(root.0.load(std::sync::atomic::Ordering::Relaxed)).filter(|root| *root != 0)
    }
}

/// Where [`show`] shows a view.
pub use bindings::horizon::ui::pane::Place;

/// Shows the plugin's view `state` is the state of, on it, where `place`
/// says: beside the view this is the work of (`Place::Beside`) -- in the
/// pane its tab has of that view, made again on `state`, else in a split
/// of its pane -- in its place (`Place::Here`), or in a new tab. Work of
/// no view's (a handler, a job) is the work of the pane the keys are in.
pub fn show<S: Shown>(state: &S, place: Place) {
    let mut written = String::new();
    state.wave(&mut written);
    bindings::horizon::ui::pane::show(ViewRoot::asking(), S::VIEW, &written, place);
}

/// A file the person chose, or the command line named.
pub use bindings::horizon::ui::files::File;

type Task = std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>;

thread_local! {
    /// Tasks asked for and not started yet.
    static ASKED: RefCell<Vec<Task>> = const { RefCell::new(Vec::new()) };
    /// What wakes the task that starts them.
    static STARTER: RefCell<Option<std::task::Waker>> = const { RefCell::new(None) };
}

/// Runs `task` as one of the plugin's own tasks: it goes on after the call
/// that asked for it, the host giving it a turn whenever it is woken.
/// [`spawn`] for a task that says itself when it ends (a watch, a view
/// over the workspace), whatever it was started under.
pub fn spawn_unowned(task: impl std::future::Future<Output = ()> + 'static) {
    ASKED.with(|asked| asked.borrow_mut().push(Box::pin(task)));
    if let Some(starter) = STARTER.with(|starter| starter.borrow().clone()) {
        starter.wake();
    }
}

pub fn spawn(task: impl std::future::Future<Output = ()> + 'static) {
    // (Started by a view, it ends with that view: dropped, with what it
    // waits on, when what it was started under is let go of.)
    match Owner::current() {
        Some(_) => {
            let end = Rc::new(End::default());
            let ending = end.clone();
            crate::reactive::on_cleanup(move || ending.end());
            spawn_unowned(ended_by(end, task));
        }
        None => spawn_unowned(task),
    }
}

/// What ends a task ([`ended_by`]): ended, the task is woken, and drops
/// what it waits on.
#[derive(Default)]
struct End {
    ended: Cell<bool>,
    waits: RefCell<Option<std::task::Waker>>,
}

impl End {
    fn end(&self) {
        self.ended.set(true);
        if let Some(waker) = self.waits.borrow_mut().take() {
            waker.wake();
        }
    }
}

/// `task`, until `end` is ended.
fn ended_by(
    end: Rc<End>,
    task: impl std::future::Future<Output = ()> + 'static,
) -> impl std::future::Future<Output = ()> + 'static {
    let mut task = Box::pin(task);
    std::future::poll_fn(move |context| {
        if end.ended.get() {
            return std::task::Poll::Ready(());
        }
        *end.waits.borrow_mut() = Some(context.waker().clone());
        task.as_mut().poll(context)
    })
}

/// Starts the task that starts the tasks asked for (`events.tasks`).
pub fn start_tasks() {
    wit_bindgen::spawn_local(std::future::poll_fn(|context| {
        STARTER.with(|starter| *starter.borrow_mut() = Some(context.waker().clone()));
        for task in ASKED.with(|asked| std::mem::take(&mut *asked.borrow_mut())) {
            wit_bindgen::spawn_local(task);
        }
        std::task::Poll::<()>::Pending
    }));
}

/// A file watched ([`watch`]): until it is dropped, `changed` is called
/// whenever the file changed and has sat still. `changed` reads
/// the file and writes signals, whose effects draw it; it does not
/// change the document itself, which may not be changed when it is
/// called.
pub struct Watch(Rc<End>);

impl Drop for Watch {
    /// The task that follows the file ends, with the stream it reads.
    fn drop(&mut self) {
        self.0.end();
    }
}

/// Watches the file at `path` (`horizon:ui/files`' `changes`, a state
/// followed for each change).
pub fn watch(path: &str, changed: impl Fn() + 'static) -> Watch {
    // Watched from here on, not from when the task first runs: a change
    // before that would not be seen.
    let (_, mut changes) = bindings::horizon::ui::files::changes(path);
    let end = Rc::new(End::default());
    spawn_unowned(ended_by(end.clone(), async move {
        // (What it writes to signals is drawn when the host next runs the
        // plugin's effects: a task does not change the document.)
        while let Some(Ok(_)) = changes.next().await {
            changed();
        }
    }));
    Watch(end)
}

/// A state of the host's, as a function of `plugin.wit` gives it -- the
/// value as it is now, and a stream that gives the latest each time it
/// changes -- as a signal: followed for as long as what it was made under
/// lasts, and the stream let go of with it.
///
/// ```ignore
/// let workspace = guest::state(workspace::workspace());
/// ```
pub fn state<T: 'static>((now, mut changes): (T, wit_bindgen::StreamReader<T>)) -> Accessor<T> {
    let (value, set) = crate::reactive::signal(now);
    spawn(async move {
        while let Some(now) = changes.next().await {
            set.try_set(now);
        }
    });
    value
}

/// A state of the plugin's, for the host -- what a function a plugin
/// exports gives as `tuple<T, stream<T>>`, made of the signal `value` as
/// [`state`] makes one of it: its value now, and a stream that gives the
/// latest each time it changes (one the host has not read before the
/// next is skipped). Given until the host lets go of the stream, or what
/// it was made under goes. `stream` is a new stream of the plugin's
/// bindings, which only they make.
///
/// ```ignore
/// guest::give(summary, bindings::wit_stream::new())
/// ```
pub fn give<T: Clone + 'static>(
    value: Accessor<T>,
    (mut writer, reader): (wit_bindgen::StreamWriter<T>, wit_bindgen::StreamReader<T>),
) -> (T, wit_bindgen::StreamReader<T>) {
    let _ = Executor::init_local_custom_executor(Effects);
    let now = value.get_untracked();
    // The latest not yet given, and the task that waits for one.
    let latest: Rc<RefCell<(Option<T>, Option<std::task::Waker>)>> = Rc::default();
    let told = latest.clone();
    // (Its first run gives again what was given now, at worst: whether it
    // changed in between is not known without comparing.)
    Effect::new(move |_| {
        let now = value.get();
        let mut told = told.borrow_mut();
        told.0 = Some(now);
        if let Some(waits) = told.1.take() {
            waits.wake();
        }
    });
    spawn(async move {
        loop {
            let next = std::future::poll_fn(|context| {
                let mut latest = latest.borrow_mut();
                match latest.0.take() {
                    Some(next) => std::task::Poll::Ready(next),
                    None => {
                        latest.1 = Some(context.waker().clone());
                        std::task::Poll::Pending
                    }
                }
            })
            .await;
            // (Given back: the host has let go of the stream.)
            if writer.write_one(next).await.is_some() {
                break;
            }
        }
    });
    (now, reader)
}

/// Runs `task` as a job of the plugin's: apart from the view that starts
/// it, which may go before it is done, the plugin's instance kept while it
/// runs (`horizon:ui/jobs`).
pub fn job(task: impl std::future::Future<Output = ()> + 'static) {
    let held = bindings::horizon::ui::jobs::Job::new();
    spawn_unowned(async move {
        task.await;
        drop(held);
    });
}

/// `text` as a WAVE string.
pub fn wave_string(text: &str) -> String {
    let mut written = String::with_capacity(text.len() + 2);
    written.push('"');
    for character in text.chars() {
        match character {
            '"' => written.push_str("\\\""),
            '\\' => written.push_str("\\\\"),
            '\n' => written.push_str("\\n"),
            '\r' => written.push_str("\\r"),
            '\t' => written.push_str("\\t"),
            character if character.is_control() => {
                written.push_str(&format!("\\u{{{:x}}}", character as u32));
            }
            character => written.push(character),
        }
    }
    written.push('"');
    written
}

/// What a view over the workspace takes itself away with.
#[derive(Clone, Default)]
pub struct Close(Rc<End>);

impl Close {
    /// Takes the view away.
    pub fn close(&self) {
        self.0.end();
    }
}

/// What the workspace's cursor is on (`horizon:ui/workspace`).
pub use bindings::horizon::ui::workspace::CursorTarget;

/// Moves the workspace's cursor from `view` to the session `session`
/// (`horizon:ui/sessions`' id), shown while the focus is in `view` and for
/// as long as it is there; none takes it back.
pub fn set_cursor(view: El, session: Option<&str>) {
    bindings::horizon::ui::workspace::set_cursor(id(view), session);
}

/// Puts the view `view` makes over the workspace, in a sheet in the middle
/// of it and with the keys (`horizon:ui/modal`), until it is left -- a
/// press outside the sheet, Escape the view did not stop, something else
/// put over the workspace -- or takes itself away with what `view` is
/// given. The view is let go of then, with what was made for it.
pub fn modal(view: impl FnOnce(Close) -> El) {
    let _ = Executor::init_local_custom_executor(Effects);
    let outer = Owner::new();
    let inner = outer.child();
    let close = Close::default();
    // (Opened by a view, it goes with that view.)
    if Owner::current().is_some() {
        let closing = close.clone();
        crate::reactive::on_cleanup(move || closing.close());
    }
    let root = inner.with(|| view(close.clone()));
    let shown = bindings::horizon::ui::modal::Modal::new(id(root));
    // (A task does not change the document: the view is let go of by an
    // effect, when the task says it is there no longer.)
    let (there, set_there) = outer.with(|| signal(true));
    outer.with(|| {
        Effect::new(move |_| {
            if !there.get() {
                inner.cleanup();
                drop_node(root.0);
            }
        })
    });
    let (_, mut changes) = shown.shown();
    spawn_unowned(async move {
        // (Until it is not there, or it is taken away.)
        ended_by(close.0, async move {
            while let Some(true) = changes.next().await {}
        })
        .await;
        // (Dropped, it is taken away if it was there still.)
        drop(shown);
        let _ = set_there.try_set(false);
    });
    // (Kept until the next: what the effect and the signal are made under.)
    KEPT.with(|kept| *kept.over.borrow_mut() = Some(outer));
}

/// Exports what every plugin exports (`events`): a plugin's crate calls
/// it once, beside its own exports.
#[macro_export]
macro_rules! export_view {
    () => {
        const _: () = {
            struct HorizonEvents;

            impl $crate::guest::bindings::exports::horizon::ui::events::Guest for HorizonEvents {
                fn handle(
                    node: u64,
                    target: u64,
                    event: String,
                    capture: bool,
                    data: $crate::guest::bindings::exports::horizon::ui::events::EventData,
                ) -> $crate::guest::bindings::exports::horizon::ui::events::Handled {
                    $crate::guest::handle(node, target, &event, capture, &data)
                }

                fn unmount(root: u64) {
                    $crate::guest::unmount(root);
                }

                fn command(node: u64, name: String) -> bool {
                    $crate::guest::command(node, &name)
                }

                fn after_dispatch() {
                    $crate::guest::after_dispatch();
                }

                fn after_layout() {
                    $crate::guest::after_layout();
                }

                fn run_effects() {
                    $crate::guest::run_effects();
                }

                async fn tasks() {
                    $crate::guest::start_tasks();
                }
            }

            $crate::guest::bindings::export_events!(
                HorizonEvents with_types_in $crate::guest::bindings
            );
        };
    };
}
