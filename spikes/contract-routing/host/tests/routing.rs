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
fn counts_a_request_like_its_sender() {
    use abi::{Value, request_bytes};

    let sender = Core::native(GUEST).unwrap();
    let bytes = sender.scenario("size").unwrap().parse::<u64>().unwrap();
    assert_eq!(bytes, 8 + "résumé".len() as u64);
    assert_eq!(sender.request_bytes(), bytes);
    assert_eq!(sender.calls(), 1);
    let nested = Value::Record(vec![
        ("data", Value::Bytes(vec![0, 1, 2])),
        (
            "tags",
            Value::List(vec![Value::Text("é".into()), Value::U32(0)]),
        ),
    ]);
    assert_eq!(request_bytes(&[nested]), 8 + 3 + 2 * 8 + 2);

    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("hundred").unwrap(), "100 notes");
    assert_eq!(core.scenario("large").unwrap(), "16777216 bytes, complete");
    assert_eq!(core.calls(), 2);
}

#[test]
fn routes_a_call_it_has_no_types_for() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("find").unwrap(), "42:rust:one,two");
    assert_eq!(core.calls(), 1);
}

fn refused(provider: &str, scenario: &str, reason: &str) {
    let core = Core::load(GUEST, provider).unwrap();
    let answer = core.scenario(scenario).unwrap();
    assert_eq!(core.calls(), 0, "the provider ran for {scenario}");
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
fn refuses_a_different_parameter_type() {
    refused(OTHER, "pieces", "different-type");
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
    assert_eq!(core.copied_chains(), [["sender", "provider"]]);
    assert_eq!(core.calls(), 1);
}

#[test]
fn carries_a_stream_of_bytes() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("read").unwrap(), "131089 bytes, complete");
    assert_eq!(core.scenario("write").unwrap(), "131089 bytes");
    assert_eq!(core.calls(), 2);
}

#[test]
fn carries_a_stream_of_core_items() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert_eq!(core.scenario("pieces").unwrap(), "17:one,21:two, complete");
    assert_eq!(core.documents(), [17, 21]);
    assert_eq!(core.calls(), 1);
}

#[test]
fn a_native_provider_answers() {
    let sender = Core::native(GUEST).unwrap();
    assert_eq!(sender.scenario("find").unwrap(), "99:rust:native");
    assert_eq!(sender.calls(), 1);
}

#[test]
fn a_native_provider_streams_bytes() {
    let sender = Core::native(GUEST).unwrap();
    assert_eq!(sender.scenario("read").unwrap(), "131089 bytes, complete");
    assert_eq!(sender.calls(), 1);
}

#[test]
fn a_native_stream_of_another_type_is_refused() {
    let sender = Core::native(GUEST).unwrap();
    let answer = sender.scenario("pieces").unwrap();
    assert!(answer.contains("different-type"), "{answer}");
    assert_eq!(sender.calls(), 1);
    assert_eq!(sender.scenario("ping").unwrap(), "alive");
}

#[test]
fn a_native_answer_with_swapped_names_is_refused() {
    let sender = Core::native(GUEST).unwrap();
    let answer = sender.scenario("swapped").unwrap();
    assert!(
        answer.contains("Refused") && answer.contains("different-type"),
        "{answer}"
    );
    assert_eq!(sender.calls(), 1);
    assert_eq!(sender.scenario("ping").unwrap(), "alive");
}

#[test]
fn a_wrong_native_answer_ends_nobody() {
    let sender = Core::native(GUEST).unwrap();
    let answer = sender.scenario("wrong").unwrap();
    assert!(
        answer.contains("Refused") && answer.contains("different-type"),
        "{answer}"
    );
    assert_eq!(sender.scenario("ping").unwrap(), "alive");
    assert_eq!(sender.scenario("find").unwrap(), "99:rust:native");
    assert_eq!(sender.calls(), 2);
}

#[test]
fn checks_every_grant_before_wasm_dispatch() {
    let core = Core::load(GUEST, GUEST).unwrap();
    for granted in [["sender"], ["provider"]] {
        core.sender().set_grants(&granted);
        let answer = core.scenario("find").unwrap();
        assert!(answer.contains("unavailable"), "{answer}");
        assert_eq!(core.calls(), 0);
        assert_eq!(core.provider_scenario("ping").unwrap(), "alive");
    }
    core.sender().set_grants(&["sender", "provider"]);
    assert_eq!(core.scenario("find").unwrap(), "42:rust:one,two");
    assert_eq!(core.calls(), 1);
}

