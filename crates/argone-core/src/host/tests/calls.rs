//! Test calls between modules, cancellation and request allowances.

use super::answers_first;
use super::loop_wait::LOOP_WAIT;
use super::support::{
    ASYNC, PING, WAIT, module, peer, ping, ping_with, start_module, test_permits, wait,
};
use super::support::{CALLERS, simple_request, swap_call};
use crate::host::table::Origin;
use crate::host::{Allowance, Ended, Limits, Module, Permits, RequestError, engine};
use crate::host::{Answer, Call, Permit, State, start};
use argone_abi::MESSAGE_BYTES;
use argone_policy::chain::Chain;
use argone_policy::module::{Identity, Owner};
use futures_channel::oneshot;
use std::future::pending;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::{Duration, Instant};
use wasmtime::component::{Accessor, Component, Instance, Resource};

#[test]
fn request_errors_say_what_happened() {
    for (error, message) in [
        (
            RequestError::Busy,
            "the request could not start because there was no room",
        ),
        (RequestError::TooLarge, "the request was too large to start"),
        (
            RequestError::NotAllowed,
            "a module behind the request lacks a declaration or a grant",
        ),
        (
            RequestError::Unavailable,
            "the receiver was unavailable and never started the request",
        ),
        (
            RequestError::Interrupted,
            "the receiver stopped after starting the request and may have made changes",
        ),
        (
            RequestError::AnswerDropped,
            "the receiver answered, but the answer did not fit",
        ),
    ] {
        assert_eq!(error.to_string(), message);
    }

    fn propagate(result: Result<(), RequestError>) -> wasmtime::Result<()> {
        result?;
        Ok(())
    }

    let error = propagate(Err(RequestError::Interrupted)).unwrap_err();
    assert_eq!(
        error.downcast_ref::<RequestError>(),
        Some(&RequestError::Interrupted)
    );
}

enum Exit {
    Cancel,
    Trap,
    Stop,
}

fn receiver_survives(exit: Exit) {
    let (receiver, _) = module(PING, |_| Ok(()));
    let receiver = Arc::new(receiver);
    let target = receiver.clone();
    let (started, entered) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    let text = match exit {
        Exit::Cancel => ASYNC.replace(
            "(global.set $set (call $new))",
            "(drop (call $cancel (local.get $task)))
             (call $drop-task (local.get $task))
             (return (call $done))",
        ),
        Exit::Trap => ASYNC.replace("(global.set $set (call $new))", "unreachable"),
        Exit::Stop => ASYNC.to_owned(),
    };
    let (caller, reports) = module(&text, move |linker| {
        let permits = test_permits(Limits::default());
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            let started = started.clone();
            let finished = finished.clone();
            let answer = simple_request(
                &target,
                permits.take(peer(0), 0).unwrap(),
                Box::new(move |cx, instance| {
                    Box::pin(async move {
                        let (resume, pause) = oneshot::channel();
                        started.send(resume).unwrap();
                        pause.await.unwrap();
                        let ping =
                            cx.with(|ctx| instance.get_typed_func::<(), (u32,)>(ctx, "ping"))?;
                        let (value,) = ping.call_concurrent(cx, ()).await?;
                        finished.send(value).unwrap();
                        Ok((value, 4))
                    })
                }),
            );
            Box::pin(async move {
                assert_eq!(answer.await, Ok(42));
                Ok(())
            })
        })
    });
    let answer = ping(&caller);
    let resume = entered
        .recv_timeout(WAIT)
        .unwrap_or_else(|error| panic!("{error:?}, {:?}", reports.recv_timeout(Duration::ZERO)));
    match exit {
        Exit::Cancel => {
            assert_eq!(wait(answer), Ok(42));
            assert_eq!(wait(ping(&receiver)), Ok(42));
            caller.stop();
        }
        Exit::Trap => {
            assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
            assert_eq!(wait(answer), Err(RequestError::Interrupted));
        }
        Exit::Stop => {
            caller.stop();
            assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
            assert_eq!(wait(answer), Err(RequestError::Interrupted));
        }
    }
    resume.send(()).unwrap();
    assert_eq!(done.recv_timeout(WAIT).unwrap(), 42);
    assert_eq!(wait(ping(&receiver)), Ok(42));
}

#[test]
fn receiver_lives_when_the_caller_cancels() {
    receiver_survives(Exit::Cancel);
}

