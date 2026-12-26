//! Components and helpers shared by host tests and benchmarks.

use argone_core::host::{
    Ended, Limits, Module, Permit, Permits, RequestError, State, TimedEngine, engine, start,
};
use futures_executor::block_on;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;
use wasmtime::Result;
use wasmtime::component::{Component, Linker};

pub const WAIT: Duration = Duration::from_secs(60);

pub fn wait<T: Send + 'static>(answer: impl Future<Output = T> + Send + 'static) -> T {
    let (send, receive) = mpsc::channel();
    thread::spawn(move || send.send(block_on(answer)).unwrap());
    receive.recv_timeout(WAIT).unwrap()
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
    let module = start(engine, limits, load, link, move |end| {
        let _ = send.send(end);
    })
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
    module.request(
        permit,
        Box::new(|accessor, instance| {
            Box::pin(async move {
                let ping = accessor.with(|cx| instance.get_typed_func::<(), (u32,)>(cx, "ping"))?;
                let (result,) = ping.call_concurrent(accessor, ()).await?;
                Ok((result, 4))
            })
        }),
    )
}

pub const PING: &str = r#"(component
    (core module $m (func (export "ping") (result i32) i32.const 42))
    (core instance $i (instantiate $m))
    (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;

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
