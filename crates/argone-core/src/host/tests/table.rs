//! Check a workbench's module files, runs and reports.

use super::support::{
    ASYNC, Caller, Files, LOOP, PING, PING_NAME, Reports, WAIT, command, contract, open, ping_call,
    provider, wait, within, without_caller,
};
use crate::host::{Allowance, Answer, Call, Ended, Host, Limits, RequestError, Source, engine};
use argone_policy::chain::Chain;
use argone_policy::module::{ModuleId, Owner};
use argone_policy::module_file::FileError;
use argone_policy::registry::Selection;
use futures_channel::oneshot;
use futures_util::FutureExt;
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[test]
fn a_command_runs_in_its_module() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", &PING.replace("42", "43"));
    let (host, _) = open(&files);
    assert_eq!(wait(command(&host, &a)), Ok(42));
    assert_eq!(wait(command(&host, &b)), Ok(43));
    let (identity, load, chain) = wait(host.request(
        &b,
        Source::User,
        0,
        Box::new(|cx, _, caller| {
            Box::pin(async move {
                let origin = cx.with(|mut cx| {
                    let state = cx.data_mut();
                    (
                        state.identity().clone(),
                        state.load(),
                        state.take_caller(caller).unwrap(),
                    )
                });
                Ok((origin, 0))
            })
        }),
    ))
    .unwrap();
    assert_eq!(identity.id(), &b);
    assert_eq!(chain.modules(), std::slice::from_ref(&identity));
    assert_eq!(host.running()[&b], (load, true));
}

#[test]
fn a_refused_file_is_returned_and_the_others_run() {
    let mut files = Files::new();
    let component = provider(&[PING_NAME]);
    let good = files.add_provider("good", &component);
    let other = files.add_provider("other", &component.replace("i32.const 42", "f32.const 42"));
    let bad: ModuleId = "test.bad".parse().unwrap();
    let wrong = files.paths.remove(&other).unwrap();
    files.paths.insert(bad.clone(), wrong);
    let (send, reports) = mpsc::channel();
    let (host, errors) = Host::new(
        engine().unwrap(),
        files.modules(BTreeSet::from([good.clone(), bad.clone()])),
        Limits::default(),
        None,
        |_| Ok(()),
        move |id, _| send.send(id.clone()).unwrap(),
    );
    assert!(
        matches!(&errors[..], [(id, FileError::WrongId{expected, found})]
        if id == &bad && expected == id && found == &other)
    );
    assert_eq!(wait(command(&host, &bad)), Err(RequestError::Unavailable));
    assert!(host.running().is_empty());
    assert_eq!(
        host.providers(&contract("ping")),
        std::slice::from_ref(&good)
    );
    assert_eq!(wait(command(&host, &good)), Ok(42));
    host.stop(&good);
    assert_eq!(reports.recv_timeout(WAIT), Ok(good));
}

#[test]
fn a_refused_thread_leaves_the_module_free_to_start_again() {
    let mut files = Files::new();
    let id = files.add_provider("a", &provider(&[PING_NAME]));
    let (host, reports) = open(&files);
    let failed = || {
        assert_eq!(
            reports.recv_timeout(Duration::ZERO),
            Ok((id.clone(), Ended::Failed("no thread".into())))
        );
        assert_eq!(
            reports.recv_timeout(Duration::ZERO),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        assert!(host.running().is_empty());
        assert!(host.providers(&contract("ping")).is_empty());
    };
    for _ in 0..2 {
        crate::host::module::REFUSAL.set(Some("no\nthread"));
        assert_eq!(
            command(&host, &id).now_or_never(),
            Some(Err(RequestError::Unavailable))
        );
        failed();
    }
    crate::host::module::REFUSAL.set(Some("no\nthread"));
    host.restart(&id);
    failed();
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(
        reports.recv_timeout(Duration::ZERO),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
}

#[test]
fn the_file_limit_applies_at_open_and_again_at_launch() {
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    let mut files = Files::new();
    let id = files.add("a", PING);
    let path = &files.paths[&id];
    let size = fs::metadata(path).unwrap().len();
    let limits = Limits {
        file: size - 1,
        ..Limits::default()
    };
    let (_, errors) = Host::new(
        engine().unwrap(),
        files.modules(BTreeSet::from([id.clone()])),
        limits,
        None,
        |_| Ok(()),
        |_, _| {},
    );
    assert!(matches!(&errors[..], [(module, FileError::TooLarge)] if module == &id));
    let (host, reports) = files.open(
        engine().unwrap(),
        Limits {
            file: size,
            ..limits
        },
        |_| Ok(()),
    );
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(&[0])
        .unwrap();
    assert_eq!(wait(command(&host, &id)), Err(RequestError::Unavailable));
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok((
            id,
            Ended::Failed("the module file exceeds the size limit".into())
        ))
    );
}

#[test]
fn a_file_that_changed_fails_its_start() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, reports) = open(&files);
    files.add("a", &PING.replace("42", "43"));
    assert_eq!(wait(command(&host, &id)), Err(RequestError::Unavailable));
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok((id, Ended::Failed("the module file changed".into())))
    );
    assert!(host.running().is_empty());
}

