//! Distinguish waits, occupied places and time spent polling a module.

use super::loop_wait::LOOP_WAIT;
use super::support::{
    Caller, Files, LOOP, PING, WAIT, command, ping_call, report_while_ticking, wait,
};
use super::{answers_first, events, table};
use crate::host::{
    Activity, Answer, Ended, Host, Limits, RequestError, Source, engine, engine_with_manual_ticks,
};
use argone_policy::module::ModuleId;
use argone_policy::registry::Selection;
use futures_channel::oneshot;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

fn open(files: &Files) -> (Host, impl Fn()) {
    let (clock, tick) = engine_with_manual_ticks().unwrap();
    let (host, _) = files.open(clock, Limits::default(), |_| Ok(()));
    (host, tick)
}

fn activity(host: &Host, id: &ModuleId) -> Activity {
    host.activity()
        .into_iter()
        .find(|a| &a.module == id)
        .unwrap()
}

fn hold(host: &Host, id: &ModuleId, source: Source<'_>) -> (Answer<()>, oneshot::Sender<()>) {
    let (started, running) = mpsc::channel();
    let answer = host.request(id, source, 0, table::hold(started));
    (answer, running.recv_timeout(WAIT).unwrap())
}

fn until(mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < LOOP_WAIT, "activity did not change");
        thread::park_timeout(Duration::from_millis(1));
    }
}

#[test]
fn an_unanswered_request_ages() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, tick) = open(&files);
    assert!(host.activity().is_empty());
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(activity(&host, &id).oldest_unanswered, None);
    tick();
    let (answer, release) = hold(&host, &id, Source::User);
    let age = || activity(&host, &id).oldest_unanswered;
    assert_eq!(age(), Some(Duration::ZERO));
    for _ in 0..30 {
        tick();
    }
    assert_eq!(age(), Some(Duration::from_secs(3)));
    release.send(()).unwrap();
    assert_eq!(wait(answer), Ok(()));
    assert_eq!(age(), None);
    assert_eq!(activity(&host, &id).unfinished, 0);
    host.stop(&id);
    assert!(host.activity().is_empty());
}

#[test]
fn the_oldest_request_counts() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, tick) = open(&files);
    let (first, release) = hold(&host, &id, Source::User);
    tick();
    let (_second, _resume) = hold(&host, &id, Source::Core);
    tick();
    assert_eq!(
        activity(&host, &id).oldest_unanswered,
        Some(Duration::from_millis(200))
    );
    release.send(()).unwrap();
    assert_eq!(wait(first), Ok(()));
    assert_eq!(
        activity(&host, &id).oldest_unanswered,
        Some(Duration::from_millis(100))
    );
}

#[test]
fn a_request_nobody_waits_for_has_no_age() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let (host, tick) = open(&files);
    let caller = Caller::get(&host, &a);
    let (answer, _held) = hold(&host, &b, caller.source());
    drop(answer);
    tick();
    let receiver = activity(&host, &b);
    assert_eq!(receiver.oldest_unanswered, None);
    assert_eq!(receiver.unfinished, 1);
    assert!(!receiver.at_limit);
    assert!(activity(&host, &a).waiting_for.is_empty());
}

#[test]
fn a_full_module_is_named() {
    let mut files = Files::new();
    let id = files.add("early", &answers_first::component());
    let (started, waiting) = mpsc::channel();
    let (clock, tick) = engine_with_manual_ticks().unwrap();
    let limits = Limits {
        unfinished: 1,
        ..Limits::default()
    };
    let (host, _) = files.open(clock, limits, move |linker| {
        let started = started.clone();
        linker.root().func_wrap_concurrent("record", move |_, ()| {
            let (resume, paused) = oneshot::channel();
            started.send(resume).unwrap();
            Box::pin(async move {
                let _ = paused.await;
                Ok(())
            })
        })
    });
    let answer = command(&host, &id);
    let resume = waiting.recv_timeout(WAIT).unwrap();
    assert_eq!(wait(answer), Ok(42));
    tick();
    let busy = activity(&host, &id);
    assert_eq!(busy.oldest_unanswered, None);
    assert_eq!(busy.unfinished, 1);
    assert!(busy.at_limit);
    assert_eq!(wait(command(&host, &id)), Err(RequestError::Busy));
    resume.send(()).unwrap();
    until(|| activity(&host, &id).unfinished == 0);
    assert!(!activity(&host, &id).at_limit);
}

