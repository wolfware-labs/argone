//! Exercise the contract router with two independent module stores.

use super::contracts::{LARGE_WAIT, keep, run_with_limit};
use super::support::routes::{NETWORK, NO_NEEDS, NOTES, Observed, Pair, VALUES, provider, sender};
use super::support::{
    Caller, Files, PING, WAIT, command, in_background, number_call, open, ping_with_exports,
    resource_imports, wait, while_changing, within_limit, without_caller,
};
use crate::host::shape::size;
use crate::host::{Allowance, Ended, Host, Limits, RequestError, Source};
use argone_policy::module::{Identity, ModuleId, Owner};
use argone_policy::signature::{PublicKey, attach, signed_message};
use ed25519_dalek::{Signer, SigningKey};
use futures_channel::oneshot;
use futures_executor::block_on;
use std::collections::BTreeSet;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;
use wasmtime::component::Val;

impl Pair {
    fn run(&self, name: &str) -> Result<(), String> {
        run_with_limit(&self.host, &self.sender, name, WAIT)
    }

    fn calls(&self) -> u32 {
        calls(&self.host, &self.provider)
    }

    fn identity(&self, id: &ModuleId) -> Identity {
        self.host
            .manifests()
            .into_iter()
            .find(|(owner, _)| owner.id() == id)
            .unwrap()
            .0
    }

    fn check_alive(&self, expected: u32) {
        for id in [&self.sender, &self.provider] {
            let count = without_caller(Box::new(|cx, _| {
                Box::pin(async move {
                    let count = cx.with(|mut store| store.data_mut().callers.len());
                    Ok((count, 0))
                })
            }));
            assert_eq!(
                wait(self.host.request(id, Source::Core, 0, count)),
                Ok(0),
                "{id}"
            );
        }
        assert_eq!(self.run("alive"), Ok(()));
        assert_eq!(self.calls(), expected);
        assert_eq!(self.host.usage(&self.sender).0, 0);
        assert_eq!(self.host.usage(&self.sender).1, 0);
    }
}

fn calls(host: &Host, id: &ModuleId) -> u32 {
    wait(host.run_command(id, "calls"))
        .unwrap()
        .unwrap_err()
        .parse()
        .unwrap()
}

fn observed(limits: Limits, reveals: bool) -> (Pair, Receiver<Observed>) {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let needs = (false, reveals);
    let provider = provider(&mut files, "test.provider", needs, needs);
    Pair::open(files, sender, provider, limits)
}

/// On a busy machine, 65,536 one-byte writes in one poll can reach the default limit.
/// `while_bytes_move` still ends a test whose stream stops.
fn no_tick_limit() -> Limits {
    Limits {
        ticks: u64::MAX,
        ..Limits::default()
    }
}

#[test]
fn an_import_can_define_its_own_resource() {
    let mut files = Files::new();
    let component = ping_with_exports(
        r#"(import "argone:test/things@0.1.0" (instance (export "handle" (type (sub resource)))))"#,
    );
    let id = files.add("things", &component);
    let (host, _) = open(&files);
    assert_eq!(wait(command(&host, &id)), Ok(42));
}

#[test]
fn a_call_can_use_an_interface_that_defines_and_reuses_resources() {
    let mut files = Files::new();
    let sender = files.add("caller", &resource_imports());
    let provider = provider(&mut files, "test.provider", NO_NEEDS, NO_NEEDS);
    let (pair, _) = Pair::open(files, sender, provider, Limits::default());
    let answer = pair
        .host
        .request(&pair.sender, Source::User, 0, number_call("call"));
    assert_eq!(wait(answer), Ok(42));
    assert_eq!(pair.calls(), 1);
}

#[test]
fn a_call_reaches_the_other_module() {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let provider = provider(&mut files, "test.provider", NO_NEEDS, NO_NEEDS);
    let third = files.add("third", PING);
    let (pair, observed) = Pair::open(files, sender, provider, Limits::default());
    let first = pair.identity(&pair.sender);
    let last = pair.identity(&pair.provider);
    let answer = pair.host.run_command(&pair.sender, "inspect");
    let (chain, resume) = observed.recv_timeout(WAIT).unwrap();
    assert_eq!(chain.modules(), [first.clone(), last.clone()]);
    resume.send(()).unwrap();
    assert_eq!(wait(answer), Ok(Ok(())));

    let third = Caller::get(&pair.host, &third);
    keep(&pair.host, &pair.sender, &third);
    let answer = pair.host.run_command(&pair.sender, "use-kept");
    let (chain, resume) = observed.recv_timeout(WAIT).unwrap();
    assert_eq!(chain.modules(), [pair.identity(&third.id), first, last]);
    resume.send(()).unwrap();
    assert_eq!(wait(answer), Ok(Ok(())));
    pair.check_alive(2);
}

