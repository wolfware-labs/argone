//! Carry the identities behind a request in a resource local to its receiver.

use super::State;
use argone_policy::chain::Chain;
use wasmtime::Result;
use wasmtime::component::{LinkerInstance, Resource, ResourceType};

/// Define the caller resource and the operation that begins a chain in this module.
pub fn link_callers(interface: &mut LinkerInstance<'_, State>) -> Result<()> {
    interface.resource("caller", ResourceType::host::<Chain>(), |mut cx, rep| {
        cx.data_mut().take_caller(Resource::new_own(rep))?;
        Ok(())
    })?;
    interface.func_wrap("begin", |mut cx, ()| {
        let chain = Chain::begin(cx.data().identity());
        Ok((cx.data_mut().callers.push(chain)?,))
    })
}

impl State {
    /// Consume an owned caller handle and return its chain.
    pub fn take_caller(&mut self, caller: Resource<Chain>) -> Result<Chain> {
        Ok(self.callers.delete(caller)?)
    }
}
