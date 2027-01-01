//! Exercise a workbench using only the public host interface.

use crate::host::{
    Answer, Call, CodeCache, Ended, Host, Limits, Modules, Source, State, TimedEngine,
};
use argone_policy::access::Access;
use argone_policy::chain::Chain;
use argone_policy::contract::ContractName;
use argone_policy::manifest;
use argone_policy::module::ModuleId;
use argone_policy::registry::Selection;
use futures_executor::block_on;
use futures_util::future::BoxFuture;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};
use wasmtime::component::{Accessor, Instance, Linker, Resource};

/// A busy machine can need more than 5 s for a healthy module. Only a stuck test waits this long.
pub const WAIT: Duration = Duration::from_secs(60);

/// On a busy machine, one long poll can reach the default computing limit.
pub fn no_tick_limit() -> Limits {
    Limits {
        ticks: u64::MAX,
        ..Limits::default()
    }
}

pub fn wait<T: Send + 'static>(answer: impl Future<Output = T> + Send + 'static) -> T {
    within(move || block_on(answer))
}

pub fn within<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    within_limit(WAIT, work)
}

pub fn within_limit<T: Send + 'static>(
    limit: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    in_background(work).recv_timeout(limit).unwrap()
}

pub fn in_background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(work());
    });
    receive
}

/// Poll until there is an answer, or return `None` once `progress` has not changed for `limit`.
pub fn while_changing<T, P: PartialEq>(
    limit: Duration,
    mut poll: impl FnMut() -> Option<T>,
    progress: impl Fn() -> P,
) -> Option<T> {
    let mut last = progress();
    let mut start = Instant::now();
    loop {
        let answer = poll();
        if answer.is_some() {
            return answer;
        }
        let current = progress();
        if current != last {
            last = current;
            start = Instant::now();
        } else if start.elapsed() >= limit {
            return None;
        }
    }
}

#[test]
fn a_wait_lasts_while_there_is_progress() {
    let polls = std::cell::Cell::new(0);
    let poll = || {
        polls.set(polls.get() + 1);
        (polls.get() == 5).then_some(())
    };
    assert_eq!(
        while_changing(Duration::ZERO, poll, || polls.get()),
        Some(())
    );
}

#[test]
fn progress_restarts_the_limit() {
    let limit = Duration::from_secs(1);
    let polls = std::cell::Cell::new(0);
    let poll = || {
        polls.set(polls.get() + 1);
        if polls.get() == 1 {
            thread::sleep(limit);
        }
        (polls.get() == 3).then_some(())
    };
    assert_eq!(while_changing(limit, poll, || polls.get().min(1)), Some(()));
}

#[test]
fn a_wait_ends_without_progress() {
    assert_eq!(while_changing(Duration::ZERO, || None::<()>, || ()), None);
}

pub type Reports = Receiver<(ModuleId, Ended)>;

pub fn contract(name: &str) -> ContractName {
    format!("argone:test/{name}@0.1").parse().unwrap()
}

pub struct Files {
    directory: PathBuf,
    pub paths: BTreeMap<ModuleId, PathBuf>,
    pub code: Option<PathBuf>,
}

