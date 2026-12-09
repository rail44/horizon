//! What `horizon-ui` would give an extension that runs off the UI thread,
//! cut down to what the spike needs: elements written as now, keys whose
//! condition is apart from what they do, and filters and placements
//! declared on elements. The host decides from what was last sent; what
//! an extension writes, and how its conditions now read, is sent each
//! time its work stops to wait.
//!
//! (Signals here are cells read again at every send, not reactive
//! graph nodes: enough to show what is sent and when.)

// (What it offers is more than the spike's extension uses.)
#![allow(dead_code)]

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::future::Future;
use std::marker::PhantomData;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use crate::spike::declared::document::{self as host, Op};

// -- signals ------------------------------------------------------------

thread_local! {
    static CELLS: RefCell<Vec<Rc<dyn Any>>> = RefCell::default();
}

/// What reads a signal.
pub struct Get<T>(usize, PhantomData<T>);
/// What writes it.
pub struct Set<T>(usize, PhantomData<T>);

impl<T> Clone for Get<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Get<T> {}
impl<T> Clone for Set<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Set<T> {}

pub fn signal<T: Clone + 'static>(value: T) -> (Get<T>, Set<T>) {
    let index = CELLS.with(|cells| {
        let mut cells = cells.borrow_mut();
        cells.push(Rc::new(RefCell::new(value)));
        cells.len() - 1
    });
    (Get(index, PhantomData), Set(index, PhantomData))
}

fn cell<T: 'static>(index: usize) -> Rc<RefCell<T>> {
    let cell = CELLS.with(|cells| cells.borrow()[index].clone());
    cell.downcast::<RefCell<T>>().ok().expect("a signal of its type")
}

impl<T: Clone + 'static> Get<T> {
    pub fn get(&self) -> T {
        cell::<T>(self.0).borrow().clone()
    }
}

impl<T: Clone + 'static> Set<T> {
    pub fn set(&self, value: T) {
        *cell::<T>(self.0).borrow_mut() = value;
    }
}

// -- what is sent -------------------------------------------------------

/// A value fixed when written, or read again at every send.
pub enum Value {
    Fixed(String),
    Read(Box<dyn Fn() -> String>),
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::Fixed(value.to_string())
    }
}

impl<F: Fn() -> String + 'static> From<F> for Value {
    fn from(read: F) -> Self {
        Value::Read(Box::new(read))
    }
}

type Handler = Rc<dyn Fn(&Event)>;

/// An element's keys as declared: each binding's condition, and what it
/// does.
struct Bound {
    chord: String,
    label: String,
    id: u32,
    taken: Option<Box<dyn Fn() -> bool>>,
    run: Rc<dyn Fn()>,
}

#[derive(Default)]
struct Written {
    ops: Vec<Op>,
    /// Attributes and texts read again at every send, with what was sent.
    read: Vec<(u32, Option<String>, Box<dyn Fn() -> String>, Option<String>)>,
    /// Keys by element, with whether each was taken as last sent.
    keys: Vec<(u32, Vec<Bound>, Vec<bool>)>,
    handlers: HashMap<(u32, String), Handler>,
    bindings: HashMap<u32, Rc<dyn Fn()>>,
}

thread_local! {
    static WRITTEN: RefCell<Written> = RefCell::default();
    static NEXT: Cell<u32> = const { Cell::new(1) };
}

fn write(op: Op) {
    WRITTEN.with(|written| written.borrow_mut().ops.push(op));
}

fn next_id() -> u32 {
    NEXT.with(|next| {
        let id = next.get();
        next.set(id + 1);
        id
    })
}