#[test]
fn receiver_lives_when_the_caller_traps() {
    receiver_survives(Exit::Trap);
}

#[test]
fn receiver_lives_when_the_caller_is_stopped() {
    receiver_survives(Exit::Stop);
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Waiting,
    Computing,
    Sync,
}

fn call_back(mode: Mode) {
    let caller = Arc::new(OnceLock::<Weak<Module>>::new());
    let target = caller.clone();
    let busy = Arc::new(AtomicBool::new(mode == Mode::Computing));
    let release = busy.clone();
    let (started, computing) = mpsc::channel();
    let computing = Mutex::new(computing);
    let (send, returned) = mpsc::channel();
    let (receiver, _) = module(ASYNC, move |linker| {
        let permits = test_permits(Limits::default());
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            let a = target.get().unwrap().upgrade().unwrap();
            if mode == Mode::Computing {
                computing.lock().unwrap().recv_timeout(WAIT).unwrap();
            }
            let (scheduled, pending_call) = oneshot::channel();
            let send = send.clone();
            let answer = simple_request(
                &a,
                permits.take(peer(0), 0).unwrap(),
                Box::new(move |cx, instance| {
                    Box::pin(async move {
                        let pong =
                            cx.with(|ctx| instance.get_typed_func::<(), (u32,)>(ctx, "pong"))?;
                        let call = cx.with(|ctx| pong.start_call_concurrent(ctx, ()))?;
                        let _ = scheduled.send(());
                        let (original_returned,) = pong.finish_call_concurrent(cx, call).await?;
                        send.send(original_returned).unwrap();
                        Ok(((), 0))
                    })
                }),
            );
            release.store(false, Ordering::Release);
            Box::pin(async move {
                if mode == Mode::Sync {
                    pending_call.await.unwrap();
                } else {
                    answer.await.unwrap();
                }
                Ok(())
            })
        })
    });
    let text = callback_component(mode);
    let (a, reports) = module(&text, move |linker| {
        if mode == Mode::Computing {
            let entered = OnceLock::new();
            linker.root().func_wrap("busy", move |_, ()| {
                entered.get_or_init(|| started.send(()).unwrap());
                Ok((busy.load(Ordering::Acquire),))
            })?;
        }
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            let answer = ping(&receiver);
            Box::pin(async move {
                assert_eq!(answer.await, Ok(42));
                Ok(())
            })
        })
    });
    let a = Arc::new(a);
    caller.set(Arc::downgrade(&a)).unwrap();
    let answer = wait(ping(&a));
    assert_eq!(answer, Ok(42), "{:?}", reports.recv_timeout(Duration::ZERO));
    assert_eq!(
        returned.recv_timeout(WAIT).unwrap(),
        u32::from(mode == Mode::Sync)
    );
}