#[test]
fn a_refusal_from_a_module_reads_as_interrupted() {
    let pair = Pair::new(false, false);
    for (index, (name, error)) in [
        ("refuse", "Refusal::Interrupted"),
        ("first", "first Refusal::Interrupted"),
        ("second", "first Refusal::Interrupted"),
        ("message", "a plain error"),
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(pair.run(name), Err((*error).into()));
        pair.check_alive(index as u32 + 1);
    }
    pair.run("data").unwrap();
    pair.check_alive(5);
}

#[test]
fn two_modules_call_each_other() {
    let pair = Pair::new(false, false);
    pair.select_sender();
    pair.run("bounce").unwrap();
    pair.check_alive(1);
}

#[test]
fn the_largest_messages_cross_twice() {
    let pair = Pair::new(false, false);
    let run = |name| run_with_limit(&pair.host, &pair.sender, name, LARGE_WAIT);
    for round in 1..=2 {
        run("count").unwrap();
        run("entries").unwrap();
        assert_eq!(run("too-many"), Err("too-large".into()));
        assert_eq!(run("extra-entry"), Err("too-large".into()));
        pair.check_alive(round * 2);
    }
    assert_eq!(run("unchecked"), Err("too-large".into()));
    pair.check_alive(4);
}

#[test]
fn a_copy_above_the_store_limit_ends_only_its_sender() {
    let pair = Pair::new(false, false);
    assert_eq!(
        wait(pair.host.run_command(&pair.sender, "oversize")),
        Err(RequestError::Interrupted)
    );
    assert_eq!(pair.calls(), 0);
}

#[test]
fn a_module_can_stream_to_its_own_service() {
    let pair = Pair::new(false, false);
    pair.select_sender();
    for name in ["empty", "write", "read"] {
        assert_eq!(pair.run(name), Ok(()), "{name}");
        pair.check_alive(0);
    }
}

#[test]
fn every_byte_and_the_final_result_cross_both_ways() {
    for direction in ["upload", "download"] {
        let pair = Pair::new(false, false);
        for (mode, count) in [("sizes", 5), ("busy", 7), ("interrupt", 9)] {
            let name = format!("{direction}-{mode}");
            assert_eq!(pair.run(&name), Ok(()), "{name}");
            pair.check_alive(count);
        }
    }
}

/// Bytes that move restart the limit, so a slow stream finishes and a stuck one fails.
/// A read raises the check count, and a write raises the buffer's fill, so both are needed.
fn while_bytes_move<T>(host: &Host, answer: &Receiver<T>) -> T {
    let poll = || match answer.recv_timeout(Duration::from_millis(20)) {
        Err(RecvTimeoutError::Timeout) => None,
        answer => Some(answer.unwrap()),
    };
    let progress = || (host.stream_stats(), host.open_pipes());
    while_changing(LARGE_WAIT, poll, progress)
        .unwrap_or_else(|| panic!("the stream stopped at {:?}", progress()))
}

fn paused_ends(next: impl Fn() -> Observed) -> (oneshot::Sender<()>, oneshot::Sender<()>) {
    let (first, resume) = next();
    let (second, other) = next();
    assert_ne!(first.modules().len(), second.modules().len());
    if first.modules().len() < second.modules().len() {
        (resume, other)
    } else {
        (other, resume)
    }
}

fn release_both(pauses: &Receiver<Observed>, while_paused: impl FnOnce()) {
    let (resume, other) = paused_ends(|| pauses.recv_timeout(LARGE_WAIT).unwrap());
    while_paused();
    resume.send(()).unwrap();
    other.send(()).unwrap();
}

#[test]
fn canceling_one_read_keeps_the_stream_open() {
    for name in ["upload-cancel", "download-cancel"] {
        let (pair, pauses) = observed(Limits::default(), false);
        let answer = pair.host.run_command(&pair.sender, name);
        for _ in 0..2 {
            release_both(&pauses, || {});
        }
        assert_eq!(wait(answer), Ok(Ok(())));
        pair.check_alive(2);
    }
}

fn wait_for_download_release(pair: &Pair) {
    let start = std::time::Instant::now();
    loop {
        let (requests, bytes, _) = pair.host.usage(&pair.sender);
        if (requests, bytes) == (0, 0) || start.elapsed() >= WAIT {
            assert_eq!((requests, bytes), (0, 0));
            return;
        }
        std::thread::park_timeout(std::time::Duration::from_millis(1));
    }
}

