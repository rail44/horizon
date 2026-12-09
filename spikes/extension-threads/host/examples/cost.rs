//! What one more instance of a component costs: how long it takes to
//! instantiate, and the linear memory it starts with. Its imports other
//! than WASI's trap; nothing in it is called.
//!
//!   cargo run --release -p spike-threads-host --example cost -- <component.wasm>...

use std::time::{Duration, Instant};

use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, ResourceLimiter, Store};
use wasmtime_wasi::{WasiCtx, WasiCtxView, WasiView};

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    memory: usize,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

impl ResourceLimiter for State {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _: Option<usize>,
    ) -> wasmtime::Result<bool> {
        self.memory += desired - current;
        Ok(true)
    }

    fn table_growing(&mut self, _: usize, _: usize, _: Option<usize>) -> wasmtime::Result<bool> {
        Ok(true)
    }
}

const TIMES: u32 = 20;

fn main() -> wasmtime::Result<()> {
    let mut config = Config::new();
    config.wasm_component_model(true);
    config.wasm_component_model_async(true);
    let engine = Engine::new(&config)?;
    for path in std::env::args().skip(1) {
        let began = Instant::now();
        let component = Component::from_file(&engine, &path)?;
        let compiled = began.elapsed();
        let mut linker = Linker::<State>::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker)?;
        linker.define_unknown_imports_as_traps(&component)?;
        let pre = linker.instantiate_pre(&component)?;
        let mut took = Duration::ZERO;
        let mut memory = 0;
        for _ in 0..TIMES {
            let mut store = Store::new(
                &engine,
                State {
                    wasi: WasiCtx::builder().build(),
                    table: ResourceTable::new(),
                    memory: 0,
                },
            );
            store.limiter(|state| state);
            let began = Instant::now();
            futures::executor::block_on(pre.instantiate_async(&mut store))?;
            took += began.elapsed();
            memory = store.data().memory;
        }
        let name = std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().into_owned();
        println!(
            "{name}: {} KiB component, compiled in {compiled:?}; an instance in {:?}, starting with {} KiB of linear memory",
            std::fs::metadata(&path)?.len() >> 10,
            took / TIMES,
            memory >> 10,
        );
    }
    Ok(())
}
