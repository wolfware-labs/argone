//! Test loading, running and stopping a module on its own thread.

use super::answers_first;
use super::loop_wait::LOOP_WAIT;
use super::support::simple_request;
use super::support::{
    self, ASYNC, PING, WAIT, module, ping, ping_with, start_module, test_permits, wait,
};
use crate::host::permit::Budget;
use crate::host::{
    Allowance, Ended, Limits, Module, Permits, RequestError, State, TimedEngine, engine,
    engine_with_manual_ticks,
};
use futures_util::FutureExt;
use std::future::poll_fn;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::{Duration, Instant};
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
    let (module, resume, _) = held_module(load_ping, |_| Ok(()));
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

struct StopOnWake(Mutex<Option<Module>>);

impl Wake for StopOnWake {
    fn wake(self: Arc<Self>) {
        let module = self.0.lock().unwrap().take();
        drop(module);
    }
}

#[test]
fn a_failure_is_reported_even_if_its_caller_stops_the_module() {
    fn release(
        module: Module,
        answer: impl Future<Output = Result<u32, RequestError>> + Send + 'static,
        resume: mpsc::Sender<()>,
        reports: mpsc::Receiver<Ended>,
        expected: RequestError,
    ) -> Ended {
        let mut answer: crate::host::Answer<u32> = Box::pin(answer);
        let stop = stop_on_wake(module, &mut answer);
        resume.send(()).unwrap();
        let report = reports.recv_timeout(WAIT).unwrap();
        assert!(stop.0.lock().unwrap().is_none());
        assert_eq!(answer.now_or_never(), Some(Err(expected)));
        report
    }

    let [trap, queued] = [false, true].map(|queue_second| {
        let (send, entered) = mpsc::channel();
        let (resume, pause) = mpsc::channel();
        let text = IMPORT.replace("i32.const 42", "unreachable");
        let (module, reports) = module(&text, move |linker| {
            let pause = Mutex::new(pause);
            linker.root().func_wrap("record", move |_, ()| {
                send.send(()).unwrap();
                pause.lock().unwrap().recv_timeout(WAIT).unwrap();
                Ok(())
            })
        });
        let first = ping(&module);
        entered.recv_timeout(WAIT).unwrap();
        if queue_second {
            let second = ping(&module);
            let report = release(module, second, resume, reports, RequestError::Unavailable);
            assert_eq!(wait(first), Err(RequestError::Interrupted));
            report
        } else {
            release(module, first, resume, reports, RequestError::Interrupted)
        }
    });

    let [call, load] = [false, true].map(|fail_load| {
        let (module, resume, reports) = held_module(
            move |engine| {
                if fail_load {
                    wasmtime::bail!("load failed");
                }
                load_ping(engine)
            },
            |_| Ok(()),
        );
        let permit = test_permits(Limits::default()).take(0, 0).unwrap();
        let answer = simple_request(
            &module,
            permit,
            Box::new(|_, _| Box::pin(async { Err(wasmtime::Error::msg("call failed")) })),
        );
        let expected = if fail_load {
            RequestError::Unavailable
        } else {
            RequestError::Interrupted
        };
        release(module, answer, resume, reports, expected)
    });

    let cause = wasmtime::Trap::UnreachableCodeReached.to_string();
    for end in [&trap, &queued] {
        assert!(
            matches!(end, Ended::Failed(text) if text.starts_with(&cause)),
            "{trap:?}, {queued:?}, {call:?}, {load:?}"
        );
    }
    assert_eq!(call, Ended::Failed("call failed".into()));
    assert_eq!(load, Ended::Failed("load failed".into()));
}

struct PanicOnDrop;

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("request cleanup failed");
    }
}

struct PanicOnWake;

impl Wake for PanicOnWake {
    fn wake(self: Arc<Self>) {
        panic!("caller failed to wake");
    }
}

#[derive(Clone, Copy)]
enum KeyFault {
    Drop,
    Compare,
}

#[derive(Clone)]
struct Key {
    armed: Arc<AtomicBool>,
    fault: KeyFault,
}

impl Drop for Key {
    fn drop(&mut self) {
        if matches!(self.fault, KeyFault::Drop) && self.armed.swap(false, Ordering::Relaxed) {
            panic!("permit cleanup failed");
        }
    }
}

impl PartialEq for Key {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Key {}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Key {
    fn cmp(&self, _: &Self) -> std::cmp::Ordering {
        if matches!(self.fault, KeyFault::Compare) && self.armed.swap(false, Ordering::Relaxed) {
            panic!("key comparison failed");
        }
        std::cmp::Ordering::Equal
    }
}

fn pending_record(
    text: &str,
    panic_on_drop: bool,
) -> (Module, mpsc::Receiver<Ended>, mpsc::Receiver<()>) {
    let (send, started) = mpsc::channel();
    let (module, reports) = module(text, move |linker| {
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            let send = send.clone();
            Box::pin(async move {
                let _guard = if panic_on_drop {
                    Some(PanicOnDrop)
                } else {
                    None
                };
                send.send(()).unwrap();
                std::future::pending::<wasmtime::Result<()>>().await
            })
        })
    });
    (module, reports, started)
}