#[test]
fn a_disabled_module_never_loads() {
    let mut files = Files::new();
    let id = files.add("off", PING);
    let count = Arc::new(AtomicUsize::new(0));
    let loads = count.clone();
    let (host, errors) = Host::new(
        engine().unwrap(),
        files.modules(BTreeSet::new()),
        Limits::default(),
        None,
        move |_| {
            loads.fetch_add(1, Ordering::Relaxed);
            Ok(())
        },
        |_, _| {},
    );
    assert!(errors.is_empty());
    assert_eq!(wait(command(&host, &id)), Err(RequestError::Unavailable));
    assert_eq!(count.load(Ordering::Relaxed), 0);
    assert!(host.running().is_empty());
    host.select(&Selection {
        enabled: BTreeSet::from([id.clone()]),
        ..Selection::default()
    });
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

pub(super) fn hold_first_load(
    files: &Files,
    clock: crate::host::TimedEngine,
    limits: Limits,
) -> (Host, Reports, Receiver<()>, Sender<()>) {
    let (entered, loading) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let held = Mutex::new(held);
    let count = AtomicUsize::new(0);
    let (host, reports) = files.open(clock, limits, move |_| {
        if count.fetch_add(1, Ordering::Relaxed) == 0 {
            entered.send(()).unwrap();
            held.lock().unwrap().recv_timeout(WAIT).unwrap();
        }
        Ok(())
    });
    (host, reports, loading, resume)
}

#[test]
fn turning_a_module_off_ends_its_work() {
    let mut files = Files::new();
    let a = files.add("loading", PING);
    let b = files.add("computing", LOOP);
    let c = files.add("waiting", ASYNC);
    let (entered, started) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let hold = Mutex::new(Some(held));
    let (host, reports) = files.open(
        engine().unwrap(),
        Limits {
            ticks: u64::MAX,
            ..Limits::default()
        },
        move |linker| {
            let held = hold.lock().unwrap().take();
            if let Some(held) = held {
                entered.send(()).unwrap();
                held.recv_timeout(WAIT).unwrap();
            }
            let computing = entered.clone();
            linker.root().func_wrap("started", move |_, ()| {
                computing.send(()).unwrap();
                Ok(())
            })?;
            let waiting = entered.clone();
            linker
                .root()
                .func_wrap_concurrent::<(), (), _>("record", move |_, ()| {
                    waiting.send(()).unwrap();
                    Box::pin(std::future::pending())
                })
        },
    );
    let mut answers = Vec::new();
    for id in [&a, &b, &c] {
        answers.push(command(&host, id));
        started.recv_timeout(WAIT).unwrap();
    }
    host.select(&Selection::default());
    assert!(host.running().is_empty());
    resume.send(()).unwrap();
    let mut stopped = BTreeSet::new();
    for _ in 0..3 {
        let (id, end) = reports.recv_timeout(WAIT).unwrap();
        assert_eq!(end, Ended::Stopped);
        stopped.insert(id);
    }
    assert_eq!(stopped, BTreeSet::from([a, b, c]));
    assert_eq!(
        answers.into_iter().map(wait).collect::<Vec<_>>(),
        [
            Err(RequestError::Unavailable),
            Err(RequestError::Interrupted),
            Err(RequestError::Interrupted)
        ]
    );
}

#[test]
fn reports_name_the_module() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, reports) = open(&files);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    host.stop(&id);
    assert_eq!(reports.recv_timeout(WAIT), Ok((id, Ended::Stopped)));
}

