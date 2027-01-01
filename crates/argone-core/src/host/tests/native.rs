//! Call a linked provider through the same imports as a WebAssembly provider.

use super::contracts::{LARGE_WAIT, run_with_limit};
use super::routing::wait_for_pipes;
use super::support::notes::MANIFEST;
use super::support::routes::{
    NETWORK, NO_NEEDS, NOTES, VALUES, provider, sender, versioned_sender,
};
use super::support::{Files, WAIT, contract, wait};
use crate::host::pipe::CAPACITY;
use crate::host::shape::STREAM_BYTES;
use crate::host::{Ended, Host, Limits, Native, RequestError, engine};
use argone_abi::{Answer, Bytes, Caller, Hold, Provider, Stopped, VALUE_BYTES, Value};
use argone_policy::chain::Chain;
use argone_policy::contract::ContractName;
use argone_policy::manifest::Contract;
use argone_policy::module::ModuleId;
use argone_policy::registry::Selection;
use futures_channel::oneshot;
use futures_util::future::BoxFuture;
use std::future::poll_fn;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::task::{Context, Poll};

type Handler =
    dyn Fn(Caller, Hold, (&str, &str), Vec<Value>) -> BoxFuture<'static, Answer> + Send + Sync;

struct Service {
    name: &'static str,
    calls: Arc<AtomicUsize>,
    handler: Box<Handler>,
}

impl Service {
    fn unused() -> Self {
        Self {
            name: VALUES,
            calls: Arc::default(),
            handler: Box::new(|_, _, _, _| unreachable!()),
        }
    }
}

