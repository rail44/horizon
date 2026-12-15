//! The interfaces another extension provides, linked as this host's
//! functions and resources (`crate::provided`).

use super::*;

/// What the host offers a plugin: WASI, the interfaces of `horizon:ui`,
/// and those of the interfaces other extensions provide that `component`
/// imports and `provided` lets it have.
pub(super) fn linker(
    engine: &Engine,
    component: &Component,
    background: &[String],
    provided: impl Fn(&str) -> bool,
) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::<State>::new(engine);
    // WASI 0.3, the extensions' own (`wasm32-wasip3`), and WASI 0.2, for
    // an extension built for `wasm32-wasip2`: a component imports one.
    wasmtime_wasi::p3::add_to_linker(&mut linker)?;
    wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
    // An extension's requests (`super::requests`).
    wasmtime_wasi_http::p3::add_to_linker(&mut linker)?;
    View::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
    // (The finder is a world of its own: its listing holds a stream.)
    // (The finder alone: its world's WASI is linked above.)
    finder_imports::horizon::ui::finder::add_to_linker::<_, HasSelf<State>>(
        &mut linker,
        |state| state,
    )?;
    for (interface, resources, functions) in crate::provided::imported(component, background) {
        if provided(&interface) {
            link_provided(&mut linker, &interface, &resources, &functions)?;
        }
    }
    Ok(linker)
}

/// Links `interface`, which another extension provides: its resources are
/// this host's, each carrying the number the provider's is held under,
/// and its functions carry each call to the provider. An `async` function
/// is answered as the provider's instance is driven, beside the plugin's
/// other work; another is answered while the plugin waits, the provider's
/// instance called there and then ([`crate::provided::POLLED`]), as a
/// resource let go of is dropped.
fn link_provided(
    linker: &mut Linker<State>,
    interface: &str,
    resources: &[String],
    functions: &[(String, bool)],
) -> wasmtime::Result<()> {
    let mut instance = linker.instance(interface)?;
    for resource in resources {
        let ty = ResourceType::host_dynamic(crate::provided::resource_type(interface, resource));
        let named = interface.to_string();
        instance.resource(resource, ty, move |mut store, id| {
            let state = store.data_mut();
            if !state.held.lock().unwrap().remove(&(named.clone(), id)) {
                return Ok(());
            }
            // (Its own second instance's is let go of on that instance's
            // thread, once this poll is over.)
            let now = crate::provided::POLLED
                .with_borrow(Clone::clone)
                .filter(|_| !state.uses.background(&named));
            match now {
                Some(now) => (now.release)(named.clone(), id),
                None => {
                    state.ask(Asked::Released(named.clone(), id));
                }
            }
            Ok(())
        })?;
    }
    let linked = Arc::new(Linked {
        interface: interface.to_string(),
        resources: resources.to_vec(),
    });
    for (function, asynchronous) in functions {
        let (linked, named) = (linked.clone(), function.clone());
        if *asynchronous {
            instance.func_new_concurrent(function, move |accessor, _, params, results| {
                let (linked, function) = (linked.clone(), named.clone());
                Box::pin(async move {
                    let (answer, answered) = tokio::sync::oneshot::channel();
                    accessor.with(|mut access| -> wasmtime::Result<()> {
                        let call = linked.call(&mut access, &function, params, answer)?;
                        access.get().ask(Asked::Provided(call));
                        Ok(())
                    })?;
                    // (The provider's instance answers once the poll this
                    // was asked in is over.)
                    let mut given = answered.await.map_err(drop);
                    // Unanswered by its own second instance, which
                    // trapped: what that said is why.
                    if given.is_err() {
                        let mut ended = accessor.with(|mut access| {
                            let state = access.get();
                            (state.uses.background(&linked.interface))
                                .then(|| state.background_ended.clone())
                        });
                        if let Some(ended) = &mut ended
                            && let Ok(said) = ended.wait_for(Option::is_some).await
                            && let Some(said) = said.clone()
                        {
                            given = Ok(Err(said));
                        }
                    }
                    accessor.with(|mut access| linked.given(&mut access, given, results))
                })
            })?;
        } else {
            instance.func_new(function, move |mut store, _, params, results| {
                let (answer, mut answered) = tokio::sync::oneshot::channel();
                let call = linked.call(&mut store, &named, params, answer)?;
                let now = crate::provided::POLLED.with_borrow(Clone::clone);
                if let Some(now) = now {
                    (now.call)(call);
                }
                linked.given(&mut store, answered.try_recv(), results)
            })?;
        }
    }
    Ok(())
}

/// An interface another extension provides, as a plugin's store links it.
struct Linked {
    interface: String,
    resources: Vec<String>,
}

impl Linked {
    /// The call of `function` with `params`, the provider's resources in
    /// them named by the numbers they are held under. One handed back is
    /// no longer the plugin's.
    pub(super) fn call(
        &self,
        mut store: impl wasmtime::AsContextMut<Data = State>,
        function: &str,
        params: &[Val],
        answer: crate::provided::ProvidedAnswer,
    ) -> wasmtime::Result<ProvidedCall> {
        let interface = &self.interface;
        let mut handed = Vec::new();
        let mut args = Vec::new();
        for param in params {
            args.push(Carried::of(param.clone(), &mut |named| {
                let crate::provided::Named::Resource(any) = named else {
                    return Err(wasmtime::Error::msg("a stream is not given to a provider"));
                };
                let held = ResourceDynamic::try_from_resource_any(any, &mut store)?;
                let resource = (self.resources.iter())
                    .find(|resource| {
                        crate::provided::resource_type(interface, resource) == held.ty()
                    })
                    .cloned()
                    .ok_or_else(|| {
                        wasmtime::Error::msg(format!("not a resource of `{interface}`"))
                    })?;
                if held.owned() {
                    handed.push(held.rep());
                }
                Ok(Carried::Held {
                    id: held.rep(),
                    resource,
                    owned: held.owned(),
                })
            })?);
        }
        let mut store = store.as_context_mut();
        let state = store.data_mut();
        let mut held = state.held.lock().unwrap();
        for id in handed {
            held.remove(&(interface.clone(), id));
        }
        Ok(ProvidedCall {
            interface: interface.clone(),
            function: function.to_string(),
            args,
            answer,
        })
    }

    /// Puts what the provider gave in `results`, each resource of its as
    /// the plugin's resource that carries its number.
    pub(super) fn given<E>(
        &self,
        mut store: impl wasmtime::AsContextMut<Data = State>,
        given: Result<Result<Vec<Carried>, String>, E>,
        results: &mut [Val],
    ) -> wasmtime::Result<()> {
        let interface = &self.interface;
        let given = given
            .unwrap_or_else(|_| Err(format!("nothing provides `{interface}` here")))
            .map_err(wasmtime::Error::msg)?;
        let mut taken = Vec::new();
        for (slot, carried) in results.iter_mut().zip(given) {
            *slot = carried.into_val(&mut |made| {
                let (id, resource) = match made {
                    crate::provided::Making::Held { id, resource, .. } => (id, resource),
                    crate::provided::Making::Lines(lines) => return lines.given(&mut store),
                };
                taken.push(id);
                let ty = crate::provided::resource_type(interface, &resource);
                let held = ResourceDynamic::new_own(id, ty);
                Ok(Val::Resource(held.try_into_resource_any(&mut store)?))
            })?;
        }
        let mut store = store.as_context_mut();
        let mut held = store.data_mut().held.lock().unwrap();
        held.extend(taken.into_iter().map(|id| (interface.clone(), id)));
        Ok(())
    }
}