fn available_permits(account: &Permits<u32>) -> usize {
    let mut held = Vec::new();
    for _ in 0..=Limits::default().requests.requests_per_peer {
        let Ok(permit) = account.take(0, 0) else {
            break;
        };
        held.push(permit);
    }
    held.len()
}

#[test]
fn a_fault_in_the_store_still_frees_every_caller() {
    let (module, reports, started) = pending_record(ASYNC, true);
    let account = test_permits(Limits::default());
    let answers = [(); 3].map(|()| ping_with(&module, account.take(0, 0).unwrap()));
    for _ in &answers {
        started.recv_timeout(WAIT).unwrap();
    }
    module.stop();
    let report = reports.recv_timeout(WAIT);
    let answers = answers.map(FutureExt::now_or_never);
    assert_eq!(
        (report, answers, available_permits(&account)),
        (
            Ok(Ended::Stopped),
            [Some(Err(RequestError::Interrupted)); 3],
            64
        )
    );
}

#[test]
fn a_permit_that_panics_keeps_the_report() {
    for answered in [false, true] {
        let text = if answered {
            answers_first::component()
        } else {
            ASYNC.to_owned()
        };
        let (module, reports, started) = pending_record(&text, answered);
        let armed = Arc::new(AtomicBool::new(false));
        let faulty = test_permits(Limits::default());
        let ordinary = test_permits(Limits::default());
        let key = Key {
            armed: armed.clone(),
            fault: KeyFault::Drop,
        };
        let first = ping_with(&module, faulty.take(key, 0).unwrap());
        let second = ping_with(&module, ordinary.take(0, 0).unwrap());
        started.recv_timeout(WAIT).unwrap();
        started.recv_timeout(WAIT).unwrap();
        if answered {
            assert_eq!(wait(first), Ok(42));
        }
        armed.store(true, Ordering::Relaxed);
        module.stop();
        let report = reports.recv_timeout(WAIT);
        let told = second.now_or_never().is_some();
        let free = available_permits(&ordinary);
        assert_eq!(
            (report, told, free, armed.load(Ordering::Relaxed)),
            (Ok(Ended::Stopped), true, 64, false),
            "answered = {answered}"
        );
    }
}

fn check_key_panic(fault: KeyFault, expected: RequestError) {
    let (module, resume, reports) = held_module(load_ping, |_| Ok(()));
    let limits = Limits::default();
    let ordinary = test_permits(limits);
    let budget = Budget::new(8, 2);
    let faulty = Permits::new(limits.requests, &budget);
    let pending = simple_request::<()>(
        &module,
        ordinary.take(0, 0).unwrap(),
        Box::new(|_, _| Box::pin(std::future::pending())),
    );
    let armed = Arc::new(AtomicBool::new(false));
    let key = Key {
        armed: armed.clone(),
        fault,
    };
    let arm = armed.clone();
    let mut answer = simple_request(
        &module,
        faulty.take(key, 3).unwrap(),
        Box::new(move |_, _| {
            Box::pin(async move {
                arm.store(true, Ordering::Relaxed);
                Ok(((), limits.requests.bytes_per_peer + 1))
            })
        }),
    );
    let stop = stop_on_wake(module, &mut answer);
    resume.send(()).unwrap();
    let report = reports.recv_timeout(WAIT);
    assert_eq!(
        (
            report,
            answer.now_or_never(),
            pending.now_or_never(),
            available_permits(&ordinary),
            armed.load(Ordering::Relaxed),
            stop.0.lock().unwrap().is_none(),
        ),
        (
            Ok(Ended::Failed("A host function panicked.".into())),
            Some(Err(expected)),
            Some(Err(RequestError::Interrupted)),
            64,
            false,
            true,
        )
    );
    assert_eq!(budget.remaining(), 4);
}

#[test]
fn a_key_that_panics_when_dropped_keeps_the_report() {
    check_key_panic(KeyFault::Drop, RequestError::AnswerDropped);
}

#[test]
fn a_key_that_panics_when_compared_keeps_the_report() {
    check_key_panic(KeyFault::Compare, RequestError::Interrupted);

    let budget = Budget::new(8, 2);
    let account = Permits::new(Limits::default().requests, &budget);
    let armed = Arc::new(AtomicBool::new(false));
    let key = Key {
        armed: armed.clone(),
        fault: KeyFault::Compare,
    };
    let permit = account.take(key, 3).unwrap();
    armed.store(true, Ordering::Relaxed);
    assert!(catch_unwind(AssertUnwindSafe(|| drop(permit))).is_err());
    assert_eq!(budget.remaining(), 4);
}

#[test]
fn a_faulty_call_does_not_keep_what_the_others_hold() {
    let (module, reports) = module(PING, |_| Ok(()));
    let account = test_permits(Limits::default());
    let other = test_permits(Limits {
        requests: Allowance {
            requests_per_peer: 2,
            ..Limits::default().requests
        },
        ..Limits::default()
    });
    let (send, started) = mpsc::channel();
    let answers = [0, 1, 2].map(|index| {
        let held = (index != 1).then(|| other.take(0, 0).unwrap());
        let guard = if index == 1 { Some(PanicOnDrop) } else { None };
        let send = send.clone();
        simple_request::<()>(
            &module,
            account.take(0, 0).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    let _held = (held, guard);
                    send.send(()).unwrap();
                    std::future::pending().await
                })
            }),
        )
    });
    for _ in &answers {
        started.recv_timeout(WAIT).unwrap();
    }
    module.stop();
    assert_eq!(reports.recv_timeout(WAIT), Ok(Ended::Stopped));
    assert_eq!(
        answers.map(FutureExt::now_or_never),
        [Some(Err(RequestError::Interrupted)); 3]
    );
    assert_eq!(available_permits(&other), 2);
}