impl Provider for Service {
    fn call(
        &self,
        caller: Caller,
        hold: Hold,
        interface: &str,
        function: &str,
        arguments: Vec<Value>,
    ) -> BoxFuture<'static, Answer> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let name = ContractName::from_interface(interface).unwrap();
        assert_eq!(name.as_str(), self.name);
        (self.handler)(caller, hold, (interface, function), arguments)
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
        handler: impl Fn(Caller, Hold, (&str, &str), Vec<Value>) -> BoxFuture<'static, Answer>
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
        Self::linked(files, sender, VALUES, limits, needs, handler)
    }

    fn linked(
        files: Files,
        sender: ModuleId,
        name: &'static str,
        limits: Limits,
        needs: (bool, bool),
        handler: Box<Handler>,
    ) -> (Self, mpsc::Receiver<super::support::routes::Observed>) {
        let native: ModuleId = "linked".parse().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut modules = files.modules(files.paths.keys().cloned().collect());
        modules.selection.enabled.insert(native.clone());
        let service = Contract {
            name: name.parse().unwrap(),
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
        if name == NOTES {
            modules
                .selection
                .providers
                .insert(service.name.clone(), native.clone());
        }
        modules.native.insert(
            native.clone(),
            Native::new(
                [service],
                Service {
                    name,
                    calls: calls.clone(),
                    handler,
                },
            ),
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

    fn wait_for_zero_usage(&self) {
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
fn a_native_provider_receives_the_callers_patch_version() {
    let mut files = Files::new();
    let sender = versioned_sender(&mut files, "argone:test/values@0.1.3");
    let (guest, _) = Guest::linked(
        files,
        sender,
        VALUES,
        Limits::default(),
        NO_NEEDS,
        Box::new(|_, _, target, mut args| {
            assert_eq!(target, ("argone:test/values@0.1.3", "number"));
            ready(done(args.pop().unwrap()))
        }),
    );
    guest.run("patch").unwrap();
    assert_eq!(guest.count(), 1);
}

#[test]
fn the_contract_error_survives_but_a_providers_refusal_does_not() {
    let guest = Guest::new(|_, _, (_, name), args| {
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
    let guest = Guest::new(|_, _, (_, name), mut args| {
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
fn an_answer_must_match_the_declared_cases_fields_and_payloads() {
    let number = || Value::U32(7);
    let id = || ("id".into(), number());
    let bytes = || {
        Value::Bytes(Box::new(Pieces {
            bytes: data(1),
            empty: false,
            stop: false,
        }))
    };
    for (function, value) in [
        ("color", Value::Case("unknown".into(), None)),
        (
            "color",
            Value::Case("dark".into(), Some(Box::new(number()))),
        ),
        ("edit", Value::Case("unknown".into(), None)),
        ("edit", Value::Case("rename".into(), None)),
        ("item", Value::Record(vec![id()])),
        (
            "item",
            Value::Record(vec![
                id(),
                ("title".into(), Value::Text("new".into())),
                ("extra".into(), number()),
            ]),
        ),
        ("strings", Value::List(vec![number()])),
        ("maybe", Value::Option(Some(Box::new(number())))),
        ("outcome", Value::Result(Ok(None))),
        ("strings", Value::List(vec![bytes()])),
        ("number", bytes()),
    ] {
        let answer = std::sync::Mutex::new(Some(value));
        let guest = Guest::new(move |_, _, (_, name), mut args| {
            let value = if name == function {
                answer.lock().unwrap().take().unwrap()
            } else {
                args.pop().unwrap()
            };
            ready(done(value))
        });
        assert_eq!(
            guest.run("values"),
            Err("Refusal::AnswerLost".into()),
            "{function}"
        );
        guest.run("alive").unwrap();
    }
}

#[test]
fn two_senders_share_the_providers_last_place() {
    let mut files = Files::new();
    let second = files.add_plugin(
        "contracts",
        &MANIFEST.replace("test.contracts", "test.second"),
    );
    let limits = Limits {
        unfinished: 1,
        ..Limits::default()
    };
    let (send, calls) = mpsc::channel();
    let guest = Guest::open(
        files,
        limits,
        NO_NEEDS,
        Box::new(move |_, _, _, _| {
            let (resume, answer) = oneshot::channel();
            if send.send(resume).is_ok() {
                Box::pin(async move { answer.await.unwrap() })
            } else {
                ready(done(Value::U32(42)))
            }
        }),
    );
    assert_ne!(guest.sender, second);
    let first = guest.host.run_command(&guest.sender, "small");
    let resume = calls.recv_timeout(LARGE_WAIT).unwrap();
    drop(calls);
    let run = || run_with_limit(&guest.host, &second, "small", LARGE_WAIT);
    assert_eq!(run(), Err("Refusal::Busy".into()));
    assert_eq!(guest.count(), 1);
    assert!(resume.send(done(Value::U32(42))).is_ok());
    assert_eq!(wait(first), Ok(Ok(())));
    run().unwrap();
    assert_eq!(guest.count(), 2);
}

fn waiting_provider() -> (Guest, mpsc::Receiver<oneshot::Sender<Answer>>) {
    let (send, receive) = mpsc::channel();
    let guest = Guest::new(move |_, _, _, _| {
        let (resume, answer) = oneshot::channel();
        send.send(resume).unwrap();
        Box::pin(async move { answer.await.unwrap() })
    });
    (guest, receive)
}

#[test]
fn the_sender_can_work_while_another_thread_answers() {
    let (guest, receive) = waiting_provider();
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
    let (guest, calls) = waiting_provider();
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
    guest.wait_for_zero_usage();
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
    guest.wait_for_zero_usage();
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
    guest.wait_for_zero_usage();
}

#[test]
fn a_worker_can_keep_the_charge_after_the_download_closes() {
    struct WorkerSource {
        hold: Option<Hold>,
        worker: mpsc::Sender<Hold>,
        writer: Endless,
    }

    impl Bytes for WorkerSource {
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
        ready(done(Value::Bytes(Box::new(WorkerSource {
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
    let (requests, bytes, _) = guest.host.usage(&guest.sender);
    let arguments = 2 * VALUE_BYTES + "forward-leave".len();
    let answer = VALUE_BYTES + STREAM_BYTES;
    assert_eq!(requests, 1);
    assert_eq!(bytes, arguments + CAPACITY + answer);
    drop(hold);
    guest.wait_for_zero_usage();
}

#[derive(Default)]
struct Panics {
    drops: Arc<AtomicUsize>,
}

impl Drop for Panics {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::Relaxed);
        panic!("provider cleanup");
    }
}

impl Provider for Panics {
    fn call(
        &self,
        _: Caller,
        _: Hold,
        _: &str,
        _: &str,
        _: Vec<Value>,
    ) -> BoxFuture<'static, Answer> {
        unreachable!()
    }
}

#[test]
fn dropping_a_native_module_contains_a_panic_from_its_provider() {
    let provider = Panics::default();
    let drops = provider.drops.clone();
    drop(Native::new([], provider));
    assert_eq!(drops.load(Ordering::Relaxed), 1);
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
            _ => Box::pin(Panics::default()),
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
    let values: ContractName = VALUES.parse().unwrap();
    assert!(guest.host.conflicts().contains(&values));
    guest.refused("Unavailable");
    let mut selection = Selection {
        enabled: [guest.sender.clone(), wasm.clone(), guest.native.clone()].into(),
        ..Selection::default()
    };
    for id in [&wasm, &guest.native] {
        selection.providers.insert(values.clone(), id.clone());
        guest.host.select(&selection);
        guest.run("small").unwrap();
        assert_eq!(guest.count(), usize::from(id == &guest.native));
    }
    assert_eq!(guest.host.manifests().len(), 2);
    assert!(guest.host.subscriptions(&contract("event")).is_empty());
    guest.host.restart(&guest.native);
    assert!(!guest.host.running().contains_key(&guest.native));
    selection.enabled.remove(&guest.native);
    guest.host.select(&selection);
    guest.refused("Unavailable");
}

#[test]
fn a_native_provider_must_still_be_available_when_reserving_a_call() {
    let guest = Guest::new(|_, _, _, _| unreachable!());
    guest.run("alive").unwrap();
    let load = guest.host.running()[&guest.sender].0;
    let service = VALUES.parse().unwrap();
    let provider = guest.host.provider(&service).unwrap().native.unwrap();
    let available = provider.requests.available();
    let reserve = || {
        guest
            .host
            .native_request(&provider, &guest.sender, load, VALUE_BYTES, 0)
    };

    let mut selection = Selection {
        enabled: [guest.sender.clone()].into(),
        ..Selection::default()
    };
    guest.host.select(&selection);
    assert!(matches!(reserve(), Err(RequestError::Unavailable)));
    let (requests, bytes, _) = guest.host.usage(&guest.sender);
    assert_eq!((requests, bytes), (0, 0));
    assert_eq!(provider.requests.available(), available);

    selection.enabled.insert(guest.native.clone());
    selection
        .providers
        .insert(service.clone(), guest.sender.clone());
    guest.host.select(&selection);
    assert!(guest.host.provider(&service).is_none());
    reserve().unwrap();
}

#[test]
fn a_native_provider_can_finish_an_accepted_call_after_it_is_turned_off() {
    let (guest, receive) = waiting_provider();
    let pending = guest.host.run_command(&guest.sender, "small");
    let resume = receive.recv_timeout(WAIT).unwrap();
    drop(receive);
    guest.host.select(&Selection {
        enabled: [guest.sender.clone()].into(),
        ..Selection::default()
    });
    assert!(resume.send(done(Value::U32(42))).is_ok());
    assert_eq!(wait(pending), Ok(Ok(())));
    guest.refused("Unavailable");
    assert_eq!(guest.count(), 1);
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

fn upload(mut args: Vec<Value>) -> (u32, Box<dyn Bytes>) {
    let Some(Value::Bytes(input)) = args.pop() else {
        unreachable!()
    };
    let [Value::Text(_), Value::U32(size)] = args[..] else {
        unreachable!()
    };
    (size, input)
}

async fn read_upload(mut input: Box<dyn Bytes>) -> (Vec<u8>, Result<(), Stopped>) {
    let mut bytes = Vec::new();
    loop {
        match poll_fn(|cx| input.poll_next(cx)).await {
            Ok(Some(piece)) => bytes.extend(piece),
            end => return (bytes, end.map(|_| ())),
        }
    }
}

#[test]
fn another_thread_can_read_an_upload_and_answer() {
    let guest = Guest::new(|_, hold, (_, name), args| {
        assert_eq!(name, "upload");
        let (size, input) = upload(args);
        let (send, answer) = oneshot::channel();
        std::thread::spawn(move || {
            let (bytes, end) = futures_executor::block_on(read_upload(input));
            assert_eq!(end, Ok(()));
            assert!(bytes == data(size));
            drop(hold);
            assert!(send.send(Answer::Done(Ok(None))).is_ok());
        });
        Box::pin(async move { answer.await.unwrap() })
    });
    guest.run("upload-sizes").unwrap();
    assert_eq!(guest.count(), 5);
    guest.wait_for_zero_usage();
}

struct PendingUpload {
    input: Box<dyn Bytes>,
    hold: Hold,
    answer: oneshot::Sender<Answer>,
}

fn hold_upload(
    worker: &mpsc::Sender<PendingUpload>,
    hold: Hold,
    args: Vec<Value>,
) -> BoxFuture<'static, Answer> {
    let (_, input) = upload(args);
    let (answer, receive) = oneshot::channel();
    worker
        .send(PendingUpload {
            input,
            hold,
            answer,
        })
        .unwrap();
    Box::pin(async move { receive.await.unwrap() })
}

#[test]
fn stopping_the_sender_leaves_the_buffered_upload_for_the_worker() {
    let (send, worker) = mpsc::channel();
    let guest = Guest::new(move |_, hold, _, args| hold_upload(&send, hold, args));
    let command = guest.host.run_command(&guest.sender, "upload-transfer");
    let pending = worker.recv_timeout(LARGE_WAIT).unwrap();
    wait_for_pipes(&guest.host, &[65_536], 1);
    guest.host.stop(&guest.sender);
    assert_eq!(
        guest.reports.recv_timeout(WAIT),
        Ok((guest.sender.clone(), Ended::Stopped))
    );
    assert!(pending.answer.is_canceled());
    assert_eq!(wait(command), Err(RequestError::Interrupted));
    let (bytes, end) = wait(read_upload(pending.input));
    assert!(bytes == data(65_536));
    assert_eq!(end, Err(Stopped));
    assert_eq!(guest.host.usage(&guest.sender).0, 1);
    drop(pending.hold);
    guest.wait_for_zero_usage();
}

fn relay(
    handler: Box<Handler>,
) -> (
    Guest,
    ModuleId,
    mpsc::Receiver<super::support::routes::Observed>,
) {
    let mut files = Files::new();
    let sender = sender(&mut files);
    let relay = provider(&mut files, "test.provider", NO_NEEDS, NO_NEEDS);
    let (guest, pauses) = Guest::linked(files, sender, NOTES, Limits::default(), NO_NEEDS, handler);
    (guest, relay, pauses)
}

fn download(args: &[Value]) -> BoxFuture<'static, Answer> {
    let [Value::Text(_), Value::U32(size)] = args else {
        unreachable!()
    };
    ready(done(Value::Bytes(Box::new(Pieces {
        bytes: data(*size),
        empty: false,
        stop: false,
    }))))
}

#[test]
fn a_relay_passes_every_byte_and_the_result_to_and_from_a_native_provider() {
    let (guest, _, _) = relay(Box::new(|_, _, (_, name), args| {
        if name == "download" {
            return download(&args);
        }
        assert_eq!(name, "upload");
        let (size, input) = upload(args);
        Box::pin(async move {
            let (bytes, end) = read_upload(input).await;
            assert_eq!(end, Ok(()));
            assert!(bytes == data(size));
            Answer::Done(Ok(None))
        })
    }));
    for direction in ["upload", "download"] {
        guest.run(&format!("{direction}-forward-sizes")).unwrap();
        wait_for_pipes(&guest.host, &[], 0);
    }
    assert_eq!(guest.count(), 10);
}

#[test]
fn a_native_reader_gets_the_buffered_bytes_when_the_relay_stops() {
    let (send, worker) = mpsc::channel();
    let (guest, relay, _) = relay(Box::new(move |_, hold, _, args| {
        hold_upload(&send, hold, args)
    }));
    let command = guest
        .host
        .run_command(&guest.sender, "upload-forward-stop-relay");
    let pending = worker.recv_timeout(LARGE_WAIT).unwrap();
    wait_for_pipes(&guest.host, &[65_536], 1);
    guest.host.stop(&relay);
    assert_eq!(
        guest.reports.recv_timeout(WAIT),
        Ok((relay, Ended::Stopped))
    );
    assert!(pending.answer.is_canceled());
    let (bytes, end) = wait(read_upload(pending.input));
    assert!(bytes == data(65_536));
    assert_eq!(end, Err(Stopped));
    drop(pending.hold);
    assert_eq!(wait(command), Ok(Err("Refusal::Interrupted".into())));
}

#[test]
fn a_download_from_a_native_writer_is_interrupted_when_the_relay_stops() {
    let (guest, relay, pauses) = relay(Box::new(|_, _, _, args| download(&args)));
    let command = guest
        .host
        .run_command(&guest.sender, "download-forward-stop-relay");
    let (_, resume) = pauses.recv_timeout(LARGE_WAIT).unwrap();
    wait_for_pipes(&guest.host, &[65_536], 1);
    guest.host.stop(&relay);
    assert_eq!(
        guest.reports.recv_timeout(WAIT),
        Ok((relay, Ended::Stopped))
    );
    resume.send(()).unwrap();
    assert_eq!(wait(command), Ok(Ok(())));
}

#[test]
fn bytes_and_the_final_result_cross_in_both_directions() {
    let guest = Guest::new(|_, _, (_, name), mut args| {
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
    Native::new([service.clone(), service], Service::unused());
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
    guest.wait_for_zero_usage();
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
    guest.wait_for_zero_usage();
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
    modules
        .native
        .insert(native.clone(), Native::new([service], Service::unused()));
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
    assert_eq!(
        host.providers(&VALUES.parse::<ContractName>().unwrap()),
        std::slice::from_ref(&native)
    );
    assert_eq!(
        wait(command(&host, &native)),
        Err(RequestError::Unavailable)
    );
    assert_eq!(wait(command(&host, &other)), Ok(42));
}