#[test]
fn events_alone_can_fill_a_module() {
    let mut files = Files::new();
    let id = files.add_with_subscriptions("listener", PING, &["changed"]);
    let publishers: Vec<_> = (0..8)
        .map(|i| files.add(&format!("sender{i}"), PING))
        .collect();
    let (host, tick) = open(&files);
    let mut held = Vec::new();
    for publisher in &publishers {
        let caller = Caller::get(&host, publisher);
        for _ in 0..64 {
            held.push(events::receive(&events::send(&host, &caller, "changed", 1)));
        }
    }
    tick();
    let busy = activity(&host, &id);
    assert_eq!(busy.unfinished, 512);
    assert!(busy.at_limit);
    assert_eq!(busy.oldest_unanswered, None);
    assert!(host.activity().iter().all(|a| a.waiting_for.is_empty()));
    assert_eq!(wait(command(&host, &id)), Err(RequestError::Busy));
    drop(held.pop());
    until(|| activity(&host, &id).unfinished == 511);
    assert!(!activity(&host, &id).at_limit);
    assert_eq!(wait(command(&host, &id)), Ok(42));
}

#[test]
fn a_waiting_module_names_the_one_it_waits_for() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let c = files.add("c", PING);
    let (host, tick) = open(&files);
    let first = Caller::get(&host, &a);
    let (_user, _held) = hold(&host, &a, Source::User);
    let (one, _one) = hold(&host, &b, first.source());
    let (two, _two) = hold(&host, &b, first.source());
    tick();
    let age = Some(Duration::from_millis(100));
    assert_eq!(activity(&host, &a).oldest_unanswered, age);
    assert_eq!(activity(&host, &b).oldest_unanswered, age);
    assert_eq!(activity(&host, &a).waiting_for, std::slice::from_ref(&b));
    assert!(activity(&host, &b).waiting_for.is_empty());
    drop((one, two));
    let middle = Caller::from_request(&host, &b, first.source());
    let again = Caller::from_request(&host, &a, middle.source());
    let (_answer, _release) = hold(&host, &c, again.source());
    assert_eq!(activity(&host, &a).waiting_for, [c]);
    assert!(activity(&host, &b).waiting_for.is_empty());
}

#[test]
fn a_restarted_caller_has_no_old_waits() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let (host, tick) = open(&files);
    let caller = Caller::get(&host, &a);
    let (answer, _release) = hold(&host, &b, caller.source());
    host.restart(&a);
    tick();
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
    assert!(activity(&host, &a).waiting_for.is_empty());
    assert_eq!(activity(&host, &b).unfinished, 1);
    assert_eq!(activity(&host, &b).oldest_unanswered, None);
}

#[test]
fn a_restart_in_a_waker_ignores_waits_from_the_old_run() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let (host, _tick) = open(&files);
    let caller = Caller::get(&host, &a);
    let (mut first, _one) = hold(&host, &b, caller.source());
    let (second, _two) = hold(&host, &b, caller.source());
    let (send, readings) = mpsc::channel();
    let restart = host.clone();
    table::on_wake(&mut first, move || {
        let answer = command(&restart, &caller.id);
        send.send((answer, restart.activity())).unwrap();
    });
    host.stop(&a);
    let (answer, snapshot) = readings.recv_timeout(Duration::ZERO).unwrap();
    let source = snapshot.iter().find(|entry| entry.module == a).unwrap();
    let target = snapshot.iter().find(|entry| entry.module == b).unwrap();
    assert!(source.waiting_for.is_empty());
    assert_eq!(target.oldest_unanswered, None);
    assert_eq!(target.unfinished, 2);
    assert_eq!(wait(second), Err(RequestError::Interrupted));
    assert_eq!(wait(answer), Ok(42));
}

#[test]
fn a_refused_handle_leaves_no_wait() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let (clock, _) = engine_with_manual_ticks().unwrap();
    let limits = Limits {
        callers: 1,
        ..Limits::default()
    };
    let (host, _) = files.open(clock, limits, |_| Ok(()));
    let caller = Caller::get(&host, &a);
    // Leave the only caller handle in the store until restart.
    assert_eq!(
        wait(host.request(
            &b,
            Source::User,
            0,
            Box::new(|_, _, _| { Box::pin(async { Ok(((), 0)) }) })
        )),
        Ok(())
    );
    assert_eq!(
        wait(host.request(&b, caller.source(), 1, ping_call())),
        Err(RequestError::Busy)
    );
    assert!(activity(&host, &a).waiting_for.is_empty());
    assert_eq!(activity(&host, &b).oldest_unanswered, None);
    assert_eq!(activity(&host, &b).unfinished, 0);
    host.restart(&b);
    assert_eq!(wait(command(&host, &b)), Ok(42));
}

