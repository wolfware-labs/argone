//! Call a linked provider through the same imports as a WebAssembly provider.

use super::contracts::{LARGE_WAIT, run_with_limit};
use super::support::routes::{NETWORK, NO_NEEDS, VALUES, provider, sender};
use super::support::{Files, WAIT, wait};
use crate::host::{Ended, Host, Limits, Native, RequestError, engine};
use argone_abi::{Answer, Bytes, Caller, Hold, Provider, Stopped, Value};
use argone_policy::chain::Chain;
use argone_policy::manifest::Contract;
use argone_policy::module::ModuleId;
use argone_policy::registry::Selection;
use futures_channel::oneshot;
use futures_util::future::BoxFuture;
use std::future::poll_fn;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::task::{Context, Poll};

type Handler = dyn Fn(Caller, Hold, &str, Vec<Value>) -> BoxFuture<'static, Answer> + Send + Sync;

struct Service(Arc<AtomicUsize>, Box<Handler>);

impl Provider for Service {
    fn call(
        &self,
        caller: Caller,
        hold: Hold,
        interface: &str,
        function: &str,
        arguments: Vec<Value>,
    ) -> BoxFuture<'static, Answer> {
        self.0.fetch_add(1, Ordering::Relaxed);
        assert_eq!(interface, "argone:test/values@0.1.0");
        (self.1)(caller, hold, function, arguments)
    }
}

struct Guest {
    host: Host,
    sender: ModuleId,
    native: ModuleId,
    calls: Arc<AtomicUsize>,
    reports: super::support::Reports,
    files: Files,
}

impl Guest {
    fn new(
        handler: impl Fn(Caller, Hold, &str, Vec<Value>) -> BoxFuture<'static, Answer>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::open(Files::new(), Limits::default(), NO_NEEDS, Box::new(handler))
    }

    fn open(files: Files, limits: Limits, needs: (bool, bool), handler: Box<Handler>) -> Self {
        Self::observed(files, limits, needs, handler).0
    }

    fn observed(
        mut files: Files,
        limits: Limits,
        needs: (bool, bool),
        handler: Box<Handler>,
    ) -> (Self, mpsc::Receiver<super::support::routes::Observed>) {
        let sender = sender(&mut files);
        let native: ModuleId = "linked".parse().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut modules = files.modules(files.paths.keys().cloned().collect());
        modules.selection.enabled.insert(native.clone());
        let service = Contract {
            name: VALUES.parse().unwrap(),
            requires: needs
                .0
                .then(|| NETWORK.parse().unwrap())
                .into_iter()
                .collect(),
            reveals: needs
                .1
                .then(|| NETWORK.parse().unwrap())
                .into_iter()
                .collect(),
        };
        modules.native.insert(
            native.clone(),
            Native::new([service], Service(calls.clone(), handler)),
        );
        let (send, observed) = mpsc::channel();
        let (host, reports) = files.open_with_modules(
            engine().unwrap(),
            limits,
            modules,
            super::support::routes::link_observed(send),
        );
        (
            Self {
                host,
                sender,
                native,
                calls,
                reports,
                files,
            },
            observed,
        )
    }

    fn run(&self, command: &str) -> Result<(), String> {
        run_with_limit(&self.host, &self.sender, command, LARGE_WAIT)
    }

    fn count(&self) -> usize {
        self.calls.load(Ordering::Relaxed)
    }

    fn waiting_for(&self) -> Vec<ModuleId> {
        let mut readings = self.host.activity();
        assert_eq!(readings.len(), 1);
        let activity = readings.pop().unwrap();
        assert_eq!(activity.module, self.sender);
        activity.waiting_for
    }

    fn wait_until_idle(&self) {
        let start = std::time::Instant::now();
        loop {
            let (requests, bytes, _) = self.host.usage(&self.sender);
            if (requests, bytes) == (0, 0) {
                return;
            }
            assert!(start.elapsed() < WAIT, "{requests} requests, {bytes} bytes");
            std::thread::park_timeout(std::time::Duration::from_millis(1));
        }
    }

