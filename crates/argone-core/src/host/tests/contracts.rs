//! Exercise both ends of a contract with a Rust guest and a test host.

use super::support::notes::{Action, ByteStream, MANIFEST, Options, Refusal, collect, link_notes};
use super::support::{Caller, Files, PING, WAIT, wait, within_limit};
use crate::host::{Host, Limits, Source, engine};
use argone_abi::LABEL_BYTES;
use argone_policy::chain::Chain;
use argone_policy::module::ModuleId;
use futures_executor::block_on;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;
use wasmtime::component::{ComponentExportIndex, FutureReader, Instance, Resource, StreamReader};

struct Guest {
    host: Host,
    id: ModuleId,
    calls: Receiver<(Chain, Action)>,
    _files: Files,
}

impl Guest {
    fn new(options: Options) -> Self {
        let mut files = Files::new();
        let id = files.add_plugin("contracts", MANIFEST);
        files.add("other", PING);
        let (send, calls) = mpsc::channel();
        let (host, _) = files.open(
            engine().unwrap(),
            Limits::default(),
            link_notes(send, options),
        );
        Self {
            host,
            id,
            calls,
            _files: files,
        }
    }

    fn run(&self, name: &str) -> Result<(), String> {
        run_with_limit(&self.host, &self.id, name, WAIT)
    }

    fn recorded(&self) -> Action {
        self.calls.recv_timeout(Duration::ZERO).unwrap().1
    }

    fn check_forwarded_count(&self, other: &Caller) {
        let (chain, action) = self.calls.recv_timeout(Duration::ZERO).unwrap();
        assert_eq!(action, Action::Count(1));
        let ids: Vec<_> = chain.modules().iter().map(|module| module.id()).collect();
        assert_eq!(ids, [&other.id, &self.id]);
    }

    fn check_write(&self, expected: &[u8], outcome: Result<(), Refusal>) {
        let Action::Write(bytes, result) = self.recorded() else {
            panic!("expected a write");
        };
        assert_eq!(result, outcome);
        assert_eq!(bytes.len(), expected.len());
        assert!(bytes == expected);
    }
}

// Large copies need more time under load but must fail before the mutation runner's 20 s limit.
pub(super) const LARGE_WAIT: Duration = Duration::from_secs(15);

pub(super) fn run_with_limit(
    host: &Host,
    id: &ModuleId,
    name: &str,
    limit: Duration,
) -> Result<(), String> {
    let answer = host.run_command(id, name);
    within_limit(limit, move || block_on(answer)).unwrap()
}