impl Files {
    pub fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let exe = std::env::current_exe().unwrap();
        let directory = loop {
            let number = NEXT.fetch_add(1, Ordering::Relaxed);
            let dir = exe.with_file_name(format!("workbench-{}-{number}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        };
        Self {
            directory,
            paths: BTreeMap::new(),
            code: None,
        }
    }

    pub fn add(&mut self, name: &str, component: &str) -> ModuleId {
        self.add_with_subscriptions(name, component, &[])
    }

    pub fn add_with_subscriptions(
        &mut self,
        name: &str,
        component: &str,
        events: &[&str],
    ) -> ModuleId {
        self.add_bytes(name, &wat::parse_str(component).unwrap(), events)
    }

    pub fn add_bytes(&mut self, name: &str, bytes: &[u8], events: &[&str]) -> ModuleId {
        let events: Vec<_> = events
            .iter()
            .map(|name| contract(name).to_string())
            .collect();
        self.write(name, bytes, &format!("subscriptions={events:?}\n"))
    }

    pub fn add_provider(&mut self, name: &str, component: &str) -> ModuleId {
        let ping = contract("ping");
        let service = format!("[[services]]\nname='{ping}'\nrequires=[]\nreveals=[]\n");
        self.write(name, &wat::parse_str(component).unwrap(), &service)
    }

    fn write(&mut self, name: &str, bytes: &[u8], declarations: &str) -> ModuleId {
        let events = ["change", "changed", "hold"]
            .map(|event| format!("{{name='{}',requires=[],reveals=[]}}", contract(event)))
            .join(",");
        let text = format!(
            "id='test.{name}'\nname='Test'\nversion='1.0.0'\ninterface='0.1.0'\nevents=[{events}]\n{declarations}"
        );
        self.add_packed(bytes, &text)
    }

    pub fn add_packed(&mut self, bytes: &[u8], text: &str) -> ModuleId {
        let id = manifest::parse(text.as_bytes()).unwrap().id;
        let path = self.directory.join(format!("{id}.wasm"));
        fs::write(&path, manifest::embed(bytes, text.as_bytes()).unwrap()).unwrap();
        self.paths.insert(id.clone(), path);
        id
    }

    pub fn grants_path(&self) -> PathBuf {
        self.directory.join("private").join("grants.toml")
    }

    pub fn access(&self) -> Access {
        Access::new(self.grants_path())
    }

    pub fn grants(&self, host: &Host) -> Access {
        let mut grants = self.access();
        for (identity, manifest) in host.manifests() {
            grants.add(&identity, manifest.capabilities);
        }
        grants
    }

    pub fn pad_grants(&self) {
        let path = self.grants_path();
        let mut text = fs::read(&path).unwrap();
        text.extend_from_slice(b"\n#");
        text.resize(argone_policy::store::MAX_BYTES as usize - 1, b'x');
        fs::write(path, text).unwrap();
    }

    pub fn modules(&self, enabled: BTreeSet<ModuleId>) -> Modules {
        Modules {
            files: self.paths.clone(),
            native: BTreeMap::new(),
            selection: Selection {
                enabled,
                ..Selection::default()
            },
            access: self.access(),
        }
    }

    pub fn open(
        &self,
        engine: TimedEngine,
        limits: Limits,
        link: impl Fn(&mut Linker<State>) -> wasmtime::Result<()> + Send + Sync + 'static,
    ) -> (Host, Reports) {
        self.open_with_modules(
            engine,
            limits,
            self.modules(self.paths.keys().cloned().collect()),
            link,
        )
    }

    pub fn open_with_modules(
        &self,
        engine: TimedEngine,
        limits: Limits,
        modules: Modules,
        link: impl Fn(&mut Linker<State>) -> wasmtime::Result<()> + Send + Sync + 'static,
    ) -> (Host, Reports) {
        let (send, reports) = mpsc::channel();
        let (host, errors) = Host::new(
            engine,
            modules,
            limits,
            self.code
                .clone()
                .map(|folder| CodeCache::new(folder, |error| panic!("{error}"))),
            link,
            move |id, end| {
                let _ = send.send((id.clone(), end));
            },
        );
        assert!(errors.is_empty(), "{errors:?}");
        (host, reports)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.directory).unwrap();
    }
}

pub fn command(host: &Host, id: &ModuleId) -> Answer<u32> {
    host.request(id, Source::User, 0, ping_call())
}

/// Keep a manual clock going until a module reports, since a stop can wait for the next tick.
pub fn report_while_ticking(
    reports: &Reports,
    limit: Duration,
    tick: impl Fn(),
) -> Result<(ModuleId, Ended), RecvTimeoutError> {
    let start = Instant::now();
    loop {
        tick();
        let report = reports.recv_timeout(Duration::from_millis(1));
        if report != Err(RecvTimeoutError::Timeout) || start.elapsed() >= limit {
            return report;
        }
    }
}

pub type PlainCall<T> = Box<
    dyn for<'a> FnOnce(&'a Accessor<State>, Instance) -> BoxFuture<'a, wasmtime::Result<(T, usize)>>
        + Send,
>;

pub fn without_caller<T: 'static>(call: PlainCall<T>) -> Call<T> {
    Box::new(move |cx, instance, caller| {
        cx.with(|mut ctx| ctx.data_mut().take_caller(caller))
            .unwrap();
        call(cx, instance)
    })
}

pub fn ping_call() -> Call<u32> {
    number_call("ping")
}

