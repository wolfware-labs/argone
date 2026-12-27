//! Check contract routing between two stores.

use contract_routing_host::Core;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const GUEST: &str = env!("CONTRACT_ROUTING_GUEST");
const OTHER: &str = env!("CONTRACT_ROUTING_OTHER_GUEST");

#[test]
fn routes_a_call_it_has_no_types_for() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("find").unwrap(), "42:rust:one,two");
    assert_eq!(core.calls(), 1);
}

fn refused(provider: &str, scenario: &str, reason: &str) {
    let core = Core::load(GUEST, provider).unwrap();
    let answer = core.scenario(scenario).unwrap();
    assert_eq!(core.calls(), 0, "the provider ran");
    assert!(answer.contains(reason), "{answer}");
    if scenario == "find" {
        assert!(answer.contains("Refused"), "{answer}");
    }
    assert_eq!(core.provider_scenario("ping").unwrap(), "alive");
    assert_eq!(core.scenario("ping").unwrap(), "alive");
}

#[test]
fn refuses_a_different_type() {
    refused(OTHER, "find", "different-type");
}

#[test]
fn refuses_a_missing_export() {
    refused(OTHER, "read", "unavailable");
}

#[test]
fn refuses_a_stream_of_unknown_items() {
    refused(GUEST, "watch", "unsupported-type");
}

#[test]
fn a_provider_that_stops_refuses_the_call() {
    let core = Core::load(GUEST, GUEST).unwrap();
    let stopped = core.scenario("stop").unwrap();
    assert!(
        stopped.contains("Refused") && stopped.contains("interrupted"),
        "{stopped}"
    );
    let next = core.scenario("find").unwrap();
    assert!(
        next.contains("Refused") && next.contains("unavailable"),
        "{next}"
    );
    assert_eq!(core.calls(), 1);
    assert_eq!(core.scenario("ping").unwrap(), "alive");
}

#[test]
fn passes_the_contracts_own_error() {
    let core = Core::load(GUEST, GUEST).unwrap();
    let answer = core.scenario("empty").unwrap();
    assert!(answer.contains("EmptyPrefix"), "{answer}");
    assert_eq!(core.calls(), 1);
}

#[test]
fn a_deferred_call_keeps_its_caller() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("defer").unwrap(), "42:deferst:one,two");
    assert_eq!(core.provider_scenario("later").unwrap(), "copied");
    assert_eq!(core.provider_scenario("later").unwrap(), "none");
    assert_eq!(core.calls(), 1);
}

#[test]
fn carries_a_stream_of_bytes() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("read").unwrap(), "131089 bytes");
    assert_eq!(core.scenario("write").unwrap(), "131089 bytes");
    assert_eq!(core.calls(), 2);
}

#[test]
fn carries_a_stream_of_core_items() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("pieces").unwrap(), "17:one,21:two");
    assert_eq!(core.documents(), [17, 21]);
    assert_eq!(core.calls(), 1);
}

fn paused_stream() -> Core {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("hold").unwrap(), "holding");
    assert_eq!(core.wait_for_full_buffer().unwrap(), 65536);
    core
}

#[test]
fn a_slow_reader_holds_the_writer_back() {
    let core = paused_stream();
    assert_eq!(core.provider_scenario("status").unwrap(), "writing");
    assert_eq!(core.scenario("resume").unwrap(), "131089 bytes");
    assert_eq!(core.peak_bytes(), 65536);
    assert_eq!(core.provider_scenario("ping").unwrap(), "alive");
}

#[test]
fn a_stream_ends_when_a_side_stops() {
    let reader_stops = paused_stream();
    reader_stops.stop_sender().unwrap();
    reader_stops.wait_for_reader_drop().unwrap();
    assert_eq!(reader_stops.provider_scenario("ping").unwrap(), "alive");

    let writer_stops = paused_stream();
    writer_stops.stop_provider().unwrap();
    assert_eq!(writer_stops.scenario("resume").unwrap(), "65536 bytes");
    assert_eq!(writer_stops.scenario("ping").unwrap(), "alive");
}

fn component(name: &str, wat: String) -> String {
    let file = Path::new(GUEST).with_file_name(format!("{name}.wasm"));
    let (send, receive) = mpsc::channel();
    let output = file.clone();
    std::thread::spawn(move || {
        let mut child = Command::new("wasm-tools")
            .args(["parse", "-o"])
            .arg(output)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(wat.as_bytes())
            .unwrap();
        send.send(child.wait().unwrap()).unwrap();
    });
    assert!(
        receive
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .success()
    );
    file.to_str().unwrap().to_owned()
}

fn broken(name: &str, signature: &str, reason: &str) {
    let file = component(
        name,
        format!(
            r#"
        (component
            (import "argone:routing/core@0.1.0" (instance $core
                (export "caller" (type (sub resource)))))
            (alias export $core "caller" (type $caller))
            (import "argone:routing/broken@0.1.0" (instance
                (export "caller" (type $resource (eq $caller)))
                (type $own (own $resource))
                (type $error (enum "unavailable" "different-type" "unsupported-type" "interrupted"))
                (export "refusal" (type $refusal (eq $error)))
                (type $answer (result (error $refusal)))
                (export "{name}" (func {signature})))))"#
        ),
    );
    let Err(error) = Core::load(&file, &file) else {
        panic!("accepted {name}");
    };
    let message = format!("{error:#}");
    assert!(
        message.contains(name) && message.contains(reason),
        "{message}"
    );
}

#[test]
fn refuses_contracts_without_a_leading_caller() {
    broken(
        "no-caller",
        r#"async (param "prefix" string) (result $answer)"#,
        "caller first",
    );
    broken(
        "caller-last",
        r#"async (param "prefix" string) (param "caller" $own) (result $answer)"#,
        "caller first",
    );
}

#[test]
fn refuses_a_function_that_is_not_async() {
    broken(
        "not-async",
        r#"(param "caller" $own) (result $answer)"#,
        "must be async",
    );
}

#[test]
fn refuses_an_answer_without_a_refusal() {
    broken(
        "no-refusal",
        r#"async (param "caller" $own) (result u32)"#,
        "cannot carry a refusal",
    );
}
