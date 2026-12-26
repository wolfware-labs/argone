//! Test individual modules without a workbench.

mod host;
pub use host::*;

use crate::host::{
    Ended, Limits, Module, Permit, Permits, RequestError, State, TimedEngine, engine, start,
};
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
        crate::host::table::Origin::isolated(),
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

pub fn ping(module: &Module) -> impl Future<Output = Result<u32, RequestError>> + Send + 'static {
    ping_with(module, Permits::new(Limits::default()).take(0, 0).unwrap())
}

pub fn ping_with(
    module: &Module,
    permit: Permit,
) -> impl Future<Output = Result<u32, RequestError>> + Send + 'static {
    module.request(permit, ping_call())
}