fn callback_component(mode: Mode) -> String {
    match mode {
        Mode::Sync => ASYNC
            .replace(
                "(canon lower (func $record) async)",
                "(canon lower (func $record))",
            )
            .replace("(func $record (result i32))", "(func $record)")
            .replace(
                "(local.set $task (i32.shr_u (call $record) (i32.const 4)))",
                "call $record",
            ),
        Mode::Waiting => ASYNC.to_owned(),
        Mode::Computing => ASYNC
            .replace(
                "(core func $new",
                "(import \"busy\" (func $busy (result bool)))
                (core func $busy (canon lower (func $busy))) (core func $new",
            )
            .replace(
                "(import \"\" \"new\"",
                "(import \"\" \"busy\" (func $busy (result i32))) (import \"\" \"new\"",
            )
            .replace(
                "(export \"new\"",
                "(export \"busy\" (func $busy)) (export \"new\"",
            )
            .replace(
                "(global.set $set (call $new))",
                "(loop $spin (br_if $spin (call $busy)))
                (global.set $set (call $new))",
            ),
    }
}

#[test]
fn a_waiting_module_answers_a_call_back() {
    call_back(Mode::Waiting);
}

#[test]
fn a_computing_module_answers_when_it_is_done() {
    call_back(Mode::Computing);
}

#[test]
fn a_call_back_waits_behind_a_sync_import() {
    call_back(Mode::Sync);
}

#[test]
fn canceled_requests_count_until_they_finish() {
    let permits = test_permits(Limits::default());
    let (silent, _) = module(PING, |_| Ok(()));
    for _ in 0..64 {
        drop(simple_request::<()>(
            &silent,
            permits.take(peer(0), 0).unwrap(),
            Box::new(|_, _| Box::pin(pending())),
        ));
    }
    assert_eq!(permits.take(peer(0), 0).err(), Some(RequestError::Busy));
    silent.stop();
}

#[test]
fn a_silent_receiver_blocks_only_itself() {
    let permits = test_permits(Limits {
        requests: Allowance {
            requests_per_peer: 1,
            ..Limits::default().requests
        },
        ..Limits::default()
    });
    let (silent, _) = module(PING, |_| Ok(()));
    let (other, _) = module(PING, |_| Ok(()));
    let blocked = simple_request::<()>(
        &silent,
        permits.take(peer(0), 0).unwrap(),
        Box::new(|_, _| Box::pin(pending())),
    );
    assert_eq!(permits.take(peer(0), 0).err(), Some(RequestError::Busy));
    assert_eq!(
        wait(ping_with(&other, permits.take(peer(1), 0).unwrap())),
        Ok(42)
    );
    silent.stop();
    assert!(wait(blocked).is_err());
    other.stop();
}

#[test]
fn all_receivers_share_one_total() {
    let permits = test_permits(Limits::default());
    let held: Vec<_> = (0..256)
        .map(|n| permits.take(peer(n / 64), 0).unwrap())
        .collect();
    assert_eq!(permits.take(peer(4), 0).err(), Some(RequestError::Busy));
    drop(held);
    assert!(permits.take(peer(4), 0).is_ok());
}

#[test]
fn a_full_receiver_is_busy_and_still_answers() {
    let (receiver, _) = module(PING, |_| Ok(()));
    let mut waiting = Vec::new();
    for _ in 0..8 {
        let account = test_permits(Limits::default());
        for _ in 0..64 {
            let (release, pause) = oneshot::channel();
            let answer = simple_request(
                &receiver,
                account.take(peer(0), 0).unwrap(),
                Box::new(move |_, _| {
                    Box::pin(async move {
                        let _ = pause.await;
                        Ok(((), 0))
                    })
                }),
            );
            waiting.push((release, answer));
        }
    }
    let ninth = test_permits(Limits {
        requests: Allowance {
            requests_per_peer: 1,
            ..Limits::default().requests
        },
        ..Limits::default()
    });
    let request = || ping_with(&receiver, ninth.take(peer(0), 0).unwrap());
    assert_eq!(wait(request()), Err(RequestError::Busy));
    let (release, answer) = waiting.pop().unwrap();
    release.send(()).unwrap();
    assert_eq!(wait(answer), Ok(()));
    assert_eq!(wait(request()), Ok(42));
}

fn answers_then_waits(
    limits: Limits,
    started: mpsc::Sender<oneshot::Sender<()>>,
) -> (Module, mpsc::Receiver<Ended>) {
    let text = answers_first::component();
    let bytes = wat::parse_str(text).unwrap();
    start_module(
        &engine().unwrap(),
        limits,
        move |engine| Component::from_binary(engine, &bytes),
        move |linker| {
            linker.root().func_wrap_concurrent("record", move |_, ()| {
                let (resume, paused) = oneshot::channel();
                started.send(resume).unwrap();
                Box::pin(async move {
                    let _ = paused.await;
                    Ok(())
                })
            })
        },
    )
}

fn resume_and_wait(resume: oneshot::Sender<()>, account: &Permits) {
    resume.send(()).unwrap();
    let start = Instant::now();
    while let Err(error) = account.take(peer(0), 0) {
        assert_eq!(error, RequestError::Busy);
        assert!(start.elapsed() < LOOP_WAIT, "the permit was not released");
        std::thread::park_timeout(Duration::from_millis(1));
    }
}

#[test]
fn work_started_by_the_call_itself_counts() {
    let limits = Limits {
        requests: Allowance {
            requests_per_peer: 1,
            ..Limits::default().requests
        },
        ..Limits::default()
    };
    let (started, waiting) = mpsc::channel();
    let (receiver, _) = answers_then_waits(limits, started);
    let account = test_permits(limits);
    let answer = simple_request(
        &receiver,
        account.take(peer(0), 0).unwrap(),
        Box::new(|cx, instance| {
            let ping = cx
                .with(|ctx| instance.get_typed_func::<(), (u32,)>(ctx, "ping"))
                .unwrap();
            let call = cx.with(|ctx| ping.start_call_concurrent(ctx, ()));
            Box::pin(async move {
                let (value,) = ping.finish_call_concurrent(cx, call?).await?;
                Ok((value, 4))
            })
        }),
    );
    let resume = waiting.recv_timeout(WAIT).unwrap();
    assert_eq!(wait(answer), Ok(42));
    assert_eq!(account.take(peer(0), 0).err(), Some(RequestError::Busy));
    resume_and_wait(resume, &account);
}

#[test]
fn a_request_counts_until_its_work_ends() {
    enum End {
        Resume,
        Stop,
        Trap,
    }

    for end in [End::Resume, End::Stop, End::Trap] {
        let (started, waiting) = mpsc::channel();
        let limits = Limits {
            unfinished: if matches!(end, End::Trap) { 2 } else { 1 },
            requests: Allowance {
                requests_per_peer: 1,
                ..Limits::default().requests
            },
            ..Limits::default()
        };
        let (receiver, reports) = answers_then_waits(limits, started);
        let account = test_permits(limits);
        let answer = ping_with(&receiver, account.take(peer(0), 0).unwrap());
        let resume = waiting.recv_timeout(WAIT).unwrap();
        assert_eq!(wait(answer), Ok(42));
        assert_eq!(account.take(peer(0), 0).err(), Some(RequestError::Busy));

        let other = test_permits(limits);
        let next = || {
            simple_request(
                &receiver,
                other.take(peer(0), 0).unwrap(),
                Box::new(|cx, instance| {
                    Box::pin(async move {
                        let pong =
                            cx.with(|ctx| instance.get_typed_func::<(), (u32,)>(ctx, "pong"))?;
                        pong.call_concurrent(cx, ()).await?;
                        Ok(((), 0))
                    })
                }),
            )
        };
        if limits.unfinished == 1 {
            assert_eq!(wait(next()), Err(RequestError::Busy));
        }
        match end {
            End::Resume => {
                resume_and_wait(resume, &account);
                let answer = simple_request(
                    &receiver,
                    other.take(peer(0), 0).unwrap(),
                    Box::new(|_, _| Box::pin(async { Ok(((), 0)) })),
                );
                assert_eq!(wait(answer), Ok(()));
            }
            End::Stop => {
                receiver.stop();
                assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
            }
            End::Trap => {
                assert_eq!(wait(next()), Err(RequestError::Interrupted));
                assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
            }
        }
        assert!(account.take(peer(0), 0).is_ok());
    }
}

fn copy_limits() -> Limits {
    Limits {
        requests: Allowance {
            bytes_per_peer: 65_536,
            ..Limits::default().requests
        },
        ..Limits::default()
    }
}

#[test]
fn a_large_answer_is_dropped_and_the_module_lives() {
    let bytes = wat::parse_str(
        r#"(component
        (core module $m
            (memory (export "memory") 3)
            (func (export "answer") (param i32) (result i32)
                (i32.store (i32.const 0) (i32.const 8))
                (i32.store (i32.const 4) (local.get 0))
                i32.const 0))
        (core instance $i (instantiate $m))
        (func (export "answer") (param "size" u32) (result string)
            (canon lift (core func $i "answer") (memory (core memory $i "memory")))))"#,
    )
    .unwrap();
    let (module, reports) = start_module(
        &engine().unwrap(),
        copy_limits(),
        move |engine| Component::from_binary(engine, &bytes),
        |_| Ok(()),
    );
    let account = test_permits(copy_limits());
    let answer = |size| {
        wait(simple_request(
            &module,
            account.take(peer(0), 0).unwrap(),
            Box::new(move |cx, instance| {
                Box::pin(async move {
                    let func =
                        cx.with(|ctx| instance.get_typed_func::<(u32,), (String,)>(ctx, "answer"))?;
                    let (value,) = func.call_concurrent(cx, (size,)).await?;
                    Ok((value.len(), value.len()))
                })
            }),
        ))
    };
    assert_eq!(answer(65_536), Ok(65_536));
    for size in [131_072, 65_537] {
        assert_eq!(answer(size), Err(RequestError::AnswerDropped), "{size}");
        assert_eq!(answer(1), Ok(1));
    }
    assert_eq!(answer(131_073), Err(RequestError::Interrupted));
    assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
}