#[test]
fn a_waker_that_panics_on_an_answer_frees_the_others() {
    let (module, reports) = module(PING, |_| Ok(()));
    let account = test_permits(Limits::default());
    let (send, started) = mpsc::channel();
    let [(_first, a), (second, b), (_third, c)] =
        [(); 3].map(|()| futures_channel::oneshot::channel());
    let mut answers = [a, b, c].map(|release| {
        let send = send.clone();
        simple_request(
            &module,
            account.take(0, 0).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    send.send(()).unwrap();
                    release.await.unwrap();
                    Ok((42, 4))
                })
            }),
        )
    });
    for _ in &answers {
        started.recv_timeout(WAIT).unwrap();
    }
    let waker = Waker::from(Arc::new(PanicOnWake));
    assert!(
        answers[1]
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
    second.send(()).unwrap();
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok(Ended::Failed("A host function panicked.".into()))
    );
    let interrupted = Some(Err(RequestError::Interrupted));
    assert_eq!(
        answers.map(FutureExt::now_or_never),
        [interrupted, Some(Ok(42)), interrupted]
    );
}

fn held_module(
    load: impl FnOnce(&wasmtime::Engine) -> wasmtime::Result<Component> + Send + 'static,
    link: impl FnOnce(&mut Linker<State>) -> wasmtime::Result<()> + Send + 'static,
) -> (Module, mpsc::Sender<()>, mpsc::Receiver<Ended>) {
    let (resume, loading) = mpsc::channel();
    let (module, reports) = start_module(
        &engine().unwrap(),
        Limits::default(),
        move |engine| {
            loading.recv_timeout(WAIT).unwrap();
            load(engine)
        },
        link,
    );
    (module, resume, reports)
}

fn load_ping(engine: &wasmtime::Engine) -> wasmtime::Result<Component> {
    Component::from_binary(engine, &wat::parse_str(PING).unwrap())
}

fn stop_on_wake<T>(module: Module, answer: &mut crate::host::Answer<T>) -> Arc<StopOnWake> {
    let stop = Arc::new(StopOnWake(Mutex::new(Some(module))));
    let waker = Waker::from(stop.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(answer.as_mut().poll(&mut cx).is_pending());
    stop
}

#[test]
fn a_request_is_released_before_its_caller_is_told() {
    struct CheckPermit {
        permits: Permits<u32>,
        send: mpsc::Sender<bool>,
    }

    impl Wake for CheckPermit {
        fn wake(self: Arc<Self>) {
            let free = self.permits.take(0, 0).is_ok();
            self.send.send(free).unwrap();
        }
    }

    #[derive(Clone, Copy)]
    enum Case {
        Refused,
        Failed,
        NeverStarted,
        Stopped,
    }

    let cases = [
        Case::Refused,
        Case::Failed,
        Case::NeverStarted,
        Case::Stopped,
    ];
    let results = cases.map(|case| {
        let limits = Limits {
            requests: Allowance {
                requests: 1,
                requests_per_peer: 1,
                ..Limits::default().requests
            },
            ..Limits::default()
        };
        let permits = test_permits(limits);
        let (module, resume, _) = held_module(
            move |engine| {
                if matches!(case, Case::NeverStarted) {
                    wasmtime::bail!("load failed");
                }
                load_ping(engine)
            },
            |_| Ok(()),
        );
        let (send, started) = mpsc::channel();
        // Start no WebAssembly task. It would keep the permit until it ended.
        let mut answer = simple_request(
            &module,
            permits.take(0, 0).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    match case {
                        Case::Refused => Ok(((), limits.requests.bytes_per_peer + 1)),
                        Case::Failed => wasmtime::bail!("call failed"),
                        Case::NeverStarted => unreachable!(),
                        Case::Stopped => {
                            send.send(()).unwrap();
                            std::future::pending().await
                        }
                    }
                })
            }),
        );
        let (send, checked) = mpsc::channel();
        let waker = Waker::from(Arc::new(CheckPermit { permits, send }));
        let pending = answer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending();
        resume.send(()).unwrap();
        if matches!(case, Case::Stopped) {
            started.recv_timeout(WAIT).unwrap();
            module.stop();
        }
        let free = checked.recv_timeout(WAIT);
        (pending, free, answer.now_or_never())
    });
    let expected = [
        RequestError::AnswerDropped,
        RequestError::Interrupted,
        RequestError::Unavailable,
        RequestError::Interrupted,
    ];
    assert_eq!(
        results,
        expected.map(|error| (true, Ok(true), Some(Err(error)))),
        "{results:?}"
    );
}