#[test]
fn a_module_stopped_while_loading_loads_again() {
    let mut files = Files::new();
    let id = files.add_provider("a", &provider(&[PING_NAME]));
    let (host, reports, loading, resume) =
        hold_first_load(&files, engine().unwrap(), Limits::default());
    let first = command(&host, &id);
    loading.recv_timeout(WAIT).unwrap();
    let (old, _) = host.running()[&id];
    host.stop(&id);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    let second = host.running();
    assert_ne!(second[&id].0, old);
    resume.send(()).unwrap();
    assert_eq!(reports.recv_timeout(WAIT), Ok((id.clone(), Ended::Stopped)));
    assert_eq!(wait(first), Err(RequestError::Unavailable));
    assert_eq!(host.running(), second);
    assert_eq!(host.providers(&contract("ping")), std::slice::from_ref(&id));
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(host.running(), second);
}

#[test]
fn a_ready_module_is_active() {
    let mut files = Files::new();
    let component = r#"(component
        (import "start" (func $start))
        (core func $start (canon lower (func $start)))
        (core module $m
            (import "" "start" (func $start))
            (start $start)
            (func (export "ping") (result i32) i32.const 42))
        (core instance $i (instantiate $m
            (with "" (instance (export "start" (func $start))))))
        (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#;
    let id = files.add("a", component);
    let (entered, loading) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let held = Arc::new(Mutex::new(held));
    let (host, _) = files.open(engine().unwrap(), Limits::default(), move |linker| {
        let held = held.clone();
        let entered = entered.clone();
        linker.root().func_wrap("start", move |_, ()| {
            entered.send(()).unwrap();
            held.lock().unwrap().recv_timeout(WAIT).unwrap();
            Ok(())
        })
    });
    let answer = command(&host, &id);
    loading.recv_timeout(WAIT).unwrap();
    let (load, active) = host.running()[&id];
    assert!(!active);
    resume.send(()).unwrap();
    assert_eq!(wait(answer), Ok(42));
    assert_eq!(host.running()[&id], (load, true));
}

#[test]
fn manifests_name_the_verified_owner() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", &PING.replace("42", "43"));
    let (host, _) = open(&files);
    let entries = host.manifests();
    assert_eq!(entries.len(), 2);
    assert_ne!(entries[0].0.owner(), entries[1].0.owner());
    for ((identity, manifest), id) in entries.into_iter().zip([a, b]) {
        assert_eq!(manifest.id, id);
        assert_eq!(identity.id(), &id);
        assert!(matches!(identity.owner(), Owner::Content(_)));
        let inspect = without_caller(Box::new(|cx, _| {
            Box::pin(async move {
                let seen = cx.with(|mut cx| cx.data_mut().identity().clone());
                Ok((seen, 0))
            })
        }));
        assert_eq!(
            wait(host.request(&id, Source::User, 0, inspect)),
            Ok(identity)
        );
    }
}

#[test]
fn manifests_are_there_before_any_module_runs() {
    let mut files = Files::new();
    let component = provider(&[PING_NAME]);
    let b = files.add_provider("b", &component);
    files.add_provider("off", &component);
    let a = files.add_provider("a", &component);
    let (host, _) = open(&files);
    host.select(&Selection {
        enabled: BTreeSet::from([a.clone(), b.clone()]),
        ..Selection::default()
    });
    let ids: Vec<_> = host.manifests().into_iter().map(|(_, m)| m.id).collect();
    assert_eq!(ids, [a, b]);
    assert_eq!(host.providers(&contract("ping")), ids);
    assert!(host.running().is_empty());
}

