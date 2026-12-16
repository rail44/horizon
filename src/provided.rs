//! Interfaces extensions provide to each other
//! (`docs/agent-as-extension-design.md`, board #114).
//!
//! An extension (the provider) exports an interface of its own package,
//! `horizon-ext:<name>/<interface>`, and says so in its manifest's
//! `provides`; another (the consumer) imports it and names it in its
//! `uses`. Each runs in a store of its own, so nothing of one store goes
//! into the other: the consumer's imports are this host's functions
//! (`plugin_host`), which carry each call's values across as [`Carried`],
//! and the provider's instance makes the call ([`Serving::call`]).
//!
//! A resource the provider hands out stays in the provider's store, held
//! by this host under a number ([`Serving`]); the consumer is given a
//! resource of the host's that carries that number. Dropped by the
//! consumer, or let go of with the consumer's instance, the provider's is
//! dropped too.
//!
//! A provider runs while a call into it has not returned, or while a
//! resource it handed out is held ([`Serving::idle`]). A call whose caller
//! has gone no longer counts, though the provider's task goes on. A
//! resource let go of no longer keeps the provider, and is dropped once no
//! call lends it (dropping one that is lent would end the provider); the
//! provider may end before then.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use wasmtime::StoreContextMut;
use wasmtime::component::types::ComponentItem;
use wasmtime::component::{
    Accessor, Component, Destination, ResourceAny, ResourceType, Source, StreamAny, StreamConsumer,
    StreamProducer, StreamReader, StreamResult, Val,
};

use crate::plugin_host::{Calling, Plugin, State};
use crate::streams::hand_over;
use crate::wake::Wake;

/// What the name of an interface an extension provides begins with.
pub const PROVIDED: &str = "horizon-ext:";

/// A value carried from one store to another: a WIT value, a resource of
/// the provider's named by the number the host holds it under.
#[derive(Clone, Debug, PartialEq)]
pub enum Carried {
    Bool(bool),
    S8(i8),
    U8(u8),
    S16(i16),
    U16(u16),
    S32(i32),
    U32(u32),
    S64(i64),
    U64(u64),
    Float32(f32),
    Float64(f64),
    Char(char),
    String(String),
    List(Vec<Carried>),
    Map(Vec<(Carried, Carried)>),
    Record(Vec<(String, Carried)>),
    Tuple(Vec<Carried>),
    Variant(String, Option<Box<Carried>>),
    Enum(String),
    Option(Option<Box<Carried>>),
    Result(Result<Option<Box<Carried>>, Option<Box<Carried>>>),
    Flags(Vec<String>),
    FixedLengthList(Vec<Carried>),
    /// A resource of the provider's: the number it is held under, which of
    /// the interface's resources it is, and whether it is handed over
    /// (`own`) or lent (`borrow`).
    Held {
        id: u32,
        resource: String,
        owned: bool,
    },
    /// A stream of strings of the provider's, which the host reads.
    Lines(Lines),
}

/// What of a store a value names, which is not carried as it is.
pub enum Named {
    Resource(ResourceAny),
    Stream(StreamAny),
}

/// What is made in a store of a value carried there, which is not a value
/// of its own.
pub enum Making {
    /// A resource of the provider's: the number it is held under, which of
    /// the interface's resources it is, and whether it is handed over.
    Held {
        id: u32,
        resource: String,
        owned: bool,
    },
    Lines(Lines),
}

/// A stream of strings of one store, as the host reads it for another:
/// the strings read, in order, and none past its end. A stream carries
/// only strings, as wasmtime has the host read a stream into a type of
/// its own and not into a [`Val`].
#[derive(Clone)]
pub struct Lines(Arc<Mutex<Option<UnboundedReceiver<String>>>>);

impl std::fmt::Debug for Lines {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Lines")
    }
}

impl PartialEq for Lines {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Lines {
    /// The stream `any` of the store `access` is of, read from now on.
    fn read<D: 'static>(
        any: StreamAny,
        access: impl wasmtime::AsContextMut<Data = D>,
    ) -> wasmtime::Result<Self> {
        let reader = (any.try_into_stream_reader::<String>()).map_err(|_| {
            wasmtime::Error::msg(
                "a stream of anything but strings is not carried between extensions",
            )
        })?;
        let (read, lines) = tokio::sync::mpsc::unbounded_channel();
        reader.pipe(access, ReadLines(read))?;
        Ok(Self(Arc::new(Mutex::new(Some(lines)))))
    }