fn check_final_result(modes: &[&str]) {
    let (pair, pauses) = observed(Limits::default(), false);
    pair.select_sender();
    for &mode in modes {
        for direction in ["upload", "download"] {
            let name = format!("{direction}-{mode}");
            let answer = pair.host.run_command(&pair.sender, &name);
            for _ in 0..2 {
                release_both(&pauses, || {});
                if mode == "exact-held" {
                    let (_, resume) = pauses.recv_timeout(LARGE_WAIT).unwrap();
                    if direction == "download" {
                        wait_for_download_release(&pair);
                    }
                    resume.send(()).unwrap();
                }
            }
            assert_eq!(
                within_limit(LARGE_WAIT, move || block_on(answer)),
                Ok(Ok(())),
                "{name}"
            );
        }
    }
    pair.check_alive(4 * modes.len() as u32);
}

#[test]
fn the_last_byte_is_enough_to_get_the_result() {
    check_final_result(&["exact", "forward-exact"]);
}

#[test]
fn a_reader_can_hold_the_stream_while_waiting_for_the_result() {
    check_final_result(&["exact-held"]);
}

#[test]
fn a_writer_can_finish_after_the_reader_leaves() {
    check_final_result(&["exact-late", "forward-exact-late"]);
}

#[test]
fn an_empty_write_after_the_reader_leaves_loses_no_bytes() {
    check_final_result(&["exact-empty"]);
}

#[test]
fn a_write_after_the_reader_leaves_loses_bytes() {
    check_final_result(&["exact-more", "forward-exact-more"]);
}

#[test]
fn leaving_bytes_in_the_buffer_interrupts_the_stream() {
    check_final_result(&["exact-unread"]);
}

pub(super) fn wait_for_pipes(host: &Host, expected: &[usize], results: usize) {
    let start = std::time::Instant::now();
    loop {
        let (buffers, waiting) = host.open_pipes();
        if buffers == expected && waiting == results {
            return;
        }
        assert!(
            start.elapsed() < WAIT,
            "{buffers:?} bytes, {waiting} results"
        );
        std::thread::park_timeout(std::time::Duration::from_millis(1));
    }
}

fn drop_passed_stream(direction: &str, full: bool) {
    let (pair, pauses) = observed(Limits::default(), false);
    pair.select_sender();
    let mode = if full { "release-full" } else { "release" };
    let name = format!("{direction}-forward-{mode}");
    let _answer = pair.host.run_command(&pair.sender, &name);
    let (caller, service) = paused_ends(|| pauses.recv_timeout(LARGE_WAIT).unwrap());
    let (writer, reader) = if direction == "upload" {
        (caller, service)
    } else {
        (service, caller)
    };
    let (buffers, waiting) = pair.host.open_pipes();
    assert_eq!(buffers.len(), 2);
    assert_eq!(buffers[0] > 0, full);
    assert_eq!(waiting, 2);
    reader.send(()).unwrap();
    wait_for_pipes(&pair.host, &[], 0);
    let _ = writer.send(());
}

#[test]
fn a_passed_argument_closes_when_the_reader_leaves() {
    for full in [false, true] {
        drop_passed_stream("upload", full);
    }
}

#[test]
fn a_passed_answer_closes_when_the_reader_leaves() {
    for full in [false, true] {
        drop_passed_stream("download", full);
    }
}

#[test]
fn a_passed_stream_succeeds_only_when_every_byte_reaches_the_next_step() {
    std::thread::scope(|scope| {
        for direction in ["upload", "download"] {
            scope.spawn(move || {
                let mut files = Files::new();
                let sender = sender(&mut files);
                let provider = provider(&mut files, "test.provider", NO_NEEDS, NO_NEEDS);
                let (pair, pauses, reports) =
                    Pair::open_with_reports(files, sender, provider, Limits::default());
                pair.select_sender();
                let name = format!("{direction}-forward-stop-relay");
                let answer = pair.host.run_command(&pair.sender, &name);
                let (_, resume) = pauses.recv_timeout(LARGE_WAIT).unwrap();
                wait_for_pipes(&pair.host, &[65_536], 1);
                pair.host.stop(&pair.provider);
                assert_eq!(
                    reports.recv_timeout(WAIT),
                    Ok((pair.provider.clone(), Ended::Stopped))
                );
                resume.send(()).unwrap();
                let output = || pair.host.output(&pair.sender).unwrap().text;
                let expected = if direction == "upload" {
                    let (_, done) = pauses
                        .recv_timeout(WAIT)
                        .unwrap_or_else(|error| panic!("{name} {error} {}", output()));
                    done.send(()).unwrap();
                    Ok(Err("Refusal::Interrupted".into()))
                } else {
                    Ok(Ok(()))
                };
                assert_eq!(wait(answer), expected, "{name} {}", output());
            });
        }
    });
}