#[test]
fn dropping_the_host_stops_every_module() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", ASYNC);
    let (send, waiting) = mpsc::channel();
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), move |linker| {
        let entered = send.clone();
        linker
            .root()
            .func_wrap_concurrent::<(), (), _>("record", move |cx, ()| {
                let entered = entered.clone();
                Box::pin(async move {
                    assert!(cx.with(|mut cx| cx.data_mut().host().is_some()));
                    entered.send(()).unwrap();
                    std::future::pending().await
                })
            })
    });
    assert_eq!(wait(command(&host, &a)), Ok(42));
    let answer = command(&host, &b);
    waiting.recv_timeout(WAIT).unwrap();
    drop(host);
    let mut stopped = BTreeSet::from([a, b]);
    for _ in 0..2 {
        let (id, end) = reports.recv_timeout(WAIT).unwrap();
        assert_eq!(end, Ended::Stopped);
        assert!(stopped.remove(&id));
    }
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
}

#[test]
fn a_report_can_call_the_host() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (send, receive) = mpsc::channel::<Host>();
    let receive = Mutex::new(receive);
    let (done, reports) = mpsc::channel();
    let (host, errors) = Host::new(
        engine().unwrap(),
        files.modules(BTreeSet::from([id.clone()])),
        Limits::default(),
        None,
        |_| Ok(()),
        move |id, end| {
            let host = receive.lock().unwrap().recv_timeout(WAIT).unwrap();
            assert_eq!(host.manifests()[0].1.id, *id);
            host.stop(id);
            done.send(end).unwrap();
        },
    );
    assert!(errors.is_empty());
    send.send(host.clone()).unwrap();
    assert_eq!(wait(command(&host, &id)), Ok(42));
    host.stop(&id);
    assert_eq!(
        reports.recv_timeout(super::loop_wait::LOOP_WAIT),
        Ok(Ended::Stopped)
    );
}

pub(super) fn hold(started: Sender<oneshot::Sender<()>>) -> Call<()> {
    without_caller(Box::new(move |_, _| {
        Box::pin(async move {
            let (release, waiting) = oneshot::channel();
            started.send(release).unwrap();
            let _ = waiting.await;
            Ok(((), 0))
        })
    }))
}

pub(super) fn one_per_peer() -> Limits {
    Limits {
        requests: Allowance {
            requests_per_peer: 1,
            ..Limits::default().requests
        },
        ..Limits::default()
    }
}

#[test]
fn the_first_call_starts_the_provider_and_waits() {
    let mut files = Files::new();
    let id = files.add_provider("provider", &provider(&[PING_NAME]));
    let (host, _, loading, resume) = hold_first_load(&files, engine().unwrap(), Limits::default());
    assert_eq!(host.providers(&contract("ping")), std::slice::from_ref(&id));
    assert!(host.running().is_empty());
    let mut answer = host.request(&id, Source::Core, 0, ping_call());
    loading.recv_timeout(WAIT).unwrap();
    assert_eq!(answer.as_mut().now_or_never(), None);
    resume.send(()).unwrap();
    assert_eq!(wait(answer), Ok(42));
}

#[test]
fn every_kind_of_first_use_starts_a_module() {
    let mut files = Files::new();
    let view = files.add("view", PING);
    let command_id = files.add("command", PING);
    let service = files.add("service", PING);
    let background = files.add("background", PING);
    let (host, _) = open(&files);
    let caller = Caller::get(&host, &view);
    assert_eq!(wait(command(&host, &command_id)), Ok(42));
    let reply = Caller::from_request(&host, &service, caller.source());
    let core = Caller::from_request(&host, &background, Source::Core);
    assert_eq!(reply.chain.modules()[0], caller.chain.modules()[0]);
    assert_eq!(reply.chain.modules()[1].id(), &service);
    assert_eq!(core.chain.modules().len(), 1);
    assert_eq!(core.chain.modules()[0].id(), &background);
    assert_eq!(host.running().len(), 4);
}

