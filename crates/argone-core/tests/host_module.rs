mod support;

use argone_core::host::{
    Ended, Engine, Limits, Module, Refused, State, engine, engine_with_manual_ticks, start,
};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use support::{PING, WAIT, module, ping, wait};
use wasmtime::component::{Component, Linker};

const IMPORT: &str = r#"(component
    (import "record" (func $record))
    (core func $record (canon lower (func $record)))
    (core module $m
        (import "" "record" (func $record))
        (func (export "ping") (result i32) call $record i32.const 42))
    (core instance $i (instantiate $m (with "" (instance (export "record" (func $record))))))
    (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;

#[test]
fn answers_off_the_calling_thread() {
    let (send, threads) = mpsc::channel();
    let (module, reports) = module(IMPORT, move |linker| {
        linker.root().func_wrap("record", move |_, ()| {
            send.send(thread::current().id()).unwrap();
            Ok(())
        })
    });
    assert_eq!(wait(ping(&module)), Ok(42));
    assert_ne!(threads.recv_timeout(WAIT).unwrap(), thread::current().id());
    module.stop();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
}

#[test]
fn calls_made_while_loading_wait() {
    let (resume, loading) = mpsc::channel();
    let module = start(
        &engine().unwrap(),
        Default::default(),
        move |engine| {
            loading.recv_timeout(WAIT).unwrap();
            Component::from_binary(engine, &wat::parse_str(PING).unwrap())
        },
        |_| Ok(()),
        |_| {},
    );
    let answer = ping(&module);
    resume.send(()).unwrap();
    assert_eq!(wait(answer), Ok(42));
    module.stop();
}

#[test]
fn a_trap_ends_only_that_module() {
    let (bad, reports) = module(&PING.replace("i32.const 42", "unreachable"), |_| Ok(()));
    let (good, _) = module(PING, |_| Ok(()));
    let answer = ping(&bad);
    assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
    assert!(wait(answer).is_err());
    assert_eq!(wait(ping(&good)), Ok(42));
    good.stop();
}

#[test]
fn a_bad_file_fails_and_releases_waiting_calls() {
    for bytes in [vec![1, 2, 3], wat::parse_str(IMPORT).unwrap()] {
        let (resume, loading) = mpsc::channel();
        let (send, reports) = mpsc::channel();
        let module = start(
            &engine().unwrap(),
            Default::default(),
            move |engine| {
                loading.recv_timeout(WAIT).unwrap();
                Component::from_binary(engine, &bytes)
            },
            |_| Ok(()),
            move |end| send.send(end).unwrap(),
        );
        let answer = ping(&module);
        resume.send(()).unwrap();
        assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
        assert_eq!(wait(answer), Err(Refused::Unavailable));
    }
}

#[test]
fn stopping_an_idle_module_ends_it() {
    let (module, reports) = module(PING, |_| Ok(()));
    assert_eq!(wait(ping(&module)), Ok(42));
    module.stop();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
    assert_eq!(
        reports.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    );
}

#[test]
fn a_panic_in_a_host_function_is_reported() {
    let (module, reports) = module(IMPORT, |linker| {
        linker
            .root()
            .func_wrap("record", |_, ()| -> wasmtime::Result<()> {
                panic!("test host failure")
            })
    });
    let answer = ping(&module);
    assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
    assert!(wait(answer).is_err());
}

#[test]
fn error_text_is_short_and_plain() {
    let name = format!("trap\\0a\\1b{}", "x".repeat(5 * 1024));
    let text = PING.replace("i32.const 42", "unreachable").replace(
        "(func (export \"ping\") (result i32)",
        &format!("(func (@name \"{name}\") (export \"ping\") (result i32)"),
    );
    let (module, reports) = module(&text, |_| Ok(()));
    let answer = ping(&module);
    let Ended::Failed(message) = reports.recv_timeout(WAIT).unwrap() else {
        panic!()
    };
    assert!(wait(answer).is_err());
    assert!(!message.is_empty() && message.len() <= 1024);
    assert!(!message.contains(char::is_control));
}

fn timed(
    engine: &Engine,
    ticks: u64,
    text: &str,
    link: impl FnOnce(&mut Linker<State>) -> wasmtime::Result<()> + Send + 'static,
) -> (Module, mpsc::Receiver<Ended>) {
    let bytes = wat::parse_str(text).unwrap();
    let (send, reports) = mpsc::channel();
    let module = start(
        engine,
        Limits {
            ticks,
            ..Limits::default()
        },
        move |engine| Component::from_binary(engine, &bytes),
        link,
        move |end| {
            let _ = send.send(end);
        },
    );
    (module, reports)
}

#[test]
fn an_endless_loop_is_stopped() {
    let engine = engine().unwrap();
    let spin = PING.replace("i32.const 42", "(loop br 0) unreachable");
    let (bad, reports) = timed(&engine, 2, &spin, |_| Ok(()));
    let (good, _) = timed(&engine, 50, PING, |_| Ok(()));
    let answer = ping(&bad);
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Overran);
    assert!(wait(answer).is_err());
    assert_eq!(wait(ping(&good)), Ok(42));
    good.stop();
}