#[test]
fn a_failed_call_is_reported_before_its_future_is_dropped() {
    let results = [true, false].map(|owns_module| {
        let (module, resume, reports) = held_module(load_ping, |_| Ok(()));
        let module = Arc::new(module);
        let last = owns_module.then(|| module.clone());
        let guard = if owns_module { None } else { Some(PanicOnDrop) };
        let answer = simple_request::<()>(
            &module,
            test_permits(Limits::default()).take(0, 0).unwrap(),
            Box::new(move |_, _| {
                // An async block would drop its values inside the poll,
                // before the host could record the error.
                Box::pin(poll_fn(move |_| {
                    let _ = (&last, &guard);
                    Poll::Ready(Err(wasmtime::Error::msg("call failed")))
                }))
            }),
        );
        if owns_module {
            drop(module);
        }
        resume.send(()).unwrap();
        (reports.recv_timeout(WAIT), answer.now_or_never())
    });
    let expected = (
        Ok(Ended::Failed("call failed".into())),
        Some(Err(RequestError::Interrupted)),
    );
    assert_eq!(results, [expected.clone(), expected], "{results:?}");
}

#[test]
fn a_refused_answer_that_panics_is_still_reported() {
    let (module, resume, reports) = held_module(load_ping, |_| Ok(()));
    let limits = Limits::default();
    let mut answer = simple_request(
        &module,
        test_permits(limits).take(0, 0).unwrap(),
        Box::new(move |_, _| {
            Box::pin(async move { Ok((PanicOnDrop, limits.requests.bytes_per_peer + 1)) })
        }),
    );
    let stop = stop_on_wake(module, &mut answer);
    resume.send(()).unwrap();
    let report = reports.recv_timeout(WAIT);
    let result = answer.now_or_never().map(Result::err);
    let stopped = stop.0.lock().unwrap().is_none();
    assert_eq!(
        (report, result, stopped),
        (
            Ok(Ended::Failed("A host function panicked.".into())),
            Some(Some(RequestError::AnswerDropped)),
            true,
        )
    );
}

#[test]
fn a_faulty_error_is_still_reported() {
    #[derive(Debug)]
    enum FaultyError {
        Display,
        Drop,
    }

    impl std::fmt::Display for FaultyError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            assert!(!matches!(self, Self::Display), "display failed");
            f.write_str("load failed")
        }
    }

    impl std::error::Error for FaultyError {}

    impl Drop for FaultyError {
        fn drop(&mut self) {
            assert!(!matches!(self, Self::Drop), "drop failed");
        }
    }

    let (module, resume, reports) = held_module(load_ping, |_| Ok(()));
    let mut answer = simple_request::<()>(
        &module,
        test_permits(Limits::default()).take(0, 0).unwrap(),
        Box::new(|_, _| Box::pin(async { Err(wasmtime::Error::new(FaultyError::Display)) })),
    );
    let stop = stop_on_wake(module, &mut answer);
    resume.send(()).unwrap();
    let call = (reports.recv_timeout(WAIT), answer.now_or_never());
    let stopped = stop.0.lock().unwrap().is_none();
    let loads = [FaultyError::Display, FaultyError::Drop].map(|error| {
        let (module, resume, reports) =
            held_module(move |_| Err(wasmtime::Error::new(error)), |_| Ok(()));
        let answer = ping(&module);
        resume.send(()).unwrap();
        (reports.recv_timeout(WAIT), answer.now_or_never())
    });
    let panic = Ok(Ended::Failed("A host function panicked.".into()));
    let unavailable = Some(Err(RequestError::Unavailable));
    assert_eq!(
        (call, stopped, loads),
        (
            (panic.clone(), Some(Err(RequestError::Interrupted))),
            true,
            [
                (panic, unavailable),
                (Ok(Ended::Failed("load failed".into())), unavailable),
            ]
        )
    );
}

#[test]
fn a_failed_call_ends_the_run_at_once() {
    let (module, resume, reports) = held_module(load_ping, |_| Ok(()));
    let permits = test_permits(Limits::default());
    let (started, waiting) = mpsc::channel();
    let first_started = started.clone();
    let (fail, ready) = futures_channel::oneshot::channel();
    let (wake, woken) = futures_channel::oneshot::channel();
    let first = simple_request::<()>(
        &module,
        permits.take(0, 0).unwrap(),
        Box::new(move |_, _| {
            Box::pin(async move {
                first_started.send(()).unwrap();
                ready.await.unwrap();
                wake.send(()).unwrap();
                wasmtime::bail!("call failed")
            })
        }),
    );
    let second = simple_request(
        &module,
        permits.take(0, 0).unwrap(),
        Box::new(move |_, _| {
            Box::pin(async move {
                started.send(()).unwrap();
                woken.await.unwrap();
                Ok(((), 0))
            })
        }),
    );
    resume.send(()).unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    fail.send(()).unwrap();
    let report = reports.recv_timeout(WAIT);
    let interrupted = Some(Err(RequestError::Interrupted));
    assert_eq!(
        (report, first.now_or_never(), second.now_or_never()),
        (
            Ok(Ended::Failed("call failed".into())),
            interrupted,
            interrupted
        )
    );
}

