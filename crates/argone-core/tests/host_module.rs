mod support;

use argone_core::host::{Ended, Refused, engine, start};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use support::{PING, WAIT, module, ping, wait};
use wasmtime::component::Component;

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