    fn grant(&self) -> impl FnOnce() {
        let mut grants = self.files.access();
        let (identity, manifest) = self.host.manifests().pop().unwrap();
        grants.add(&identity, manifest.capabilities.clone());
        grants.grant(&identity, &manifest.capabilities).unwrap();
        move || {
            grants
                .withdraw(&identity, &NETWORK.parse().unwrap())
                .unwrap()
        }
    }

    fn refused(&self, reason: &str) {
        assert_eq!(self.run("small"), Err(format!("Refusal::{reason}")));
        self.run("alive").unwrap();
    }
}

fn ready(answer: Answer) -> BoxFuture<'static, Answer> {
    Box::pin(std::future::ready(answer))
}

fn done(value: Value) -> Answer {
    Answer::Done(Ok(Some(value)))
}

#[test]
fn plain_values_and_the_callers_chain_reach_the_provider() {
    let (send, receive) = mpsc::channel();
    let guest = Guest::new(move |caller, _, _, mut values| {
        send.send(caller).unwrap();
        assert_eq!(values.len(), 1);
        ready(done(values.pop().unwrap()))
    });
    guest.run("values").unwrap();
    assert_eq!(guest.count(), 17);
    let caller = receive.recv_timeout(WAIT).unwrap();
    let chain = guest.host.native_callers().get::<Chain>(&caller).unwrap();
    let ids: Vec<_> = chain.modules().iter().map(|m| m.id()).collect();
    assert_eq!(ids, [&guest.sender, &guest.native]);
    let other = Guest::new(|_, _, _, _| unreachable!());
    assert!(other.host.native_callers().get::<Chain>(&caller).is_none());
}

#[test]
fn the_contract_error_survives_but_a_providers_refusal_does_not() {
    let guest = Guest::new(|_, _, name, args| {
        let busy = Value::Case("busy".into(), None);
        let error = match (name, args.as_slice()) {
            ("fail", [Value::U32(0)]) => Value::Case(
                "message".into(),
                Some(Box::new(Value::Text("failed".into()))),
            ),
            ("fail", [Value::U32(2)]) => Value::Case("second".into(), Some(Box::new(busy))),
            ("refuse", []) => busy,
            ("data", []) => return ready(done(busy)),
            _ => unreachable!(),
        };
        ready(Answer::Done(Err(Some(error))))
    });
    assert_eq!(guest.run("message"), Err("failed".into()));
    assert_eq!(guest.run("refuse"), Err("Refusal::Interrupted".into()));
    assert_eq!(
        guest.run("second"),
        Err("first Refusal::Interrupted".into())
    );
    guest.run("data").unwrap();
    assert_eq!(guest.count(), 4);
}

#[test]
fn the_provider_can_decline_or_stop_a_call() {
    for (answer, reason) in [
        (Answer::NoFunction, "Unavailable"),
        (Answer::WrongType, "DifferentType"),
        (Answer::Stopped, "Interrupted"),
    ] {
        let answer = std::sync::Mutex::new(Some(answer));
        let guest = Guest::new(move |_, _, _, _| ready(answer.lock().unwrap().take().unwrap()));
        guest.refused(reason);
        assert_eq!(guest.count(), 1);
    }
}

#[test]
fn a_bad_answer_is_lost_without_repeating_the_call() {
    for value in [
        None,
        Some(Value::Text("42".into())),
        Some(Value::Case("dark".into(), None)),
    ] {
        let value = std::sync::Mutex::new(value);
        let guest =
            Guest::new(move |_, _, _, _| ready(Answer::Done(Ok(value.lock().unwrap().take()))));
        guest.refused("AnswerLost");
        assert_eq!(guest.count(), 1);
    }
    let guest = Guest::new(|_, _, name, mut args| {
        let mut value = args.pop().unwrap();
        if name == "many" {
            let Value::List(items) = &mut value else {
                unreachable!()
            };
            let Value::Record(fields) = &mut items[0] else {
                unreachable!()
            };
            let (first, rest) = fields.split_first_mut().unwrap();
            std::mem::swap(&mut first.0, &mut rest[0].0);
        }
        ready(done(value))
    });
    assert_eq!(guest.run("many"), Err("Refusal::AnswerLost".into()));
    assert_eq!(guest.count(), 1);
    guest.run("alive").unwrap();
}

