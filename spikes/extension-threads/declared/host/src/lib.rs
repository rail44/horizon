//! A host that never waits for its extension. The extension runs on a
//! thread of its own and sends what it writes and declares, a batch at a
//! time; the UI thread applies the batches as a frame begins, decides
//! each input event at once from what was declared (keys, filters), lays
//! out and places what was declared placed, and tells the extension of
//! the event afterwards.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use wasmtime::component::{Accessor, Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../wit",
    world: "declared",
    imports: {
        "spike:declared/document.next": async | store | trappable,
        default: trappable,
    },
    exports: { default: async | store },
});

use spike::declared::document::{Event, Filter, KeyBinding, Op, Placement};

// -- the link -----------------------------------------------------------

/// What joins the UI thread and the extension's.
pub struct Link {
    batches: Mutex<Vec<Vec<Op>>>,
    events: UnboundedSender<Event>,
    received: tokio::sync::Mutex<UnboundedReceiver<Event>>,
}

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    link: Arc<Link>,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl spike::declared::document::Host for State {
    fn apply(&mut self, ops: Vec<Op>) -> wasmtime::Result<()> {
        self.link.batches.lock().unwrap().push(ops);
        Ok(())
    }
}

impl<T: Send> spike::declared::document::HostWithStore<T> for HasSelf<State> {
    async fn next(accessor: &Accessor<T, Self>) -> wasmtime::Result<Event> {
        let link = accessor.with(|mut access| access.get().link.clone());
        let next = link.received.lock().await.recv().await;
        next.ok_or_else(|| wasmtime::Error::msg("the shell is gone"))
    }
}

/// Starts the extension in `path` on a thread of its own.
fn start(path: &Path, link: Arc<Link>) -> wasmtime::Result<std::thread::JoinHandle<wasmtime::Result<()>>> {
    let mut config = Config::new();
    config.wasm_component_model(true);
    config.wasm_component_model_async(true);
    let engine = Engine::new(&config)?;
    let component = Component::from_file(&engine, path)?;
    Ok(std::thread::spawn(move || {
        let runtime = (tokio::runtime::Builder::new_current_thread())
            .enable_all()
            .build()?;
        runtime.block_on(async move {
            let mut linker = Linker::new(&engine);
            wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
            Declared::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
            let mut store = Store::new(
                &engine,
                State {
                    wasi: WasiCtx::builder().build(),
                    table: ResourceTable::new(),
                    link,
                },
            );
            let declared = Declared::instantiate_async(&mut store, &component, &linker).await?;
            store
                .run_concurrent(async |accessor| declared.call_run(accessor).await)
                .await??;
            Ok(())
        })
    }))
}

// -- the document, on the UI thread ---------------------------------------

#[derive(Default)]
struct Node {
    tag: String,
    attrs: HashMap<String, String>,
    text: String,
    parent: Option<u32>,
    children: Vec<u32>,
    listens: HashSet<String>,
    keys: Vec<KeyBinding>,
    filters: Vec<Filter>,
    place: Option<Placement>,
}

/// Where an element was laid out: its top and its height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Laid {
    pub top: f32,
    pub height: f32,
}

/// What the UI thread did with an input event, at once.
#[derive(Debug, Default)]
pub struct Decided {
    pub prevented: bool,
    pub stopped: bool,
    /// The binding that took a key: what the extension runs.
    pub binding: Option<String>,
    /// How long deciding took.
    pub took: Duration,
}

/// What a frame did.
#[derive(Debug, Default)]
pub struct Frame {
    pub batches: usize,
    pub ops: usize,
    pub took: Duration,
}

/// The shell's side: the document, and the extension's thread.
pub struct Shell {
    nodes: HashMap<u32, Node>,
    focus: u32,
    laid: HashMap<u32, Laid>,
    link: Arc<Link>,
    _thread: std::thread::JoinHandle<wasmtime::Result<()>>,
}

