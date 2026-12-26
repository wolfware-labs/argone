//! Check a workbench's module files, runs and reports.

use super::support::{ASYNC, Files, LOOP, PING, Reports, WAIT, command, wait};
use crate::host::{Ended, Host, Limits, RequestError, engine};
use argone_policy::module::ModuleId;
use argone_policy::module_file::FileError;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

fn open(files: &Files) -> (Host, Reports) {
    files.open(engine().unwrap(), Limits::default(), |_| Ok(()))
}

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
    let good = files.add("good", PING);
    let other = files.add("other", &PING.replace("i32.const 42", "f32.const 42"));
    let bad: ModuleId = "test.bad".parse().unwrap();
    let wrong = files.paths.remove(&other).unwrap();
    files.paths.insert(bad.clone(), wrong);
    let (send, reports) = mpsc::channel();
    let (host, errors) = Host::new(
        engine().unwrap(),
        files.paths.clone(),
        &BTreeSet::from([good.clone(), bad.clone()]),
        Limits::default(),
        |_| Ok(()),
        move |id, _| send.send(id.clone()).unwrap(),
    );
    assert!(
        matches!(&errors[..], [(id, FileError::WrongId{expected, found})]
        if id == &bad && expected == id && found == &other)
    );
    assert_eq!(wait(command(&host, &bad)), Err(RequestError::Unavailable));
    assert!(host.running().is_empty());
    assert_eq!(host.providers("ping"), std::slice::from_ref(&good));
    assert_eq!(wait(command(&host, &good)), Ok(42));
    host.stop(&good);
    assert_eq!(reports.recv_timeout(WAIT), Ok(good));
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
        files.paths.clone(),
        &BTreeSet::new(),
        Limits::default(),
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
    host.set_enabled(&BTreeSet::from([id.clone()]));
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

fn hold_first_load(files: &Files) -> (Host, Reports, Receiver<()>, Sender<()>) {
    let (entered, loading) = mpsc::channel();
    let (resume, held) = mpsc::channel();
    let held = Mutex::new(held);
    let count = AtomicUsize::new(0);
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), move |_| {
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
    host.set_enabled(&BTreeSet::new());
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
    let id = files.add("a", PING);
    let (host, reports, loading, resume) = hold_first_load(&files);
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
    assert_eq!(host.providers("ping"), std::slice::from_ref(&id));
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
fn manifests_are_there_before_any_module_runs() {
    let mut files = Files::new();
    let b = files.add("b", PING);
    files.add("off", PING);
    let a = files.add("a", PING);
    let (host, _) = open(&files);
    host.set_enabled(&BTreeSet::from([a.clone(), b.clone()]));
    let ids: Vec<_> = host.manifests().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, [a, b]);
    assert_eq!(host.providers("ping"), ids);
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
        files.paths.clone(),
        &BTreeSet::from([id.clone()]),
        Limits::default(),
        |_| Ok(()),
        move |id, end| {
            let host = receive.lock().unwrap().recv_timeout(WAIT).unwrap();
            assert_eq!(host.manifests()[0].id, *id);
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