#[test]
fn the_sender_can_work_while_another_thread_answers() {
    let (send, receive) = mpsc::channel();
    let guest = Guest::new(move |_, _, _, _| {
        let (resume, answer) = oneshot::channel();
        send.send(resume).unwrap();
        Box::pin(async move { answer.await.unwrap() })
    });
    let pending = guest.host.run_command(&guest.sender, "small");
    let resume = receive.recv_timeout(WAIT).unwrap();
    assert_eq!(guest.host.usage(&guest.sender).0, 1);
    guest.run("alive").unwrap();
    assert!(resume.send(done(Value::U32(42))).is_ok());
    assert_eq!(wait(pending), Ok(Ok(())));
    assert_eq!(guest.host.usage(&guest.sender).0, 0);
}

#[test]
fn activity_names_a_linked_provider_until_its_last_answer() {
    let (send, calls) = mpsc::channel();
    let guest = Guest::new(move |_, _, _, _| {
        let (resume, answer) = oneshot::channel();
        send.send(resume).unwrap();
        Box::pin(async move { answer.await.unwrap() })
    });
    let start = || {
        let command = guest.host.run_command(&guest.sender, "small");
        let resume = calls.recv_timeout(LARGE_WAIT).unwrap();
        assert_eq!(guest.waiting_for(), std::slice::from_ref(&guest.native));
        move || {
            assert!(resume.send(done(Value::U32(42))).is_ok());
            assert_eq!(wait(command), Ok(Ok(())));
        }
    };
    let first = start();
    let second = start();
    first();
    assert_eq!(guest.waiting_for(), std::slice::from_ref(&guest.native));
    second();
    assert!(guest.waiting_for().is_empty());
}

#[test]
fn a_restarted_sender_does_not_wait_for_its_old_native_call() {
    let (send, calls) = mpsc::channel();
    let guest = Guest::new(move |_, hold, _, _| {
        let send = send.clone();
        Box::pin(async move {
            let (resume, pause) = mpsc::channel();
            send.send((hold, resume)).unwrap();
            pause.recv_timeout(WAIT).unwrap();
            std::future::pending().await
        })
    });
    let command = guest.host.run_command(&guest.sender, "small");
    let (hold, resume) = calls.recv_timeout(LARGE_WAIT).unwrap();
    assert_eq!(guest.waiting_for(), std::slice::from_ref(&guest.native));
    guest.host.stop(&guest.sender);
    assert!(guest.host.activity().is_empty());
    guest.host.restart(&guest.sender);
    assert!(guest.waiting_for().is_empty());
    resume.send(()).unwrap();
    assert_eq!(wait(command), Err(RequestError::Interrupted));
    guest.run("alive").unwrap();
    assert!(guest.waiting_for().is_empty());
    assert_eq!(guest.host.usage(&guest.sender).0, 1);
    drop(hold);
    guest.wait_until_idle();
}

#[test]
fn canceled_calls_count_until_the_worker_drops_its_holds() {
    let mut limits = Limits::default();
    limits.requests.requests_per_peer = 2;
    let (send, worker) = mpsc::channel();
    let (guest, pauses) = Guest::observed(
        Files::new(),
        limits,
        NO_NEEDS,
        Box::new(move |_, hold, _, _| {
            if send.send(hold).is_ok() {
                Box::pin(std::future::pending())
            } else {
                ready(done(Value::U32(42)))
            }
        }),
    );
    let mut holds = Vec::new();
    for _ in 0..2 {
        let command = guest.host.run_command(&guest.sender, "cancel-number");
        let (_, resume) = pauses.recv_timeout(LARGE_WAIT).unwrap();
        holds.push(worker.recv_timeout(WAIT).unwrap());
        resume.send(()).unwrap();
        assert_eq!(wait(command), Ok(Ok(())));
    }
    guest.refused("Busy");
    assert_eq!(guest.count(), 2);
    drop(worker);
    drop(holds);
    guest.wait_until_idle();
    guest.run("small").unwrap();
    assert_eq!(guest.count(), 3);
}