#[test]
fn a_panic_in_any_cleanup_step_is_still_reported() {
    fn link_with_guard(linker: &mut Linker<State>) -> wasmtime::Result<()> {
        let guard = PanicOnDrop;
        linker.root().func_wrap("record", move |_, ()| {
            let _ = &guard;
            Ok(())
        })
    }

    let guard = PanicOnDrop;
    let (loading, resume, reports) = held_module(
        |_| wasmtime::bail!("load failed"),
        move |_| {
            let _guard = guard;
            Ok(())
        },
    );
    let answer = ping(&loading);
    resume.send(()).unwrap();
    let link = (reports.recv_timeout(WAIT), answer.now_or_never());

    let (linking, resume, reports) = held_module(
        |engine| {
            let text = r#"(component (import "record" (func)) (import "missing" (func)))"#;
            Component::from_binary(engine, &wat::parse_str(text).unwrap())
        },
        link_with_guard,
    );
    let answer = ping(&linking);
    resume.send(()).unwrap();
    let linker = (reports.recv_timeout(WAIT), answer.now_or_never());

    let (running, reports) = module(IMPORT, link_with_guard);
    let (send, started) = mpsc::channel();
    let answer = simple_request::<()>(
        &running,
        test_permits(Limits::default()).take(0, 0).unwrap(),
        Box::new(move |_, _| {
            Box::pin(async move {
                send.send(()).unwrap();
                std::future::pending().await
            })
        }),
    );
    started.recv_timeout(WAIT).unwrap();
    running.stop();
    let store = (reports.recv_timeout(WAIT), answer.now_or_never());

    let unavailable = Some(Err(RequestError::Unavailable));
    assert_eq!(
        link,
        (Ok(Ended::Failed("load failed".into())), unavailable),
        "{link:?}, {linker:?}, {store:?}"
    );
    assert!(
        matches!(&linker.0, Ok(Ended::Failed(text)) if text.contains("`missing`")),
        "{link:?}, {linker:?}, {store:?}"
    );
    assert_eq!(linker.1, unavailable, "{link:?}, {linker:?}, {store:?}");
    assert_eq!(
        store,
        (Ok(Ended::Stopped), Some(Err(RequestError::Interrupted))),
        "{link:?}, {linker:?}, {store:?}"
    );
}

#[test]
fn a_refused_call_that_panics_leaves_the_receiver_running() {
    let (resume, loading) = mpsc::channel();
    let (module, reports) = start_module(
        &engine().unwrap(),
        Limits {
            unfinished: 1,
            ..Limits::default()
        },
        move |engine| {
            loading.recv_timeout(WAIT).unwrap();
            load_ping(engine)
        },
        |_| Ok(()),
    );
    let first = ping(&module);
    let permits = test_permits(Limits {
        requests: Allowance {
            requests: 1,
            ..Limits::default().requests
        },
        ..Limits::default()
    });
    let permit = permits.take(0, 0).unwrap();
    let guard = PanicOnDrop;
    let call: support::PlainCall<()> = Box::new(move |_, _| {
        let _guard = guard;
        Box::pin(async { Ok(((), 0)) })
    });
    let second = catch_unwind(AssertUnwindSafe(|| simple_request(&module, permit, call)))
        .map(FutureExt::now_or_never);

    resume.send(()).unwrap();
    let first = wait(first);
    module.stop();
    let report = reports.recv_timeout(WAIT);
    let permit_back = permits.take(0, 0).is_ok();
    assert!(
        second.is_err() && first == Ok(42) && report == Ok(Ended::Stopped) && permit_back,
        "{second:?}, {first:?}, {report:?}, {permit_back:?}"
    );
}

#[test]
fn a_cleanup_panic_after_caller_table_refusal_ends_the_module() {
    let limits = Limits {
        callers: 0,
        ..Limits::default()
    };
    let (module, reports) = start_module(&engine().unwrap(), limits, load_ping, |_| Ok(()));
    let guard = PanicOnDrop;
    let answer = simple_request(
        &module,
        test_permits(limits).take(0, 0).unwrap(),
        Box::new(move |_, _| {
            let _guard = guard;
            Box::pin(async { Ok(((), 0)) })
        }),
    );
    assert_eq!(wait(answer), Err(RequestError::Busy));
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok(Ended::Failed("A host function panicked.".into()))
    );
}

#[test]
fn a_late_request_that_panics_when_dropped_is_unavailable() {
    let (module, reports) = start_module(
        &engine().unwrap(),
        Limits::default(),
        |_| wasmtime::bail!("load failed"),
        |_| Ok(()),
    );
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok(Ended::Failed("load failed".into()))
    );
    let permits = test_permits(Limits {
        requests: Allowance {
            requests: 1,
            ..Limits::default().requests
        },
        ..Limits::default()
    });
    let guard = PanicOnDrop;
    let answer = simple_request(
        &module,
        permits.take(0, 0).unwrap(),
        Box::new(move |_, _| {
            let _guard = guard;
            Box::pin(async { Ok(((), 0)) })
        }),
    );
    assert_eq!(answer.now_or_never(), Some(Err(RequestError::Unavailable)));
    assert!(permits.take(0, 0).is_ok());
}

#[derive(Clone, Copy)]
enum Cleanup {
    Queued,
    Started,
    Unpolled,
}

#[derive(Debug, PartialEq)]
struct AfterCleanup {
    report: Result<Ended, RecvTimeoutError>,
    answers: Vec<Option<Result<(), RequestError>>>,
    permits_free: bool,
}

