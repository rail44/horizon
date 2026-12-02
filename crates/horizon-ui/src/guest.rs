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
//! pastes and the clipboard, the page's selection.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::marker::PhantomData;
use std::rc::Rc;
use std::str::FromStr;

use any_spawner::Executor;
use blitz_traits::events::{
    BlitzFocusEvent, BlitzInputEvent, BlitzKeyEvent, BlitzPointerEvent, BlitzPointerId, DomEvent,
    DomEventData, EventDispatchSource, KeyState, MouseEventButton, MouseEventButtons,
    PointerCoords,
};
use blitz_traits::node_id::NodeId;
use keyboard_types::{Code, Key, Location, Modifiers, NamedKey};
use reactive_graph::effect::Effect;
use reactive_graph::owner::{Owner, on_cleanup};
use reactive_graph::signal::signal;
use reactive_graph::traits::{Get, Set};

use crate::class::Classes;
use crate::component::Component;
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

use bindings::exports::horizon::ui::events::{EventData, Handled, KeyEvent, PointerEvent};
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
/// Work done after every layout, under the id it is taken back out by.
type LayoutWork = (u64, Box<dyn FnMut(&Page)>);
type DispatchedWork = Box<dyn FnOnce(&Page)>;

/// What the layer keeps on the plugin's side.
#[derive(Default)]
struct Kept {
    handlers: RefCell<Handlers>,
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
        }
    });
}

