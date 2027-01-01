//! Test individual modules without a workbench.

mod guest;
mod host;
pub mod notes;
pub mod routes;
pub use guest::*;
pub use host::*;

use crate::host::refusal;
use crate::host::table::Origin;
use crate::host::{
    Answer, Ended, Limits, Module, Permit, Permits, RequestError, State, TimedEngine, engine, start,
};
use crate::host::{Call, Host, Source};
use argone_policy::chain::Chain;
use argone_policy::module::ModuleId;
use argone_policy::registry::LoadId;
use std::sync::mpsc::{self, Receiver};
use wasmtime::Result;
use wasmtime::component::{Component, Linker};

pub fn open(files: &Files) -> (Host, Reports) {
    files.open(engine().unwrap(), Limits::default(), |_| Ok(()))
}

pub fn run(host: &Host, id: &ModuleId, name: &str) -> Result<(), String> {
    wait(host.run_command(id, name)).unwrap()
}

pub fn starts(host: &Host, reports: &Reports, id: &ModuleId) {
    assert_eq!(wait(command(host, id)), Ok(42));
    host.stop(id);
    assert_eq!(reports.recv_timeout(WAIT), Ok((id.clone(), Ended::Stopped)));
}

pub fn refused(host: &Host, reports: &Reports, id: &ModuleId) -> String {
    assert_eq!(wait(command(host, id)), Err(RequestError::Unavailable));
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(&module, id);
    let Ended::Failed(message) = end else {
        panic!("expected a load failure, got {end:?}");
    };
    message
}

pub fn grant(files: &Files, host: &Host, ids: &[&ModuleId]) {
    let access = files.grants(host);
    for (identity, manifest) in host.manifests() {
        if ids.contains(&identity.id()) {
            access.grant(&identity, &manifest.capabilities).unwrap();
        } else {
            access.remove_grants(identity.id()).unwrap();
        }
    }
}

pub fn assert_no_callers(host: &Host, id: &ModuleId) {
    let count = without_caller(Box::new(|cx, _| {
        Box::pin(async move {
            let count = cx.with(|mut store| store.data_mut().callers.len());
            Ok((count, 0))
        })
    }));
    assert_eq!(
        wait(host.request(id, Source::Core, 0, count)),
        Ok(0),
        "{id}"
    );
}

pub const PREPARE: &str =
    r#"async (param "who" (own $caller)) (param "change" $change) (result (list string))"#;
pub const FINISH: &str =
    r#"async (param "who" (own $caller)) (param "change" $change) (param "canceled" bool)"#;

pub fn lifecycle_interface(base: &str, version: &str, prepare: &str, finish: &str) -> String {
    let prepare = prepare.replace("$service", "$prepare");
    let finish = finish.replace("$service", "$finish");
    with_exports(
        base,
        &format!(
            r#"{CONTRACT_TYPES}
        (type $cases-change (variant (case "tab" u64) (case "modules" (list string))))
        (import "change" (type $change (eq $cases-change)))
        {prepare}{finish}
        (instance $interface
            (export "prepare" (func $prepare))
            (export "finish" (func $finish)))
        (export "argone:core/lifecycle@{version}" (instance $interface))"#
        ),
    )
}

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
        |_| {},
        move |end| {
            let _ = send.send(end);
        },
    )
    .unwrap();
    (module, reports)
}

pub fn peer(number: usize) -> ModuleId {
    format!("test.peer{number}").parse().unwrap()
}

pub fn test_permits(limits: Limits) -> Permits {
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
    ping_with(
        module,
        test_permits(Limits::default()).take(peer(0), 0).unwrap(),
    )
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

pub struct Caller {
    pub id: ModuleId,
    pub load: LoadId,
    pub chain: Chain,
}

impl Caller {
    pub fn get(host: &Host, module: &ModuleId) -> Self {
        Self::from_request(host, module, Source::User)
    }

    pub fn from_request(host: &Host, module: &ModuleId, source: Source<'_>) -> Self {
        let call: Call<Self> = Box::new(|cx, _, handle| {
            Box::pin(async move {
                let caller = cx.with(|mut cx| {
                    let state = cx.data_mut();
                    Self {
                        id: state.identity().id().clone(),
                        load: state.load(),
                        chain: state.take_caller(handle).unwrap(),
                    }
                });
                Ok((caller, 0))
            })
        });
        wait(host.request(module, source, 0, call)).unwrap()
    }

    pub fn source(&self) -> Source<'_> {
        Source::Module {
            caller: &self.id,
            load: self.load,
            chain: &self.chain,
        }
    }
}