fn cleanup(case: Cleanup) -> AfterCleanup {
    let (count, fault) = match case {
        Cleanup::Queued => (3, 0),
        Cleanup::Started => (3, 1),
        Cleanup::Unpolled => (4, 2),
    };
    let limits = Limits {
        requests: Allowance {
            requests_per_peer: count,
            ..Limits::default().requests
        },
        ..Limits::default()
    };
    let permits = test_permits(limits);
    let (resume, loading) = mpsc::channel();
    let (module, reports) = start_module(
        &engine().unwrap(),
        limits,
        move |engine| {
            loading.recv_timeout(WAIT).unwrap();
            if matches!(case, Cleanup::Queued) {
                wasmtime::bail!("load failed");
            }
            Component::from_binary(engine, &wat::parse_str(PING).unwrap())
        },
        |_| Ok(()),
    );
    let (send, started) = mpsc::channel();
    let mut answers = Vec::new();
    for index in 0..count {
        let send = send.clone();
        let guard = if index == fault {
            Some(PanicOnDrop)
        } else {
            None
        };
        answers.push(simple_request::<()>(
            &module,
            permits.take(0, 0).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    let _guard = guard;
                    if matches!(case, Cleanup::Unpolled) && index == 0 {
                        wasmtime::bail!("call failed");
                    }
                    send.send(()).unwrap();
                    std::future::pending().await
                })
            }),
        ));
    }
    resume.send(()).unwrap();
    if matches!(case, Cleanup::Started) {
        for _ in 0..count {
            started.recv_timeout(WAIT).unwrap();
        }
        module.stop();
    }
    let report = reports.recv_timeout(WAIT);
    let answers = answers.into_iter().map(FutureExt::now_or_never).collect();
    let permits_free = (0..count)
        .map(|_| permits.take(0, 0))
        .collect::<Result<Vec<_>, _>>()
        .is_ok();
    AfterCleanup {
        report,
        answers,
        permits_free,
    }
}

#[test]
fn a_panic_during_cleanup_is_still_reported() {
    assert_eq!(
        cleanup(Cleanup::Queued),
        AfterCleanup {
            report: Ok(Ended::Failed("load failed".into())),
            answers: vec![Some(Err(RequestError::Unavailable)); 3],
            permits_free: true,
        }
    );
}

#[test]
fn a_waker_that_panics_leaves_the_others_their_results() {
    let (module, resume, reports) = held_module(load_ping, |_| Ok(()));
    let permits = test_permits(Limits::default());
    let (send, started) = mpsc::channel();
    let mut answers = [(); 3].map(|()| {
        let send = send.clone();
        simple_request::<()>(
            &module,
            permits.take(0, 0).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    send.send(()).unwrap();
                    std::future::pending().await
                })
            }),
        )
    });
    let waker = Waker::from(Arc::new(PanicOnWake));
    let mut cx = Context::from_waker(&waker);
    assert!(answers[1].as_mut().poll(&mut cx).is_pending());
    resume.send(()).unwrap();
    for _ in &answers {
        started.recv_timeout(WAIT).unwrap();
    }
    module.stop();
    let report = reports.recv_timeout(WAIT);
    let answers = answers.map(FutureExt::now_or_never);
    assert_eq!(
        (report, answers),
        (
            Ok(Ended::Stopped),
            [Some(Err(RequestError::Interrupted)); 3]
        )
    );
}

#[test]
fn a_panic_in_one_request_still_frees_the_others() {
    let results = [Cleanup::Started, Cleanup::Unpolled].map(cleanup);
    let interrupted = Some(Err(RequestError::Interrupted));
    let unavailable = Some(Err(RequestError::Unavailable));
    assert_eq!(
        results,
        [
            AfterCleanup {
                report: Ok(Ended::Stopped),
                answers: vec![interrupted; 3],
                permits_free: true,
            },
            AfterCleanup {
                report: Ok(Ended::Failed("call failed".into())),
                answers: vec![interrupted, unavailable, unavailable, unavailable],
                permits_free: true,
            },
        ],
        "{results:?}"
    );
}

#[test]
fn a_stop_before_a_host_panic_is_stopped() {
    let (send, entered) = mpsc::channel();
    let (resume, pause) = mpsc::channel();
    let (module, reports) = module(IMPORT, move |linker| {
        let pause = Mutex::new(pause);
        linker
            .root()
            .func_wrap("record", move |_, ()| -> wasmtime::Result<()> {
                send.send(()).unwrap();
                pause.lock().unwrap().recv_timeout(WAIT).unwrap();
                panic!("test host failure")
            })
    });
    let answer = ping(&module);
    entered.recv_timeout(WAIT).unwrap();
    module.stop();
    resume.send(()).unwrap();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
    assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
}