#[test]
fn a_module_can_pass_on_a_stream() {
    for direction in ["upload", "download"] {
        let (pair, pauses) = observed(Limits::default(), false);
        pair.select_sender();
        let sizes = format!("{direction}-forward-sizes");
        run_with_limit(&pair.host, &pair.sender, &sizes, LARGE_WAIT).unwrap();
        wait_for_pipes(&pair.host, &[], 0);
        pair.check_alive(5);

        let name = format!("{direction}-forward-leave");
        let answer = pair.host.run_command(&pair.sender, &name);
        pauses.recv_timeout(LARGE_WAIT).unwrap().1.send(()).unwrap();
        assert_eq!(
            within_limit(LARGE_WAIT, move || block_on(answer)),
            Ok(Ok(()))
        );
        pair.check_alive(6);
    }
}

#[test]
fn canceling_a_waiting_write_leaves_room_for_a_retry() {
    for name in ["upload-writer-cancel", "download-writer-cancel"] {
        let (pair, pauses) = observed(Limits::default(), false);
        let answer = pair.host.run_command(&pair.sender, name);
        release_both(&pauses, || {});
        assert_eq!(wait(answer), Ok(Ok(())));
        pair.check_alive(1);
    }
}

#[test]
fn a_dropped_reader_stops_the_next_write() {
    for name in ["upload-drop", "download-drop"] {
        let (pair, pauses) = observed(Limits::default(), false);
        let answer = pair.host.run_command(&pair.sender, name);
        for _ in 0..2 {
            pauses.recv_timeout(WAIT).unwrap().1.send(()).unwrap();
        }
        assert_eq!(wait(answer), Ok(Ok(())));
        pair.check_alive(2);
    }
}

#[test]
fn an_open_stream_checks_each_callers_grants() {
    for (name, requires, reveals) in [
        ("upload-withdraw", true, false),
        ("upload-withdraw", false, true),
        ("download-withdraw", false, true),
        ("download-continue", true, false),
    ] {
        let (pair, third, pauses) = with_third_caller(requires, reveals);
        for id in [&pair.sender, &pair.provider, &third.id] {
            pair.grant_all();
            keep(&pair.host, &pair.sender, &third);
            let answer = pair.host.run_command(&pair.sender, name);
            release_both(&pauses, || {
                pair.grants
                    .withdraw(&pair.identity(id), &NETWORK.parse().unwrap())
                    .unwrap();
            });
            let expected = if name.starts_with("upload") && reveals {
                Err("Refusal::Withheld".into())
            } else {
                Ok(())
            };
            assert_eq!(wait(answer).unwrap(), expected, "{name} {id}");
        }
        pair.check_alive(3);
    }
}

#[test]
fn a_withdrawn_grant_stops_the_first_read() {
    for upload in [true, false] {
        let (pair, _, pauses) = with_third_caller(upload, !upload);
        pair.grant_all();
        let direction = if upload { "upload" } else { "download" };
        let name = format!("{direction}-withdraw-first");
        let answer = pair.host.run_command(&pair.sender, &name);
        release_both(&pauses, || {
            pair.grants
                .withdraw(&pair.identity(&pair.sender), &NETWORK.parse().unwrap())
                .unwrap();
        });
        assert_eq!(wait(answer), Ok(Ok(())));
        pair.check_alive(1);
    }
}

#[test]
fn waiting_bytes_need_one_check() {
    for name in ["upload-gather", "download-gather"] {
        let (pair, pauses) = observed(no_tick_limit(), true);
        pair.large_grants();
        let answer = pair.host.run_command(&pair.sender, name);
        let (resume, other) = paused_ends(|| while_bytes_move(&pair.host, &pauses));
        resume.send(()).unwrap();
        other.send(()).unwrap();
        let answer = in_background(move || block_on(answer));
        assert_eq!(while_bytes_move(&pair.host, &answer), Ok(Ok(())));
        assert_eq!(pair.host.stream_stats(), (65_536, 1));
        pair.check_alive(1);
    }
}

#[test]
fn a_slow_reader_holds_the_writer_back() {
    for name in ["upload-slow", "download-slow"] {
        let (pair, pauses) = observed(Limits::default(), false);
        let answer = pair.host.run_command(&pair.sender, name);
        let (_, resume) = pauses.recv_timeout(WAIT).unwrap();
        let start = std::time::Instant::now();
        while pair.host.stream_stats().0 == 0 {
            assert!(start.elapsed() < WAIT);
            std::thread::park_timeout(std::time::Duration::from_millis(1));
        }
        assert_eq!(pair.host.stream_stats(), (65_536, 0));
        resume.send(()).unwrap();
        assert_eq!(wait(answer), Ok(Ok(())));
        assert_eq!(pair.host.stream_stats().0, 65_536);
        pair.check_alive(1);
    }
}