impl Shell {
    pub fn new(path: &Path) -> wasmtime::Result<Self> {
        let (events, received) = unbounded_channel();
        let link = Arc::new(Link {
            batches: Mutex::default(),
            events,
            received: tokio::sync::Mutex::new(received),
        });
        let thread = start(path, link.clone())?;
        let mut nodes = HashMap::new();
        nodes.insert(0, Node {
            tag: "root".to_string(),
            ..Node::default()
        });
        Ok(Shell {
            nodes,
            focus: 0,
            laid: HashMap::new(),
            link,
            _thread: thread,
        })
    }

    /// A frame: the batches sent since the last applied, laid out, placed.
    pub fn frame(&mut self) -> Frame {
        let began = Instant::now();
        let batches = std::mem::take(&mut *self.link.batches.lock().unwrap());
        let mut frame = Frame {
            batches: batches.len(),
            ..Frame::default()
        };
        for batch in batches {
            frame.ops += batch.len();
            for op in batch {
                self.apply(op);
            }
        }
        self.laid.clear();
        self.lay_out(0, 0.0);
        self.place();
        frame.took = began.elapsed();
        frame
    }

    fn apply(&mut self, op: Op) {
        match op {
            Op::Create(created) => {
                self.nodes.insert(created.node, Node {
                    tag: created.tag,
                    ..Node::default()
                });
            }
            Op::Attr(attr) => {
                self.node(attr.node).attrs.insert(attr.name, attr.value);
            }
            Op::Text(text) => self.node(text.node).text = text.text,
            Op::Append(appended) => {
                self.node(appended.parent).children.push(appended.child);
                self.node(appended.child).parent = Some(appended.parent);
            }
            Op::Listen(listened) => {
                self.node(listened.node).listens.insert(listened.event);
            }
            Op::Keys(keys) => self.node(keys.node).keys = keys.bindings,
            Op::Filters(filters) => self.node(filters.node).filters = filters.filters,
            Op::Place(placed) => self.node(placed.node).place = Some(placed.placement),
        }
    }

    fn node(&mut self, node: u32) -> &mut Node {
        self.nodes.entry(node).or_default()
    }

    /// Lays `node` out from `top`, children stacked: its height.
    fn lay_out(&mut self, node: u32, top: f32) -> f32 {
        let Some(found) = self.nodes.get(&node) else {
            return 0.0;
        };
        if found.attrs.get("hidden").map(String::as_str) == Some("true") {
            return 0.0;
        }
        let fixed = found.attrs.get("h").and_then(|h| h.parse::<f32>().ok());
        let children = found.children.clone();
        let mut below = top;
        for child in children {
            // (What is placed is out of the flow: placed after.)
            if self.nodes.get(&child).is_some_and(|child| child.place.is_some()) {
                continue;
            }
            below += self.lay_out(child, below);
        }
        let height = fixed.unwrap_or(if below > top { below - top } else { 20.0 });
        self.laid.insert(node, Laid { top, height });
        height
    }

    fn place(&mut self) {
        let placed: Vec<(u32, Placement)> = (self.nodes.iter())
            .filter_map(|(node, found)| Some((*node, found.place.clone()?)))
            .collect();
        for (node, placement) in placed {
            let hidden = self.nodes[&node].attrs.get("hidden").map(String::as_str) == Some("true");
            let (Some(anchor), Some(within)) =
                (self.laid.get(&placement.anchor).copied(), self.laid.get(&placement.within).copied())
            else {
                continue;
            };
            if hidden {
                continue;
            }
            let height = (self.nodes[&node].attrs.get("h"))
                .and_then(|h| h.parse::<f32>().ok())
                .unwrap_or(20.0);
            let below = anchor.top + anchor.height;
            let top = if below + height > within.top + within.height {
                anchor.top - height
            } else {
                below
            };
            self.lay_out(node, top);
        }
    }

    fn path(&self, target: u32) -> Vec<u32> {
        let mut path = vec![target];
        while let Some(parent) = self.nodes.get(path.last().unwrap()).and_then(|node| node.parent) {
            path.push(parent);
        }
        path
    }