#[test]
fn a_panicking_call_is_reported_even_if_its_caller_stops_the_module() {
    enum Fault {
        Call,
        Poll,
        Drop,
    }
    let results = [Fault::Call, Fault::Poll, Fault::Drop].map(|fault| {
        let (module, resume, reports) = held_module(load_ping, |_| Ok(()));
        let mut answer = simple_request(
            &module,
            test_permits(Limits::default()).take(0, 0).unwrap(),
            Box::new(move |_, _| match fault {
                Fault::Call => panic!("call failed"),
                Fault::Poll => Box::pin(async { panic!("poll failed") }),
                Fault::Drop => {
                    let guard = PanicOnDrop;
                    Box::pin(poll_fn(move |_| {
                        let _ = &guard;
                        Poll::Ready(Ok((42, 4)))
                    }))
                }
            }),
        );
        let stop = stop_on_wake(module, &mut answer);
        resume.send(()).unwrap();
        let report = reports.recv_timeout(WAIT);
        let stopped = stop.0.lock().unwrap().is_none();
        (report, answer.now_or_never(), stopped)
    });
    let interrupted = Err(RequestError::Interrupted);
    for ((report, answer, stopped), expected) in
        results.iter().zip([interrupted, interrupted, Ok(42)])
    {
        assert_eq!(
            *report,
            Ok(Ended::Failed("A host function panicked.".into())),
            "{results:?}"
        );
        assert_eq!(*answer, Some(expected), "{results:?}");
        assert!(stopped, "{results:?}");
    }
}