#[test]
fn endless_start_code_is_stopped() {
    let text = "(component (core module $m (func $f (loop br 0)) (start $f))
        (core instance (instantiate $m)))";
    let (_module, reports) = timed(&engine().unwrap(), 2, text, |_| Ok(()));
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Overran);
}

#[test]
fn waiting_is_not_counted() {
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let (send, waiting) = mpsc::channel();
    let (module, reports) = timed(&engine, 2, support::ASYNC, move |linker| {
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            let (resume, pause) = futures_channel::oneshot::channel();
            let send = send.clone();
            Box::pin(async move {
                send.send(resume).unwrap();
                pause.await.unwrap();
                Ok(())
            })
        })
    });
    let answer = ping(&module);
    let resume = waiting
        .recv_timeout(WAIT)
        .unwrap_or_else(|error| panic!("{error:?}, {:?}", reports.try_recv()));
    for _ in 0..20 {
        tick();
    }
    resume
        .send(())
        .unwrap_or_else(|_| panic!("{:?}", reports.try_recv()));
    assert_eq!(wait(answer), Ok(42));
    module.stop();
}

fn repeat_import(n: u32) -> String {
    IMPORT.replace(
        "call $record",
        &format!(
            "(local $n i32)
        (loop $next
            call $record
            (local.set $n (i32.add (local.get $n) (i32.const 1)))
            (br_if $next (i32.lt_u (local.get $n) (i32.const {n}))))"
        ),
    )
}

#[test]
fn many_short_calls_are_not_counted_together() {
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let (resume, loading) = mpsc::channel();
    let (module, _) = timed(&engine, 20, &repeat_import(3), move |linker| {
        loading.recv_timeout(WAIT).unwrap();
        linker.root().func_wrap("record", move |_, ()| {
            tick();
            Ok(())
        })
    });
    let permits = argone_core::host::Permits::new(Limits {
        requests: 300,
        requests_per_peer: 300,
        ..Limits::default()
    });
    let answers: Vec<_> = (0..300)
        .map(|_| support::ping_with(&module, permits.take(0, 0).unwrap()))
        .collect();
    resume.send(()).unwrap();
    let results = wait(futures_util::future::join_all(answers));
    assert_eq!(results, vec![Ok(42); 300]);
    module.stop();
}

#[test]
fn a_loop_that_calls_the_core_is_stopped() {
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let text = IMPORT.replace("call $record", "(loop call $record br 0)");
    let calls = Arc::new(AtomicU32::new(0));
    let count = calls.clone();
    let (module, reports) = timed(&engine, 20, &text, move |linker| {
        linker.root().func_wrap("record", move |_, ()| {
            count.fetch_add(1, Ordering::Relaxed);
            tick();
            Ok(())
        })
    });
    let answer = ping(&module);
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Overran);
    assert_eq!(calls.load(Ordering::Relaxed), 20);
    assert!(wait(answer).is_err());
}

#[test]
fn stopping_one_module_is_no_tick_for_another() {
    let (engine, _) = engine_with_manual_ticks().unwrap();
    let others = Mutex::new(
        (0..50)
            .map(|_| timed(&engine, 2, PING, |_| Ok(())).0)
            .collect::<Vec<_>>(),
    );
    let (module, _) = timed(&engine, 2, &repeat_import(50), move |linker| {
        linker.root().func_wrap("record", move |_, ()| {
            others.lock().unwrap().pop().unwrap().stop();
            Ok(())
        })
    });
    assert_eq!(wait(ping(&module)), Ok(42));
    module.stop();
}

#[test]
fn stop_interrupts_a_loop() {
    let (engine, _) = engine_with_manual_ticks().unwrap();
    let (send, started) = mpsc::channel();
    let text = IMPORT.replace("i32.const 42", "(loop br 0) unreachable");
    let (module, reports) = timed(&engine, 2, &text, move |linker| {
        linker.root().func_wrap("record", move |_, ()| {
            send.send(()).unwrap();
            Ok(())
        })
    });
    let answer = ping(&module);
    started.recv_timeout(WAIT).unwrap();
    module.stop();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
    assert!(wait(answer).is_err());
}