#[test]
fn computing_time_grows_while_it_computes() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, tick) = open(&files);
    let (entered, running) = mpsc::channel();
    let (resume, working) = mpsc::channel();
    let (paused, waiting) = mpsc::channel();
    let (release, held) = oneshot::channel();
    let answer = host.request(
        &id,
        Source::User,
        0,
        Box::new(move |cx, _, caller| {
            Box::pin(async move {
                cx.with(|mut cx| cx.data_mut().take_caller(caller))?;
                entered.send(()).unwrap();
                working.recv_timeout(WAIT).unwrap();
                paused.send(()).unwrap();
                held.await.unwrap();
                Ok(((), 0))
            })
        }),
    );
    running.recv_timeout(WAIT).unwrap();
    let computing = || activity(&host, &id).computing;
    let first = computing();
    until(|| computing() > first);
    let before_wait = computing();
    resume.send(()).unwrap();
    waiting.recv_timeout(WAIT).unwrap();
    let mut last = None;
    until(|| {
        let current = computing();
        last.replace(current) == Some(current)
    });
    let last = last.unwrap();
    assert!(last >= before_wait);
    for _ in 0..30 {
        tick();
    }
    assert_eq!(computing(), last);
    release.send(()).unwrap();
    assert_eq!(wait(answer), Ok(()));
}

#[test]
fn activity_answers_while_a_module_loops() {
    let mut files = Files::new();
    let id = files.add("loop", LOOP);
    let (clock, tick) = engine_with_manual_ticks().unwrap();
    let (entered, running) = mpsc::channel();
    let (host, reports) = files.open(clock, Limits::default(), move |linker| {
        let entered = entered.clone();
        linker.root().func_wrap("started", move |_, ()| {
            entered.send(()).unwrap();
            Ok(())
        })
    });
    let answer = command(&host, &id);
    running.recv_timeout(WAIT).unwrap();
    tick();
    let (send, result) = mpsc::channel();
    let reader = host.clone();
    thread::spawn(move || send.send(reader.activity()).unwrap());
    let snapshot = result.recv_timeout(LOOP_WAIT).unwrap();
    assert_eq!(snapshot.len(), 1);
    assert_eq!(
        snapshot[0].oldest_unanswered,
        Some(Duration::from_millis(100))
    );
    host.stop(&id);
    assert_eq!(
        report_while_ticking(&reports, LOOP_WAIT, tick),
        Ok((id, Ended::Stopped))
    );
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
}

#[test]
fn restart_replaces_a_silent_module() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, tick) = open(&files);
    let (answer, _release) = hold(&host, &id, Source::User);
    let first = host.running()[&id].0;
    tick();
    host.restart(&id);
    assert_ne!(host.running()[&id].0, first);
    assert_eq!(wait(command(&host, &id)), Ok(42));
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
    assert_eq!(activity(&host, &id).oldest_unanswered, None);
    host.select(&Selection::default());
    host.restart(&id);
    assert!(host.activity().is_empty());
}

#[test]
fn a_loading_module_is_marked() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (clock, tick) = engine_with_manual_ticks().unwrap();
    let (host, _, loading, resume) = table::hold_first_load(&files, clock);
    let answer = command(&host, &id);
    loading.recv_timeout(WAIT).unwrap();
    tick();
    let loading = activity(&host, &id);
    assert!(loading.loading);
    assert_eq!(loading.oldest_unanswered, Some(Duration::from_millis(100)));
    resume.send(()).unwrap();
    assert_eq!(wait(answer), Ok(42));
    assert!(!activity(&host, &id).loading);
}

#[test]
fn the_real_ticker_ages_a_silent_request() {
    let mut files = Files::new();
    let id = files.add("a", PING);
    let (host, _) = files.open(engine().unwrap(), Limits::default(), |_| Ok(()));
    let (_answer, _release) = hold(&host, &id, Source::User);
    until(|| {
        activity(&host, &id)
            .oldest_unanswered
            .is_some_and(|age| !age.is_zero())
    });
}