#[test]
fn tiny_pieces_do_not_pile_up() {
    for name in ["upload-tiny", "download-tiny"] {
        let (pair, _) = observed(no_tick_limit(), false);
        let answer = pair.host.run_command(&pair.sender, name);
        let answer = in_background(move || block_on(answer));
        assert_eq!(while_bytes_move(&pair.host, &answer), Ok(Ok(())));
        pair.check_alive(1);
    }
}

#[test]
fn open_streams_are_charged() {
    const BUFFER: usize = 65_536;
    for (name, count, message) in [("four", 4, 768), ("download-charge", 1, 134)] {
        let bytes = count * BUFFER + message;
        let (pair, pauses) = observed(
            Limits {
                requests: Allowance {
                    bytes: bytes + 256,
                    bytes_per_peer: 768,
                    ..Limits::default().requests
                },
                ..Limits::default()
            },
            false,
        );
        let answer = pair.host.run_command(&pair.sender, name);
        let (_, resume) = pauses.recv_timeout(WAIT).unwrap();
        assert_eq!(pair.host.usage(&pair.sender).1, bytes);
        resume.send(()).unwrap();
        if count == 1 {
            let (_, resume) = pauses.recv_timeout(WAIT).unwrap();
            assert_eq!(pair.host.usage(&pair.sender).1, bytes + 256);
            resume.send(()).unwrap();
        }
        assert_eq!(wait(answer), Ok(Ok(())));
        pair.check_alive(1);

        let caller = Caller::get(&pair.host, &pair.sender);
        let (resume, held) = futures_channel::oneshot::channel();
        let hold = pair.host.request(
            &pair.sender,
            caller.source(),
            257,
            without_caller(Box::new(move |_, _| {
                Box::pin(async move {
                    held.await.unwrap();
                    Ok(((), 0))
                })
            })),
        );
        assert_eq!(pair.run(name), Err("Refusal::Busy".into()));
        resume.send(()).unwrap();
        assert_eq!(wait(hold), Ok(()));
        pair.check_alive(1);

        let (small, _) = observed(
            Limits {
                requests: Allowance {
                    bytes: bytes - 1,
                    ..Limits::default().requests
                },
                ..Limits::default()
            },
            false,
        );
        assert_eq!(small.run(name), Err("too-large".into()));
        small.check_alive(0);
    }
}

#[test]
fn a_refused_or_lost_stream_has_no_reader() {
    for (name, error, count, bytes) in [
        ("upload-refused", "too-large", 0, 132),
        ("upload-refused-large", "too-large", 0, 138),
        ("download-lost", "Refusal::AnswerLost", 1, 132),
        ("download-lost-large", "Refusal::AnswerLost", 1, 138),
    ] {
        let (pair, pauses) = observed(
            Limits {
                requests: Allowance {
                    bytes: 65_536 + bytes,
                    ..Limits::default().requests
                },
                ..Limits::default()
            },
            false,
        );
        assert_eq!(pair.run(name), Err(error.into()));
        pauses.recv_timeout(WAIT).unwrap().1.send(()).unwrap();
        pair.check_alive(count);
    }
    let (pair, pauses) = observed(Limits::default(), true);
    assert_eq!(
        pair.run("upload-refused"),
        Err("Refusal::NotAllowed".into())
    );
    pauses.recv_timeout(WAIT).unwrap().1.send(()).unwrap();
    pair.check_alive(0);
    let pair = Pair::new(false, false);
    assert_eq!(
        pair.run("download-error"),
        Err("Refusal::Interrupted".into())
    );
    pair.check_alive(1);
    let pair = Pair::version("argone:test/values@0.1.3", "argone:test/values@0.1.0");
    assert_eq!(
        pair.run("wrong-stream"),
        Err("Refusal::DifferentType".into())
    );
    pair.check_alive(0);
}

#[test]
fn a_refused_stream_releases_both_handles() {
    let limits = Limits {
        requests: Allowance {
            requests: 2,
            requests_per_peer: 2,
            ..Limits::default().requests
        },
        ..Limits::default()
    };
    let (pair, _) = observed(limits, true);
    for _ in 0..4 {
        assert_eq!(pair.run("write"), Err("Refusal::NotAllowed".into()));
    }
    pair.check_alive(0);
}