    /// A stream of the store `access` is of that gives the strings read.
    pub fn given<D: 'static>(
        self,
        mut access: impl wasmtime::AsContextMut<Data = D>,
    ) -> wasmtime::Result<Val> {
        let lines = (self.0.lock().unwrap().take())
            .ok_or_else(|| wasmtime::Error::msg("a stream is given once"))?;
        let reader = StreamReader::new(&mut access, GiveLines { lines, next: None })?;
        Ok(Val::Stream(StreamAny::try_from_stream_reader(
            &mut access,
            reader,
        )?))
    }
}

/// Reads a stream of strings of a provider's into a channel.
struct ReadLines(UnboundedSender<String>);

impl<D> StreamConsumer<D> for ReadLines {
    type Item = String;

    fn poll_consume(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        store: StoreContextMut<D>,
        mut source: Source<'_, String>,
        _: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let mut taken = None;
        source.read(store, &mut taken)?;
        if let Some(line) = taken
            && self.0.send(line).is_err()
        {
            // (Whoever it was given to has let go of it.)
            return Poll::Ready(Ok(StreamResult::Dropped));
        }
        Poll::Ready(Ok(StreamResult::Completed))
    }
}

/// Gives what was read of a provider's stream, as a stream of the store
/// it is given in.
struct GiveLines {
    lines: UnboundedReceiver<String>,
    /// One read off the channel, not yet given.
    next: Option<String>,
}

impl<D> StreamProducer<D> for GiveLines {
    type Item = String;
    type Buffer = Option<String>;

    fn poll_produce<'a>(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        store: StoreContextMut<'a, D>,
        destination: Destination<'a, String, Option<String>>,
        finish: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let this = self.get_mut();
        hand_over(
            &mut this.next,
            || this.lines.poll_recv(cx),
            store,
            destination,
            finish,
        )
    }
}

impl Carried {
    /// `value` carried, each resource or stream in it as `resource` says.
    pub fn of(
        value: Val,
        resource: &mut impl FnMut(Named) -> wasmtime::Result<Carried>,
    ) -> wasmtime::Result<Self> {
        let each = |values: Vec<Val>, resource: &mut _| {
            (values.into_iter())
                .map(|value| Self::of(value, resource))
                .collect::<wasmtime::Result<Vec<_>>>()
        };
        let boxed = |value: Option<Box<Val>>, resource: &mut _| {
            value
                .map(|value| Self::of(*value, resource).map(Box::new))
                .transpose()
        };
        Ok(match value {
            Val::Bool(value) => Self::Bool(value),
            Val::S8(value) => Self::S8(value),
            Val::U8(value) => Self::U8(value),
            Val::S16(value) => Self::S16(value),
            Val::U16(value) => Self::U16(value),
            Val::S32(value) => Self::S32(value),
            Val::U32(value) => Self::U32(value),
            Val::S64(value) => Self::S64(value),
            Val::U64(value) => Self::U64(value),
            Val::Float32(value) => Self::Float32(value),
            Val::Float64(value) => Self::Float64(value),
            Val::Char(value) => Self::Char(value),
            Val::String(value) => Self::String(value),
            Val::List(values) => Self::List(each(values, resource)?),
            Val::FixedLengthList(values) => Self::FixedLengthList(each(values, resource)?),
            Val::Tuple(values) => Self::Tuple(each(values, resource)?),
            Val::Map(pairs) => Self::Map(
                (pairs.into_iter())
                    .map(|(key, value)| Ok((Self::of(key, resource)?, Self::of(value, resource)?)))
                    .collect::<wasmtime::Result<_>>()?,
            ),
            Val::Record(fields) => Self::Record(
                (fields.into_iter())
                    .map(|(name, value)| Ok((name, Self::of(value, resource)?)))
                    .collect::<wasmtime::Result<_>>()?,
            ),
            Val::Variant(case, value) => Self::Variant(case, boxed(value, resource)?),
            Val::Enum(case) => Self::Enum(case),
            Val::Option(value) => Self::Option(boxed(value, resource)?),
            Val::Result(Ok(value)) => Self::Result(Ok(boxed(value, resource)?)),
            Val::Result(Err(value)) => Self::Result(Err(boxed(value, resource)?)),
            Val::Flags(flags) => Self::Flags(flags),
            Val::Resource(any) => resource(Named::Resource(any))?,
            Val::Stream(any) => resource(Named::Stream(any))?,
            Val::Future(_) | Val::ErrorContext(_) => {
                return Err(wasmtime::Error::msg(
                    "a future or an error context is not carried between extensions",
                ));
            }
        })
    }