#[test]
fn a_large_request_is_refused_and_its_sender_lives() {
    for size in [131_072, 65_537, 131_073] {
        let text = format!(
            r#"(component
            (import "send" (func $send (param "text" string)))
            (core module $mem (memory (export "memory") 3))
            (core instance $memory (instantiate $mem))
            (core func $send (canon lower (func $send) (memory (core memory $memory "memory"))))
            (core module $m
                (import "" "send" (func $send (param i32 i32)))
                (func (export "ping") (result i32)
                    (call $send (i32.const 0) (i32.const {size}))
                    i32.const 42))
            (core instance $i (instantiate $m (with "" (instance (export "send" (func $send))))))
            (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#
        );
        let bytes = wat::parse_str(text).unwrap();
        let (sent, requests) = mpsc::channel();
        let (module, reports) = start_module(
            &engine().unwrap(),
            copy_limits(),
            move |engine| Component::from_binary(engine, &bytes),
            move |linker| {
                let account = test_permits(copy_limits());
                linker
                    .root()
                    .func_wrap("send", move |_, (text,): (String,)| {
                        sent.send((text.len(), account.take(peer(0), text.len()).err()))
                            .unwrap();
                        Ok(())
                    })
            },
        );
        let answer = wait(ping(&module));
        if size == 131_073 {
            assert_eq!(answer, Err(RequestError::Interrupted));
            assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
        } else {
            assert_eq!(answer, Ok(42), "{size}");
            assert_eq!(
                requests.recv_timeout(WAIT).unwrap(),
                (size, Some(RequestError::TooLarge))
            );
        }
    }
}

fn small() -> Permits {
    test_permits(Limits {
        requests: Allowance {
            bytes: 12,
            bytes_per_peer: 8,
            ..Limits::default().requests
        },
        ..Limits::default()
    })
}

#[test]
fn the_total_byte_limit_can_be_smaller_than_the_peer_limit() {
    let permits = test_permits(Limits {
        requests: Allowance {
            bytes: 4,
            bytes_per_peer: 8,
            ..Limits::default().requests
        },
        ..Limits::default()
    });
    assert_eq!(permits.take(peer(0), 5).err(), Some(RequestError::TooLarge));
    let _full = permits.take(peer(0), 4).unwrap();
    assert_eq!(permits.take(peer(1), 1).err(), Some(RequestError::Busy));
}

#[test]
fn large_requests_are_limited_by_bytes() {
    let permits = small();
    let mut first = permits.take(peer(0), 4).unwrap();
    let _second = permits.take(peer(0), 4).unwrap();
    assert_eq!(permits.take(peer(0), 4).err(), Some(RequestError::Busy));
    assert_eq!(permits.take(peer(0), 9).err(), Some(RequestError::TooLarge));
    let _other = permits.take(peer(1), 4).unwrap();
    assert_eq!(permits.take(peer(2), 1).err(), Some(RequestError::Busy));
    assert_eq!(first.grow(usize::MAX), Err(RequestError::AnswerDropped));
    drop(first);
    assert!(permits.take(peer(0), 4).is_ok());
}

#[test]
fn a_full_request_still_gets_its_answer() {
    let permits = test_permits(Limits::default());
    let (receiver, _) = module(PING, |_| Ok(()));
    let (send, ran) = mpsc::channel();
    let request = |answer| {
        let send = send.clone();
        simple_request(
            &receiver,
            permits.take(peer(0), MESSAGE_BYTES).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    send.send(()).unwrap();
                    Ok((42, answer))
                })
            }),
        )
    };
    let unread = request(MESSAGE_BYTES);
    ran.recv_timeout(WAIT).unwrap();
    assert_eq!(wait(ping(&receiver)), Ok(42));
    assert_eq!(permits.usage().1, 2 * MESSAGE_BYTES);
    assert_eq!(wait(unread), Ok(42));
    assert_eq!(
        wait(request(MESSAGE_BYTES + 1)),
        Err(RequestError::AnswerDropped)
    );
    assert_eq!(permits.usage().1, 0);
}

