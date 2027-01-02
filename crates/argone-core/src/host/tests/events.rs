//! Check manifest subscriptions, delivery and the separate event budget.

use super::loop_wait::LOOP_WAIT;
use super::support::routes::{NETWORK, with_network};
use super::support::{
    Caller, Files, PING, WAIT, command, contract, grant, open, ping_call, wait, without_caller,
};
use crate::host::{Allowance, Call, Ended, Host, Limits, RequestError, Source, engine};
use argone_policy::chain::Chain;
use argone_policy::module::ModuleId;
use argone_policy::registry::Selection;
use futures_channel::oneshot;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

/// The subscriber stays busy until the test drops this event.
pub(super) struct Event {
    receiver: ModuleId,
    chain: Chain,
    missed: bool,
    _release: oneshot::Sender<()>,
}

pub(super) fn send(host: &Host, publisher: &Caller, event: &str, bytes: usize) -> Receiver<Event> {
    let (arrived, events) = mpsc::channel();
    host.publish(
        &contract(event),
        &publisher.id,
        publisher.load,
        &publisher.chain,
        bytes,
        move |missed| {
            let arrived = arrived.clone();
            Box::new(move |cx, _, caller| {
                Box::pin(async move {
                    let (release, held) = oneshot::channel();
                    let event = cx.with(|mut cx| {
                        let state = cx.data_mut();
                        Event {
                            receiver: state.identity().id().clone(),
                            chain: state.take_caller(caller).unwrap(),
                            missed,
                            _release: release,
                        }
                    });
                    arrived.send(event).unwrap();
                    drop(arrived);
                    let _ = held.await;
                    Ok(((), 0))
                })
            })
        },
    )
    .unwrap();
    events
}

fn skipped(events: &Receiver<Event>) {
    assert!(matches!(
        events.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    ));
}

pub(super) fn receive(events: &Receiver<Event>) -> Event {
    let event = events.recv_timeout(WAIT).unwrap();
    skipped(events);
    event
}

fn wait_until_idle(host: &Host, id: &ModuleId) {
    let start = Instant::now();
    while host.available(id) != Limits::default().unfinished || host.inbox_usage(id).0 != 0 {
        assert!(start.elapsed() < LOOP_WAIT, "events did not finish");
        std::thread::park_timeout(Duration::from_millis(1));
    }
}

fn start(limits: Limits) -> (Files, Host, Caller, ModuleId) {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add_with_subscriptions("b", PING, &["changed"]);
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let caller = Caller::get(&host, &a);
    (files, host, caller, b)
}

fn per_publisher(limit: usize) -> Limits {
    Limits {
        events: Allowance {
            requests_per_peer: limit,
            ..Limits::default().events
        },
        ..Limits::default()
    }
}

fn assert_marked_once(host: &Host, caller: &Caller, subscriber: &ModuleId) {
    for missed in [true, false] {
        let event = receive(&send(host, caller, "changed", 1));
        assert_eq!(&event.receiver, subscriber);
        assert_eq!(event.missed, missed);
        drop(event);
        wait_until_idle(host, subscriber);
    }
}

#[test]
fn a_subscription_exists_before_the_module_runs() {
    let mut files = Files::new();
    let id = files.add_with_subscriptions("on", PING, &["changed"]);
    files.add_with_subscriptions("off", PING, &["changed"]);
    let (host, _) = files.open(engine().unwrap(), Limits::default(), |_| Ok(()));
    host.select(&Selection {
        enabled: BTreeSet::from([id.clone()]),
        ..Selection::default()
    });
    let subscriptions = host.subscriptions(&contract("changed"));
    assert_eq!(subscriptions.len(), 1);
    assert_eq!(subscriptions[0].modules().len(), 1);
    assert_eq!(subscriptions[0].modules()[0].id(), &id);
    assert!(host.running().is_empty());
}

#[test]
fn only_listed_events_are_delivered() {
    let (_files, host, caller, b) = start(Limits::default());
    assert!(host.subscriptions(&contract("change")).is_empty());
    skipped(&send(&host, &caller, "change", 1));
    assert!(!host.running().contains_key(&b));
    assert!(!receive(&send(&host, &caller, "changed", 1)).missed);
}

