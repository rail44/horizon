//! What the builders, the effects and the frame reach: the document, and
//! what the layer keeps by node.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use blitz_dom::{BaseDocument, LocalName, NodeId, QualName, ns};
use blitz_traits::events::DomEvent;

use crate::input_method::InputPurpose;

pub(crate) type Handler = Rc<dyn Fn(&DomEvent)>;
pub(crate) type Handlers = RefCell<HashMap<NodeId, Vec<(&'static str, Handler)>>>;
pub(crate) type Deferred = Box<dyn FnOnce(&mut BaseDocument)>;
/// Where an element's text is being written: x, y, width and height in
/// the element's own box, or nowhere to show.
pub(crate) type TextArea = Box<dyn Fn() -> Option<(f32, f32, f32, f32)>>;
/// An element that takes text without being a text field.
pub(crate) struct TextTarget {
    /// The kind of text it takes.
    pub(crate) purpose: InputPurpose,
    pub(crate) area: TextArea,
    /// Whether it takes text now: always, where there is none.
    pub(crate) taking: Option<Box<dyn Fn() -> bool>>,
}
pub(crate) type PasteTaker = Rc<dyn Fn(&str)>;
/// Makes the widget that paints an element.
pub(crate) type WidgetMaker = Rc<dyn Fn() -> Box<dyn blitz_dom::Widget>>;
pub(crate) type PollWork = Box<dyn FnMut(&std::task::Waker)>;
/// Work done after every layout, under the id it is taken back out by.
pub(crate) type LayoutWork = (u64, Box<dyn FnMut(&mut BaseDocument)>);

/// Work done whenever the signals' effects run, under the id it is taken
/// back out by.
pub(crate) type EffectsWork = (u64, Box<dyn FnMut()>);

/// A focus asked for: the element, or with `within` the first thing
/// inside it that takes focus -- `asked`, when that was asked for before
/// and is inside it.
#[derive(Clone, Copy)]
pub(crate) struct Focus {
    pub element: NodeId,
    pub within: bool,
    pub asked: Option<NodeId>,
}

pub(crate) struct Shared {
    pub(crate) document: Rc<RefCell<BaseDocument>>,
    pub(crate) handlers: Handlers,
    /// The handlers that hear an event on its way in, before its target.
    pub(crate) captures: Handlers,
    /// Changes to the document asked for while it was busy, made once it
    /// is free.
    pub(crate) later: RefCell<Vec<Deferred>>,
    /// What handlers asked of the document as it was when they ran.
    pub(crate) dispatched: RefCell<Vec<Deferred>>,
    /// What is to have the keyboard focus once the document is next laid
    /// out ([`Focus`]).
    pub(crate) focus: Cell<Option<Focus>>,
    /// The elements to bring into view once the document is laid out.
    pub(crate) revealing: RefCell<Vec<NodeId>>,
    /// Whether work done after a layout asked for another.
    pub(crate) relayout: Cell<bool>,
    /// The elements that take text without being text fields.
    pub(crate) text_targets: RefCell<HashMap<NodeId, TextTarget>>,
    /// The element the input method was last turned on for from here.
    pub(crate) composing_for: Cell<Option<NodeId>>,
    /// The kind of text what has the focus takes, as last told to the
    /// shell ([`crate::input_purpose`]).
    pub(crate) purpose: Cell<InputPurpose>,
    /// What takes a paste when the focus is on an element that is not a
    /// text field.
    pub(crate) pastes: RefCell<HashMap<NodeId, PasteTaker>>,
    /// What takes an image pasted at an element or inside it, while the
    /// focus is in it.
    pub(crate) images: RefCell<HashMap<NodeId, crate::image_paste::Taker>>,
    /// What makes the widget of each element that has one: blitz-dom lets
    /// go of a node's widget when the node is taken out of its parent,
    /// also to be put somewhere else.
    pub(crate) widgets: RefCell<HashMap<NodeId, WidgetMaker>>,
    /// What runs after every layout, with the boxes that layout made.
    pub(crate) laid_out: RefCell<Vec<LayoutWork>>,
    /// The ids of the work whose owner has gone, to be dropped from
    /// `laid_out` before it next runs.
    pub(crate) retired: RefCell<HashSet<u64>>,
    /// What runs when the shell polls the document.
    pub(crate) polled: RefCell<Vec<PollWork>>,
    /// Whether the document was written to since the shell last asked.
    pub(crate) written: Cell<bool>,
    /// Whether the document was written to since it was last laid out:
    /// Blitz paints from lists a layout builds, which name a node removed
    /// after it (board #115).
    pub(crate) written_since_layout: Cell<bool>,
    /// The style sheets already in the document, by name (`sheet.rs`).
    pub(crate) sheets: RefCell<HashSet<String>>,
    /// Whether something woke the page since the shell last asked: a
    /// session's thread with a frame, say. The page as first built counts.
    pub(crate) woken: Arc<AtomicBool>,
    /// The waker handed to what runs on a poll, and the shell's that it
    /// is around.
    pub(crate) waker: RefCell<Option<(std::task::Waker, std::task::Waker)>>,
    /// What runs whenever the signals' effects do, under the id it is
    /// taken back out by: the effects of a graph that is not this
    /// thread's own.
    pub(crate) effects: RefCell<Vec<EffectsWork>>,
    /// The display's scale the document's styles were last computed at
    /// (`display_scale.rs`).
    pub(crate) styled_at: Cell<f32>,
    /// The animation clock the last frame was laid out at: what a layout
    /// between frames (before an input event) runs at.
    pub(crate) clock: Cell<blitz_traits::time::Timestamp>,
    /// The elements the main button's press went to, innermost first,
    /// until the button comes up: what a click is heard by is in them too.
    pub(crate) pressed: RefCell<Option<Vec<NodeId>>>,
}

impl Shared {
    pub(crate) fn new(document: BaseDocument) -> Self {
        Self {
            styled_at: Cell::new(document.viewport().scale()),
            clock: Cell::default(),
            pressed: RefCell::default(),
            document: Rc::new(RefCell::new(document)),
            handlers: RefCell::default(),
            captures: RefCell::default(),
            later: RefCell::default(),
            dispatched: RefCell::default(),
            focus: Cell::new(None),
            revealing: RefCell::default(),
            relayout: Cell::new(false),
            text_targets: RefCell::default(),
            composing_for: Cell::new(None),
            purpose: Cell::new(InputPurpose::Normal),
            pastes: RefCell::default(),
            images: RefCell::default(),
            widgets: RefCell::default(),
            laid_out: RefCell::default(),
            retired: RefCell::default(),
            polled: RefCell::default(),
            written: Cell::new(false),
            written_since_layout: Cell::new(false),
            sheets: RefCell::default(),
            woken: Arc::new(AtomicBool::new(true)),
            waker: RefCell::default(),
            effects: RefCell::default(),
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
}

/// Makes `shared` the app that builders and effects on this thread reach.
pub(crate) fn enter(shared: &Rc<Shared>) {
    CURRENT.with(|current| *current.borrow_mut() = Some(shared.clone()));
}

/// Stops `shared` being the app this thread reaches, if it is: what it
/// keeps (the document, the widgets in it) is then let go of with its
/// last owner, not left until the thread ends, when what some of it holds
/// (a GPU device's objects) can no longer be let go of.
pub(crate) fn leave(shared: &Rc<Shared>) {
    let left = CURRENT
        .try_with(|current| {
            let mut current = current.try_borrow_mut().ok()?;
            match current.as_ref() {
                Some(entered) if Rc::ptr_eq(entered, shared) => current.take(),
                _ => None,
            }
        })
        .ok()
        .flatten();
    // Let go of outside the borrow: what it drops may ask for the app.
    drop(left);
}

pub(crate) fn current() -> Option<Rc<Shared>> {
    CURRENT.with(|current| current.borrow().clone())
}

/// Whether there is an app on this thread still: none once the thread is
/// ending and what it kept is being let go of.
pub(crate) fn there() -> bool {
    CURRENT
        .try_with(|current| current.try_borrow().is_ok_and(|current| current.is_some()))
        .unwrap_or(false)
}

pub(crate) fn shared() -> Rc<Shared> {
    current().expect("inside an App")
}

/// An id no other piece of work on any app has: its owner's cleanup may
/// run while another app is the current one.
pub(crate) fn fresh_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Registers `work` in `kept` under a fresh id, to be retired with what it
/// was made under when that is gone.
pub(crate) fn keep<W>(kept: &RefCell<Vec<(u64, W)>>, work: W) {
    let id = fresh_id();
    kept.borrow_mut().push((id, work));
    if reactive_graph::owner::Owner::current().is_some() {
        reactive_graph::owner::on_cleanup(move || {
            if let Some(shared) = current() {
                shared.retired.borrow_mut().insert(id);
            }
        });
    }
}

/// The app on this thread, noted as written to: where either way of
/// changing the document starts.
fn writing() -> Rc<Shared> {
    let shared = shared();
    shared.written.set(true);
    shared.written_since_layout.set(true);
    shared
}

pub(crate) fn with_document<R>(work: impl FnOnce(&mut BaseDocument) -> R) -> R {
    let shared = writing();
    let mut document = shared.document.borrow_mut();
    work(&mut document)
}

/// The shell's waker with a note taken of its being woken: what a
/// session's thread wakes when it has something for the page.
struct Noting {
    woken: Arc<AtomicBool>,
    shell: std::task::Waker,
}

impl std::task::Wake for Noting {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.woken.store(true, Ordering::Relaxed);
        self.shell.wake_by_ref();
    }
}

impl Shared {
    /// The waker for what runs on a poll: the shell's, noting in `woken`
    /// that it was woken.
    pub(crate) fn waker(&self, shell: &std::task::Waker) -> std::task::Waker {
        let mut kept = self.waker.borrow_mut();
        match kept.as_ref() {
            Some((around, noting)) if around.will_wake(shell) => noting.clone(),
            _ => {
                let noting = std::task::Waker::from(Arc::new(Noting {
                    woken: self.woken.clone(),
                    shell: shell.clone(),
                }));
                *kept = Some((shell.clone(), noting.clone()));
                noting
            }
        }
    }
}

/// Changes the document: now if it is free, and otherwise (from a handler
/// the document is running, or from work done after a layout) once it is.
pub(crate) fn write(work: impl FnOnce(&mut BaseDocument) + 'static) {
    let shared = writing();
    let Ok(mut document) = shared.document.try_borrow_mut() else {
        shared.later.borrow_mut().push(Box::new(work));
        return;
    };
    work(&mut document);
}

pub(crate) fn name(local: &str) -> QualName {
    QualName::new(None, ns!(), LocalName::from(local))
}

/// Whether `node` is `element` or inside it, by the parents it is under.
pub(crate) fn inside(document: &BaseDocument, element: NodeId, mut node: Option<NodeId>) -> bool {
    while let Some(id) = node {
        if id == element {
            return true;
        }
        node = document.get_node(id).and_then(|node| node.parent);
    }
    false
}

/// Takes a node out of the document for good with everything inside it,
/// and with it what the layer kept for those nodes.
pub(crate) fn drop_node(shared: &Shared, document: &mut BaseDocument, node: NodeId) {
    if document.get_node(node).is_none() {
        return;
    }
    let mut pending = vec![node];
    while let Some(id) = pending.pop() {
        if let Some(node) = document.get_node(id) {
            pending.extend(node.children.iter().copied());
        }
        shared.handlers.borrow_mut().remove(&id);
        shared.captures.borrow_mut().remove(&id);
        shared.text_targets.borrow_mut().remove(&id);
        shared.pastes.borrow_mut().remove(&id);
        shared.images.borrow_mut().remove(&id);
        shared.widgets.borrow_mut().remove(&id);
    }
    document.mutate().remove_and_drop_node(node);
}