#[test]
fn the_largest_message_crosses_and_one_more_is_refused() {
    let guest = Guest::new(Options::default());
    let run = |name| run_with_limit(&guest.host, &guest.id, name, LARGE_WAIT);
    run("count").unwrap();
    assert_eq!(guest.recorded(), Action::Count(524_287));
    assert_eq!(run("too-many"), Err("too-large".into()));
    assert_eq!(
        guest.calls.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );

    run("entries").unwrap();
    assert_eq!(
        guest.recorded(),
        Action::Entries(58_254, vec![(LABEL_BYTES, LABEL_BYTES); 8])
    );
    assert_eq!(run("extra-entry"), Err("too-large".into()));
    assert_eq!(
        guest.calls.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
    run("size").unwrap();
    assert_eq!(guest.recorded(), Action::Count(1));
}

#[test]
fn a_written_stream_ends_with_its_result() {
    let guest = Guest::new(Options::default());
    guest.run("write").unwrap();
    let expected = [vec![1; 70_000], vec![2; 70_000], vec![3; 70_000]].concat();
    guest.check_write(&expected, Ok(()));
    guest.run("interrupt").unwrap();
    guest.check_write(&vec![1; 70_000], Err(Refusal::Interrupted));
}

#[test]
fn a_reader_gets_the_final_result() {
    let guest = Guest::new(Options::default());
    for (command, size) in [
        ("read", 210_000),
        ("empty", 0),
        ("short", 100),
        ("resume", 70_000),
        ("at-limit", 70_000),
        ("over-limit", 70_001),
    ] {
        guest.run(command).unwrap();
        assert_eq!(guest.recorded(), Action::Read(size));
    }
    let guest = Guest::new(Options {
        withhold: true,
        ..Options::default()
    });
    guest.run("withheld").unwrap();
    assert_eq!(guest.recorded(), Action::Read(70_000));
    guest.run("withheld-end").unwrap();
    assert_eq!(guest.recorded(), Action::Read(70_000));
    guest.run("withheld-empty").unwrap();
    assert_eq!(guest.recorded(), Action::Read(0));
}

#[test]
fn a_writer_stops_when_the_reader_exceeds_its_limit() {
    let guest = Guest::new(Options::default());
    guest.run("own-limit").unwrap();
    assert_eq!(guest.calls.recv_timeout(WAIT).unwrap().1, Action::Count(1));
}

#[test]
fn a_writer_learns_that_the_reader_left() {
    let guest = Guest::new(Options {
        drop_after_first: true,
        ..Options::default()
    });
    guest.run("write").unwrap();
    guest.check_write(&vec![1; 70_000], Err(Refusal::Interrupted));
    assert_eq!(guest.host.output(&guest.id).unwrap().text, "Stopped\n");
}

fn export(
    instance: Instance,
    mut store: impl wasmtime::AsContextMut,
    name: &str,
) -> ComponentExportIndex {
    let notes = instance
        .get_export_index(&mut store, None, "argone:test/notes@0.1.0")
        .unwrap();
    instance
        .get_export_index(store, Some(&notes), name)
        .unwrap()
}

#[test]
fn a_provider_writes_after_it_answered() {
    let guest = Guest::new(Options::default());
    let other = Caller::get(&guest.host, &"test.other".parse().unwrap());
    let answer = guest.host.request(
        &guest.id,
        other.source(),
        0,
        Box::new(|cx, instance, caller| {
            Box::pin(async move {
                let read = cx.with(|mut store| {
                    let index = export(instance, &mut store, "read");
                    instance
                        .get_typed_func::<(Resource<Chain>, u32), (Result<ByteStream, Refusal>,)>(
                            store, &index,
                        )
                })?;
                let (stream,) = read.call_concurrent(cx, (caller, 300_000)).await?;
                let received = collect(cx, stream.unwrap(), false).await?;
                Ok((received, 0))
            })
        }),
    );
    let (bytes, result) = wait(answer).unwrap();
    assert_eq!(result, Ok(()));
    assert_eq!(bytes.len(), 300_000);
    assert!(bytes.iter().all(|&byte| byte == 7));
    guest.check_forwarded_count(&other);
}

#[test]
fn a_provider_reports_interruption_after_reading_too_much() {
    let guest = Guest::new(Options::default());
    for (size, expected) in [
        (1 << 20, Ok(1 << 20)),
        ((1 << 20) + 1, Err(Refusal::Interrupted)),
    ] {
        let answer = guest.host.request(
            &guest.id,
            Source::User,
            0,
            Box::new(move |cx, instance, caller| {
                Box::pin(async move {
                    let (write, stream) = cx.with(|mut store| {
                        let index = export(instance, &mut store, "write");
                        let write = instance.get_typed_func::<
                            (Resource<Chain>, ByteStream),
                            (Result<u32, Refusal>,),
                        >(&mut store, &index)?;
                        let bytes = StreamReader::new(&mut store, vec![7_u8; size])?;
                        let done = FutureReader::new(store, async {
                            wasmtime::error::Ok(Ok::<(), Refusal>(()))
                        })?;
                        wasmtime::error::Ok((write, (bytes, done)))
                    })?;
                    let (result,) = write.call_concurrent(cx, (caller, stream)).await?;
                    Ok((result, 0))
                })
            }),
        );
        assert_eq!(wait(answer), Ok(expected));
    }
}

#[test]
fn later_work_passes_on_the_caller_it_received() {
    let guest = Guest::new(Options::default());
    let other = Caller::get(&guest.host, &"test.other".parse().unwrap());
    keep(&guest.host, &guest.id, &other);
    guest.run("use-kept").unwrap();
    guest.check_forwarded_count(&other);
}

pub(super) fn keep(host: &Host, id: &ModuleId, other: &Caller) {
    let keep = host.request(
        id,
        other.source(),
        0,
        Box::new(|cx, instance, caller| {
            Box::pin(async move {
                let keep = cx.with(|mut store| {
                    let index = export(instance, &mut store, "keep");
                    instance
                        .get_typed_func::<(Resource<Chain>,), (Result<(), Refusal>,)>(store, &index)
                })?;
                let (result,) = keep.call_concurrent(cx, (caller,)).await?;
                Ok((result, 0))
            })
        }),
    );
    assert_eq!(wait(keep), Ok(Ok(())));
}
