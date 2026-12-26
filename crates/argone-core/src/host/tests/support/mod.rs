//! Test individual modules without a workbench.

mod host;
pub use host::*;

use crate::host::table::Origin;
use crate::host::{
    Answer, Ended, Limits, Module, Permit, Permits, RequestError, State, TimedEngine, engine, start,
};
use argone_policy::chain::Chain;
use std::sync::mpsc::{self, Receiver};
use wasmtime::Result;
use wasmtime::component::{Component, Linker};

pub fn module(
    text: &str,
    link: impl FnOnce(&mut Linker<State>) -> Result<()> + Send + 'static,
) -> (Module, Receiver<Ended>) {
    let bytes = wat::parse_str(text).unwrap();
    start_module(
        &engine().unwrap(),
        Limits::default(),
        move |engine| Component::from_binary(engine, &bytes),
        link,
    )
}

pub fn start_module(
    engine: &TimedEngine,
    limits: Limits,
    load: impl FnOnce(&wasmtime::Engine) -> Result<Component> + Send + 'static,
    link: impl FnOnce(&mut Linker<State>) -> Result<()> + Send + 'static,
) -> (Module, Receiver<Ended>) {
    let (send, reports) = mpsc::channel();
    let module = start(
        engine,
        limits,
        Origin::isolated(),
        load,
        link,
        || {},
        move |end| {
            let _ = send.send(end);
        },
    )
    .unwrap();
    (module, reports)
}

pub fn test_permits<K: Ord + Clone + Send + 'static>(limits: Limits) -> Permits<K> {
    let budget = crate::host::permit::Budget::new(limits.total_bytes, 1);
    Permits::new(limits.requests, &budget)
}

pub fn simple_request<T: Send + 'static>(
    module: &Module,
    permit: Permit,
    call: PlainCall<T>,
) -> Answer<T> {
    let chain = Chain::begin(&Origin::isolated().identity);
    module.request(permit, chain, without_caller(call))
}

pub fn ping(module: &Module) -> impl Future<Output = Result<u32, RequestError>> + Send + 'static {
    ping_with(module, test_permits(Limits::default()).take(0, 0).unwrap())
}

pub fn ping_with(
    module: &Module,
    permit: Permit,
) -> impl Future<Output = Result<u32, RequestError>> + Send + 'static {
    module.request(
        permit,
        Chain::begin(&Origin::isolated().identity),
        ping_call(),
    )
}