    /// A key pressed: decided at once from what the extension declared,
    /// then told to it.
    pub fn key(&mut self, key: &str, character: Option<char>) -> Decided {
        let began = Instant::now();
        let target = self.focus;
        let mut decided = Decided::default();
        let mut told = Vec::new();
        for node in self.path(target) {
            let found = &self.nodes[&node];
            if let Some(binding) = found.keys.iter().find(|binding| binding.taken && binding.chord == key) {
                decided.prevented = true;
                decided.stopped = true;
                decided.binding = Some(binding.label.clone());
                told.push(Event {
                    node,
                    kind: "keydown".to_string(),
                    key: Some(key.to_string()),
                    character: character.map(String::from),
                    binding: Some(binding.id),
                });
                break;
            }
            let mut focus = None;
            for filter in &found.filters {
                if filter.event == "keydown"
                    && (!filter.character || character.is_some())
                    && (!filter.at_self || node == target)
                {
                    decided.prevented |= filter.prevent;
                    decided.stopped |= filter.stop;
                    focus = focus.or(filter.focus);
                }
            }
            if found.listens.contains("keydown") {
                told.push(Event {
                    node,
                    kind: "keydown".to_string(),
                    key: Some(key.to_string()),
                    character: character.map(String::from),
                    binding: None,
                });
            }
            if let Some(focus) = focus {
                self.focus = focus;
            }
            if decided.stopped {
                break;
            }
        }
        // The default: what a key types goes into the field the keys are in.
        if !decided.prevented
            && let Some(character) = character
            && let Some(field) = self.nodes.get_mut(&self.focus)
            && field.tag == "input"
        {
            field.attrs.entry("value".to_string()).or_default().push(character);
        }
        decided.took = began.elapsed();
        for event in told {
            let _ = self.link.events.send(event);
        }
        decided
    }

    /// A pointer event `kind` at the element named `name`.
    pub fn pointer(&mut self, kind: &str, name: &str) -> Decided {
        let began = Instant::now();
        let target = self.named(name).expect("the element");
        let mut decided = Decided::default();
        let mut told = Vec::new();
        for node in self.path(target) {
            let found = &self.nodes[&node];
            for filter in &found.filters {
                if filter.event == kind && (!filter.at_self || node == target) && filter.button.is_none() {
                    decided.prevented |= filter.prevent;
                    decided.stopped |= filter.stop;
                }
            }
            if found.listens.contains(kind) {
                told.push(Event {
                    node,
                    kind: kind.to_string(),
                    key: None,
                    character: None,
                    binding: None,
                });
            }
            if decided.stopped {
                break;
            }
        }
        decided.took = began.elapsed();
        for event in told {
            let _ = self.link.events.send(event);
        }
        decided
    }

    /// Moves the keys to the element named `name`.
    pub fn focus(&mut self, name: &str) {
        self.focus = self.named(name).expect("the element");
    }

    pub fn named(&self, name: &str) -> Option<u32> {
        (self.nodes.iter())
            .find(|(_, node)| node.attrs.get("name").map(String::as_str) == Some(name))
            .map(|(node, _)| *node)
    }

    pub fn attr(&self, name: &str, attr: &str) -> Option<String> {
        let node = self.named(name)?;
        self.nodes[&node].attrs.get(attr).cloned()
    }

    pub fn text(&self, name: &str) -> Option<String> {
        Some(self.nodes[&self.named(name)?].text.clone())
    }

    /// Where the element named `name` was laid out in the last frame, if
    /// it was shown.
    pub fn laid(&self, name: &str) -> Option<Laid> {
        self.laid.get(&self.named(name)?).copied()
    }

    /// Whether the key `chord` is taken somewhere, as last declared.
    pub fn taken(&self, chord: &str) -> bool {
        (self.nodes.values()).any(|node| (node.keys.iter()).any(|key| key.chord == chord && key.taken))
    }

    pub fn focused(&self) -> Option<String> {
        self.nodes[&self.focus].attrs.get("name").cloned()
    }
}