#[test]
fn an_event_nobody_can_receive_is_never_built() {
    let (_files, host, caller, subscriber) = start(per_publisher(1));
    let publish = |name| {
        host.publish_with(
            &contract(name),
            &caller.id,
            caller.load,
            &caller.chain,
            1,
            || -> fn(bool) -> Call<()> { panic!("built an event for nobody") },
        )
    };
    assert_eq!(publish("change"), Ok(()));
    let held = receive(&send(&host, &caller, "changed", 1));
    assert_eq!(held.receiver, subscriber);
    assert_eq!(publish("changed"), Ok(()));
}

#[test]
fn an_event_missing_from_the_publishers_manifest_is_refused() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add_with_subscriptions("b", PING, &["unlisted"]);
    let (host, _) = open(&files);
    let caller = Caller::get(&host, &a);
    assert_refused(&host, &caller, "unlisted");
    assert!(!host.running().contains_key(&b));
}

fn assert_refused(host: &Host, publisher: &Caller, event: &str) {
    let result = host.publish(
        &contract(event),
        &publisher.id,
        publisher.load,
        &publisher.chain,
        1,
        |_| without_caller(Box::new(|_, _| Box::pin(async { Ok(((), 0)) }))),
    );
    assert_eq!(
        result.err().map(|error| error.to_string()).as_deref(),
        Some("a module behind the request lacks a declaration or a grant")
    );
}

fn guarded(requires: bool, reveals: bool) -> (Files, Host, [ModuleId; 3]) {
    let mut files = Files::new();
    let changed = contract("changed");
    let needs = |check| if check { &[NETWORK][..] } else { &[] };
    let publisher = format!(
        "events=[{{name='{changed}',requires={:?},reveals={:?}}}]",
        needs(requires),
        needs(reveals)
    );
    let subscriber = format!("subscriptions=['{changed}']");
    let ids = [
        with_network(&mut files, "a", &publisher),
        with_network(&mut files, "b", &subscriber),
        with_network(&mut files, "c", &subscriber),
    ];
    let (host, _) = open(&files);
    (files, host, ids)
}

#[test]
fn every_module_behind_an_event_needs_its_grants() {
    for (requires, reveals) in [(true, false), (false, true)] {
        let (files, host, [a, b, c]) = guarded(requires, reveals);
        let first = Caller::get(&host, &c);
        let caller = Caller::from_request(&host, &a, first.source());
        for allowed in [[&b, &c], [&a, &b]] {
            grant(&files, &host, &allowed);
            assert_refused(&host, &caller, "changed");
            assert!(!host.running().contains_key(&b));
        }
        grant(&files, &host, &[&a, &b, &c]);
        let events = send(&host, &caller, "changed", 1);
        let received = [(); 2].map(|_| events.recv_timeout(WAIT).unwrap().receiver);
        skipped(&events);
        assert_eq!(BTreeSet::from(received), BTreeSet::from([b, c]));
    }
}

#[test]
fn a_subscriber_without_a_grant_is_skipped_and_learns_nothing() {
    for (requires, reveals) in [(true, false), (false, true)] {
        let (files, host, [a, b, c]) = guarded(requires, reveals);
        let caller = Caller::get(&host, &a);
        grant(&files, &host, &[&a, &c]);
        assert_eq!(receive(&send(&host, &caller, "changed", 1)).receiver, c);
        assert!(!host.running().contains_key(&b));
        grant(&files, &host, &[&a, &b]);
        let next = receive(&send(&host, &caller, "changed", 1));
        assert_eq!(next.receiver, b);
        assert!(!next.missed);
    }
}

#[test]
fn an_unreadable_grants_file_refuses_the_event() {
    let (files, host, [a, b, c]) = guarded(true, true);
    let caller = Caller::get(&host, &a);
    grant(&files, &host, &[&a, &b, &c]);
    std::fs::write(files.grants_path(), "[").unwrap();
    assert_refused(&host, &caller, "changed");
    assert!(!host.running().contains_key(&b));
    assert!(!host.running().contains_key(&c));
}

