//! Publish and receive events through a module's contract.

use super::contract::{refused, starts};
use super::events::grant;
use super::support::routes::{Observed, link_observed, renamed};
use super::support::{
    CHANGED, CONTRACT_TYPES, EVENT, Files, PING, Reports, STREAM_EVENT, WAIT, assert_no_callers,
    command, event_export, event_import, open, ping_with_exports, publisher, subscriber, wait,
};
use crate::host::{Ended, Host, Limits, engine};
use argone_policy::module::ModuleId;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

const ANSWER: &str = r#"async (param "who" (own $caller)) (result (result u32 (error $refusal)))"#;
const SERVICE: &str = r#"
id = "test.service"
name = "Service"
version = "1.0.0"
interface = "0.1.0"
services = [{ name = "argone:test/changed@0.1", requires = [], reveals = [] }]
"#;

#[test]
fn an_event_returns_nothing_and_takes_no_stream() {
    for (signature, flat, reason) in [
        (ANSWER, "i32", "returns a value"),
        (STREAM_EVENT, "i32 i32 i32", "takes a byte stream"),
    ] {
        let mut files = Files::new();
        let component = |body| ping_with_exports(&format!("{CONTRACT_TYPES}{body}"));
        let publisher = files.add("publisher", &component(event_import(signature)));
        let subscriber = files.add_with_subscriptions(
            "subscriber",
            &component(event_export(signature, flat)),
            &["changed"],
        );
        let (host, reports) = open(&files);
        for id in [&publisher, &subscriber] {
            assert_eq!(
                refused(&host, &reports, id),
                format!("{CHANGED} edited is an event but {reason}")
            );
        }
    }
}

#[test]
fn a_service_that_is_also_a_subscription_follows_the_event_rules() {
    let manifest = format!("{SERVICE}subscriptions = ['argone:test/changed@0.1']");
    for signature in [EVENT, ANSWER] {
        let mut files = Files::new();
        let function = event_export(signature, "i32");
        let component = ping_with_exports(&format!("{CONTRACT_TYPES}{function}"));
        let id = files.add_packed(&wat::parse_str(component).unwrap(), &manifest);
        let (host, reports) = open(&files);
        if signature == EVENT {
            starts(&host, &reports, &id);
        } else {
            assert_eq!(
                refused(&host, &reports, &id),
                format!("{CHANGED} edited is an event but returns a value")
            );
        }
    }
}

#[test]
fn a_service_with_the_name_of_an_event_can_return_a_value() {
    let manifest = format!(
        "{SERVICE}events = [{{ name = 'argone:test/changed@0.1', requires = [], reveals = [] }}]"
    );
    let mut files = Files::new();
    let publisher = event_import(EVENT);
    let provider = event_export(ANSWER, "i32");
    let component = ping_with_exports(&format!("{CONTRACT_TYPES}{publisher}{provider}"));
    let id = files.add_packed(&wat::parse_str(component).unwrap(), &manifest);
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}

fn listen(files: &Files) -> (Host, Reports, Receiver<Observed>) {
    let (send, observed) = mpsc::channel();
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), link_observed(send));
    (host, reports, observed)
}

fn pair(files: &mut Files) -> (ModuleId, ModuleId) {
    let sender = files.add_plugin("publisher", &publisher(false));
    let listener = files.add_plugin("subscriber", &subscriber("listener", false));
    (sender, listener)
}

fn run(host: &Host, id: &ModuleId, name: &str) -> Result<(), String> {
    wait(host.run_command(id, name)).unwrap()
}

fn received(host: &Host, listener: &ModuleId) -> String {
    run(host, listener, "received").unwrap_err()
}

#[test]
fn every_subscriber_receives_the_values() {
    let mut files = Files::new();
    let (sender, first) = pair(&mut files);
    let second = files.add_plugin("subscriber", &subscriber("other", false));
    let (host, _, observed) = listen(&files);
    for name in ["edit", "close", "list"] {
        run(&host, &sender, name).unwrap();
    }
    for _ in 0..2 {
        let (_, resume) = observed.recv_timeout(WAIT).unwrap();
        resume.send(()).unwrap();
    }
    for id in [&first, &second] {
        assert_eq!(
            received(&host, id),
            "edit 7 Notebook, close 7, list 10000 9999 Note 9999"
        );
        assert_no_callers(&host, id);
    }
    assert_no_callers(&host, &sender);
}

#[test]
fn a_subscriber_joins_the_chain_and_the_publisher_does_not_wait() {
    let mut files = Files::new();
    let (sender, listener) = pair(&mut files);
    let (host, _, observed) = listen(&files);
    run(&host, &sender, "hold").unwrap();
    let (chain, resume) = observed.recv_timeout(WAIT).unwrap();
    let ids: Vec<_> = chain.modules().iter().map(|module| module.id()).collect();
    assert_eq!(ids, [&sender, &listener]);
    run(&host, &sender, "close").unwrap();
    resume.send(()).unwrap();
}

#[test]
fn a_later_event_can_start_before_an_earlier_one_finishes() {
    let mut files = Files::new();
    let (sender, listener) = pair(&mut files);
    let (host, _, observed) = listen(&files);
    run(&host, &sender, "hold").unwrap();
    let (_, resume) = observed.recv_timeout(WAIT).unwrap();
    run(&host, &sender, "close").unwrap();
    assert_eq!(received(&host, &listener), "edit 8 Notebook, close 7");
    resume.send(()).unwrap();
}

