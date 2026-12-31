//! Keep one module's store data and account for memory and table growth.

use super::log::Log;
use super::table::Origin;
use super::timers::Timers;
use super::{Host, Limits};
use argone_abi::{LABEL_BYTES, VALUE_BYTES};
use argone_policy::module::Identity;
use argone_policy::registry::LoadId;
use std::sync::Arc;
use wasmtime::component::{ResourceTable, Val};
use wasmtime::{Engine, ResourceLimiter, Result, Store};

/// Per-module store data shared by host functions.
pub struct State {
    budget: MemoryBudget,
    origin: Origin,
    pub(super) callers: ResourceTable,
    pub(super) timers: Arc<Timers>,
}

impl State {
    /// The verified identity of this module.
    pub fn identity(&self) -> &Identity {
        &self.origin.identity
    }

    /// Identifies this run, even after a restart.
    pub fn load(&self) -> LoadId {
        self.origin.load
    }

    pub(super) fn log(&self) -> Arc<Log> {
        self.origin.log.clone()
    }

    /// Get a handle for the duration of a host operation, if the workbench is still open.
    pub fn host(&self) -> Option<Host> {
        self.origin.host()
    }
}

impl Limits {
    /// Create a store that checks its deadline at the next epoch.
    pub(crate) fn store(self, engine: &Engine, origin: Origin) -> Store<State> {
        let mut callers = ResourceTable::new();
        callers.set_max_capacity(self.callers);
        let state = State {
            callers,
            origin,
            timers: Arc::default(),
            budget: MemoryBudget {
                remaining: self.memory,
            },
        };
        let mut store = Store::new(engine, state);
        store.limiter(|state| &mut state.budget);
        store.set_max_component_handles(self.handles);
        // Some entries in this table have no handle in the module.
        store
            .concurrent_resource_table()
            .expect("the host engine enables concurrency")
            .set_max_capacity(self.async_entries);
        // Allow the host to refuse data above one peer's share before Wasmtime traps.
        const _: () = assert!(size_of::<Val>() + 2 * LABEL_BYTES <= 2 * VALUE_BYTES);
        store.set_hostcall_fuel(self.requests.bytes_per_peer.saturating_mul(2));
        store.set_epoch_deadline(1);
        store
    }
}

struct MemoryBudget {
    remaining: usize,
}

impl MemoryBudget {
    fn reserve(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
        size: usize,
    ) -> bool {
        if maximum.is_some_and(|max| desired > max) {
            return false;
        }
        let Some(bytes) = (desired - current).checked_mul(size) else {
            return false;
        };
        if bytes > self.remaining {
            return false;
        }
        self.remaining -= bytes;
        true
    }
}

impl ResourceLimiter for MemoryBudget {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool> {
        Ok(self.reserve(current, desired, maximum, 1))
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool> {
        Ok(self.reserve(current, desired, maximum, 16))
    }

    fn instances(&self) -> usize {
        256
    }

    fn tables(&self) -> usize {
        64
    }

    fn memories(&self) -> usize {
        16
    }
}