#[test]
fn an_answer_over_the_total_is_dropped() {
    let permits = small();
    let mut request = permits.take(peer(0), 6).unwrap();
    assert_eq!(request.grow(7), Err(RequestError::AnswerDropped));
    assert_eq!(permits.usage().1, 6);
    assert_eq!(request.grow(6), Ok(()));
    assert_eq!(permits.usage().1, 12);
}

#[test]
fn both_counts_come_back() {
    let permits = small();
    let _held = permits.take(peer(0), 1).unwrap();
    for (request, answer) in [(3, 7), (7, 3)] {
        let mut permit = permits.take(peer(0), request).unwrap();
        assert_eq!(permit.grow(answer), Ok(()));
        assert_eq!(permits.usage().1, 11);
        assert_eq!(permits.take(peer(0), 1).err(), Some(RequestError::Busy));
        assert!(permits.take(peer(1), 1).is_ok());
        drop(permit);
        assert_eq!(permits.usage().1, 1);
        assert!(permits.take(peer(0), 7).is_ok());
    }
}

#[test]
fn an_answer_is_charged_to_its_caller() {
    let permits = small();
    let (receiver, _) = module(PING, |_| Ok(()));
    let (send, ran) = mpsc::channel();
    let request = |bytes| {
        let send = send.clone();
        simple_request(
            &receiver,
            permits.take(peer(0), bytes).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    send.send(()).unwrap();
                    Ok((42, 8))
                })
            }),
        )
    };
    assert_eq!(wait(request(5)), Err(RequestError::AnswerDropped));
    assert_eq!(ran.try_iter().count(), 1);
    let unread = request(4);
    ran.recv_timeout(WAIT).unwrap();
    assert_eq!(wait(ping(&receiver)), Ok(42));
    assert_eq!(permits.take(peer(0), 1).err(), Some(RequestError::Busy));
    drop(unread);
    assert!(permits.take(peer(0), 8).is_ok());
    receiver.stop();
}