#[test]
fn stopping_either_end_closes_the_stream() {
    for direction in ["upload", "download"] {
        for end in ["reader", "writer"] {
            for suffix in ["", "-large"] {
                let (pair, pauses) = observed(Limits::default(), false);
                let name = format!("{direction}-stop-{end}{suffix}");
                let answer = pair.host.run_command(&pair.sender, &name);
                let (chain, mut paused) = pauses.recv_timeout(WAIT).unwrap();
                let sender = (direction == "upload") == (end == "writer");
                let stopped = if sender { &pair.sender } else { &pair.provider };
                assert_eq!(chain.modules().last().unwrap().id(), stopped, "{name}");
                pair.host.stop(stopped);
                let paused = wait(async move {
                    paused.cancellation().await;
                    paused
                });
                assert!(paused.send(()).is_err());
                let (other, resume) = pauses.recv_timeout(WAIT).unwrap();
                assert_ne!(other.modules().last().unwrap().id(), stopped, "{name}");
                resume.send(()).unwrap();
                let expected = if sender {
                    Err(RequestError::Interrupted)
                } else if end == "reader" {
                    Ok(Err("Refusal::Interrupted".into()))
                } else {
                    Ok(Ok(()))
                };
                assert_eq!(wait(answer), expected, "{name}");
                pair.host.restart(stopped);
                pair.check_alive(u32::from(sender));
            }
        }
    }
}

#[test]
fn an_answer_lost_to_the_budget_ran_once() {
    let limits = Limits {
        requests: Allowance {
            bytes: 191,
            ..Limits::default().requests
        },
        ..Limits::default()
    };
    let (pair, _) = observed(limits, false);
    assert_eq!(pair.run("small"), Err("Refusal::AnswerLost".into()));
    pair.check_alive(1);
}

#[test]
fn each_service_has_its_own_grant_check() {
    let pair = Pair::with_services(NO_NEEDS, (true, false));
    pair.run("size").unwrap();
    assert_eq!(pair.run("small"), Err("Refusal::NotAllowed".into()));
    pair.check_alive(1);
}

fn with_third_caller(requires: bool, reveals: bool) -> (Pair, Caller, Receiver<Observed>) {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let needs = (requires, reveals);
    let provider = provider(&mut files, "test.provider", needs, needs);
    let third = files.add_packed(&wat::parse_str(PING).unwrap(), &format!(
        "id='test.third'\nname='Third'\nversion='1.0.0'\ninterface='0.1.0'\ncapabilities=['{NETWORK}']"
    ));
    let (pair, calls) = Pair::open(files, sender, provider, Limits::default());
    let third = Caller::get(&pair.host, &third);
    (pair, third, calls)
}

#[test]
fn a_missing_grant_starts_nothing() {
    for (requires, reveals) in [(true, false), (false, true)] {
        let (pair, third, _) = with_third_caller(requires, reveals);
        for id in [&pair.sender, &pair.provider, &third.id] {
            pair.grant_all();
            pair.grants
                .withdraw(&pair.identity(id), &NETWORK.parse().unwrap())
                .unwrap();
            keep(&pair.host, &pair.sender, &third);
            assert_eq!(
                pair.run("use-kept"),
                Err("Refusal::NotAllowed".into()),
                "{id}"
            );
            assert!(!pair.host.running().contains_key(&pair.provider));
        }
        pair.check_alive(0);
        pair.grant_all();
        pair.run("small").unwrap();
        pair.check_alive(1);
    }
}

#[test]
fn only_reveals_is_checked_again_for_every_module_in_the_chain() {
    for (requires, reveals, expected) in [
        (false, true, Err("Refusal::Withheld".into())),
        (true, false, Ok(())),
    ] {
        let (pair, third, calls) = with_third_caller(requires, reveals);
        for id in [&pair.sender, &pair.provider, &third.id] {
            pair.grant_all();
            keep(&pair.host, &pair.sender, &third);
            let answer = pair.host.run_command(&pair.sender, "use-kept");
            let (_, resume) = calls.recv_timeout(WAIT).unwrap();
            pair.grants
                .withdraw(&pair.identity(id), &NETWORK.parse().unwrap())
                .unwrap();
            resume.send(()).unwrap();
            assert_eq!(wait(answer).unwrap(), expected, "{id}");
        }
        pair.check_alive(3);
    }
}

#[test]
fn a_full_table_is_busy_until_the_provider_releases_a_caller() {
    let (pair, _) = observed(
        Limits {
            callers: 1,
            ..Limits::default()
        },
        false,
    );
    pair.run("small").unwrap();
    let (send, ready) = std::sync::mpsc::channel();
    let (resume, held) = futures_channel::oneshot::channel();
    let hold = pair.host.request(
        &pair.provider,
        Source::User,
        0,
        Box::new(move |cx, _, who| {
            Box::pin(async move {
                send.send(()).unwrap();
                held.await.unwrap();
                cx.with(|mut store| store.data_mut().take_caller(who))?;
                Ok(((), 0))
            })
        }),
    );
    ready.recv_timeout(WAIT).unwrap();
    assert_eq!(pair.run("small"), Err("Refusal::Busy".into()));
    resume.send(()).unwrap();
    assert_eq!(wait(hold), Ok(()));
    pair.check_alive(1);
}