#[test]
fn a_bad_file_fails_and_releases_waiting_calls() {
    for bytes in [vec![1, 2, 3], wat::parse_str(IMPORT).unwrap()] {
        let (module, resume, reports) = held_module(
            move |engine| Component::from_binary(engine, &bytes),
            |_| Ok(()),
        );
        let answer = ping(&module);
        resume.send(()).unwrap();
        assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
        assert_eq!(wait(answer), Err(RequestError::Unavailable));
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

fn trap_message(text: &str) -> String {
    let (module, reports) = module(text, |_| Ok(()));
    let answer = ping(&module);
    let Ended::Failed(message) = reports.recv_timeout(WAIT).unwrap() else {
        panic!()
    };
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
    message
}

#[test]
fn error_text_is_short_and_plain() {
    let marks = [
        '\u{2028}', '\u{2029}', '\u{061c}', '\u{200e}', '\u{200f}', '\u{202a}', '\u{202b}',
        '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ];
    let escaped: String = marks.into_iter().flat_map(char::escape_unicode).collect();
    let name = format!("trap\\0a\\1b{escaped}{}", "x".repeat(5 * 1024));
    let text = PING.replace("i32.const 42", "unreachable").replace(
        "(func (export \"ping\") (result i32)",
        &format!("(func (@name \"{name}\") (export \"ping\") (result i32)"),
    );
    let message = trap_message(&text);
    assert!(!message.is_empty() && message.len() <= 1024);
    assert!(!message.contains(char::is_control));
    assert!(!message.contains(marks));
}

#[test]
fn error_text_keeps_the_cause() {
    let mut frames = String::from("(func $trap (result i32) unreachable)");
    let mut last = String::from("trap");
    for i in 0..20 {
        let name = format!("frame{i:02}{}", "x".repeat(53));
        frames.push_str(&format!("(func ${name} (result i32) call ${last})"));
        last = name;
    }
    let text = PING
        .replace("(core module $m", &format!("(core module $m {frames}"))
        .replace("i32.const 42", &format!("call ${last}"));
    let message = trap_message(&text);
    assert!(message.starts_with(&wasmtime::Trap::UnreachableCodeReached.to_string()));
    assert!(message.len() <= 1024);

    let (_module, reports) = start_module(
        &engine().unwrap(),
        Limits::default(),
        |_| Err(wasmtime::Error::msg("load failed")),
        |_| Ok(()),
    );
    assert_eq!(
        reports.recv_timeout(WAIT).unwrap(),
        Ended::Failed("load failed".into())
    );
}

#[test]
fn stopping_a_module_while_it_loads() {
    let text = IMPORT.replacen(
        "(func (export \"ping\")",
        "(start $record) (func (export \"ping\")",
        1,
    );
    for bytes in [wat::parse_str(text).unwrap(), vec![1, 2, 3]] {
        let (record, calls) = mpsc::channel();
        let (module, resume, reports) = held_module(
            move |engine| Component::from_binary(engine, &bytes),
            move |linker| {
                linker.root().func_wrap("record", move |_, ()| {
                    record.send(()).unwrap();
                    Ok(())
                })
            },
        );
        let answer = ping(&module);
        module.stop();
        resume.send(()).unwrap();
        assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
        assert_eq!(
            reports.recv_timeout(WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
        assert_eq!(wait(answer), Err(RequestError::Unavailable));
        assert_eq!(
            calls.recv_timeout(WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
    }
}

fn timed(
    engine: &TimedEngine,
    ticks: u64,
    text: &str,
    link: impl FnOnce(&mut Linker<State>) -> wasmtime::Result<()> + Send + 'static,
) -> (Module, mpsc::Receiver<Ended>) {
    let bytes = wat::parse_str(text).unwrap();
    start_module(
        engine,
        Limits {
            ticks,
            ..Limits::default()
        },
        move |engine| Component::from_binary(engine, &bytes),
        link,
    )
}

#[test]
fn an_endless_loop_is_stopped() {
    let engine = engine().unwrap();
    let spin = PING.replace("i32.const 42", "(loop br 0) unreachable");
    let (bad, reports) = timed(&engine, 2, &spin, |_| Ok(()));
    let (good, _) = timed(&engine, 50, PING, |_| Ok(()));
    let answer = ping(&bad);
    assert_eq!(reports.recv_timeout(LOOP_WAIT).unwrap(), Ended::Overran);
    assert!(wait(answer).is_err());
    assert_eq!(wait(ping(&good)), Ok(42));
    good.stop();
}

#[test]
fn endless_start_code_is_stopped() {
    let text = "(component (core module $m (func $f (loop br 0)) (start $f))
        (core instance (instantiate $m)))";
    let (_module, reports) = timed(&engine().unwrap(), 2, text, |_| Ok(()));
    assert_eq!(reports.recv_timeout(LOOP_WAIT).unwrap(), Ended::Overran);
}

#[test]
fn waiting_is_not_counted() {
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    wait_through(&engine, 2, |_| {
        for _ in 0..20 {
            tick();
        }
    });
}

#[test]
#[ignore = "uses the real five-second limit and runs separately in CI"]
fn the_default_limit_counts_computing_but_not_waiting() {
    let engine = engine().unwrap();
    let ticks = Limits::default().ticks;
    wait_through(&engine, ticks, |waiting| {
        let (send, started) = mpsc::channel();
        let (busy, reports) = timed(&engine, ticks, support::LOOP, move |linker| {
            linker.root().func_wrap("started", move |_, ()| {
                send.send(Instant::now()).unwrap();
                Ok(())
            })
        });
        let deadline = Instant::now() + Duration::from_secs(60);
        let remaining = || deadline.saturating_duration_since(Instant::now());
        let answer = ping(&busy);
        let start = started.recv_timeout(remaining()).unwrap();
        assert_eq!(reports.recv_timeout(remaining()), Ok(Ended::Overran));
        assert!(start.elapsed() >= Duration::from_millis(4800));
        assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
        assert_eq!(
            waiting.recv_timeout(Duration::from_secs(1)),
            Err(RecvTimeoutError::Timeout)
        );
    });
}

fn wait_through(engine: &TimedEngine, ticks: u64, hold: impl FnOnce(&mpsc::Receiver<Ended>)) {
    let (send, waiting) = mpsc::channel();
    let (module, reports) = timed(engine, ticks, support::ASYNC, move |linker| {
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
        .unwrap_or_else(|error| panic!("{error:?}, {:?}", reports.recv_timeout(Duration::ZERO)));
    hold(&reports);
    resume
        .send(())
        .unwrap_or_else(|_| panic!("{:?}", reports.recv_timeout(Duration::ZERO)));
    assert_eq!(wait(answer), Ok(42));
    module.stop();
}

#[test]
fn a_long_request_in_short_steps_is_answered() {
    let text = support::ASYNC
        .replace(
            "(core func $new",
            r#"(import "tick" (func $tick))
            (core func $tick (canon lower (func $tick))) (core func $new"#,
        )
        .replace(
            r#"(import "" "new""#,
            r#"(import "" "tick" (func $tick))
            (import "" "new""#,
        )
        .replace(
            r#"(export "new""#,
            r#"(export "tick" (func $tick)) (export "new""#,
        )
        .replace(
            r#"(func (export "ping") (result i32) (local $task i32)"#,
            r#"(global $steps (mut i32) (i32.const 0))
            (func $step (export "ping") (result i32) (local $task i32) (local $n i32)
                (if (i32.eq (global.get $steps) (i32.const 3)) (then (return (call $done))))
                (global.set $steps (i32.add (global.get $steps) (i32.const 1)))
                (loop $next
                    call $tick
                    (local.set $n (i32.add (local.get $n) (i32.const 1)))
                    (br_if $next (i32.lt_u (local.get $n) (i32.const 10))))"#,
        )
        .replace(
            "call $done))\n    (core instance",
            "call $step))\n    (core instance",
        );
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let ticks = Arc::new(AtomicU32::new(0));
    let count = ticks.clone();
    let (module, reports) = timed(&engine, 20, &text, move |linker| {
        linker.root().func_wrap("tick", move |_, ()| {
            count.fetch_add(1, Ordering::Relaxed);
            tick();
            Ok(())
        })?;
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            // Yield three times so the call stays pending until the module
            // thread polls again and resets the tick count.
            let mut pending = 3;
            Box::pin(poll_fn(move |cx| {
                if pending == 0 {
                    return Poll::Ready(Ok(()));
                }
                pending -= 1;
                cx.waker().wake_by_ref();
                Poll::Pending
            }))
        })
    });
    assert_eq!(
        wait(ping(&module)),
        Ok(42),
        "{:?}",
        reports.recv_timeout(Duration::ZERO)
    );
    assert_eq!(ticks.load(Ordering::Relaxed), 30);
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
    let permits = test_permits(Limits {
        requests: Allowance {
            requests: 300,
            requests_per_peer: 300,
            ..Limits::default().requests
        },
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
    assert_eq!(reports.recv_timeout(LOOP_WAIT).unwrap(), Ended::Overran);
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
    assert_eq!(reports.recv_timeout(LOOP_WAIT).unwrap(), Ended::Stopped);
    assert!(wait(answer).is_err());
}

#[test]
fn a_call_that_blocks_inside_a_poll_is_reported() {
    let (module, reports) = module(IMPORT, |linker| {
        linker.root().func_wrap("record", |_, ()| {
            futures_executor::block_on(std::future::pending::<()>());
            Ok(())
        })
    });
    let answer = ping(&module);
    assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
}