#[test]
fn stopping_a_sender_keeps_its_workers_charge() {
    let (send, worker) = mpsc::channel();
    let guest = Guest::new(move |_, hold, _, _| {
        send.send(hold).unwrap();
        Box::pin(std::future::pending())
    });
    let command = guest.host.run_command(&guest.sender, "small");
    let hold = worker.recv_timeout(LARGE_WAIT).unwrap();
    guest.host.stop(&guest.sender);
    assert_eq!(
        guest.reports.recv_timeout(WAIT),
        Ok((guest.sender.clone(), Ended::Stopped))
    );
    assert_eq!(wait(command), Err(RequestError::Interrupted));
    assert_eq!(guest.host.usage(&guest.sender).0, 1);
    drop(hold);
    guest.wait_until_idle();
}

#[test]
fn a_worker_can_keep_the_charge_after_the_download_closes() {
    struct Source {
        hold: Option<Hold>,
        worker: mpsc::Sender<Hold>,
        writer: Endless,
    }

    impl Bytes for Source {
        fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
            if let Some(hold) = self.hold.take() {
                self.worker.send(hold).unwrap();
            }
            self.writer.poll_next(cx)
        }
    }

    let (send, worker) = mpsc::channel();
    let (dropped, last) = mpsc::channel();
    let guest = Guest::new(move |_, hold, _, _| {
        ready(done(Value::Bytes(Box::new(Source {
            hold: Some(hold),
            worker: send.clone(),
            writer: Endless {
                started: None,
                dropped: dropped.clone(),
                empty: false,
            },
        }))))
    });
    guest.run("download-forward-leave").unwrap();
    let hold = worker.recv_timeout(WAIT).unwrap();
    last.recv_timeout(WAIT).unwrap();
    assert_eq!(guest.host.usage(&guest.sender).0, 1);
    drop(hold);
    guest.wait_until_idle();
}

struct Panics;

impl Drop for Panics {
    fn drop(&mut self) {
        panic!("provider cleanup");
    }
}

impl Future for Panics {
    type Output = Answer;