#[test]
fn a_publisher_missing_from_its_chain_still_needs_its_grants() {
    let (files, host, [a, b, c]) = guarded(true, true);
    let publisher = Caller::get(&host, &a);
    let other = Caller::get(&host, &c);
    let expected = other.chain.pass_to(&publisher.chain.modules()[0]);
    let caller = Caller {
        chain: other.chain,
        ..publisher
    };
    grant(&files, &host, &[&b, &c]);
    assert_refused(&host, &caller, "changed");
    assert!(!host.running().contains_key(&b));
    grant(&files, &host, &[&a, &b, &c]);
    let events = send(&host, &caller, "changed", 1);
    for _ in [&b, &c] {
        let event = events.recv_timeout(WAIT).unwrap();
        assert_eq!(&event.chain.modules()[..2], expected.modules());
    }
    skipped(&events);
}

#[cfg(unix)]
mod changes_during_grant_reads {
    use super::super::support::within;
    use super::{
        Caller, Files, Host, RequestError, Selection, WAIT, contract, grant, guarded, receive,
        send, without_caller,
    };
    use std::collections::BTreeSet;
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::process::Command;
    use std::sync::mpsc::{self, Receiver};
    use std::thread;

    /// Opening the writing end of the FIFO waits for the host to open the reading end.
    fn hold_next_read(files: &Files) -> Receiver<File> {
        let path = files.grants_path();
        let pipe = path.with_extension("pipe");
        assert!(
            Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        fs::rename(pipe, &path).unwrap();
        let (opened, held) = mpsc::channel();
        thread::spawn(move || opened.send(OpenOptions::new().write(true).open(path).unwrap()));
        held
    }

    /// Replace the FIFO before releasing the reader so the next check opens a regular file.
    fn restore(files: &Files, text: &[u8]) {
        let path = files.grants_path();
        let next = path.with_extension("next");
        fs::write(&next, text).unwrap();
        fs::rename(next, path).unwrap();
    }

    #[test]
    fn a_publisher_that_ends_during_the_reads_cannot_publish() {
        let results = [Host::stop, Host::restart].map(|end| {
            let (files, host, [a, b, c]) = guarded(true, true);
            let caller = Caller::get(&host, &a);
            grant(&files, &host, &[&a, &b, &c]);
            let text = fs::read(files.grants_path()).unwrap();
            within(move || {
                thread::scope(|scope| {
                    let held = hold_next_read(&files);
                    let publish = scope.spawn(|| {
                        host.publish(
                            &contract("changed"),
                            &a,
                            caller.load,
                            &caller.chain,
                            1,
                            |_| without_caller(Box::new(|_, _| Box::pin(async { Ok(((), 0)) }))),
                        )
                    });
                    let mut writer = held.recv_timeout(WAIT).unwrap();
                    restore(&files, &text);
                    end(&host, &a);
                    writer.write_all(&text).unwrap();
                    drop(writer);
                    let result = publish.join().unwrap();
                    let running = host.running();
                    (result, running.contains_key(&b), running.contains_key(&c))
                })
            })
        });
        assert_eq!(results, [(Err(RequestError::Unavailable), false, false); 2]);
    }

    #[test]
    fn a_subscriber_turned_on_during_the_reads_gets_nothing() {
        let (files, host, [a, b, c]) = guarded(true, true);
        grant(&files, &host, &[&a, &c]);
        let text = fs::read(files.grants_path()).unwrap();
        let mut selection = Selection {
            enabled: BTreeSet::from([a.clone(), c.clone()]),
            ..Selection::default()
        };
        host.select(&selection);
        let caller = Caller::get(&host, &a);
        within(move || {
            thread::scope(|scope| {
                let first = hold_next_read(&files);
                let publish = scope.spawn(|| send(&host, &caller, "changed", 1));
                let mut publisher = first.recv_timeout(WAIT).unwrap();
                let second = hold_next_read(&files);
                publisher.write_all(&text).unwrap();
                drop(publisher);

                let mut subscriber = second.recv_timeout(WAIT).unwrap();
                restore(&files, &text);
                selection.enabled.insert(b.clone());
                host.select(&selection);
                subscriber.write_all(&text).unwrap();
                drop(subscriber);
                assert_eq!(receive(&publish.join().unwrap()).receiver, c);
                assert!(!host.running().contains_key(&b));
            })
        });
    }
}

#[test]
fn an_event_starts_its_subscriber() {
    let (_files, host, caller, b) = start(Limits::default());
    let event = receive(&send(&host, &caller, "changed", 1));
    let subscriber = host.subscriptions(&contract("changed"));
    assert_eq!(event.receiver, b);
    assert_eq!(
        event.chain,
        caller.chain.pass_to(&subscriber[0].modules()[0])
    );
    assert!(!event.missed);
    assert!(host.running()[&b].1);
}

#[test]
fn a_refused_thread_does_not_stop_delivery_to_another_subscriber() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add_with_subscriptions("b", PING, &["changed"]);
    let c = files.add_with_subscriptions("c", PING, &["changed"]);
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), |_| Ok(()));
    let caller = Caller::get(&host, &a);
    crate::host::module::REFUSAL.set(Some("no\nthread"));
    let events = send(&host, &caller, "changed", 1);
    assert_eq!(
        reports.recv_timeout(Duration::ZERO),
        Ok((b.clone(), Ended::Failed("no thread".into())))
    );
    assert_eq!(
        reports.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
    assert!(!host.running().contains_key(&b));
    assert_eq!(host.subscriptions(&contract("changed")).len(), 1);
    assert_eq!(receive(&events).receiver, c);
}

