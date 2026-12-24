//! Deliver requests between component instances and record the callers behind each read.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError, Weak};

use futures_executor::block_on;
use wasmtime::component::{Accessor, Component, HasSelf, Linker, Resource, ResourceTable, bindgen};
use wasmtime::{Config, Engine, Error, Result, Store};

use argone::caller_chain::core::{Host, HostCaller, HostWithStore};
use chain::Chain;

#[path = "../../../../crates/argone-policy/src/chain.rs"]
pub mod chain;

bindgen!({
    path: "../wit",
    world: "module",
    imports: { default: trappable },
    with: { "argone:caller-chain/core.caller": crate::chain::Chain },
});

/// How many caller handles one module can hold at a time in this experiment.
pub const MAX_HANDLES: usize = 1_024;

/// Each module runs in its own store, even when the same component plays every role.
pub struct Core {
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    idle: Mutex<BTreeMap<String, Instance>>,
    reads: Mutex<Vec<Chain>>,
}

struct Instance {
    store: Store<State>,
    bindings: Module,
}

struct State {
    id: String,
    handles: ResourceTable,
    core: Weak<Shared>,
}

impl Shared {
    /// Release the lock before running a module so it can call another.
    /// Only a successful return makes the instance available again.
    async fn invoke<T>(
        &self,
        id: &str,
        run: impl AsyncFnOnce(&Module, &Accessor<State>) -> Result<T>,
    ) -> Result<T> {
        let mut instance = self
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id)
            .ok_or_else(|| Error::msg("module unavailable"))?;
        let result = instance
            .store
            .run_concurrent(async |accessor| run(&instance.bindings, accessor).await)
            .await??;
        self.idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_owned(), instance);
        Ok(result)
    }
}

impl Core {
    /// Link only the core interface. Any other import traps if called.
    pub fn new(component: &[u8], ids: &[&str]) -> Result<Self> {
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .wasm_component_model_async(true)
            .concurrency_support(true);
        let engine = Engine::new(&config)?;
        let component = Component::new(&engine, component)?;
        let mut linker = Linker::new(&engine);
        Module::add_to_linker::<_, HasSelf<State>>(&mut linker, |state| state)?;
        linker.define_unknown_imports_as_traps(&component)?;

        let shared = Arc::new(Shared::default());
        for &id in ids {
            let mut handles = ResourceTable::new();
            handles.set_max_capacity(MAX_HANDLES);
            let state = State {
                id: id.to_owned(),
                handles,
                core: Arc::downgrade(&shared),
            };
            let mut store = Store::new(&engine, state);
            let bindings = block_on(Module::instantiate_async(&mut store, &component, &linker))?;
            shared
                .idle
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(id.to_owned(), Instance { store, bindings });
        }
        Ok(Self { shared })
    }

    /// Start in one module's view and ask it to call another.
    /// The inner result tells the caller whether the receiver answered.
    pub fn use_view(&self, id: &str, module: &str, task: Task) -> Result<Result<(), ()>> {
        block_on(self.shared.invoke(id, async |bindings, accessor| {
            let handle = accessor.with(|mut access| access.get().handles.push(Chain::begin(id)));
            let Ok(caller) = handle else {
                return Ok(Err(()));
            };
            bindings
                .call_ask(accessor, caller, module.to_owned(), task)
                .await
        }))
    }

    /// Fire a timer without supplying a caller.
    pub fn fire_timer(&self, id: &str) -> Result<()> {
        block_on(self.shared.invoke(id, async |bindings, accessor| {
            bindings.call_timer(accessor).await
        }))
    }

    /// Ask the module for the number of its most recently kept handle.
    pub fn kept(&self, id: &str) -> Result<u32> {
        block_on(self.shared.invoke(id, async |bindings, accessor| {
            bindings.call_kept(accessor).await
        }))
    }

    /// Have the test component pass a number directly to the read import.
    pub fn forge(&self, id: &str, handle: u32) -> Result<()> {
        block_on(self.shared.invoke(id, async |bindings, accessor| {
            bindings.call_forge(accessor, handle).await
        }))
    }

    /// Only idle modules have a table available to inspect.
    pub fn handles(&self, id: &str) -> Option<usize> {
        let idle = self
            .shared
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Some(idle.get(id)?.store.data().handles.len())
    }

    /// All reads in the order the core received them.
    pub fn reads(&self) -> Vec<Chain> {
        self.shared
            .reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl HostCaller for State {
    fn drop(&mut self, caller: Resource<Chain>) -> Result<()> {
        self.handles.delete(caller)?;
        Ok(())
    }
}

impl Host for State {
    fn begin(&mut self) -> Result<Resource<Chain>> {
        Ok(self.handles.push(Chain::begin(&self.id))?)
    }

    fn read(&mut self, caller: Resource<Chain>) -> Result<()> {
        let chain = self.handles.get(&caller)?.clone();
        let core = self
            .core
            .upgrade()
            .ok_or_else(|| Error::msg("core stopped"))?;
        core.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(chain);
        Ok(())
    }
}

impl<T> HostWithStore<T> for HasSelf<State> {
    async fn call(
        accessor: &Accessor<T, Self>,
        caller: Resource<Chain>,
        module: String,
        task: Task,
    ) -> Result<Result<(), ()>> {
        let (core, chain) = accessor.with(|mut access| -> Result<_> {
            let state = access.get();
            let chain = state.handles.get(&caller)?.pass_to(&module);
            let core = state
                .core
                .upgrade()
                .ok_or_else(|| Error::msg("core stopped"))?;
            Ok((core, chain))
        })?;
        let delivery = core
            .invoke(&module, async |bindings, receiver| {
                let handle = receiver.with(|mut access| access.get().handles.push(chain));
                let Ok(caller) = handle else {
                    return Ok(Err(()));
                };
                bindings.call_run(receiver, caller, task).await?;
                Ok(Ok(()))
            })
            .await;
        Ok(delivery.unwrap_or(Err(())))
    }
}