#[test]
fn two_first_calls_start_it_once() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let starts = Arc::new(AtomicUsize::new(0));
    let loads = starts.clone();
    let (host, _) = files.open(engine().unwrap(), Limits::default(), move |_| {
        loads.fetch_add(1, Ordering::Relaxed);
        Ok(())
    });
    let gate = Barrier::new(2);
    within(move || {
        thread::scope(|scope| {
            let threads = [(); 2].map(|_| {
                scope.spawn(|| {
                    gate.wait();
                    wait(command(&host, &id))
                })
            });
            for handle in threads {
                assert_eq!(handle.join().unwrap(), Ok(42));
            }
        })
    });
    assert_eq!(starts.load(Ordering::Relaxed), 1);
}

#[test]
fn a_call_to_a_failed_module_fails_at_once() {
    let mut files = Files::new();
    let id = files.add_provider("a", &provider(&[PING_NAME]));
    let starts = Arc::new(AtomicUsize::new(0));
    let loads = starts.clone();
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), move |_| {
        if loads.fetch_add(1, Ordering::Relaxed) == 0 {
            wasmtime::bail!("first load failed");
        }
        Ok(())
    });
    assert_eq!(wait(command(&host, &id)), Err(RequestError::Unavailable));
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok((id.clone(), Ended::Failed("first load failed".into())))
    );
    assert!(host.providers(&contract("ping")).is_empty());
    assert_eq!(
        host.request(&id, Source::Core, 0, ping_call())
            .now_or_never(),
        Some(Err(RequestError::Unavailable))
    );
    assert_eq!(starts.load(Ordering::Relaxed), 1);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(starts.load(Ordering::Relaxed), 2);
}

#[test]
fn the_core_pays_for_what_it_asks() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, _) = files.open(engine().unwrap(), one_per_peer(), |_| Ok(()));
    let caller = Caller::get(&host, &id);
    for source in [Source::User, Source::Core] {
        let (started, running) = mpsc::channel();
        let answer = host.request(&id, source, 8, hold(started));
        let release = running.recv_timeout(WAIT).unwrap();
        for other in [Source::Core, Source::User] {
            assert_eq!(
                wait(host.request(&id, other, 0, ping_call())),
                Err(RequestError::Busy)
            );
        }
        assert_eq!(
            wait(host.request(&id, caller.source(), 0, ping_call())),
            Ok(42)
        );
        release.send(()).unwrap();
        assert_eq!(wait(answer), Ok(()));
    }
}

#[test]
fn a_restart_gives_no_second_allowance() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let (host, _) = files.open(engine().unwrap(), one_per_peer(), |_| Ok(()));
    let first = Caller::get(&host, &a);
    let (started, running) = mpsc::channel();
    let pending = host.request(&b, first.source(), 1, hold(started));
    let release = running.recv_timeout(WAIT).unwrap();
    host.stop(&a);
    let second = Caller::get(&host, &a);
    assert_ne!(first.load, second.load);
    assert_eq!(
        wait(host.request(&b, second.source(), 1, ping_call())),
        Err(RequestError::Busy)
    );
    assert_eq!(pending.now_or_never(), Some(Err(RequestError::Interrupted)));
    release.send(()).unwrap();
    assert_eq!(wait(command(&host, &b)), Ok(42));
    assert_eq!(
        wait(host.request(&b, second.source(), 1, ping_call())),
        Ok(42)
    );
}

#[test]
fn a_failed_load_answers_every_waiting_caller() {
    let mut files = Files::new();
    let module = files.add("a", PING);
    let (entered, loading) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let held = Mutex::new(held);
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), move |_| {
        entered.send(()).unwrap();
        held.lock().unwrap().recv_timeout(WAIT).unwrap();
        wasmtime::bail!("load failed")
    });
    let first = command(&host, &module);
    loading.recv_timeout(WAIT).unwrap();
    let second = host.request(&module, Source::Core, 1, ping_call());
    resume.send(()).unwrap();
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok((module, Ended::Failed("load failed".into())))
    );
    for answer in [first, second] {
        assert_eq!(answer.now_or_never(), Some(Err(RequestError::Unavailable)));
    }
}