#[test]
fn a_stopped_provider_interrupts() {
    let (pair, calls) = observed(Limits::default(), false);
    let answer = pair.host.run_command(&pair.sender, "inspect");
    let (_, resume) = calls.recv_timeout(WAIT).unwrap();
    assert_eq!(pair.calls(), 1);
    pair.host.stop(&pair.provider);
    assert_eq!(wait(answer), Ok(Err("Refusal::Interrupted".into())));
    assert!(resume.send(()).is_err());
    assert_eq!(pair.run("small"), Err("Refusal::Unavailable".into()));
    pair.run("alive").unwrap();
}

#[test]
fn a_stopped_sender_leaves_the_provider_running() {
    let (pair, calls) = observed(Limits::default(), false);
    let answer = pair.host.run_command(&pair.sender, "inspect");
    let (_, resume) = calls.recv_timeout(WAIT).unwrap();
    let run = pair.host.running()[&pair.provider];
    pair.host.stop(&pair.sender);
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
    resume.send(()).unwrap();
    assert_eq!(pair.calls(), 1);
    assert_eq!(pair.host.running()[&pair.provider], run);
}

#[test]
fn a_refused_call_ends_nobody() {
    let pair = Pair::new(true, false);
    pair.check_alive(0);
    let mut selection = pair.selection();
    selection
        .providers
        .insert(VALUES.into(), pair.sender.clone());
    pair.host.select(&selection);
    assert_eq!(pair.run("small"), Err("Refusal::Unavailable".into()));
    assert_eq!(pair.run("first"), Err("first Refusal::Unavailable".into()));
    pair.check_alive(0);
    pair.host.select(&pair.selection());
    assert_eq!(pair.run("small"), Err("Refusal::NotAllowed".into()));
    pair.check_alive(0);
    pair.grant_all();
    pair.run("small").unwrap();
    pair.check_alive(1);
}

#[test]
fn a_chosen_provider_that_is_not_installed_is_never_replaced() {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let missing = provider(&mut files, "test.missing", NO_NEEDS, NO_NEEDS);
    let other = provider(&mut files, "test.other", NO_NEEDS, NO_NEEDS);
    files.paths.remove(&missing).unwrap();
    let (pair, _) = Pair::open(files, sender, other, Limits::default());
    let mut selection = pair.selection();
    selection.providers.insert(VALUES.into(), missing);
    pair.host.select(&selection);
    for _ in 0..2 {
        assert_eq!(pair.run("small"), Err("Refusal::Unavailable".into()));
        pair.run("alive").unwrap();
    }
    let running = pair.host.running();
    assert_eq!(running.len(), 1);
    assert!(running.contains_key(&pair.sender));
    pair.host.select(&pair.selection());
    pair.run("small").unwrap();
    assert_eq!(pair.calls(), 1);
}

#[test]
fn a_provider_that_fails_to_load_is_unavailable() {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let provider = provider(&mut files, "test.provider", NO_NEEDS, NO_NEEDS);
    let (pair, _, reports) = Pair::open_with_reports(files, sender, provider, Limits::default());
    std::fs::write(&pair.files.paths[&pair.provider], []).unwrap();
    for attempt in 0..2 {
        assert_eq!(pair.run("small"), Err("Refusal::Unavailable".into()));
        if attempt == 0 {
            let (id, end) = reports.recv_timeout(WAIT).unwrap();
            assert_eq!(id, pair.provider);
            assert!(matches!(end, Ended::Failed(_)), "{end:?}");
        }
        assert!(!pair.host.running().contains_key(&pair.provider));
        pair.run("alive").unwrap();
    }
}

#[test]
fn a_choice_settles_a_conflict_while_running() {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let first = provider(&mut files, "test.first", NO_NEEDS, NO_NEEDS);
    let other = provider(&mut files, "test.other", NO_NEEDS, NO_NEEDS);
    let (pair, observed) = Pair::open(files, sender, first, Limits::default());
    let mut selection = pair.selection();
    selection
        .providers
        .insert(NOTES.into(), pair.sender.clone());
    selection.enabled.remove(&other);
    pair.host.select(&selection);
    pair.run("small").unwrap();
    let pending = pair.host.run_command(&pair.sender, "inspect");
    let (_, resume) = observed.recv_timeout(WAIT).unwrap();
    selection.enabled.insert(other.clone());
    pair.host.select(&selection);
    assert_eq!(pair.host.conflicts(), [VALUES]);
    assert_eq!(pair.run("small"), Err("Refusal::Unavailable".into()));
    selection.providers.insert(VALUES.into(), other.clone());
    pair.host.select(&selection);
    assert!(pair.host.conflicts().is_empty());
    pair.run("small").unwrap();
    resume.send(()).unwrap();
    assert_eq!(wait(pending), Ok(Ok(())));
    pair.check_alive(2);
    assert_eq!(calls(&pair.host, &other), 1);
    pair.host.stop(&other);
    assert_eq!(pair.run("small"), Err("Refusal::Unavailable".into()));
    selection.enabled.remove(&other);
    pair.host.select(&selection);
    assert_eq!(pair.run("small"), Err("Refusal::Unavailable".into()));
    pair.check_alive(2);
}