    /// The value in a store, each resource or stream in it as `resource`
    /// makes it.
    pub fn into_val(
        self,
        resource: &mut impl FnMut(Making) -> wasmtime::Result<Val>,
    ) -> wasmtime::Result<Val> {
        let each = |values: Vec<Carried>, resource: &mut _| {
            (values.into_iter())
                .map(|value| value.into_val(resource))
                .collect::<wasmtime::Result<Vec<_>>>()
        };
        let boxed = |value: Option<Box<Carried>>, resource: &mut _| {
            value
                .map(|value| value.into_val(resource).map(Box::new))
                .transpose()
        };
        Ok(match self {
            Self::Bool(value) => Val::Bool(value),
            Self::S8(value) => Val::S8(value),
            Self::U8(value) => Val::U8(value),
            Self::S16(value) => Val::S16(value),
            Self::U16(value) => Val::U16(value),
            Self::S32(value) => Val::S32(value),
            Self::U32(value) => Val::U32(value),
            Self::S64(value) => Val::S64(value),
            Self::U64(value) => Val::U64(value),
            Self::Float32(value) => Val::Float32(value),
            Self::Float64(value) => Val::Float64(value),
            Self::Char(value) => Val::Char(value),
            Self::String(value) => Val::String(value),
            Self::List(values) => Val::List(each(values, resource)?),
            Self::FixedLengthList(values) => Val::FixedLengthList(each(values, resource)?),
            Self::Tuple(values) => Val::Tuple(each(values, resource)?),
            Self::Map(pairs) => Val::Map(
                (pairs.into_iter())
                    .map(|(key, value)| Ok((key.into_val(resource)?, value.into_val(resource)?)))
                    .collect::<wasmtime::Result<_>>()?,
            ),
            Self::Record(fields) => Val::Record(
                (fields.into_iter())
                    .map(|(name, value)| Ok((name, value.into_val(resource)?)))
                    .collect::<wasmtime::Result<_>>()?,
            ),
            Self::Variant(case, value) => Val::Variant(case, boxed(value, resource)?),
            Self::Enum(case) => Val::Enum(case),
            Self::Option(value) => Val::Option(boxed(value, resource)?),
            Self::Result(Ok(value)) => Val::Result(Ok(boxed(value, resource)?)),
            Self::Result(Err(value)) => Val::Result(Err(boxed(value, resource)?)),
            Self::Flags(flags) => Val::Flags(flags),
            Self::Held {
                id,
                resource: name,
                owned,
            } => resource(Making::Held {
                id,
                resource: name,
                owned,
            })?,
            Self::Lines(lines) => resource(Making::Lines(lines))?,
        })
    }
}

/// The calls a plugin makes into interfaces other extensions provide,
/// while its future is polled: a function that is not `async` is answered
/// there and then, the plugin waiting.
#[derive(Clone)]
pub struct ProvidedNow {
    /// Makes the call in the provider's instance, and answers it before
    /// coming back.
    pub call: Rc<dyn Fn(ProvidedCall)>,
    /// Drops the provider's resource held under a number before coming
    /// back.
    pub release: Rc<dyn Fn(String, u32)>,
}

thread_local! {
    /// What answers the calls of the plugin whose future this thread is
    /// polling.
    pub static POLLED: RefCell<Option<ProvidedNow>> = const { RefCell::new(None) };
}

/// The answer to a call into a provider: what its function gave, or why
/// it gave nothing.
pub type ProvidedAnswer = tokio::sync::oneshot::Sender<Result<Vec<Carried>, String>>;

/// A call a consumer made into an interface another extension provides.
pub struct ProvidedCall {
    /// The interface, `horizon-ext:<provider>/<interface>`.
    pub interface: String,
    /// The function, as the component model names it (`open`,
    /// `[method]tally.add`).
    pub function: String,
    pub args: Vec<Carried>,
    pub answer: ProvidedAnswer,
}

