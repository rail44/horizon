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
//!
//! The parts with a life of their own are modules of this one: the host's
//! events as this layer's (`events`), the executor effects run on
//! (`effects`), the panes a view is mounted in and shown from (`pane`), and
//! the tasks a plugin runs (`tasks`).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::marker::PhantomData;
use std::rc::Rc;

use any_spawner::Executor;
use blitz_traits::events::DomEvent;
use blitz_traits::node_id::NodeId;
use reactive_graph::effect::Effect;
use reactive_graph::owner::{Owner, on_cleanup};
use reactive_graph::signal::signal;
use reactive_graph::traits::{Get, Set};

use crate::class::Classes;
use crate::component::Component;
use crate::image_paste::{EVENT as PASTE_IMAGE, PastedImage};
use crate::list::Children;
use crate::reactive::Accessor;
use crate::value::{ClassList, Given, Value};

mod effects;
mod events;
pub mod fetch;
mod pane;
mod read_under;
mod tasks;

pub use effects::run_effects;
pub use pane::{
    Place, Shown, Wave, mount_pane, mount_stateless, show, show_stateless, wave_string,
};
pub use tasks::{Watch, give, job, spawn, spawn_unowned, start_tasks, state, watch, within};

use effects::Effects;
use events::dom_event;
use tasks::{End, ended_by};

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
        // (The directory it gives is a `wasi:filesystem` descriptor.)
        generate_all,
    });
}

/// The standard interfaces an extension uses (`wasi:http`), bound by the
/// SDK's `wit-bindgen`: the one its own bindings and their tasks are.
#[doc(hidden)]
pub mod standard_bindings {
    wit_bindgen::generate!({
        path: "wit",
        world: "standard-imports",
        generate_all,
    });
}

/// `wasi:http`: a request is sent with `client::send`, a redirect is
/// answered as it came, and the request where it goes is the extension's
/// to send.
pub use standard_bindings::wasi::http;

/// The files under a session's directory, as the shell lists them: the
/// directory it started the session in, and the files under it in batches,
/// then how the listing ended.
pub use finder_bindings::horizon::ui::finder;

/// `wasi:filesystem`, as the finder's directory is read with it.
pub use finder_bindings::wasi::filesystem;
pub use read_under::{Unread, read_under};

use bindings::exports::horizon::ui::events::{EventData, Handled};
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
/// A task of the plugin's: a future it runs for what it does, giving
/// nothing back.
type Task = std::pin::Pin<Box<dyn std::future::Future<Output = ()>>>;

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
    if let Some(event) = dom_event(name, node(target), data) {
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

/// Hands a URL to the desktop.
pub fn open_url(url: &str) {
    bindings::horizon::ui::desktop::open_url(url);
}

/// Opens the file at `path` with the first plugin that opens files of
/// its media type; nothing where none does.
pub fn open_file(path: &str) {
    bindings::horizon::ui::files::open(path);
}

/// A file the person chose, or the command line named.
pub use bindings::horizon::ui::files::File;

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