#[test]
fn checks_every_grant_before_native_dispatch() {
    let sender = Core::native(GUEST).unwrap();
    for granted in [["sender"], ["provider"]] {
        sender.set_grants(&granted);
        let answer = sender.scenario("find").unwrap();
        assert!(answer.contains("unavailable"), "{answer}");
        assert_eq!(sender.calls(), 0);
        assert_eq!(sender.scenario("ping").unwrap(), "alive");
    }
    sender.set_grants(&["sender", "provider"]);
    assert_eq!(sender.scenario("find").unwrap(), "99:rust:native");
    assert_eq!(sender.calls(), 1);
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
    assert_eq!(core.scenario("resume").unwrap(), "131089 bytes, complete");
    assert_eq!(core.peak_in_flight(), 65536);
    assert_eq!(core.scenario("large").unwrap(), "16777216 bytes, complete");
    assert_eq!(core.peak_in_flight(), 65536);
    assert_eq!(core.provider_scenario("ping").unwrap(), "alive");
}

#[test]
fn a_stream_ends_when_a_side_stops() {
    let reader_stops = paused_stream();
    reader_stops.stop_sender().unwrap();
    reader_stops.wait_for_reader_drop().unwrap();
    assert_eq!(
        reader_stops.provider_scenario("status").unwrap(),
        "65553 left"
    );
    assert_eq!(reader_stops.provider_scenario("ping").unwrap(), "alive");

    let writer_stops = paused_stream();
    writer_stops.stop_provider().unwrap();
    assert_eq!(
        writer_stops.scenario("resume").unwrap(),
        "65536 bytes, Interrupted"
    );
    assert_eq!(writer_stops.scenario("ping").unwrap(), "alive");
}

#[test]
fn a_sender_that_stops_cuts_its_stream() {
    let core = Core::load(GUEST, GUEST).unwrap();
    assert!(core.scenario("cut").is_err());
    assert_eq!(
        core.provider_scenario("received").unwrap(),
        "65536 bytes, Interrupted"
    );
}

#[test]
fn refuses_a_stream_without_a_final_result() {
    for scenario in [
        "bare-answer",
        "bare-argument",
        "other-result",
        "string-error",
        "success-value",
    ] {
        refused(GUEST, scenario, "unsupported-type");
    }
}

#[test]
fn finds_a_document_inside_an_argument() {
    let guest = component("document", DOCUMENT.into());
    let missing = Core::load(&guest, GUEST).unwrap();
    assert_eq!(missing.scenario("attach").unwrap(), "no");
    assert_eq!(missing.calls(), 0);
    assert_eq!(missing.handle_counts().unwrap(), (0, 0));
    let core = Core::load(&guest, &guest).unwrap();
    assert_eq!(core.scenario("attach").unwrap(), "ok");
    assert_eq!(core.calls(), 1);
    assert_eq!(core.documents(), [73]);
    assert_eq!(core.handle_counts().unwrap(), (0, 0));
}