#[test]
fn an_event_does_not_restart_a_failed_subscriber() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add_with_subscriptions("b", PING, &["changed"]);
    files.add_with_subscriptions("c", PING, &["hold"]);
    let limits = Limits {
        total_event_bytes: 24,
        ..Limits::default()
    };
    let (host, reports) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let caller = Caller::get(&host, &a);
    let failed = host.request::<()>(
        &b,
        Source::User,
        0,
        Box::new(|_, _, _| Box::pin(async { wasmtime::bail!("failed") })),
    );
    assert_eq!(wait(failed), Err(RequestError::Interrupted));
    assert_eq!(
        reports.recv_timeout(WAIT),
        Ok((b.clone(), Ended::Failed("failed".into())))
    );
    assert!(host.subscriptions(&contract("changed")).is_empty());
    let _held = receive(&send(&host, &caller, "hold", 16));
    skipped(&send(&host, &caller, "changed", 5));
    assert!(!host.running().contains_key(&b));
    assert_eq!(wait(command(&host, &b)), Ok(42));
    assert!(!receive(&send(&host, &caller, "changed", 1)).missed);
}

#[test]
fn one_publisher_cannot_stop_a_subscriber() {
    let (_files, host, caller, b) = start(Limits::default());
    let held: Vec<_> = (0..64)
        .map(|_| receive(&send(&host, &caller, "changed", 1)))
        .collect();
    skipped(&send(&host, &caller, "changed", 1));
    assert_eq!(wait(command(&host, &b)), Ok(42));
    drop(held);
    wait_until_idle(&host, &b);
    assert_marked_once(&host, &caller, &b);
}

#[test]
fn other_publishers_still_reach_a_subscriber() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let c = files.add_with_subscriptions("c", PING, &["changed"]);
    let (host, _) = files.open(engine().unwrap(), Limits::default(), |_| Ok(()));
    let first = Caller::get(&host, &a);
    let second = Caller::get(&host, &b);
    let _hold = receive(&send(&host, &first, "changed", 4 << 20));
    skipped(&send(&host, &first, "changed", 1));
    let event = receive(&send(&host, &second, "changed", 4 << 20));
    assert_eq!(event.receiver, c);
    assert!(event.missed);
}

#[test]
fn a_full_subscriber_does_not_cut_off_the_others() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add_with_subscriptions("b", PING, &["changed", "hold"]);
    let c = files.add_with_subscriptions("c", PING, &["changed"]);
    let (host, _) = files.open(engine().unwrap(), per_publisher(1), |_| Ok(()));
    let caller = Caller::get(&host, &a);
    let held = receive(&send(&host, &caller, "hold", 1));
    assert_eq!(held.receiver, b);
    let event = receive(&send(&host, &caller, "changed", 1));
    assert_eq!(event.receiver, c);
    assert!(!event.missed);
}