#[test]
fn a_declared_event_never_reaches_a_provider() {
    let mut files = Files::new();
    let sender = files.add_plugin("publisher", &publisher(false));
    let manifest = subscriber("provider", false).replace(
        r#"subscriptions = ["argone:test/changed@0.1"]"#,
        "services = [{ name = 'argone:test/changed@0.1', requires = [], reveals = [] }]",
    );
    let provider = files.add_plugin("subscriber", &manifest);
    let (host, _, _) = listen(&files);
    run(&host, &sender, "edit").unwrap();
    assert!(!host.running().contains_key(&provider));
    assert_eq!(received(&host, &provider), "");
}

#[test]
fn an_event_at_another_minor_version_is_a_call() {
    let mut files = Files::new();
    let bytes = renamed("publisher", CHANGED, "argone:test/changed@0.2.0");
    let sender = files.add_component("publisher-minor", &bytes, &publisher(false));
    let listener = files.add_plugin("subscriber", &subscriber("listener", false));
    let (host, _, _) = listen(&files);
    assert_eq!(
        run(&host, &sender, "edit"),
        Err("Refusal::Unavailable".into())
    );
    assert_eq!(received(&host, &listener), "");
}

#[test]
fn publishing_without_subscribers_succeeds() {
    let mut files = Files::new();
    let sender = files.add_plugin("publisher", &publisher(false));
    let (host, _) = open(&files);
    run(&host, &sender, "edit").unwrap();
    assert_no_callers(&host, &sender);
}

#[test]
fn the_size_limit_counts_the_values() {
    let mut files = Files::new();
    let (sender, listener) = pair(&mut files);
    let (host, _, _) = listen(&files);
    assert_eq!(run(&host, &sender, "over"), Err("Refusal::TooLarge".into()));
    assert!(!host.running().contains_key(&listener));
    run(&host, &sender, "exact").unwrap();
    assert_eq!(received(&host, &listener), "edit 9 4194112");
}

#[test]
fn publishing_needs_every_grant() {
    let mut files = Files::new();
    let sender = files.add_plugin("publisher", &publisher(true));
    let allowed = files.add_plugin("subscriber", &subscriber("allowed", true));
    let denied = files.add_plugin("subscriber", &subscriber("denied", false));
    let (host, _, _) = listen(&files);
    assert_eq!(
        run(&host, &sender, "edit"),
        Err("Refusal::NotAllowed".into())
    );
    assert!(!host.running().contains_key(&allowed));
    grant(&files, &host, &[&sender, &allowed]);
    run(&host, &sender, "edit").unwrap();
    assert_eq!(received(&host, &allowed), "edit 7 Notebook");
    assert!(!host.running().contains_key(&denied));
    assert_eq!(received(&host, &denied), "");
}

#[test]
fn a_subscriber_without_a_matching_function_stays_alive() {
    let mut files = Files::new();
    let sender = files.add_plugin("publisher", &publisher(false));
    let absent = files.add_with_subscriptions("absent", PING, &["changed"]);
    let edited = event_export(EVENT, "i32");
    let other = ping_with_exports(&format!("{CONTRACT_TYPES}{edited}"));
    let different = files.add_with_subscriptions("different", &other, &["changed"]);
    let (host, reports) = open(&files);
    for name in ["close", "edit"] {
        run(&host, &sender, name).unwrap();
        for id in [&absent, &different] {
            assert!(host.running().contains_key(id));
            assert_no_callers(&host, id);
            assert_eq!(wait(command(&host, id)), Ok(42));
        }
    }
    assert_eq!(
        reports.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
}

#[test]
fn a_subscriber_cannot_answer_or_stop_the_publisher() {
    let mut files = Files::new();
    let (sender, listener) = pair(&mut files);
    let (host, reports, _) = listen(&files);
    run(&host, &sender, "refuse").unwrap();
    assert_eq!(received(&host, &listener), "close 8");
    let load = host.running()[&sender].0;
    run(&host, &sender, "trap").unwrap();
    let (id, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(id, listener);
    assert!(matches!(end, Ended::Failed(_)));
    run(&host, &sender, "edit").unwrap();
    assert_eq!(host.running()[&sender].0, load);
}

#[test]
fn a_subscriber_at_another_patch_receives_the_event() {
    let mut files = Files::new();
    let sender = files.add_plugin("publisher", &publisher(false));
    let bytes = renamed("subscriber", CHANGED, "argone:test/changed@0.1.3");
    let listener = files.add_component("subscriber-patch", &bytes, &subscriber("listener", false));
    let (host, _, _) = listen(&files);
    run(&host, &sender, "edit").unwrap();
    assert_eq!(received(&host, &listener), "edit 7 Notebook");
}

#[test]
fn an_undeclared_event_is_a_call_without_a_provider() {
    let mut files = Files::new();
    let manifest = publisher(false)
        .lines()
        .filter(|line| !line.starts_with("events ="))
        .collect::<Vec<_>>()
        .join("\n");
    let sender = files.add_plugin("publisher", &manifest);
    let listener = files.add_plugin("subscriber", &subscriber("listener", false));
    let (host, _, _) = listen(&files);
    assert_eq!(
        run(&host, &sender, "edit"),
        Err("Refusal::Unavailable".into())
    );
    assert_eq!(received(&host, &listener), "");
}