    fn poll(self: std::pin::Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Answer> {
        Poll::Ready(done(Value::U32(42)))
    }
}

#[test]
fn a_panic_when_calling_polling_or_dropping_spares_the_sender() {
    for turn in 0..3 {
        let guest = Guest::new(move |_, _, _, _| match turn {
            0 => panic!("provider call"),
            1 => Box::pin(async { panic!("provider poll") }),
            _ => Box::pin(Panics),
        });
        guest.refused("Interrupted");
        assert_eq!(guest.count(), 1);
    }
}

#[test]
fn choosing_between_linked_and_loaded_providers() {
    let mut files = Files::new();
    let wasm = provider(&mut files, "test.other", NO_NEEDS, NO_NEEDS);
    let guest = Guest::open(
        files,
        Limits::default(),
        NO_NEEDS,
        Box::new(|_, _, _, _| ready(done(Value::U32(42)))),
    );
    assert!(guest.host.conflicts().contains(&VALUES.to_owned()));
    guest.refused("Unavailable");
    let mut selection = Selection {
        enabled: [guest.sender.clone(), wasm.clone(), guest.native.clone()].into(),
        ..Selection::default()
    };
    for id in [&wasm, &guest.native] {
        selection.providers.insert(VALUES.into(), id.clone());
        guest.host.select(&selection);
        guest.run("small").unwrap();
        assert_eq!(guest.count(), usize::from(id == &guest.native));
    }
    assert_eq!(guest.host.manifests().len(), 2);
    assert!(guest.host.subscriptions("event").is_empty());
    guest.host.restart(&guest.native);
    assert!(!guest.host.running().contains_key(&guest.native));
    selection.enabled.remove(&guest.native);
    guest.host.select(&selection);
    guest.refused("Unavailable");
}

#[test]
fn a_missing_grant_prevents_a_native_call() {
    for needs in [(true, false), (false, true)] {
        let guest = Guest::open(
            Files::new(),
            Limits::default(),
            needs,
            Box::new(|_, _, _, _| ready(Answer::Stopped)),
        );
        guest.refused("NotAllowed");
        assert_eq!(guest.count(), 0);
    }
}

#[test]
fn a_grant_is_checked_again_before_delivery() {
    let (send, receive) = mpsc::channel();
    let guest = Guest::open(
        Files::new(),
        Limits::default(),
        (false, true),
        Box::new(move |_, _, _, _| {
            let (resume, answer) = oneshot::channel();
            send.send(resume).unwrap();
            Box::pin(async move { answer.await.unwrap() })
        }),
    );
    let withdraw = guest.grant();
    let pending = guest.host.run_command(&guest.sender, "small");
    let resume = receive.recv_timeout(WAIT).unwrap();
    withdraw();
    assert!(resume.send(done(Value::U32(42))).is_ok());
    assert_eq!(wait(pending), Ok(Err("Refusal::Withheld".into())));
}

#[test]
fn the_sender_pays_for_the_answer_and_each_buffer() {
    let mut limits = Limits::default();
    limits.requests.bytes_per_peer = 127;
    let guest = Guest::open(
        Files::new(),
        limits,
        NO_NEEDS,
        Box::new(|_, _, _, _| ready(done(Value::U32(42)))),
    );
    guest.refused("AnswerLost");
    assert_eq!(guest.count(), 1);
    let mut limits = Limits::default();
    limits.requests.bytes = 65_536;
    let guest = Guest::open(
        Files::new(),
        limits,
        NO_NEEDS,
        Box::new(|_, _, _, _| unreachable!()),
    );
    assert_eq!(guest.run("upload-transfer"), Err("too-large".into()));
    assert_eq!(guest.run("download-transfer"), Err("too-large".into()));
    assert_eq!(guest.count(), 0);
}

struct Pieces {
    bytes: Vec<u8>,
    empty: bool,
    stop: bool,
}

impl Bytes for Pieces {
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
        if std::mem::take(&mut self.empty) {
            return Poll::Ready(Ok(Some(Vec::new())));
        }
        if self.bytes.is_empty() {
            return Poll::Ready(if self.stop { Err(Stopped) } else { Ok(None) });
        }
        let rest = self.bytes.split_off(200_000.min(self.bytes.len()));
        Poll::Ready(Ok(Some(std::mem::replace(&mut self.bytes, rest))))
    }
}

fn data(size: u32) -> Vec<u8> {
    (0..size).map(|n| (n % 251) as u8).collect()
}

#[test]
fn bytes_and_the_final_result_cross_in_both_directions() {
    let guest = Guest::new(|_, _, name, mut args| {
        let [Value::Text(mode), Value::U32(size), ..] = &args[..] else {
            unreachable!()
        };
        let expected = data(*size);
        let stop = mode == "interrupt";
        if name == "download" {
            return ready(done(Value::Bytes(Box::new(Pieces {
                bytes: expected,
                empty: true,
                stop,
            }))));
        }
        assert_eq!(name, "upload");
        let Value::Bytes(mut input) = args.pop().unwrap() else {
            unreachable!()
        };
        Box::pin(async move {
            let mut bytes = Vec::new();
            loop {
                match poll_fn(|cx| input.poll_next(cx)).await {
                    Ok(Some(piece)) => {
                        assert!((1..=65_536).contains(&piece.len()));
                        assert!(
                            piece.capacity() <= 2 * piece.len(),
                            "capacity {} for {} bytes",
                            piece.capacity(),
                            piece.len()
                        );
                        bytes.extend(piece);
                    }
                    end => {
                        assert_eq!(end, if stop { Err(Stopped) } else { Ok(None) });
                        for _ in 0..2 {
                            assert_eq!(poll_fn(|cx| input.poll_next(cx)).await, end);
                        }
                        assert!(bytes == expected);
                        return Answer::Done(Ok(None));
                    }
                }
            }
        })
    });
    for name in [
        "upload-sizes",
        "download-sizes",
        "upload-interrupt",
        "download-interrupt",
    ] {
        guest.run(name).unwrap();
    }
    assert_eq!(guest.count(), 14);
}