/// The number the host gives the type of the resource `resource` of
/// `interface` in a consumer's store: the same for the same names, in any
/// store.
pub fn resource_type(interface: &str, resource: &str) -> u32 {
    static NUMBERED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let key = format!("{interface}#{resource}");
    let mut numbered = NUMBERED.lock().unwrap();
    match numbered.iter().position(|named| *named == key) {
        Some(at) => at as u32,
        None => {
            numbered.push(key);
            (numbered.len() - 1) as u32
        }
    }
}

/// An interface of another extension's, as a component imports it: its
/// name, the names of its resources, and its functions, each with whether
/// it is `async`.
pub type Imported = (String, Vec<String>, Vec<(String, bool)>);

/// The interfaces of others `component` imports, and those of its own
/// `background` names.
pub fn imported(component: &Component, background: &[String]) -> Vec<Imported> {
    let engine = component.engine();
    (component.component_type().imports(engine))
        .filter(|(name, _)| {
            name.starts_with(PROVIDED) || background.iter().any(|named| named == name)
        })
        .filter_map(|(name, item)| {
            let ComponentItem::ComponentInstance(instance) = item.ty else {
                return None;
            };
            let (mut resources, mut functions) = (Vec::new(), Vec::new());
            for (item_name, item) in instance.exports(engine) {
                match item.ty {
                    ComponentItem::Resource(_) => resources.push(item_name.to_string()),
                    ComponentItem::ComponentFunc(function) => {
                        functions.push((item_name.to_string(), function.async_()));
                    }
                    _ => {}
                }
            }
            Some((name.to_string(), resources, functions))
        })
        .collect()
}

/// The interface of the host's an extension that hosts sessions exports.
pub const HOSTED: &str = "horizon:ui/hosted-sessions";

/// What a component's type says of the interfaces of extensions': those of
/// others' it imports, those it provides, and those of its own its second
/// instance answers.
pub struct Interfaces {
    /// Of other extensions', each `horizon-ext:<extension>/<interface>`.
    pub used: Vec<String>,
    /// Its own it exports to others (`horizon-ext:`), and the host's it
    /// exports to the workspace, `horizon:ui/hosted-sessions`.
    pub provided: Vec<String>,
    /// Of its own, both imported and exported: its first instance calls
    /// what its second exports (`background`).
    pub background: Vec<String>,
}

/// What `component`'s type says of the interfaces of extensions'.
pub fn interfaces(component: &Component) -> Interfaces {
    let engine = component.engine();
    let ty = component.component_type();
    let instances = |items: &mut dyn Iterator<Item = (&str, ComponentItem)>| -> Vec<String> {
        items
            .filter(|(_, item)| matches!(item, ComponentItem::ComponentInstance(_)))
            .map(|(name, _)| name.to_string())
            .collect()
    };
    let imported = instances(&mut ty.imports(engine).map(|(name, item)| (name, item.ty)));
    let exported = instances(&mut ty.exports(engine).map(|(name, item)| (name, item.ty)));
    let background: Vec<String> = (exported.iter())
        .filter(|name| imported.contains(name) && !name.starts_with("horizon:ui/"))
        .cloned()
        .collect();
    let used = (imported.into_iter())
        .filter(|name| name.starts_with(PROVIDED) && !background.contains(name))
        .collect();
    let provided = (exported.into_iter())
        .filter(|name| (name.starts_with(PROVIDED) || name == HOSTED) && !background.contains(name))
        .collect();
    Interfaces {
        used,
        provided,
        background,
    }
}

/// The interfaces `component` exports by the names `interfaces`, each with
/// the names of its resources; an interface it does not export is said.
pub fn exported(
    component: &Component,
    interfaces: &[String],
) -> Result<HashMap<String, Vec<String>>, String> {
    let engine = component.engine();
    let mut found = HashMap::new();
    for (name, item) in component.component_type().exports(engine) {
        if !interfaces.iter().any(|interface| interface == name) {
            continue;
        }
        let ComponentItem::ComponentInstance(instance) = item.ty else {
            continue;
        };
        let resources = (instance.exports(engine))
            .filter(|(_, item)| matches!(item.ty, ComponentItem::Resource(_)))
            .map(|(name, _)| name.to_string())
            .collect();
        found.insert(name.to_string(), resources);
    }
    match interfaces
        .iter()
        .find(|interface| !found.contains_key(*interface))
    {
        Some(missing) => Err(format!("the component does not export `{missing}`")),
        None => Ok(found),
    }
}