/// Sends what was written, and what reads differently now, together.
pub fn send() {
    let ops = WRITTEN.with(|written| {
        let mut written = written.borrow_mut();
        let written = &mut *written;
        for (node, name, read, sent) in &mut written.read {
            let now = read();
            if sent.as_ref() != Some(&now) {
                written.ops.push(match name {
                    Some(name) => Op::Attr(host::Attribute {
                        node: *node,
                        name: name.clone(),
                        value: now.clone(),
                    }),
                    None => Op::Text(host::Text {
                        node: *node,
                        text: now.clone(),
                    }),
                });
                *sent = Some(now);
            }
        }
        for (node, bound, sent) in &mut written.keys {
            let now: Vec<bool> = (bound.iter())
                .map(|bound| bound.taken.as_ref().is_none_or(|taken| taken()))
                .collect();
            if *sent != now {
                written.ops.push(Op::Keys(host::Keys {
                    node: *node,
                    bindings: (bound.iter().zip(&now))
                        .map(|(bound, taken)| host::KeyBinding {
                            id: bound.id,
                            chord: bound.chord.clone(),
                            label: bound.label.clone(),
                            taken: *taken,
                        })
                        .collect(),
                }));
                *sent = now;
            }
        }
        std::mem::take(&mut written.ops)
    });
    if !ops.is_empty() {
        host::apply(&ops);
    }
}

// -- elements -----------------------------------------------------------

/// An element.
#[derive(Clone, Copy)]
pub struct El(pub u32);

pub fn el(tag: &str) -> El {
    let node = next_id();
    write(Op::Create(host::Created {
        node,
        tag: tag.to_string(),
    }));
    El(node)
}

impl El {
    pub fn attr(self, name: &str, value: impl Into<Value>) -> Self {
        match value.into() {
            Value::Fixed(value) => write(Op::Attr(host::Attribute {
                node: self.0,
                name: name.to_string(),
                value,
            })),
            Value::Read(read) => WRITTEN.with(|written| {
                (written.borrow_mut().read).push((self.0, Some(name.to_string()), read, None))
            }),
        }
        self
    }

    pub fn text(self, text: impl Into<Value>) -> Self {
        match text.into() {
            Value::Fixed(text) => write(Op::Text(host::Text { node: self.0, text })),
            Value::Read(read) => WRITTEN.with(|written| {
                (written.borrow_mut().read).push((self.0, None, read, None))
            }),
        }
        self
    }

    pub fn child(self, child: El) -> Self {
        write(Op::Append(host::Appended {
            parent: self.0,
            child: child.0,
        }));
        self
    }

    /// Runs `handler` when `event` reaches the element: after the host has
    /// decided it, so it cannot change what the host does with it.
    pub fn on(self, event: &str, handler: impl Fn(&Event) + 'static) -> Self {
        write(Op::Listen(host::Listened {
            node: self.0,
            event: event.to_string(),
        }));
        WRITTEN.with(|written| {
            (written.borrow_mut().handlers).insert((self.0, event.to_string()), Rc::new(handler))
        });
        self
    }

    /// The keys it takes.
    pub fn keys(self, keys: Vec<Key>) -> Self {
        let bound: Vec<Bound> = (keys.into_iter())
            .map(|key| Bound {
                chord: key.chord,
                label: key.label,
                id: next_id(),
                taken: key.taken,
                run: key.run,
            })
            .collect();
        WRITTEN.with(|written| {
            let mut written = written.borrow_mut();
            for bound in &bound {
                written.bindings.insert(bound.id, bound.run.clone());
            }
            written.keys.push((self.0, bound, Vec::new()));
        });
        self
    }

    /// What the host does at once with events that pass `filters`.
    pub fn filters(self, filters: Vec<Filter>) -> Self {
        write(Op::Filters(host::Filters {
            node: self.0,
            filters: filters.into_iter().map(|filter| filter.0).collect(),
        }));
        self
    }

    /// Where the host places it, each frame.
    pub fn place(self, place: Place) -> Self {
        write(Op::Place(host::Placed {
            node: self.0,
            placement: place.0,
        }));
        self
    }
}

// -- keys ---------------------------------------------------------------