#[test]
fn a_withdrawn_grant_reaches_both_native_stream_directions() {
    for upload in [true, false] {
        let (send, receive) = mpsc::channel();
        let (guest, pauses) = Guest::observed(
            Files::new(),
            Limits::default(),
            (upload, !upload),
            Box::new(move |_, _, _, mut args| {
                if !upload {
                    return ready(done(Value::Bytes(Box::new(Pieces {
                        bytes: data(1),
                        empty: false,
                        stop: false,
                    }))));
                }
                let Some(Value::Bytes(mut input)) = args.pop() else {
                    unreachable!()
                };
                let (resume, gate) = oneshot::channel();
                send.send(resume).unwrap();
                Box::pin(async move {
                    gate.await.unwrap();
                    for _ in 0..3 {
                        assert_eq!(poll_fn(|cx| input.poll_next(cx)).await, Err(Stopped));
                    }
                    Answer::Done(Ok(None))
                })
            }),
        );
        let withdraw = guest.grant();
        let name = if upload {
            "upload-withdraw-first"
        } else {
            "download-withdraw-first"
        };
        let answer = guest.host.run_command(&guest.sender, name);
        let (_, resume) = pauses.recv_timeout(LARGE_WAIT).unwrap();
        withdraw();
        resume.send(()).unwrap();
        if upload {
            receive.recv_timeout(WAIT).unwrap().send(()).unwrap();
        }
        assert_eq!(wait(answer), Ok(Ok(())));
    }
}

struct FailingWriter {
    bytes: Option<Vec<u8>>,
    panic_on_drop: bool,
}

impl Bytes for FailingWriter {
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
        if self.bytes.is_none() && !self.panic_on_drop {
            panic!("writer poll");
        }
        Poll::Ready(Ok(self.bytes.take()))
    }
}

impl Drop for FailingWriter {
    fn drop(&mut self) {
        if self.panic_on_drop {
            panic!("writer cleanup");
        }
    }
}

#[test]
fn a_writer_panic_interrupts_only_the_stream() {
    for panic_on_drop in [true, false] {
        let guest = Guest::new(move |_, _, _, args| {
            let [_, Value::U32(size)] = args[..] else {
                unreachable!()
            };
            ready(done(Value::Bytes(Box::new(FailingWriter {
                bytes: Some(data(size)),
                panic_on_drop,
            }))))
        });
        guest.run("download-interrupt").unwrap();
        guest.run("alive").unwrap();
    }
}

#[test]
#[should_panic(expected = "duplicate native service")]
fn a_linked_module_must_declare_each_service_once() {
    let service = Contract {
        name: VALUES.parse().unwrap(),
        requires: Default::default(),
        reveals: Default::default(),
    };
    Native::new(
        [service.clone(), service],
        Service(Arc::default(), Box::new(|_, _, _, _| unreachable!())),
    );
}

struct Late {
    data: Option<Vec<u8>>,
    finish: oneshot::Receiver<()>,
}

impl Bytes for Late {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
        if let Some(piece) = self.data.take() {
            return Poll::Ready(Ok(Some(piece)));
        }
        std::pin::Pin::new(&mut self.finish)
            .poll(cx)
            .map(|result| result.map(|_| None).map_err(|_| Stopped))
    }
}

#[test]
fn a_download_that_ends_after_the_reader_leaves_can_still_succeed() {
    let (send, writers) = mpsc::channel();
    let (guest, readers) = Guest::observed(
        Files::new(),
        Limits::default(),
        NO_NEEDS,
        Box::new(move |_, _, _, args| {
            let [_, Value::U32(size)] = args[..] else {
                unreachable!()
            };
            let (finish, wait) = oneshot::channel();
            send.send(finish).unwrap();
            ready(done(Value::Bytes(Box::new(Late {
                data: Some(data(size)),
                finish: wait,
            }))))
        }),
    );
    let answer = guest.host.run_command(&guest.sender, "download-exact-late");
    for _ in 0..2 {
        let finish = writers.recv_timeout(LARGE_WAIT).unwrap();
        let (_, resume) = readers.recv_timeout(LARGE_WAIT).unwrap();
        assert_eq!(guest.host.usage(&guest.sender).0, 1);
        finish.send(()).unwrap();
        resume.send(()).unwrap();
    }
    assert_eq!(wait(answer), Ok(Ok(())));
    guest.wait_until_idle();
}

