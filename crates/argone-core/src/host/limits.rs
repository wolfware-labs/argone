use wasmtime::{Engine, ResourceLimiter, Result, Store};

/// Limits for one module. Sizes are in bytes. The defaults have not yet
/// been measured against a real module.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub memory: usize,
    pub ticks: u64,
    pub handles: usize,
    pub callers: usize,
    pub requests: usize,
    pub requests_per_peer: usize,
    pub bytes: usize,
    pub bytes_per_peer: usize,
    pub file: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: 256 << 20,
            ticks: 50,
            handles: 4096,
            callers: 1024,
            requests: 256,
            requests_per_peer: 64,
            bytes: 128 << 20,
            bytes_per_peer: 32 << 20,
            file: 64 << 20,
        }
    }
}

pub struct State {
    budget: Budget,
}

impl Limits {
    pub fn store(self, engine: &Engine) -> Store<State> {
        let state = State {
            budget: Budget {
                remaining: self.memory,
            },
        };
        let mut store = Store::new(engine, state);
        store.limiter(|state| &mut state.budget);
        store.set_max_component_handles(self.handles);
        store.set_hostcall_fuel(self.bytes_per_peer);
        store.set_epoch_deadline(self.ticks);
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