#[test]
fn errors_tell_whether_the_work_started() {
    for trap in [false, true] {
        let (send, entered) = mpsc::channel();
        let (resume, pause) = mpsc::channel();
        let (receiver, reports) = module(PING, |_| Ok(()));
        let permits = small();
        let running = simple_request::<()>(
            &receiver,
            permits.take(peer(0), 4).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    send.send(()).unwrap();
                    pause.recv_timeout(WAIT).unwrap();
                    if trap {
                        wasmtime::bail!("test trap");
                    }
                    pending().await
                })
            }),
        );
        entered.recv_timeout(WAIT).unwrap();
        let queued = ping_with(&receiver, permits.take(peer(0), 4).unwrap());
        if !trap {
            receiver.stop();
        }
        resume.send(()).unwrap();
        let end = reports.recv_timeout(WAIT).unwrap();
        if trap {
            assert!(matches!(end, Ended::Failed(_)));
        } else {
            assert_eq!(end, Ended::Stopped);
        }
        assert_eq!(wait(running), Err(RequestError::Interrupted));
        assert_eq!(wait(queued), Err(RequestError::Unavailable));
        assert!(permits.take(peer(0), 8).is_ok());
    }
}

#[test]
fn permits_come_back() {
    let permits = small();
    let (receiver, _) = module(PING, |_| Ok(()));
    assert_eq!(
        wait(ping_with(&receiver, permits.take(peer(0), 4).unwrap())),
        Ok(42)
    );
    assert!(permits.take(peer(0), 8).is_ok());
    receiver.stop();

    let (bad, reports) = module(&PING.replace("i32.const 42", "unreachable"), |_| Ok(()));
    let lost = ping_with(&bad, permits.take(peer(0), 8).unwrap());
    assert!(matches!(reports.recv_timeout(WAIT), Ok(Ended::Failed(_))));
    assert_eq!(wait(ping(&bad)), Err(RequestError::Unavailable));
    assert_eq!(wait(lost), Err(RequestError::Interrupted));
    assert!(permits.take(peer(0), 8).is_ok());

    let (silent, reports) = module(PING, |_| Ok(()));
    let blocked = simple_request::<()>(
        &silent,
        permits.take(peer(0), 8).unwrap(),
        Box::new(|_, _| Box::pin(pending())),
    );
    silent.stop();
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
    assert!(wait(blocked).is_err());
    assert!(permits.take(peer(0), 8).is_ok());
}

#[test]
fn a_stopped_module_skips_queued_work() {
    let (resume, loading) = mpsc::channel();
    let (receiver, reports) = start_module(
        &engine().unwrap(),
        Limits::default(),
        move |engine| {
            loading.recv_timeout(WAIT).unwrap();
            Component::from_binary(engine, &wat::parse_str(PING).unwrap())
        },
        |_| Ok(()),
    );
    let permits = small();
    let receiver = Arc::new(receiver);
    let last = receiver.clone();
    let first = simple_request(
        &receiver,
        permits.take(peer(0), 0).unwrap(),
        Box::new(move |_, _| {
            Box::pin(async move {
                drop(last);
                Ok(((), 0))
            })
        }),
    );
    let ran = Arc::new(AtomicBool::new(false));
    let flag = ran.clone();
    let second = simple_request(
        &receiver,
        permits.take(peer(0), 0).unwrap(),
        Box::new(move |_, _| {
            flag.store(true, Ordering::Release);
            Box::pin(async { Ok(((), 0)) })
        }),
    );
    drop(receiver);
    resume.send(()).unwrap();
    assert_eq!(wait(first), Ok(()));
    assert_eq!(wait(second), Err(RequestError::Unavailable));
    assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
    assert!(!ran.load(Ordering::Acquire));
}