pub fn number_call(name: &'static str) -> Call<u32> {
    without_caller(Box::new(move |accessor, instance| {
        Box::pin(async move {
            let function = accessor.with(|cx| instance.get_typed_func::<(), (u32,)>(cx, name))?;
            let (result,) = function.call_concurrent(accessor, ()).await?;
            Ok((result, 4))
        })
    }))
}

pub fn swap_call() -> Call<Chain> {
    Box::new(|cx, instance, caller| {
        Box::pin(async move {
            let swap = cx.with(|ctx| {
                instance.get_typed_func::<(Resource<Chain>,), (Resource<Chain>,)>(ctx, "swap")
            })?;
            let (copy,) = swap.call_concurrent(cx, (caller,)).await?;
            let chain = cx.with(|mut ctx| ctx.data_mut().take_caller(copy))?;
            Ok((chain, 0))
        })
    })
}

pub const PING: &str = r#"(component
    (core module $m (func (export "ping") (result i32) i32.const 42))
    (core instance $i (instantiate $m))
    (func $ping (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;

pub fn ping_with_exports(exports: &str) -> String {
    with_exports(PING, exports)
}

pub fn with_exports(component: &str, exports: &str) -> String {
    let base = component.strip_suffix(')').unwrap();
    format!("{base}\n{exports})")
}

pub fn command_interface(exports: &str) -> String {
    ping_with_exports(&format!(
        r#"(core module $commands
            (func (export "run") (result i32) i32.const 0)
            (func (export "callback") (param i32 i32 i32) (result i32) i32.const 0))
        (core instance $commands (instantiate $commands))
        (func $run async (canon lift (core func $commands "run")
            async (callback (core func $commands "callback"))))
        (instance $interface {exports})
        (export "argone:core/commands@0.1.0" (instance $interface))"#
    ))
}

pub const CONTRACT_TYPES: &str = r#"
    (import "argone:core/callers@0.1.0" (instance $callers
        (export "caller" (type (sub resource)))))
    (alias export $callers "caller" (type $caller))
    (type $cases (enum "busy" "too-large" "unavailable" "not-allowed" "different-type"
        "unsupported-type" "interrupted" "answer-lost" "withheld"))
    (import "argone:core/contracts@0.1.0" (instance $contracts
        (export "refusal" (type (eq $cases)))))
    (alias export $contracts "refusal" (type $refusal))"#;

pub fn imported_resources(own: usize) -> String {
    let exports = |range: std::ops::Range<usize>| {
        range
            .map(|n| format!(r#"(export "handle{n}" (type (sub resource)))"#))
            .collect::<String>()
    };
    let first = exports(0..own / 2);
    let rest = exports(own / 2..own);
    ping_with_exports(&format!(
        r#"{CONTRACT_TYPES}
        (import "argone:test/first@0.1.0" (instance $first {first}))
        (alias export $first "handle0" (type $shared))
        (import "argone:test/rest@0.1.0" (instance
            (export "caller" (type (eq $caller)))
            (export "shared" (type (eq $shared)))
            {rest}))"#
    ))
}

pub fn resource_imports() -> String {
    let types = CONTRACT_TYPES.replace(
        r#"(export "caller" (type (sub resource)))"#,
        r#"(export "caller" (type $made (sub resource)))
        (export "begin" (func (result (own $made))))"#,
    );
    ping_with_exports(&format!(
        r#"{types}
        (import "argone:test/values@0.1.0" (instance $values
            (export "caller" (type $who (eq $caller)))
            (export "refusal" (type $no (eq $refusal)))
            (export "handle" (type (sub resource)))
            (export "number" (func async (param "who" (own $who)) (param "value" u32)
                (result (result u32 (error $no)))))))
        (alias export $values "handle" (type $handle))
        (import "argone:test/things@0.1.0" (instance
            (export "handle" (type (eq $handle)))
            (export "other" (type (sub resource)))))
        (core module $memory (memory (export "memory") 1))
        (core instance $memory (instantiate $memory))
        (core func $begin (canon lower (func $callers "begin")))
        (core func $number (canon lower (func $values "number")
            (memory (core memory $memory "memory"))))
        (core module $call
            (import "" "memory" (memory 1))
            (import "" "begin" (func $begin (result i32)))
            (import "" "number" (func $number (param i32 i32 i32)))
            (func (export "call") (result i32)
                (call $number (call $begin) (i32.const 42) (i32.const 8))
                (if (i32.load8_u (i32.const 8)) (then unreachable))
                (i32.load (i32.const 12))))
        (core instance $call (instantiate $call (with "" (instance
            (export "memory" (memory $memory "memory"))
            (export "begin" (func $begin))
            (export "number" (func $number))))))
        (func (export "call") async (result u32) (canon lift (core func $call "call")))"#
    ))
}

pub const ALL_TYPES: &str = r#"
    (type $choice-type (variant (case "missing") (case "value" (option (list string)))))
    (import "choice" (type $choice (eq $choice-type)))
    (type $data-type (record
        (field "flag" bool) (field "count" u32) (field "index" u64)
        (field "change" s32) (field "distance" s64) (field "ratio" f64)
        (field "choice" $choice) (field "status" (result bool (error $refusal)))))
    (import "data" (type $data (eq $data-type)))
    (type $bytes (tuple (stream u8) (future (result (error $refusal)))))"#;

pub const ALL_VALUES: &str = r#"async (param "who" (own $caller)) (param "data" $data)
    (param "bytes" $bytes) (param "more" $bytes) (result (result $bytes (error $refusal)))"#;

pub fn service(signature: &str, flat: &str) -> String {
    let asynchronous = if signature.starts_with("async") {
        r#"async (callback (core func $service "callback"))"#
    } else {
        ""
    };
    format!(
        r#"(core module $service
            (memory (export "memory") 1)
            (func (export "realloc") (param i32 i32 i32 i32) (result i32) unreachable)
            (func (export "ping") (param {flat}) (result i32) unreachable)
            (func (export "callback") (param i32 i32 i32) (result i32) unreachable))
        (core instance $service (instantiate $service))
        (func $service {signature}
            (canon lift (core func $service "ping")
                (memory (core memory $service "memory"))
                (realloc (core func $service "realloc")) {asynchronous}))"#
    )
}

pub const CHANGED: &str = "argone:test/changed@0.1.0";
pub const EVENT: &str = r#"async (param "who" (own $caller)) (result (result (error $refusal)))"#;
pub const STREAM_EVENT: &str = r#"async (param "who" (own $caller))
    (param "data" (tuple (stream u8) (future (result (error $refusal)))))
    (result (result (error $refusal)))"#;

pub fn event_import(signature: &str) -> String {
    format!(r#"(import "{CHANGED}" (instance (export "edited" (func {signature}))))"#)
}

pub fn event_export(signature: &str, flat: &str) -> String {
    let function = service(signature, flat);
    format!(
        r#"{function}
        (instance $changed (export "edited" (func $service)))
        (export "{CHANGED}" (instance $changed))"#
    )
}

pub fn contract_ping(exports: &str) -> String {
    let ping = service(
        r#"async (param "who" (own $caller)) (result (result (error $refusal)))"#,
        "i32",
    );
    ping_with_exports(&format!("{CONTRACT_TYPES}{ping}{exports}"))
}

pub fn provider(contracts: &[&str]) -> String {
    let mut exports = String::from(r#"(instance $contract (export "ping" (func $service)))"#);
    for name in contracts {
        exports.push_str(&format!(r#"(export "{name}" (instance $contract))"#));
    }
    contract_ping(&exports)
}

pub const PING_NAME: &str = "argone:test/ping@0.1.0";
pub const BARE_PING: &str = r#"(export "argone:test/ping@0.1.0" (func $ping))"#;
pub const NESTED_PING: &str = r#"
    (instance $inner (export "ping" (func $service)))
    (instance $outer (export "inner" (instance $inner)))
    (export "argone:test/ping@0.1.0" (instance $outer))"#;
pub const PING_WITH_TYPES: &str = r#"
    (type $number u32)
    (type $handle (resource (rep i32)))
    (instance $contract
        (export "number" (type $number))
        (export "handle" (type $handle))
        (export "ping" (func $service)))
    (export "argone:test/ping@0.1.0" (instance $contract))"#;

pub const ASYNC: &str = r#"(component
    (import "record" (func $record async))
    (core func $record (canon lower (func $record) async))
    (core func $new (canon waitable-set.new))
    (core func $join (canon waitable.join))
    (core func $drop-set (canon waitable-set.drop))
    (core func $drop-task (canon subtask.drop))
    (core func $cancel (canon subtask.cancel))
    (core func $return (canon task.return (result u32)))
    (core module $m
        (import "" "record" (func $record (result i32)))
        (import "" "new" (func $new (result i32)))
        (import "" "join" (func $join (param i32 i32)))
        (import "" "drop-set" (func $drop-set (param i32)))
        (import "" "drop-task" (func $drop-task (param i32)))
        (import "" "cancel" (func $cancel (param i32) (result i32)))
        (import "" "return" (func $return (param i32)))
        (global $set (mut i32) (i32.const 0))
        (global $returned (mut i32) (i32.const 0))
        (func (export "pong") (result i32)
            (call $return (global.get $returned))
            i32.const 0)
        (func $done (result i32)
            (global.set $returned (i32.const 1))
            (call $return (i32.const 42))
            i32.const 0)
        (func (export "ping") (result i32) (local $task i32)
            (local.set $task (i32.shr_u (call $record) (i32.const 4)))
            (if (i32.eqz (local.get $task)) (then (return (call $done))))
            (global.set $set (call $new))
            (call $join (local.get $task) (global.get $set))
            (i32.or (i32.shl (global.get $set) (i32.const 4)) (i32.const 2)))
        (func (export "callback") (param i32 i32 i32) (result i32)
            (call $drop-task (local.get 1))
            (call $drop-set (global.get $set))
            call $done))
    (core instance $i (instantiate $m (with "" (instance
        (export "record" (func $record))
        (export "new" (func $new))
        (export "join" (func $join))
        (export "drop-set" (func $drop-set))
        (export "drop-task" (func $drop-task))
        (export "cancel" (func $cancel))
        (export "return" (func $return))))))
    (func (export "pong") async (result u32)
        (canon lift (core func $i "pong") async (callback (core func $i "callback"))))
    (func (export "ping") async (result u32)
        (canon lift (core func $i "ping") async (callback (core func $i "callback")))))"#;

pub const LOOP: &str = r#"(component
    (import "started" (func $started))
    (core func $started (canon lower (func $started)))
    (core module $m
        (import "" "started" (func $started))
        (func (export "ping") (result i32)
            call $started (loop br 0) unreachable))
    (core instance $i (instantiate $m
        (with "" (instance (export "started" (func $started))))))
    (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;

pub const CALLERS: &str = r#"(component
    (type $core (instance
        (export "caller" (type (sub resource)))
        (type $owned (own 0))
        (export "[method]caller.copy" (func (param "self" (borrow 0)) (result $owned)))
        (export "begin" (func (result $owned)))))
    (import "argone:core/callers@0.1.0" (instance $core (type $core)))
    (alias export $core "caller" (type $caller))
    (alias export $core "[method]caller.copy" (func $copy))
    (alias export $core "begin" (func $begin))
    (core func $copy (canon lower (func $copy)))
    (core func $begin (canon lower (func $begin)))
    (core func $drop (canon resource.drop $caller))
    (core module $m
        (import "" "begin" (func $begin (result i32)))
        (import "" "copy" (func $copy (param i32) (result i32)))
        (import "" "drop" (func $drop (param i32)))
        (func (export "swap") (param i32) (result i32)
            local.get 0 call $copy
            local.get 0 call $drop)
        (func (export "start") (result i32) call $begin)
        (func (export "ping") (result i32) call $begin call $drop i32.const 42)
        (func (export "release") (param i32) local.get 0 call $drop)
        (func (export "number") (param i32) (result i32) local.get 0)
        (func (export "fill") (param $count i32)
            (loop $again
                (drop (call $begin))
                (br_if $again (local.tee $count (i32.sub (local.get $count) (i32.const 1)))))))
    (core instance $i (instantiate $m (with "" (instance
        (export "begin" (func $begin))
        (export "copy" (func $copy))
        (export "drop" (func $drop))))))
    (func (export "swap") (param "handle" (own $caller)) (result (own $caller))
        (canon lift (core func $i "swap")))
    (func (export "start") (result (own $caller)) (canon lift (core func $i "start")))
    (func (export "ping") (result u32) (canon lift (core func $i "ping")))
    (func (export "keep") (param "handle" (own $caller)) (result u32)
        (canon lift (core func $i "number")))
    (func (export "take") (param "number" u32) (result (own $caller))
        (canon lift (core func $i "number")))
    (func (export "release") (param "number" u32) (canon lift (core func $i "release")))
    (func (export "fill") (param "count" u32) (canon lift (core func $i "fill"))))"#;