/// The number the next resource a provider hands out is held under: one
/// count for every instance, so that a number one let go of handed out is
/// no other's.
fn next_held() -> u32 {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A provider's instance as it serves others: the resources it handed out,
/// held under numbers, and the calls into it that have not returned.
pub struct Serving {
    /// The interfaces it provides, each with the names of its resources.
    interfaces: HashMap<String, Vec<String>>,
    held: RefCell<HashMap<u32, ResourceAny>>,
    /// How many calls lend each resource held: one is not dropped while
    /// any does (the provider is ended if it is). A call whose caller has
    /// gone lends it until the provider's task returns.
    lent: RefCell<HashMap<u32, usize>>,
    /// Told when a resource is lent no longer.
    returned: tokio::sync::Notify,
    pending: Cell<usize>,
    /// Wakes the page once something here has changed: whoever lets go of
    /// an idle provider looks then.
    wake: Wake,
}

impl Serving {
    pub fn new(interfaces: HashMap<String, Vec<String>>, wake: Wake) -> Rc<Self> {
        Rc::new(Self {
            interfaces,
            held: RefCell::default(),
            lent: RefCell::default(),
            returned: tokio::sync::Notify::new(),
            pending: Cell::new(0),
            wake,
        })
    }

    /// Whether nothing keeps it: no call into it has not returned, and no
    /// resource it handed out is held.
    pub fn idle(&self) -> bool {
        self.pending.get() == 0 && self.held.borrow().is_empty()
    }

    /// Whether it provides `interface`.
    pub fn provides(&self, interface: &str) -> bool {
        self.interfaces.contains_key(interface)
    }

    /// Counts the resource held under `id` as lent by one more call.
    fn lend(&self, id: u32) {
        *self.lent.borrow_mut().entry(id).or_default() += 1;
    }

    /// Counts the resource held under `id` as lent by one call fewer, and
    /// tells whoever waits for it to be lent no longer.
    fn lent_back(&self, id: u32) {
        let mut lent = self.lent.borrow_mut();
        if let Some(count) = lent.get_mut(&id) {
            *count -= 1;
            if *count == 0 {
                lent.remove(&id);
            }
        }
        drop(lent);
        self.returned.notify_waiters();
    }

    /// The work that makes `call` in the provider's instance, and answers
    /// it; it counts as under way from now until it is answered, or its
    /// caller has gone.
    pub fn call(
        self: &Rc<Self>,
        call: ProvidedCall,
    ) -> impl for<'a> FnOnce(&'a Plugin, &'a Accessor<State>) -> Calling<'a, ()> + 'static {
        self.pending.set(self.pending.get() + 1);
        let serving = self.clone();
        move |plugin, accessor| {
            Box::pin(async move {
                let ProvidedCall {
                    interface,
                    function,
                    args,
                    mut answer,
                } = call;
                let lent: Vec<u32> = (args.iter())
                    .filter_map(|arg| match arg {
                        Carried::Held {
                            id, owned: false, ..
                        } => Some(*id),
                        _ => None,
                    })
                    .collect();
                for id in &lent {
                    serving.lend(*id);
                }
                let answered = Cell::new(false);
                let made = serving
                    .make(
                        (plugin, accessor),
                        (&interface, &function),
                        args,
                        &mut answer,
                        &answered,
                    )
                    .await;
                for id in &lent {
                    serving.lent_back(*id);
                }
                if !answered.replace(true) {
                    serving.pending.set(serving.pending.get() - 1);
                }
                // (Answered before the page is woken: whoever looks then,
                // from another thread too, finds the answer.)
                let made = match made {
                    Ok(Some(results)) => {
                        let _ = answer.send(results);
                        Ok(())
                    }
                    // (Its caller has gone.)
                    Ok(None) => Ok(()),
                    Err(error) => {
                        let _ = answer.send(Err(format!("{error:#}")));
                        Err(error)
                    }
                };
                serving.wake.wake();
                made
            })
        }
    }

    async fn make(
        &self,
        (plugin, accessor): (&Plugin, &Accessor<State>),
        (interface, function): (&str, &str),
        args: Vec<Carried>,
        answer: &mut ProvidedAnswer,
        answered: &Cell<bool>,
    ) -> wasmtime::Result<Option<Result<Vec<Carried>, String>>> {
        let instance = plugin.instance;
        let none = |name: &str| wasmtime::Error::msg(format!("the provider has no `{name}`"));
        let (func, types) = accessor.with(|mut access| -> wasmtime::Result<_> {
            let within = (instance.get_export_index(&mut access, None, interface))
                .ok_or_else(|| none(interface))?;
            let index = (instance.get_export_index(&mut access, Some(&within), function))
                .ok_or_else(|| none(function))?;
            let func = (instance.get_func(&mut access, index)).ok_or_else(|| none(function))?;
            // Which of the interface's resources each resource type is.
            let mut types: Vec<(ResourceType, String)> = Vec::new();
            for resource in self.interfaces.get(interface).into_iter().flatten() {
                let ty = (instance.get_export_index(&mut access, Some(&within), resource))
                    .and_then(|index| instance.get_resource(&mut access, index));
                if let Some(ty) = ty {
                    types.push((ty, resource.clone()));
                }
            }
            Ok((func, types))
        })?;
        let params = (args.into_iter())
            .map(|arg| {
                arg.into_val(&mut |made| {
                    let Making::Held { id, owned, .. } = made else {
                        return Err(wasmtime::Error::msg("a stream is not given to a provider"));
                    };
                    let any = match owned {
                        // Handed back: the provider's own again.
                        true => self.held.borrow_mut().remove(&id),
                        false => self.held.borrow().get(&id).copied(),
                    };
                    any.map(Val::Resource).ok_or_else(|| {
                        wasmtime::Error::msg(format!("no resource {id} of `{interface}` is held"))
                    })
                })
            })
            .collect::<wasmtime::Result<Vec<_>>>();
        // A resource it does not hold -- let go of, or handed out by an
        // instance of it let go of since -- is the caller's to hear of:
        // the provider goes on.
        let params = match params {
            Ok(params) => params,
            Err(error) => return Ok(Some(Err(format!("{error:#}")))),
        };
        let count = accessor.with(|access| func.ty(&access).results().len());
        let mut results = vec![Val::Bool(false); count];
        let finished = {
            let call = std::pin::pin!(func.call_concurrent(accessor, &params, &mut results));
            // (The caller has gone once what answers it is dropped: its
            // store, and what waited in it, with it.)
            let gone = std::pin::pin!(answer.closed());
            match futures::future::select(call, gone).await {
                futures::future::Either::Left((finished, _)) => Some(finished),
                // It no longer counts as a call under way, and what it
                // lends is lent until the provider's task returns.
                futures::future::Either::Right((_, call)) => {
                    answered.set(true);
                    self.pending.set(self.pending.get() - 1);
                    self.wake.wake();
                    let _ = call.await;
                    None
                }
            }
        };
        let Some(finished) = finished else {
            return Ok(None);
        };
        finished?;
        let carried = (results.into_iter())
            .map(|result| {
                Carried::of(result, &mut |named| {
                    let any = match named {
                        Named::Resource(any) => any,
                        Named::Stream(any) => {
                            return accessor
                                .with(|access| Lines::read(any, access))
                                .map(Carried::Lines);
                        }
                    };
                    let resource = (types.iter())
                        .find(|(ty, _)| *ty == any.ty())
                        .map(|(_, name)| name.clone())
                        .ok_or_else(|| {
                            wasmtime::Error::msg(format!(
                                "`{function}` gives a resource that is not of `{interface}`"
                            ))
                        })?;
                    let id = next_held();
                    self.held.borrow_mut().insert(id, any);
                    Ok(Carried::Held {
                        id,
                        resource,
                        owned: true,
                    })
                })
            })
            .collect::<wasmtime::Result<Vec<_>>>()?;
        Ok(Some(Ok(carried)))
    }

    /// The work that runs `work` in the provider's instance with the
    /// resource held under `id` lent to it: a call of the host's own, typed,
    /// where [`Serving::call`] carries another's. It counts as under way,
    /// and the resource as lent, until `work` comes back; nothing is run if
    /// the resource is no longer held.
    pub fn lending(
        self: &Rc<Self>,
        id: u32,
        work: impl for<'a> FnOnce(ResourceAny, &'a Plugin, &'a Accessor<State>) -> Calling<'a, ()>
        + 'static,
    ) -> impl for<'a> FnOnce(&'a Plugin, &'a Accessor<State>) -> Calling<'a, ()> + 'static {
        self.pending.set(self.pending.get() + 1);
        let serving = self.clone();
        move |plugin, accessor| {
            Box::pin(async move {
                let held = serving.held.borrow().get(&id).copied();
                let made = match held {
                    Some(any) => {
                        serving.lend(id);
                        let made = work(any, plugin, accessor).await;
                        serving.lent_back(id);
                        made
                    }
                    None => Ok(()),
                };
                serving.pending.set(serving.pending.get() - 1);
                serving.wake.wake();
                made
            })
        }
    }

    /// The work that drops the resource held under `id`, which its holder
    /// has let go of.
    pub fn release(
        self: &Rc<Self>,
        id: u32,
    ) -> impl for<'a> FnOnce(&'a Plugin, &'a Accessor<State>) -> Calling<'a, ()> + 'static {
        let serving = self.clone();
        move |_, accessor| {
            Box::pin(async move {
                // Let go of: it no longer keeps the provider, which may
                // end before it is dropped.
                let Some(any) = serving.held.borrow_mut().remove(&id) else {
                    return Ok(());
                };
                serving.wake.wake();
                // (Not dropped while a call lends it.)
                loop {
                    let returned = serving.returned.notified();
                    if !serving.lent.borrow().contains_key(&id) {
                        break;
                    }
                    returned.await;
                }
                any.resource_drop_concurrent(accessor).await
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a component uses of other extensions', provides, and answers
    /// in its second instance is read from its imports and exports.
    #[test]
    fn what_a_component_uses_and_provides_is_read_from_its_type() {
        let mut config = wasmtime::Config::new();
        config.wasm_component_model(true);
        let engine = wasmtime::Engine::new(&config).unwrap();
        let component = r#"(component
            (import "horizon:ui/desktop" (instance
                (export "open-url" (func (param "url" string)))))
            (import "horizon-ext:agent/sessions" (instance))
            (import "horizon-plugin:notes/background" (instance))
            (instance $own)
            (export "horizon-ext:notes/counter" (instance $own))
            (export "horizon:ui/hosted-sessions" (instance $own))
            (export "horizon-plugin:notes/background" (instance $own))
            (export "horizon:ui/events" (instance $own)))"#;
        let component = Component::new(&engine, wat::parse_str(component).unwrap()).unwrap();
        let Interfaces {
            used,
            provided,
            background,
        } = interfaces(&component);
        assert_eq!(used, ["horizon-ext:agent/sessions"]);
        assert_eq!(
            provided,
            ["horizon-ext:notes/counter", "horizon:ui/hosted-sessions"]
        );
        assert_eq!(background, ["horizon-plugin:notes/background"]);
    }

    #[test]
    fn a_resource_type_is_numbered_by_its_names_alone() {
        let tally = resource_type("horizon-ext:counting/counter", "tally");
        assert_eq!(
            tally,
            resource_type("horizon-ext:counting/counter", "tally")
        );
        assert_ne!(
            tally,
            resource_type("horizon-ext:counting/counter", "total")
        );
        assert_ne!(tally, resource_type("horizon-ext:other/counter", "tally"));
    }

    #[test]
    fn a_value_is_carried_and_given_back_with_its_resources_named() {
        let value = Val::Record(vec![
            ("name".to_string(), Val::String("a".to_string())),
            (
                "counts".to_string(),
                Val::List(vec![Val::U32(1), Val::U32(2)]),
            ),
            (
                "maybe".to_string(),
                Val::Result(Err(Some(Box::new(Val::Enum("none".to_string()))))),
            ),
        ]);
        let carried = Carried::of(value.clone(), &mut |_| unreachable!()).unwrap();
        let back = (carried.into_val(&mut |_| unreachable!())).unwrap();
        assert_eq!(back, value);
        let held = Carried::Option(Some(Box::new(Carried::Held {
            id: 7,
            resource: "tally".to_string(),
            owned: false,
        })));
        let mut named = Vec::new();
        let _ = held.into_val(&mut |made| {
            if let Making::Held {
                id,
                resource,
                owned,
            } = made
            {
                named.push((id, resource, owned));
            }
            Ok(Val::Bool(true))
        });
        assert_eq!(named, [(7, "tally".to_string(), false)]);
    }
}