#[test]
fn every_allowed_type_crosses_both_ways() {
    let pair = Pair::new(false, false);
    pair.run("values").unwrap();
    pair.check_alive(17);
    let output = pair.host.output(&pair.sender).unwrap();
    let note = |id, title: &str| {
        Val::Record(vec![
            ("id".into(), Val::U32(id)),
            ("title".into(), Val::String(title.into())),
        ])
    };
    let string = |text: &str| Val::String(text.into());
    let values = [
        Val::Bool(true),
        Val::U32(42),
        Val::U64(u64::MAX),
        Val::S32(-123),
        Val::S64(i64::MIN),
        Val::Float64(1.25),
        string("café"),
        Val::List(vec![string("a"), string("b")]),
        Val::Option(Some(Box::new(string("note")))),
        Val::Result(Err(Some(Box::new(Val::U32(7))))),
        note(7, "new"),
        Val::Enum("dark".into()),
        Val::Variant("rename".into(), Some(Box::new(string("draft")))),
        Val::List(vec![note(5, "memo")]),
        Val::Option(None),
        Val::Result(Ok(Some(Box::new(string("ok"))))),
        Val::Variant("clear".into(), None),
    ];
    let mut lines = output.text.lines();
    for value in values {
        let request = size(&value);
        let answer = size(&Val::Result(Ok(Some(Box::new(value)))));
        assert_eq!(lines.next().unwrap(), format!("{request} {answer}"));
    }
    assert_eq!(lines.next(), None);
}

#[test]
fn patches_of_one_contract_work_together() {
    let later = "argone:test/values@0.1.3";
    for export in ["argone:test/values@0.1.0", later] {
        let pair = Pair::version(later, export);
        pair.run("small").unwrap();
        pair.run("patch").unwrap();
        pair.check_alive(2);
    }
    let pair = Pair::version("argone:test/values@0.2.0", later);
    assert_eq!(pair.run("patch"), Err("Refusal::Unavailable".into()));
    pair.check_alive(0);
}

#[test]
fn a_mismatched_signature_is_a_different_type() {
    let pair = Pair::version("argone:test/values@0.1.3", "argone:test/values@0.1.0");
    for command in ["wrong-name", "wrong-caller", "wrong-param", "wrong-result"] {
        assert_eq!(
            pair.run(command),
            Err("Refusal::DifferentType".into()),
            "{command}"
        );
        pair.check_alive(0);
    }
}

#[test]
fn a_missing_function_is_unavailable() {
    let pair = Pair::version("argone:test/values@0.1.3", "argone:test/values@0.1.0");
    assert_eq!(pair.run("absent"), Err("Refusal::Unavailable".into()));
    pair.check_alive(0);
}

#[test]
fn an_unreadable_grants_file_refuses_the_call() {
    let pair = Pair::new(true, true);
    pair.grant_all();
    pair.run("small").unwrap();
    std::fs::write(pair.files.grants_path(), "[").unwrap();
    assert_eq!(pair.run("small"), Err("Refusal::NotAllowed".into()));
    pair.check_alive(1);
}

#[test]
#[ignore = "needs a build that trusts this test key"]
fn a_module_signed_by_argone_needs_no_grant() {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let needs = (true, false);
    let provider = provider(&mut files, "test.provider", needs, needs);
    let path = &files.paths[&provider];
    let unsigned = std::fs::read(path).unwrap();
    let key = SigningKey::from_bytes(&[7; 32]);
    let public = PublicKey(key.verifying_key().to_bytes());
    let signature = key.sign(&signed_message(&unsigned).unwrap());
    let signed = attach(&unsigned, public, &signature.to_bytes()).unwrap();
    std::fs::write(path, signed).unwrap();
    files.warm_guest(&provider, "provider");

    let (pair, _) = Pair::open(files, sender, provider, Limits::default());
    assert_eq!(pair.identity(&pair.provider).owner(), Owner::Argone);
    assert_eq!(pair.run("small"), Err("Refusal::NotAllowed".into()));
    let network = BTreeSet::from([NETWORK.parse().unwrap()]);
    let caller = pair.identity(&pair.sender);
    pair.grants.grant(&caller, &network).unwrap();
    pair.run("small").unwrap();
    pair.check_alive(1);
}
