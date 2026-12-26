//! Set workbench and module limits and account for memory and table growth.

use super::Host;
use super::table::Origin;
use argone_policy::module::Identity;
use argone_policy::registry::LoadId;
use wasmtime::component::ResourceTable;
use wasmtime::{Engine, ResourceLimiter, Result, Store};

/// Limits for each module and for the workbench. Sizes are in bytes.
/// The defaults have not yet been measured against a real module.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// Maximum size of one module file.
    pub file: u64,
    /// Combined budget for linear memories and tables.
    pub memory: usize,
    /// Maximum observed ticks of continuous computation. One tick is 100 ms.
    pub ticks: u64,
    /// Maximum number of component handles in the store.
    pub handles: usize,
    /// Maximum caller chains held by one module.
    pub callers: usize,
    /// Maximum unfinished requests to this receiver, including queued requests.
    pub unfinished: usize,
    /// Requests and answers for each caller, including the core.
    pub requests: Allowance,
    /// Bytes for requests and answers across the whole workbench.
    pub total_bytes: usize,
    /// Events held by each subscriber, counted by publisher.
    pub events: Allowance,
    /// Bytes for events across the whole workbench.
    pub total_event_bytes: usize,
}

/// What one account can hold, across all its peers and with each peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Allowance {
    /// Maximum number of outstanding requests.
    pub requests: usize,
    /// Maximum outstanding requests with one peer.
    pub requests_per_peer: usize,
    /// Total bytes for requests and answers.
    pub bytes: usize,
    /// Bytes for requests and answers with one peer.
    pub bytes_per_peer: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            file: 64 << 20,
            memory: 256 << 20,
            ticks: 50,
            handles: 4096,
            callers: 1024,
            unfinished: 512,
            total_bytes: 512 << 20,
            total_event_bytes: 128 << 20,
            events: Allowance {
                requests: 512,
                requests_per_peer: 64,
                bytes: 32 << 20,
                bytes_per_peer: 4 << 20,
            },
            requests: Allowance {
                requests: 256,
                requests_per_peer: 64,
                bytes: 128 << 20,
                bytes_per_peer: 32 << 20,
            },
        }
    }
}

/// Per-module store data shared by host functions.
pub struct State {
    budget: MemoryBudget,
    origin: Origin,
    pub(super) callers: ResourceTable,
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
            budget: MemoryBudget {
                remaining: self.memory,
            },
        };
        let mut store = Store::new(engine, state);
        store.limiter(|state| &mut state.budget);
        store.set_max_component_handles(self.handles);
        // Allow the host to refuse data above one peer's share before Wasmtime traps.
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