#[test]
fn silent_subscribers_do_not_block_requests() {
    let mut files = Files::new();
    let a = files.add_with_subscriptions("a", PING, &["changed"]);
    let b = files.add_with_subscriptions("b", PING, &["changed"]);
    let limits = Limits {
        total_event_bytes: 32,
        events: Allowance {
            bytes: 16,
            ..Limits::default().events
        },
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let caller = Caller::get(&host, &a);
    let events = send(&host, &caller, "changed", 16);
    let _held = [(); 2].map(|_| events.recv_timeout(WAIT).unwrap());
    for id in [&a, &b] {
        assert_eq!(host.inbox_usage(id), (1, 16, 0));
    }
    skipped(&send(&host, &caller, "changed", 1));
    for source in [caller.source(), Source::User] {
        assert_eq!(
            wait(host.request(&b, source, (32 << 20) - 4, ping_call())),
            Ok(42)
        );
    }
}

#[test]
fn an_event_over_the_limit_is_refused() {
    let (_files, host, caller, b) = start(Limits::default());
    for event in ["changed", "unlisted"] {
        assert_eq!(
            host.publish(
                &contract(event),
                &caller.id,
                caller.load,
                &caller.chain,
                (4 << 20) + 1,
                |_| panic!("oversize event reached a subscriber")
            ),
            Err(RequestError::TooLarge)
        );
    }
    assert!(!host.running().contains_key(&b));
    assert!(!receive(&send(&host, &caller, "changed", 4 << 20)).missed);
}

#[test]
fn an_event_skips_a_receiver_at_its_limit() {
    let mut files = Files::new();
    let b = files.add_with_subscriptions("b", PING, &["changed"]);
    let ids: Vec<_> = (0..9)
        .map(|i| files.add(&format!("sender{i}"), PING))
        .collect();
    let limits = Limits {
        events: Allowance {
            requests: 513,
            ..Limits::default().events
        },
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let mut held = Vec::new();
    for id in &ids[..8] {
        let caller = Caller::get(&host, id);
        for _ in 0..64 {
            held.push(receive(&send(&host, &caller, "changed", 1)));
        }
    }
    let last = Caller::get(&host, &ids[8]);
    assert_eq!(host.available(&b), 0);
    skipped(&send(&host, &last, "changed", 1));
    drop(held);
    wait_until_idle(&host, &b);
    assert_marked_once(&host, &last, &b);
}

#[test]
fn a_restarted_subscriber_has_no_missed_events() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add_with_subscriptions("b", PING, &["changed"]);
    let (host, reports) = files.open(engine().unwrap(), per_publisher(1), |_| Ok(()));
    let caller = Caller::get(&host, &a);
    let held = receive(&send(&host, &caller, "changed", 1));
    skipped(&send(&host, &caller, "changed", 1));
    host.stop(&b);
    drop(held);
    assert_eq!(reports.recv_timeout(WAIT), Ok((b.clone(), Ended::Stopped)));
    assert_eq!(host.inbox_usage(&b).0, 0);
    assert_eq!(wait(command(&host, &b)), Ok(42));
    assert!(!receive(&send(&host, &caller, "changed", 1)).missed);
}

#[test]
fn a_queued_event_reports_a_later_event_that_was_skipped() {
    let (_files, host, caller, b) = start(per_publisher(1));
    let (started, running) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let answer = host.request(
        &b,
        Source::User,
        0,
        without_caller(Box::new(move |_, _| {
            started.send(()).unwrap();
            held.recv_timeout(WAIT).unwrap();
            Box::pin(async { Ok(((), 0)) })
        })),
    );
    running.recv_timeout(WAIT).unwrap();
    let queued = send(&host, &caller, "changed", 1);
    skipped(&send(&host, &caller, "changed", 1));
    release.send(()).unwrap();
    assert_eq!(wait(answer), Ok(()));
    assert!(receive(&queued).missed);
    wait_until_idle(&host, &b);
    assert!(!receive(&send(&host, &caller, "changed", 1)).missed);
}

#[test]
fn a_faulty_event_call_ends_only_its_subscriber() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add_with_subscriptions("b", PING, &["changed"]);
    let c = files.add_with_subscriptions("c", PING, &["changed"]);
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), |_| Ok(()));
    let caller = Caller::get(&host, &a);
    let first = AtomicBool::new(true);
    let (send, received) = mpsc::channel();
    let result = host.publish(
        &contract("changed"),
        &a,
        caller.load,
        &caller.chain,
        1,
        move |_| {
            if first.swap(false, Ordering::Relaxed) {
                panic!("failed to build the call");
            }
            let send = send.clone();
            without_caller(Box::new(move |cx, _| {
                let id = cx.with(|mut cx| cx.data_mut().identity().id().clone());
                send.send(id).unwrap();
                Box::pin(async { Ok(((), 0)) })
            }))
        },
    );
    assert_eq!(result, Ok(()));
    let delivered = received.recv_timeout(WAIT).unwrap();
    assert_eq!(
        received.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    );
    let (failed, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(end, Ended::Failed("A host function panicked.".into()));
    assert_eq!(BTreeSet::from([delivered, failed]), BTreeSet::from([b, c]));
    assert_eq!(
        reports.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
}

#[test]
fn the_next_event_says_some_were_missed() {
    let (_files, host, caller, b) = start(Limits {
        callers: 1,
        ..Limits::default()
    });
    let (release, held) = oneshot::channel();
    let (started, running) = mpsc::channel();
    let answer = host.request(
        &b,
        Source::User,
        0,
        Box::new(move |cx, _, handle| {
            Box::pin(async move {
                started.send(()).unwrap();
                held.await.unwrap();
                cx.with(|mut cx| cx.data_mut().take_caller(handle))?;
                Ok(((), 0))
            })
        }),
    );
    running.recv_timeout(WAIT).unwrap();
    skipped(&send(&host, &caller, "changed", 1));
    release.send(()).unwrap();
    assert_eq!(wait(answer), Ok(()));
    assert_marked_once(&host, &caller, &b);
}

#[test]
fn a_skipped_event_starts_nothing() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    files.add_with_subscriptions("b", PING, &["hold"]);
    let c = files.add_with_subscriptions("c", PING, &["changed"]);
    let limits = Limits {
        total_event_bytes: 24,
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let caller = Caller::get(&host, &a);
    let held = receive(&send(&host, &caller, "hold", 16));
    skipped(&send(&host, &caller, "changed", 5));
    assert!(!host.running().contains_key(&c));
    let b = held.receiver.clone();
    drop(held);
    wait_until_idle(&host, &b);
    assert_marked_once(&host, &caller, &c);
}

#[test]
fn an_old_run_cannot_publish_after_a_restart() {
    let (_files, host, first, b) = start(Limits::default());
    host.stop(&first.id);
    let current = Caller::get(&host, &first.id);
    for size in [1, usize::MAX] {
        assert_eq!(
            host.publish(
                &contract("changed"),
                &first.id,
                first.load,
                &first.chain,
                size,
                |_| panic!("stale event reached a subscriber")
            ),
            Err(RequestError::Unavailable)
        );
    }
    assert!(!host.running().contains_key(&b));
    assert!(!receive(&send(&host, &current, "changed", 1)).missed);
}

#[test]
fn an_event_after_a_call_back_counts_for_its_publisher() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let c = files.add_with_subscriptions("c", PING, &["changed"]);
    let (host, _) = files.open(engine().unwrap(), per_publisher(1), |_| Ok(()));
    let first = Caller::get(&host, &a);
    let middle = Caller::from_request(&host, &b, first.source());
    let again = Caller::from_request(&host, &a, middle.source());
    let held = receive(&send(&host, &again, "changed", 1));
    assert_eq!(
        held.chain
            .modules()
            .iter()
            .map(|m| m.id())
            .collect::<Vec<_>>(),
        [&a, &b, &c]
    );
    skipped(&send(&host, &first, "changed", 1));
    assert!(receive(&send(&host, &middle, "changed", 1)).missed);
}

#[test]
fn one_publisher_can_fill_the_shared_half() {
    let mut files = Files::new();
    let a = files.add("a", PING);
    let b = files.add("b", PING);
    let c = files.add_with_subscriptions("c", PING, &["hold"]);
    let d = files.add_with_subscriptions("d", PING, &["changed"]);
    let limits = Limits {
        total_event_bytes: 32,
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    let first = Caller::get(&host, &a);
    let second = Caller::get(&host, &b);
    // Four inboxes keep four bytes each and share the remaining 16.
    let held = receive(&send(&host, &first, "hold", 20));
    skipped(&send(&host, &second, "changed", 5));
    assert!(receive(&send(&host, &second, "changed", 4)).missed);
    drop(held);
    wait_until_idle(&host, &c);
    wait_until_idle(&host, &d);
    let small = receive(&send(&host, &second, "changed", 4));
    let large = receive(&send(&host, &second, "changed", 5));
    assert!(!small.missed && !large.missed);
}