impl El {
    /// An attribute, as it is or following what gives it.
    pub fn attr(self, attribute: &str, value: impl Value<String>) -> Self {
        match value.value() {
            Given::Fixed(value) => host::set_attribute(id(self), attribute, &value),
            Given::Read(read) => {
                let attribute = attribute.to_string();
                Effect::new(move |_| host::set_attribute(id(self), &attribute, &read()));
            }
        }
        self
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
        match value.value() {
            Given::Fixed(value) => host::set_style(id(self), property, &value),
            Given::Read(read) => {
                let property = property.to_string();
                Effect::new(move |_| host::set_style(id(self), &property, &read()));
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
        let (size, set_size) = crate::reactive::signal(None);
        each_layout(move |page| {
            let now = page.size(self);
            if size.with_untracked(|was| *was != now) {
                set_size.set(now);
                relayout();
            }
        });
        size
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

    /// An element's width and height.
    pub fn size(&self, element: El) -> Option<(f64, f64)> {
        host::size_of(id(element))
    }

    /// The plugin's elements drawn at a point of the page, innermost
    /// first.
    pub fn under(&self, x: f32, y: f32) -> Vec<El> {
        (host::under(x, y).into_iter())
            .map(|under| El(node(under)))
            .collect()
    }

    /// How far a scrolling element is scrolled down, and how far it can be.
    pub fn scrolled(&self, element: El) -> Option<(f64, f64)> {
        host::scrolled(id(element))
    }

    /// How many lines a text field's text takes, wrapped ones counted.
    pub fn lines(&self, field: El) -> Option<usize> {
        host::lines(id(field)).map(|lines| lines as usize)
    }

    /// Whether the keys go to this element.
    pub fn has_focus(&self, element: El) -> bool {
        host::has_focus(id(element))
    }

    /// Whether the keys go to this element or to something inside it.
    pub fn has_focus_within(&self, element: El) -> bool {
        host::has_focus_within(id(element))
    }

    /// The text selected on the page outside any field, as far as it is
    /// in the plugin's own elements: for each element whose own lines of
    /// text the selection covers part of, the bytes of that text
    /// ([`inline_text`](Self::inline_text)) it covers.
    pub fn selection(&self) -> Vec<(El, usize, usize)> {
        (host::selection().into_iter())
            .map(|selected| {
                (
                    El(node(selected.node)),
                    selected.start as usize,
                    selected.end as usize,
                )
            })
            .collect()
    }

    /// The text an element lays out in lines of its own: its text nodes'
    /// and its inline descendants', in order. `None` for an element that
    /// lays out blocks, or has not been laid out.
    pub fn inline_text(&self, element: El) -> Option<String> {
        host::inline_text(id(element))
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

fn key_event(event: &KeyEvent) -> BlitzKeyEvent {
    let key = match (&event.named, &event.character) {
        (Some(named), _) => {
            NamedKey::from_str(named).map_or(Key::Named(NamedKey::Unidentified), Key::Named)
        }
        (None, Some(character)) => Key::Character(character.clone()),
        (None, None) => Key::Named(NamedKey::Unidentified),
    };
    BlitzKeyEvent {
        key,
        code: Code::Unidentified,
        modifiers: Modifiers::from_bits_truncate(event.modifiers),
        location: Location::Standard,
        is_auto_repeating: event.repeat,
        is_composing: event.composing,
        state: KeyState::Pressed,
        text: event.text.as_deref().map(Into::into),
    }
}

fn pointer_event(event: &PointerEvent) -> BlitzPointerEvent {
    BlitzPointerEvent {
        id: BlitzPointerId::MOUSE,
        is_primary: true,
        coords: PointerCoords {
            page_x: event.page_x,
            page_y: event.page_y,
            screen_x: event.page_x,
            screen_y: event.page_y,
            client_x: event.client_x,
            client_y: event.client_y,
        },
        button: match event.button {
            1 => MouseEventButton::Auxiliary,
            2 => MouseEventButton::Secondary,
            3 => MouseEventButton::Fourth,
            4 => MouseEventButton::Fifth,
            _ => MouseEventButton::Main,
        },
        buttons: MouseEventButtons::from_bits_truncate(event.buttons),
        mods: Modifiers::from_bits_truncate(event.modifiers),
        details: Default::default(),
        element: Default::default(),
        active_pointers: Default::default(),
    }
}

/// The event `name` with what crossed of its payload, if the layer has
/// that event here.
fn event(name: &str, target: NodeId, data: &EventData) -> Option<DomEvent> {
    let data = match (name, data) {
        ("keydown", EventData::Key(key)) => DomEventData::KeyDown(key_event(key)),
        ("keyup", EventData::Key(key)) => DomEventData::KeyUp(key_event(key)),
        ("keypress", EventData::Key(key)) => DomEventData::KeyPress(key_event(key)),
        ("input", EventData::Input(value)) => DomEventData::Input(BlitzInputEvent {
            value: value.clone(),
        }),
        // (Nothing of a focus event crosses but its name.)
        ("focus", _) => DomEventData::Focus(BlitzFocusEvent),
        ("blur", _) => DomEventData::Blur(BlitzFocusEvent),
        ("focusin", _) => DomEventData::FocusIn(BlitzFocusEvent),
        ("focusout", _) => DomEventData::FocusOut(BlitzFocusEvent),
        (_, EventData::Pointer(pointer)) => {
            let pointer = pointer_event(pointer);
            match name {
                "pointerdown" => DomEventData::PointerDown(pointer),
                "pointermove" => DomEventData::PointerMove(pointer),
                "pointerup" => DomEventData::PointerUp(pointer),
                "mousedown" => DomEventData::MouseDown(pointer),
                "mousemove" => DomEventData::MouseMove(pointer),
                "mouseup" => DomEventData::MouseUp(pointer),
                "click" => DomEventData::Click(pointer),
                "dblclick" => DomEventData::DoubleClick(pointer),
                "contextmenu" => DomEventData::ContextMenu(pointer),
                _ => return None,
            }
        }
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
fn spawn_unowned(task: impl std::future::Future<Output = ()> + 'static) {
    ASKED.with(|asked| asked.borrow_mut().push(Box::pin(task)));
    if let Some(starter) = STARTER.with(|starter| starter.borrow().clone()) {
        starter.wake();
    }
}

pub fn spawn(task: impl std::future::Future<Output = ()> + 'static) {
    // (Started by a view, it ends with that view: dropped, with what it
    // waits on, when what it was started under is let go of.)
    let task: Task = match Owner::current() {
        Some(_) => {
            let ended = Rc::new(Cell::new(false));
            let waits: Rc<RefCell<Option<std::task::Waker>>> = Rc::default();
            let (ending, woken) = (ended.clone(), waits.clone());
            crate::reactive::on_cleanup(move || {
                ending.set(true);
                if let Some(waker) = woken.borrow_mut().take() {
                    waker.wake();
                }
            });
            let mut task = Box::pin(task);
            Box::pin(std::future::poll_fn(move |context| {
                if ended.get() {
                    return std::task::Poll::Ready(());
                }
                *waits.borrow_mut() = Some(context.waker().clone());
                task.as_mut().poll(context)
            }))
        }
        None => Box::pin(task),
    };
    ASKED.with(|asked| asked.borrow_mut().push(task));
    if let Some(starter) = STARTER.with(|starter| starter.borrow().clone()) {
        starter.wake();
    }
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
pub struct Watch(Rc<Cell<bool>>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

/// Watches the file at `path`.
pub fn watch(path: &str, changed: impl Fn() + 'static) -> Watch {
    let dropped = Rc::new(Cell::new(false));
    let stops = dropped.clone();
    // Watched from here on, not from when the task first runs: a change
    // before that would not be seen. (Held for as long as the task runs:
    // a change between two waits is told at the second.)
    let watching = bindings::horizon::ui::files::Watch::new(path);
    spawn_unowned(async move {
        while !stops.get() {
            let waited = watching.changed().await;
            if stops.get() || waited.is_err() {
                break;
            }
            // (What it writes to signals is drawn when the host next runs
            // the plugin's effects: a task does not change the document.)
            changed();
        }
    });
    Watch(dropped)
}

/// The workspace's sessions (`horizon:ui/sessions`), as they change:
/// followed for as long as what it was made under lasts. (They are told
/// to a plugin later than they change: they may be behind the host's.)
pub fn sessions() -> Accessor<Vec<bindings::horizon::ui::sessions::Session>> {
    use bindings::horizon::ui::sessions;
    // Watched before they are read: a change between the two is told.
    let watching = sessions::Watch::new();
    let (all, set_all) = crate::reactive::signal(sessions::all());
    follow_while_kept(move |kept| async move {
        while kept() {
            watching.changed().await;
            if kept() {
                set_all.try_set(sessions::all());
            }
        }
    });
    all
}

/// The workspace's sessions, the session of the pane that has the keys
/// ([`focus`]) and the cursor while it is shown ([`cursor`]): read at one
/// time, so that they never say different moments of the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub sessions: Vec<bindings::horizon::ui::sessions::Session>,
    pub focus: Option<String>,
    pub cursor: Option<CursorTarget>,
}

impl Workspace {
    fn now() -> Self {
        Self {
            sessions: bindings::horizon::ui::sessions::all(),
            focus: focus(),
            cursor: cursor(),
        }
    }
}

/// The workspace ([`Workspace`]), as it changes: followed for as long as
/// what it was made under lasts. Whichever of its sessions and where it
/// is changes, all of it is read again and written at once. (It is told
/// to a plugin later than it changes: it may be behind the host's.)
pub fn workspace() -> Accessor<Workspace> {
    use bindings::horizon::ui::{sessions, workspace};
    // Watched before they are read: a change between the two is told.
    let sessions_changed = sessions::Watch::new();
    let workspace_changed = workspace::Watch::new();
    let (at, set_at) = crate::reactive::signal(Workspace::now());
    follow_while_kept(move |kept| async move {
        while kept() {
            // (The other, if it changed too, is in what is read now; it
            // comes back at once on the next turn, with nothing new.)
            either(sessions_changed.changed(), workspace_changed.changed()).await;
            if !kept() {
                break;
            }
            let now = Workspace::now();
            if at.with_untracked(|was| *was != now) {
                set_at.try_set(now);
            }
        }
    });
    at
}

/// Comes back once either of `one` and `other` has.
async fn either(
    one: impl std::future::Future<Output = ()>,
    other: impl std::future::Future<Output = ()>,
) {
    let (mut one, mut other) = (std::pin::pin!(one), std::pin::pin!(other));
    std::future::poll_fn(|cx| {
        if one.as_mut().poll(cx).is_ready() || other.as_mut().poll(cx).is_ready() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

/// Runs the task `follow` makes as one of the plugin's, told whether what
/// it was made under is still there.
fn follow_while_kept<F>(follow: impl FnOnce(Rc<dyn Fn() -> bool>) -> F)
where
    F: std::future::Future<Output = ()> + 'static,
{
    let gone = Rc::new(Cell::new(false));
    let going = gone.clone();
    crate::reactive::on_cleanup(move || going.set(true));
    spawn_unowned(follow(Rc::new(move || !gone.get())));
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
pub struct Close(Rc<Closing>);

#[derive(Default)]
struct Closing {
    asked: Cell<bool>,
    /// What waits to hear of it.
    waits: RefCell<Option<std::task::Waker>>,
}

impl Close {
    /// Takes the view away.
    pub fn close(&self) {
        self.0.asked.set(true);
        if let Some(waits) = self.0.waits.borrow_mut().take() {
            waits.wake();
        }
    }
}

/// What the workspace's cursor is on (`horizon:ui/workspace`).
pub use bindings::horizon::ui::workspace::CursorTarget;

/// The session of the pane that has the keys (`horizon:ui/sessions`' id);
/// none where that pane shows none, or where something over the workspace
/// has them.
pub fn focus() -> Option<String> {
    bindings::horizon::ui::workspace::focus()
}

/// The workspace's cursor, while it is shown: workspace mode's, or one
/// moved from a view ([`set_cursor`]).
pub fn cursor() -> Option<CursorTarget> {
    bindings::horizon::ui::workspace::cursor()
}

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
    let closing = close.0;
    spawn_unowned(async move {
        {
            let mut closed = std::pin::pin!(shown.closed());
            std::future::poll_fn(|context| {
                if closing.asked.get() {
                    return std::task::Poll::Ready(());
                }
                *closing.waits.borrow_mut() = Some(context.waker().clone());
                closed.as_mut().poll(context)
            })
            .await;
        }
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
