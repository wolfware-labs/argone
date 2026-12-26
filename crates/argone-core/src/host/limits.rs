//! Set per-module resource limits and account for memory and table growth.

use super::Host;
use super::table::Origin;
use argone_policy::module::Identity;
use argone_policy::registry::LoadId;
use wasmtime::{Engine, ResourceLimiter, Result, Store};

/// Limits for one module. Sizes are in bytes. The defaults have not yet
/// been measured against a real module.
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
    /// Maximum unfinished requests to this receiver, including queued requests.
    pub unfinished: usize,
    /// Maximum requests this caller can have outstanding across all receivers.
    pub requests: usize,
    /// Maximum outstanding requests from this caller to one receiver.
    pub requests_per_peer: usize,
    /// Total allowance for this caller's requests and answers.
    pub bytes: usize,
    /// Allowance for requests and answers between this caller and one receiver.
    pub bytes_per_peer: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            file: 64 << 20,
            memory: 256 << 20,
            ticks: 50,
            handles: 4096,
            unfinished: 512,
            requests: 256,
            requests_per_peer: 64,
            bytes: 128 << 20,
            bytes_per_peer: 32 << 20,
        }
    }
}

/// Per-module store data shared by host functions.
pub struct State {
    budget: Budget,
    origin: Origin,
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
        let state = State {
            origin,
            budget: Budget {
                remaining: self.memory,
            },
        };
        let mut store = Store::new(engine, state);
        store.limiter(|state| &mut state.budget);
        store.set_max_component_handles(self.handles);
        // Allow the host to refuse data above one peer's share before Wasmtime traps.
        store.set_hostcall_fuel(self.bytes_per_peer.saturating_mul(2));
        store.set_epoch_deadline(1);
        store
    }
}

struct Budget {
    remaining: usize,
}

impl Budget {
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

impl ResourceLimiter for Budget {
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