struct Endless {
    started: Option<mpsc::Sender<()>>,
    dropped: mpsc::Sender<()>,
    empty: bool,
}

impl Bytes for Endless {
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
        if let Some(started) = self.started.take() {
            started.send(()).unwrap();
        }
        Poll::Ready(Ok(Some(if self.empty {
            Vec::new()
        } else {
            data(200_000)
        })))
    }
}

impl Drop for Endless {
    fn drop(&mut self) {
        let _ = self.dropped.send(());
    }
}

#[test]
fn leaving_a_download_drops_the_native_writer() {
    let (started, first) = mpsc::channel();
    let (dropped, last) = mpsc::channel();
    let guest = Guest::new(move |_, _, _, _| {
        ready(done(Value::Bytes(Box::new(Endless {
            started: Some(started.clone()),
            dropped: dropped.clone(),
            empty: false,
        }))))
    });
    guest.run("download-forward-leave").unwrap();
    first.recv_timeout(WAIT).unwrap();
    last.recv_timeout(WAIT).unwrap();
    guest.wait_until_idle();
    guest.run("alive").unwrap();
}

#[test]
fn a_sender_can_stop_while_the_provider_sends_only_empty_pieces() {
    let (started, first) = mpsc::channel();
    let (dropped, last) = mpsc::channel();
    let guest = Guest::new(move |_, _, _, _| {
        ready(done(Value::Bytes(Box::new(Endless {
            started: Some(started.clone()),
            dropped: dropped.clone(),
            empty: true,
        }))))
    });
    let pending = guest.host.run_command(&guest.sender, "download-transfer");
    first.recv_timeout(WAIT).unwrap();
    assert_eq!(guest.host.usage(&guest.sender).0, 1);
    guest.host.stop(&guest.sender);
    last.recv_timeout(WAIT).unwrap();
    assert_eq!(
        guest.reports.recv_timeout(WAIT),
        Ok((guest.sender.clone(), Ended::Stopped))
    );
    assert_eq!(wait(pending), Err(RequestError::Interrupted));
}

#[test]
fn dropping_the_upload_stops_the_guest_writer() {
    let guest = Guest::new(|_, _, _, args| {
        assert!(matches!(args.last(), Some(Value::Bytes(_))));
        ready(Answer::Done(Ok(None)))
    });
    guest.run("upload-forward-leave").unwrap();
    guest.run("alive").unwrap();
    assert_eq!(guest.count(), 1);
}

#[test]
fn a_file_cannot_take_the_id_of_a_linked_module() {
    use super::support::{PING, command};
    use argone_policy::module_file::FileError;

    let mut files = Files::new();
    let other = files.add("other", PING);
    let native: ModuleId = "linked".parse().unwrap();
    let mut modules = files.modules([native.clone(), other.clone()].into());
    modules.files.insert(
        native.clone(),
        files.paths[&other].with_extension("missing"),
    );
    let service = Contract {
        name: VALUES.parse().unwrap(),
        requires: Default::default(),
        reveals: Default::default(),
    };
    modules.native.insert(
        native.clone(),
        Native::new(
            [service],
            Service(Arc::default(), Box::new(|_, _, _, _| unreachable!())),
        ),
    );
    let (host, errors) = Host::new(
        engine().unwrap(),
        modules,
        Limits::default(),
        None,
        |_| Ok(()),
        |_, _| {},
    );
    assert!(matches!(&errors[..], [(id, FileError::BuiltInId)] if id == &native));
    assert_eq!(
        errors[0].1.to_string(),
        "the module ID belongs to a built-in module"
    );
    assert_eq!(host.providers(VALUES), std::slice::from_ref(&native));
    assert_eq!(
        wait(command(&host, &native)),
        Err(RequestError::Unavailable)
    );
    assert_eq!(wait(command(&host, &other)), Ok(42));
}