const DOCUMENT: &str = r#"(component
    (import "argone:routing/core@0.1.0" (instance $core
        (export "caller" (type $c (sub resource)))
        (export "document" (type $d (sub resource)))
        (type $r (enum "unavailable" "different-type" "unsupported-type" "interrupted"))
        (export "refusal" (type (eq $r)))
        (export "begin" (func (result (own $c))))
        (export "test-document" (func (result (own $d))))))
    (alias export $core "caller" (type $caller))
    (alias export $core "document" (type $document))
    (alias export $core "refusal" (type $refusal))
    (alias export $core "begin" (func $begin))
    (alias export $core "test-document" (func $new))
    (type $attach (func async (param "caller" (own $caller))
        (param "items" (list (tuple string (borrow $document))))
        (result (result u32 (error $refusal)))))
    (import "argone:routing/notes@0.1.0" (instance $in
        (export "attach" (func (type $attach)))))
    (alias export $in "attach" (func $send))
    (core module $mem (memory (export "memory") 1))
    (core instance $memory (instantiate $mem))
    (alias core export $memory "memory" (core memory $m))
    (core func $begin (canon lower (func $begin)))
    (core func $new (canon lower (func $new)))
    (core func $drop-caller (canon resource.drop $caller))
    (core func $drop-document (canon resource.drop $document))
    (core func $send (canon lower (func $send) (memory $m)))
    (core module $module
        (import "" "memory" (memory 1))
        (import "" "begin" (func $begin (result i32)))
        (import "" "new" (func $new (result i32)))
        (import "" "drop-caller" (func $drop-caller (param i32)))
        (import "" "drop-document" (func $drop-document (param i32)))
        (import "" "send" (func $send (param i32 i32 i32 i32)))
        (data (i32.const 64) "okno")
        (global $top (mut i32) (i32.const 128))
        (func (export "alloc") (param i32 i32 i32 i32) (result i32)
            global.get $top
            (global.set $top (i32.add (global.get $top) (i32.const 64))))
        (func (export "scenario") (param i32 i32) (result i32)
            (local $doc i32)
            (local.set $doc (call $new))
            (i32.store (i32.const 0) (i32.const 64))
            (i32.store (i32.const 4) (i32.const 2))
            (i32.store (i32.const 8) (local.get $doc))
            (call $send (call $begin) (i32.const 0) (i32.const 1) (i32.const 16))
            (call $drop-document (local.get $doc))
            (i32.store (i32.const 32) (select (i32.const 64) (i32.const 66)
                (i32.and (i32.eqz (i32.load8_u (i32.const 16)))
                    (i32.eq (i32.load (i32.const 20)) (i32.const 1)))))
            (i32.store (i32.const 36) (i32.const 2))
            i32.const 32)
        (func (export "attach") (param i32 i32 i32) (result i32)
            (call $drop-caller (local.get 0))
            (call $drop-document (i32.load offset=8 (local.get 1)))
            (i32.store (i32.const 20) (local.get 2))
            i32.const 16))
    (core instance $i (instantiate $module (with "" (instance
        (export "memory" (memory $m))
        (export "begin" (func $begin))
        (export "new" (func $new))
        (export "drop-caller" (func $drop-caller))
        (export "drop-document" (func $drop-document))
        (export "send" (func $send))))))
    (alias core export $i "alloc" (core func $alloc))
    (func (export "scenario") async (param "name" string) (result string)
        (canon lift (core func $i "scenario") (memory $m) (realloc $alloc)))
    (func $receive (type $attach)
        (canon lift (core func $i "attach") (memory $m) (realloc $alloc)))
    (instance $out
        (export "caller" (type $caller))
        (export "document" (type $document))
        (export "refusal" (type $refusal))
        (export "attach" (func $receive)))
    (export "argone:routing/notes@0.1.0" (instance $out)))"#;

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
                (type $short (enum "unavailable"))
                (export "short-refusal" (type $short-refusal (eq $short)))
                (type $short-answer (result (error $short-refusal)))
                (type $other (variant (case "other" u32)))
                (export "other-error" (type $other-error (eq $other)))
                (type $other-answer (result (error $other-error)))
                (export "{name}" (func {signature})))))"#
        ),
    );
    load_error(&file, name, reason);
}

fn load_error(file: &str, name: &str, reason: &str) {
    let Err(error) = Core::load(file, file) else {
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
    broken(
        "borrowed-caller",
        r#"async (param "caller" (borrow $resource)) (result $answer)"#,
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
    broken(
        "own-refusal",
        r#"async (param "caller" $own) (result $short-answer)"#,
        "cannot carry a refusal",
    );
    broken(
        "no-refusal-case",
        r#"async (param "caller" $own) (result $other-answer)"#,
        "cannot carry a refusal",
    );
}

#[test]
fn refuses_a_bad_contract_on_the_export_side() {
    let file = component(
        "bad-export",
        r#"(component
            (core module $module (func (export "run") (result i32) i32.const 0))
            (core instance $i (instantiate $module))
            (func $run (result u32) (canon lift (core func $i "run")))
            (instance $out (export "bad-export" (func $run)))
            (export "argone:routing/broken@0.1.0" (instance $out)))"#
            .into(),
    );
    load_error(&file, "bad-export", "caller first");
}
