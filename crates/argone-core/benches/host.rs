//! Exercise the component host with small in-memory modules.

use argone_core::host;
use argone_core::host::{
    Ended, Limits, Module, Permit, Permits, RequestError, TimedEngine, engine,
    engine_with_manual_ticks,
};
use futures_executor::block_on;
use futures_util::FutureExt;
use std::hint::black_box;
use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use support::{ASYNC, PING, WAIT, module, ping, ping_with, start_module, wait};
use wasmtime::component::Component;

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../src/host/tests/support/mod.rs"]
mod support;

type Running = (Module, Receiver<Ended>);

fn main() -> io::Result<()> {
    let engine = engine().unwrap();
    let permits = Permits::new(Limits::default());
    let take = || permits.take(black_box(0), black_box(4)).unwrap();
    let mut permit = take();
    permit.grow(4).unwrap();
    drop(permit);
    bench::measure("host.permit", 100_000, take)?;

    let bytes: Arc<[u8]> = wat::parse_str(PING).unwrap().into();
    let launch = || {
        let bytes = black_box(bytes.clone());
        let (module, reports) = start_module(
            &engine,
            Limits::default(),
            move |engine| Component::from_binary(engine, &bytes),
            |_| Ok(()),
        );
        let answer = block_on(ping_with(&module, take())).unwrap();
        ((module, reports), answer)
    };
    let (idle, first) = launch();
    assert_eq!(first, 42);
    bench::measure("host.start.small", 20, launch)?;

    let call = || block_on(ping_with(black_box(&idle.0), take())).unwrap();
    assert_eq!(call(), 42);
    bench::measure("host.call", 10_000, call)?;
    stop(idle);
    measure_stop("host.stop.idle", launch().0)?;

    failing_payload(launch().0, take());
    let mut prepared = Some(launch().0);
    bench::measure("host.call.panic", 1, || {
        failing_payload(black_box(prepared.take().unwrap()), take())
    })?;

    let (receiver, _) = module(PING, |_| Ok(()));
    let (caller, reports) = module(ASYNC, move |linker| {
        let account = Permits::new(Limits::default());
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            let reply = ping_with(&receiver, account.take(0, 0).unwrap());
            Box::pin(async move {
                wasmtime::ensure!(reply.await == Ok(42), "unexpected answer");
                Ok(())
            })
        })
    });
    assert_eq!(wait(ping(&caller)), Ok(42));
    bench::measure("host.call.between", 1000, || {
        block_on(ping_with(black_box(&caller), take())).unwrap()
    })?;
    stop((caller, reports));

    text()?;
    memory()?;
    computation()
}

fn stop((module, reports): Running) {
    module.stop();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
}

fn measure_stop(name: &str, running: Running) -> io::Result<()> {
    let mut prepared = Some(running);
    bench::measure(name, 1, || stop(black_box(prepared.take().unwrap())))
}

fn failing_payload((module, reports): Running, permit: Permit) {
    use std::panic::resume_unwind;
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Payload(Arc<AtomicBool>);

    impl Drop for Payload {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
            resume_unwind(Box::new(()));
        }
    }

    let dropped = Arc::new(AtomicBool::new(false));
    let flag = dropped.clone();
    let answer = module.request::<()>(
        permit,
        Box::new(move |_, _| resume_unwind(Box::new(Payload(flag)))),
    );
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok(Ended::Failed("A host function panicked.".into()))
    );
    assert!(dropped.load(Ordering::Relaxed));
    assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
}

fn memory() -> io::Result<()> {
    let text = PING
        .replace("(core module $m", "(core module $m (memory 1)")
        .replace("i32.const 42", "i32.const 1 memory.grow");
    let (guest, reports) = module(&text, |_| Ok(()));
    let account = Permits::new(Limits::default());
    let grow = || block_on(ping_with(black_box(&guest), account.take(0, 0).unwrap())).unwrap();
    assert_eq!(grow(), 1);
    bench::measure("host.memory.grow", 256, grow)?;
    assert_eq!(grow(), 258);
    stop((guest, reports));
    Ok(())
}

const ECHO: &str = r#"(component
    (core module $m
        (memory (export "memory") 17)
        (func (export "alloc") (param i32 i32 i32 i32) (result i32) i32.const 16)
        (func (export "echo") (param i32 i32) (result i32)
            (i32.store (i32.const 0) (local.get 0))
            (i32.store (i32.const 4) (local.get 1))
            i32.const 0))
    (core instance $i (instantiate $m))
    (alias core export $i "memory" (core memory $memory))
    (alias core export $i "alloc" (core func $alloc))
    (func (export "echo") (param "value" string) (result string)
        (canon lift (core func $i "echo") (memory $memory) (realloc $alloc))))"#;

fn text() -> io::Result<()> {
    let (guest, reports) = module(ECHO, |_| Ok(()));
    let account = Permits::new(Limits::default());
    let input: Arc<str> = "ä".repeat(1 << 19).into();
    let echo = || {
        let value = black_box(input.clone());
        block_on(guest.request(
            account.take(0, value.len()).unwrap(),
            Box::new(move |cx, instance| {
                Box::pin(async move {
                    let echo = cx.with(|ctx| {
                        instance.get_typed_func::<(Arc<str>,), (String,)>(ctx, "echo")
                    })?;
                    let (answer,) = echo.call_concurrent(cx, (value,)).await?;
                    let size = answer.len();
                    Ok((answer, size))
                })
            }),
        ))
        .unwrap()
    };
    assert_eq!(echo(), &*input);
    bench::measure("host.call.text.1mib", 100, echo)?;
    stop((guest, reports));
    Ok(())
}

const LOOP: &str = r#"(component
    (import "started" (func $started))
    (core func $started (canon lower (func $started)))
    (core module $m
        (import "" "started" (func $started))
        (func (export "ping") (result i32)
            call $started (loop br 0) unreachable))
    (core instance $i (instantiate $m
        (with "" (instance (export "started" (func $started))))))
    (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;

fn computing(engine: &TimedEngine, ticks: u64) -> Running {
    let (started, running) = mpsc::channel();
    let (guest, reports) = start_module(
        engine,
        Limits {
            ticks,
            ..Limits::default()
        },
        |engine| Component::from_binary(engine, &wat::parse_str(LOOP).unwrap()),
        move |linker| {
            linker.root().func_wrap("started", move |_, ()| {
                started.send(()).unwrap();
                Ok(())
            })
        },
    );
    drop(ping(&guest));
    running.recv_timeout(WAIT).unwrap();
    (guest, reports)
}

fn computation() -> io::Result<()> {
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let (_guest, reports) = computing(&engine, 1);
    tick();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Overran);
    let running = computing(&engine, u64::MAX);
    bench::measure("host.tick", 10_000, || black_box(&tick)())?;
    stop(running);
    measure_stop("host.stop.computing", computing(&engine, u64::MAX))
}