#[test]
fn an_ended_module_gives_back_what_it_asked_for() {
    struct DuringCleanup {
        answers: Option<[Answer<()>; 2]>,
        retained: Sender<[Answer<()>; 2]>,
    }

    impl Drop for DuringCleanup {
        fn drop(&mut self) {
            // Keep the futures observable even when the store fails to drop them.
            self.retained.send(self.answers.take().unwrap()).unwrap();
            panic!("host function cleanup failed");
        }
    }

    let mut files = Files::new();
    let a = files.add("a", ASYNC);
    let b = files.add("b", PING);
    let limits = Limits {
        total_bytes: 120,
        unfinished: 3,
        ..Limits::default()
    };
    let (started, running) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    let (retained, cleanup) = mpsc::channel();
    let receiver = b.clone();
    let (host, reports) = files.open(engine().unwrap(), limits, move |linker| {
        let started = started.clone();
        let finished = finished.clone();
        let retained = retained.clone();
        let receiver = receiver.clone();
        linker
            .root()
            .func_wrap_concurrent::<(), (), _>("record", move |cx, ()| {
                let answers = cx.with(|mut cx| {
                    let state = cx.data_mut();
                    let host = state.host().unwrap();
                    let chain = Chain::begin(state.identity());
                    let source = Source::Module {
                        caller: state.identity().id(),
                        load: state.load(),
                        chain: &chain,
                    };
                    [(); 2].map(|_| {
                        let started = started.clone();
                        let finished = finished.clone();
                        host.request(
                            &receiver,
                            source,
                            30,
                            without_caller(Box::new(move |_, _| {
                                Box::pin(async move {
                                    let (release, waiting) = oneshot::channel();
                                    started.send(release).unwrap();
                                    waiting.await.unwrap();
                                    finished.send(()).unwrap();
                                    Ok(((), 0))
                                })
                            })),
                        )
                    })
                });
                let guard = DuringCleanup {
                    answers: Some(answers),
                    retained: retained.clone(),
                };
                Box::pin(async move {
                    let _guard = guard;
                    std::future::pending().await
                })
            })
    });
    let pending = command(&host, &a);
    let releases = [(); 2].map(|_| running.recv_timeout(WAIT).unwrap());
    assert_eq!(host.usage(&a), (2, 60, 20));
    host.stop(&a);
    let retained = cleanup.recv_timeout(WAIT).unwrap();
    assert_eq!(reports.recv_timeout(WAIT), Ok((a.clone(), Ended::Stopped)));
    assert_eq!(wait(pending), Err(RequestError::Interrupted));
    for release in releases {
        release.send(()).unwrap();
    }
    for _ in 0..2 {
        done.recv_timeout(WAIT).unwrap();
    }
    // A turn on B's thread follows both completed calls.
    assert_eq!(wait(command(&host, &b)), Ok(42));
    assert_eq!(host.usage(&a), (0, 0, 60));
    assert_eq!(host.available(&b), 3);
    for answer in retained {
        assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
    }
}

#[test]
fn the_caller_pays_after_a_call_back() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let c = files.add("c", PING);
    let (host, _) = files.open(engine().unwrap(), one_per_peer(), |_| Ok(()));
    let first = Caller::get(&host, &a);
    let middle = Caller::from_request(&host, &b, first.source());
    let again = Caller::from_request(&host, &a, middle.source());
    assert_eq!(again.chain, middle.chain);
    let (send, held) = mpsc::channel();
    let (release, waiting) = oneshot::channel();
    let answer = host.request(
        &c,
        again.source(),
        4,
        Box::new(move |cx, _, handle| {
            Box::pin(async move {
                let chain = cx.with(|mut cx| cx.data_mut().take_caller(handle))?;
                send.send(chain).unwrap();
                waiting.await.unwrap();
                Ok((42, 4))
            })
        }),
    );
    let chain = held.recv_timeout(WAIT).unwrap();
    assert_eq!(
        chain.modules().iter().map(|m| m.id()).collect::<Vec<_>>(),
        [&a, &b, &c]
    );
    assert_eq!(
        wait(host.request(&c, first.source(), 1, ping_call())),
        Err(RequestError::Busy)
    );
    assert_eq!(
        wait(host.request(&c, middle.source(), 1, ping_call())),
        Ok(42)
    );
    host.stop(&b);
    release.send(()).unwrap();
    assert_eq!(wait(answer), Ok(42));
}