/// A key an element takes.
pub struct Key {
    chord: String,
    label: String,
    taken: Option<Box<dyn Fn() -> bool>>,
    run: Rc<dyn Fn()>,
}

impl Key {
    /// Always taken.
    pub fn new(chord: &str, label: &str, run: impl Fn() + 'static) -> Self {
        Key {
            chord: chord.to_string(),
            label: label.to_string(),
            taken: None,
            run: Rc::new(run),
        }
    }

    /// Taken while `taken` says so; then `run`.
    pub fn when(
        chord: &str,
        label: &str,
        taken: impl Fn() -> bool + 'static,
        run: impl Fn() + 'static,
    ) -> Self {
        Key {
            taken: Some(Box::new(taken)),
            ..Key::new(chord, label, run)
        }
    }
}

// -- filters ------------------------------------------------------------

/// What the host does at once with an event, and which events.
pub struct Filter(host::Filter);

impl Filter {
    fn on(event: &str) -> Self {
        Filter(host::Filter {
            event: event.to_string(),
            character: false,
            at_self: false,
            button: None,
            prevent: false,
            stop: false,
            focus: None,
        })
    }

    pub fn pointerdown() -> Self {
        Filter::on("pointerdown")
    }

    pub fn click() -> Self {
        Filter::on("click")
    }

    pub fn keydown() -> Self {
        Filter::on("keydown")
    }

    /// Only a key that types a character, without ctrl, alt or meta.
    pub fn character(mut self) -> Self {
        self.0.character = true;
        self
    }

    /// Only at the element itself, not one inside it.
    pub fn at_self(mut self) -> Self {
        self.0.at_self = true;
        self
    }

    pub fn secondary(mut self) -> Self {
        self.0.button = Some(2);
        self
    }

    pub fn prevent(mut self) -> Self {
        self.0.prevent = true;
        self
    }

    pub fn stop(mut self) -> Self {
        self.0.stop = true;
        self
    }

    /// Moves the keys to `to` first: what the key types goes there.
    pub fn focus(mut self, to: El) -> Self {
        self.0.focus = Some(to.0);
        self
    }
}

// -- placement ----------------------------------------------------------

pub struct Place(host::Placement);

impl Place {
    pub fn below(anchor: El) -> PlaceWithin {
        PlaceWithin(anchor)
    }
}

pub struct PlaceWithin(El);

impl PlaceWithin {
    /// Above instead where below would pass the end of `within`.
    pub fn flip_within(self, within: El) -> Place {
        Place(host::Placement {
            anchor: (self.0).0,
            within: within.0,
        })
    }
}

// -- events -------------------------------------------------------------

/// An event, after the host has decided it.
pub struct Event {
    pub kind: String,
    pub key: Option<String>,
    pub character: Option<String>,
}

/// Mounts `view` and goes on with the events, sending what was written
/// whenever the work stops to wait.
pub async fn run(view: impl FnOnce() -> El + 'static) {
    Sending(Box::pin(async move {
        let root = view();
        write(Op::Append(host::Appended {
            parent: 0,
            child: root.0,
        }));
        loop {
            let event = host::next().await;
            if let Some(binding) = event.binding {
                let run = WRITTEN.with(|written| written.borrow().bindings.get(&binding).cloned());
                if let Some(run) = run {
                    run();
                }
                continue;
            }
            let handler = WRITTEN.with(|written| {
                (written.borrow().handlers)
                    .get(&(event.node, event.kind.clone()))
                    .cloned()
            });
            if let Some(handler) = handler {
                handler(&Event {
                    kind: event.kind,
                    key: event.key,
                    character: event.character,
                });
            }
        }
    }))
    .await
}

/// Sends what was written each time the work it wraps stops to wait.
struct Sending(Pin<Box<dyn Future<Output = ()>>>);

impl Future for Sending {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let polled = self.0.as_mut().poll(context);
        send();
        polled
    }
}