fn caller_module(name: &str, limits: Limits) -> (Module, Identity, mpsc::Receiver<Ended>) {
    let identity = Identity::new(format!("test.{name}").parse().unwrap(), Owner::Argone).unwrap();
    let mut origin = Origin::isolated();
    origin.identity = identity.clone();
    let bytes = wat::parse_str(CALLERS).unwrap();
    let (send, reports) = mpsc::channel();
    let module = start(
        &engine().unwrap(),
        limits,
        origin,
        move |engine| Component::from_binary(engine, &bytes),
        |_| Ok(()),
        |_| {},
        move |end| {
            let _ = send.send(end);
        },
    )
    .unwrap();
    (module, identity, reports)
}

fn permit() -> Permit {
    test_permits(Limits::default()).take(peer(0), 0).unwrap()
}

async fn keep(
    cx: &Accessor<State>,
    instance: Instance,
    caller: Resource<Chain>,
) -> wasmtime::Result<u32> {
    let keep = cx.with(|ctx| instance.get_typed_func::<(Resource<Chain>,), (u32,)>(ctx, "keep"))?;
    let (number,) = keep.call_concurrent(cx, (caller,)).await?;
    Ok(number)
}

fn take(module: &Module, number: u32) -> Answer<Chain> {
    simple_request(
        module,
        permit(),
        Box::new(move |cx, instance| {
            Box::pin(async move {
                let take = cx.with(|ctx| {
                    instance.get_typed_func::<(u32,), (Resource<Chain>,)>(ctx, "take")
                })?;
                let (handle,) = take.call_concurrent(cx, (number,)).await?;
                let chain = cx.with(|mut cx| cx.data_mut().take_caller(handle))?;
                Ok((chain, 0))
            })
        }),
    )
}

fn retain(module: &Module, chain: Chain) -> u32 {
    wait(module.request(
        permit(),
        chain,
        Box::new(|cx, instance, caller| {
            Box::pin(async move { Ok((keep(cx, instance, caller).await?, 4)) })
        }),
    ))
    .unwrap()
}

#[test]
fn a_request_carries_its_chain() {
    let (a, first, _) = caller_module("a", Limits::default());
    let (b, middle, _) = caller_module("b", Limits::default());
    let (c, last, _) = caller_module("c", Limits::default());
    let expected = [first, middle.clone(), last.clone()];
    let inspect: Call<Chain> = Box::new(|cx, _, caller| {
        Box::pin(async move {
            let chain = cx.with(|mut cx| cx.data_mut().take_caller(caller))?;
            Ok((chain, 0))
        })
    });
    let forward: Call<Chain> = Box::new(move |cx, _, caller| {
        Box::pin(async move {
            let chain = cx.with(|mut cx| cx.data_mut().take_caller(caller))?;
            let seen = c.request(permit(), chain.pass_to(&last), inspect).await?;
            Ok((seen, 0))
        })
    });
    let answer = simple_request(
        &a,
        permit(),
        Box::new(move |cx, instance| {
            Box::pin(async move {
                let start =
                    cx.with(|ctx| instance.get_typed_func::<(), (Resource<Chain>,)>(ctx, "start"))?;
                let (caller,) = start.call_concurrent(cx, ()).await?;
                let chain = cx.with(|mut cx| cx.data_mut().take_caller(caller))?;
                let seen = b.request(permit(), chain.pass_to(&middle), forward).await?;
                Ok((seen, 0))
            })
        }),
    );
    assert_eq!(wait(answer).unwrap().modules(), expected);
}

#[test]
fn a_kept_handle_keeps_its_chain() {
    let (b, receiver, _) = caller_module("b", Limits::default());
    let a = Identity::new("test.a".parse().unwrap(), Owner::Argone).unwrap();
    let number = retain(&b, Chain::begin(&a).pass_to(&receiver));
    assert_eq!(wait(ping(&b)), Ok(42));
    assert_eq!(wait(take(&b, number)).unwrap().modules(), [a, receiver]);
}