#[test]
fn unread_answers_of_one_module_leave_the_others_alone() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let c = files.add("c", PING);
    let limits = Limits {
        requests: Allowance {
            requests: 2,
            ..Limits::default().requests
        },
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let first = Caller::get(&host, &a);
    let second = Caller::get(&host, &b);
    let (send, done) = mpsc::channel();
    let unread = [(); 2].map(|_| {
        let send = send.clone();
        host.request(
            &c,
            first.source(),
            0,
            without_caller(Box::new(move |_, _| {
                Box::pin(async move {
                    send.send(()).unwrap();
                    Ok(((), 0))
                })
            })),
        )
    });
    for _ in &unread {
        done.recv_timeout(WAIT).unwrap();
    }
    assert_eq!(
        wait(host.request(&c, second.source(), 0, ping_call())),
        Ok(42)
    );
    assert_eq!(
        wait(host.request(&c, first.source(), 0, ping_call())),
        Err(RequestError::Busy)
    );
    drop(unread);
    assert_eq!(
        wait(host.request(&c, first.source(), 0, ping_call())),
        Ok(42)
    );
}

#[test]
fn a_refused_request_starts_nothing() {
    let mut files = Files::new();
    let component = provider(&[PING_NAME]);
    let a = files.add_provider("a", &component);
    let broken = component.replace(
        r#"(func $ping (export "ping")"#,
        r#"(func $ping (export "pong")"#,
    );
    let failed = files.add_provider("failed", &broken);
    let new = files.add_provider("new", &component);
    let limits = Limits {
        requests: Allowance {
            requests: 1,
            ..Limits::default().requests
        },
        ..Limits::default()
    };
    let (host, reports) = files.open(engine().unwrap(), limits, |_| Ok(()));
    assert_eq!(
        wait(command(&host, &failed)),
        Err(RequestError::Interrupted)
    );
    assert!(matches!(
        reports.recv_timeout(WAIT),
        Ok((_, Ended::Failed(_)))
    ));
    let (started, running) = mpsc::channel();
    let held = host.request(&a, Source::User, 1, hold(started));
    let release = running.recv_timeout(WAIT).unwrap();
    for id in [&failed, &new] {
        assert_eq!(wait(command(&host, id)), Err(RequestError::Busy));
        assert_eq!(
            wait(host.request(id, Source::User, usize::MAX, ping_call())),
            Err(RequestError::TooLarge)
        );
    }
    assert_eq!(host.providers(&contract("ping")), [a, new]);
    assert_eq!(host.running().len(), 1);
    release.send(()).unwrap();
    assert_eq!(wait(held), Ok(()));
    assert_eq!(
        wait(host.request(&failed, Source::Core, 0, ping_call())),
        Err(RequestError::Unavailable)
    );
}

