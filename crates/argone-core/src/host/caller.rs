//! Carry the identities behind a request in a resource local to its receiver.

use super::State;
use argone_policy::chain::Chain;
use wasmtime::Result;
use wasmtime::component::{Linker, Resource, ResourceType};

/// Let the module begin a chain and copy or drop handles to it.
pub(super) fn link_callers(linker: &mut Linker<State>) -> Result<()> {
    let mut interface = linker.instance("argone:core/callers@0.1.0")?;
    interface.resource("caller", ResourceType::host::<Chain>(), |mut cx, rep| {
        cx.data_mut().take_caller(Resource::new_own(rep))?;
        Ok(())
    })?;
    interface.func_wrap(
        "[method]caller.copy",
        |mut cx, (caller,): (Resource<Chain>,)| {
            let callers = &mut cx.data_mut().callers;
            let chain = callers.get(&caller)?.clone();
            Ok((callers.push(chain)?,))
        },
    )?;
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