#[test]
fn a_copy_outlives_the_handle_it_came_from() {
    let (b, receiver, _) = caller_module("b", Limits::default());
    let a = Identity::new("test.a".parse().unwrap(), Owner::Argone).unwrap();
    let chain = Chain::begin(&a).pass_to(&receiver);
    assert_eq!(
        wait(b.request(permit(), chain.clone(), swap_call())),
        Ok(chain)
    );
}

#[test]
fn a_module_can_import_a_later_patch() {
    let text = CALLERS.replace("argone:core/callers@0.1.0", "argone:core/callers@0.1.3");
    let (receiver, _) = module(&text, |_| Ok(()));
    assert_eq!(wait(ping(&receiver)), Ok(42));
}

#[test]
fn copying_a_handle_with_a_full_table_stops_the_module() {
    let limits = Limits {
        callers: 1,
        ..Limits::default()
    };
    let (module, id, reports) = caller_module("a", limits);
    let answer = module.request(permit(), Chain::begin(&id), swap_call());
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
    let end = reports.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(&end, Ended::Failed(text) if text.contains("resource table has no free keys")),
        "{end:?}"
    );
}

#[test]
fn the_1025th_handle_stops_the_module() {
    let (module, _, reports) = caller_module("a", Limits::default());
    let (send, full) = mpsc::channel();
    let answer = simple_request(
        &module,
        permit(),
        Box::new(move |cx, instance| {
            Box::pin(async move {
                let fill = cx.with(|ctx| instance.get_typed_func::<(u32,), ()>(ctx, "fill"))?;
                fill.call_concurrent(cx, (1024,)).await?;
                send.send(()).unwrap();
                fill.call_concurrent(cx, (1,)).await?;
                Ok(((), 0))
            })
        }),
    );
    full.recv_timeout(WAIT).unwrap();
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
    let end = reports.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(&end, Ended::Failed(text) if text.contains("resource table has no free keys")),
        "{end:?}"
    );
}

#[test]
fn a_full_receiver_refuses_the_request() {
    let limits = Limits {
        callers: 1,
        unfinished: 2,
        requests: Allowance {
            requests_per_peer: 2,
            ..Limits::default().requests
        },
        ..Limits::default()
    };
    let (module, id, reports) = caller_module("a", limits);
    let permits = test_permits(limits);
    let (send, ready) = mpsc::channel();
    let (resume, held) = oneshot::channel();
    let first = module.request(
        permits.take(peer(0), 0).unwrap(),
        Chain::begin(&id),
        Box::new(move |cx, instance, caller| {
            Box::pin(async move {
                let number = keep(cx, instance, caller).await?;
                send.send(()).unwrap();
                held.await.unwrap();
                let release =
                    cx.with(|ctx| instance.get_typed_func::<(u32,), ()>(ctx, "release"))?;
                release.call_concurrent(cx, (number,)).await?;
                Ok(((), 0))
            })
        }),
    );
    ready.recv_timeout(WAIT).unwrap();
    let second = ping_with(&module, permits.take(peer(0), 0).unwrap());
    assert_eq!(wait(second), Err(RequestError::Busy));
    let next = permits.take(peer(0), 0).unwrap();
    resume.send(()).unwrap();
    assert_eq!(wait(first), Ok(()));
    assert_eq!(wait(ping_with(&module, next)), Ok(42));
    module.stop();
    assert_eq!(reports.recv_timeout(WAIT), Ok(Ended::Stopped));
}

#[test]
fn a_copied_number_never_gives_the_other_chain() {
    let (a, first, _) = caller_module("a", Limits::default());
    let (b, second, _) = caller_module("b", Limits::default());
    let (empty, _, reports) = caller_module("empty", Limits::default());
    let number = retain(&a, Chain::begin(&first));
    assert_eq!(retain(&b, Chain::begin(&second)), number);
    assert_eq!(wait(take(&empty, number)), Err(RequestError::Interrupted));
    let end = reports.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(&end, Ended::Failed(text) if text.contains("unknown handle index")),
        "{end:?}"
    );
    assert_eq!(wait(take(&b, number)).unwrap().modules(), [second]);
    assert_eq!(wait(take(&a, number)).unwrap().modules(), [first]);
}