#[test]
fn an_old_run_cannot_ask_after_a_restart() {
    let mut files = Files::new();
    let a = files.add("a", ASYNC);
    let b = files.add("b", PING);
    let receiver = b.clone();
    let (started, entered) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let (send, result) = mpsc::channel();
    let held = Mutex::new(Some(held));
    let (host, _) = files.open(engine().unwrap(), Limits::default(), move |linker| {
        let first = held.lock().unwrap().take();
        let first = Mutex::new(first);
        let started = started.clone();
        let send = send.clone();
        let receiver = receiver.clone();
        linker.root().func_wrap_concurrent("record", move |cx, ()| {
            if let Some(held) = first.lock().unwrap().take() {
                started.send(()).unwrap();
                held.recv_timeout(WAIT).unwrap();
                let answer = cx.with(|mut cx| {
                    let state = cx.data_mut();
                    let chain = Chain::begin(state.identity());
                    let source = Source::Module {
                        caller: state.identity().id(),
                        load: state.load(),
                        chain: &chain,
                    };
                    state
                        .host()
                        .unwrap()
                        .request(&receiver, source, 4, ping_call())
                });
                send.send(answer).unwrap();
            }
            Box::pin(async { Ok(()) })
        })
    });
    let old = command(&host, &a);
    entered.recv_timeout(WAIT).unwrap();
    host.stop(&a);
    assert_eq!(wait(command(&host, &a)), Ok(42));
    resume.send(()).unwrap();
    let answer = result.recv_timeout(WAIT).unwrap();
    assert_eq!(answer.now_or_never(), Some(Err(RequestError::Unavailable)));
    assert_eq!(host.usage(&a).0, 0);
    assert!(!host.running().contains_key(&b));
    drop(old);
}

#[test]
fn a_refused_call_that_panics_leaves_the_host_working() {
    struct Fault;
    impl Drop for Fault {
        fn drop(&mut self) {
            panic!("call cleanup failed");
        }
    }
    let mut files = Files::new();
    let id = files.add("a", PING);
    let limits = Limits {
        unfinished: 1,
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let refused = || {
        let fault = Fault;
        let call: Call<()> = Box::new(move |_, _, _| {
            let _guard = fault;
            Box::pin(async { Ok(((), 0)) })
        });
        assert!(
            catch_unwind(AssertUnwindSafe(|| host.request(
                &id,
                Source::Core,
                0,
                call
            )))
            .is_err()
        );
    };
    assert_eq!(wait(command(&host, &id)), Ok(42));
    host.stop(&id);
    refused();
    let (started, running) = mpsc::channel();
    let first = host.request(&id, Source::User, 0, hold(started));
    let release = running.recv_timeout(WAIT).unwrap();
    refused();
    release.send(()).unwrap();
    assert_eq!(wait(first), Ok(()));
    assert_eq!(wait(command(&host, &id)), Ok(42));
}

pub(super) fn on_wake(answer: &mut Answer<()>, action: impl FnOnce() + Send + 'static) {
    use std::task::{Context, Wake, Waker};

    struct Notify<F>(Mutex<Option<F>>);

    impl<F: FnOnce() + Send> Wake for Notify<F> {
        fn wake(self: Arc<Self>) {
            let action = self.0.lock().unwrap().take();
            if let Some(action) = action {
                action();
            }
        }
    }

    let waker = Waker::from(Arc::new(Notify(Mutex::new(Some(action)))));
    assert!(
        answer
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending()
    );
}

#[test]
fn a_panicking_waker_cannot_change_the_report_after_stop() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let (host, reports) = open(&files);
    let caller = Caller::get(&host, &a);
    let (started, running) = mpsc::channel();
    let mut answer = host.request(&b, caller.source(), 0, hold(started));
    let _held = running.recv_timeout(WAIT).unwrap();
    let (notify, wakes) = mpsc::channel();
    on_wake(&mut answer, move || {
        notify.send(()).unwrap();
        panic!("failed to wake the caller");
    });
    host.stop(&a);
    assert_eq!(wakes.recv_timeout(Duration::ZERO), Ok(()));
    assert_eq!(reports.recv_timeout(WAIT), Ok((a, Ended::Stopped)));
    assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
}

#[test]
fn stopping_a_caller_wakes_its_pending_answer() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let (host, _) = open(&files);
    let caller = Caller::get(&host, &a);
    let (started, running) = mpsc::channel();
    let mut answer = host.request(&b, caller.source(), 0, hold(started));
    let release = running.recv_timeout(WAIT).unwrap();
    let (notify, wakes) = mpsc::channel();
    on_wake(&mut answer, move || notify.send(()).unwrap());
    host.stop(&a);
    assert_eq!(wakes.recv_timeout(Duration::ZERO), Ok(()));
    assert_eq!(answer.now_or_never(), Some(Err(RequestError::Interrupted)));
    release.send(()).unwrap();
}
