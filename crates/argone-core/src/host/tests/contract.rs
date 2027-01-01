//! Check the contracts a module imports and exports at each start.

use super::support::{
    ALL_TYPES, ALL_VALUES, BARE_PING, COMMANDS, CONTRACT_TYPES, FINISH, Files, NESTED_PING, PING,
    PING_NAME, PING_WITH_TYPES, PREPARE, Reports, WAIT, command, command_interface, contract_ping,
    has_saved_code, imported_resources, lifecycle_interface, open, ping_with_exports, provider,
    service, wait,
};
use crate::host::{Ended, Host, Limits, RequestError, engine};
use argone_policy::module::ModuleId;

pub(super) fn starts(host: &Host, reports: &Reports, id: &ModuleId) {
    assert_eq!(wait(command(host, id)), Ok(42));
    host.stop(id);
    assert_eq!(reports.recv_timeout(WAIT), Ok((id.clone(), Ended::Stopped)));
}

pub(super) fn refused(host: &Host, reports: &Reports, id: &ModuleId) -> String {
    assert_eq!(wait(command(host, id)), Err(RequestError::Unavailable));
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(&module, id);
    let Ended::Failed(message) = end else {
        panic!("expected a load failure, got {end:?}");
    };
    message
}

#[test]
fn a_module_can_import_64_distinct_resources_and_reuse_them() {
    let mut files = Files::new();
    let id = files.add("resources", &imported_resources(63));
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}

#[test]
fn a_module_cannot_import_a_65th_resource() {
    let mut files = Files::new();
    let id = files.add("resources", &imported_resources(64));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module imports more than 64 resources"
    );
}

#[test]
fn lifecycle_needs_both_async_functions_with_their_exact_types() {
    let prepare = service(PREPARE, "i32 i32 i64 i32");
    let finish = service(FINISH, "i32 i32 i64 i32 i32");
    let sync_prepare = service(PREPARE.strip_prefix("async ").unwrap(), "i32 i32 i64 i32");
    let sync_finish = service(
        FINISH.strip_prefix("async ").unwrap(),
        "i32 i32 i64 i32 i32",
    )
    .replace("i64 i32 i32) (result i32)", "i64 i32 i32)");
    let extra_prepare = service(
        &PREPARE.replace("(result", r#"(param "extra" u32) (result"#),
        "i32 i32 i64 i32 i32",
    );
    let extra_finish = service(
        &format!(r#"{FINISH} (param "extra" u32)"#),
        "i32 i32 i64 i32 i32 i32",
    );
    let other_caller = format!(
        r#"(import "other" (type $other (sub resource))){}"#,
        prepare.replace("(own $caller)", "(own $other)")
    );
    for version in ["0.1.0", "0.1.3"] {
        let interface = lifecycle_interface(PING, version, &prepare, &finish);
        let mut files = Files::new();
        let id = files.add("valid", &interface);
        let (host, reports) = open(&files);
        starts(&host, &reports, &id);
        let check = |item, text: String, description: &str| {
            assert_ne!(text, interface);
            let mut files = Files::new();
            let id = files.add("wrong", &text);
            let (host, reports) = open(&files);
            assert_eq!(
                refused(&host, &reports, &id),
                format!(
                    "the module exports argone:core/lifecycle@{version}, \
                     where {item} is missing or has another type"
                ),
                "{description}"
            );
        };
        for (item, old, new) in [
            ("prepare", r#"(export "prepare" (func $prepare))"#, ""),
            ("prepare", "(func $prepare))", "(func $ping))"),
            ("prepare", CALLER, r#"(param "who" u32)"#),
            ("prepare", r#""tab""#, r#""other""#),
            ("prepare", "u64", "s64"),
            ("prepare", r#""modules""#, r#""other""#),
            (
                "prepare",
                r#"(case "modules" (list string))"#,
                r#"(case "modules" (list string)) (case "extra")"#,
            ),
            ("prepare", "(list string)", "(list u32)"),
            ("prepare", "(result (list string))", "(result (list u32))"),
            ("finish", r#"(export "finish" (func $finish))"#, ""),
            ("finish", "(func $finish))", "(func $ping))"),
            ("finish", r#""canceled" bool"#, r#""canceled" u32"#),
            (
                "finish",
                r#""canceled" bool)"#,
                r#""canceled" bool) (result u32)"#,
            ),
        ] {
            check(
                item,
                interface.replacen(old, new, 1),
                &format!("{old} to {new}"),
            );
        }
        for (item, prepare, finish, description) in [
            ("prepare", &other_caller, &finish, "another caller resource"),
            ("prepare", &sync_prepare, &finish, "synchronous prepare"),
            ("finish", &prepare, &sync_finish, "synchronous finish"),
            (
                "prepare",
                &extra_prepare,
                &finish,
                "extra prepare parameter",
            ),
            ("finish", &prepare, &extra_finish, "extra finish parameter"),
        ] {
            check(
                item,
                lifecycle_interface(PING, version, prepare, finish),
                description,
            );
        }
    }
}

#[test]
fn run_must_be_async() {
    for version in ["0.1.0", "0.1.3"] {
        eprintln!("Checking synchronous run at {version}");
        let mut files = Files::new();
        let text = command_interface(r#"(export "run" (func $ping))"#).replace("0.1.0", version);
        let id = files.add_packed(&wat::parse_str(text).unwrap(), COMMANDS);
        let (host, reports) = open(&files);
        assert_eq!(
            refused(&host, &reports, &id),
            format!("the module exports argone:core/commands@{version}, where run is not async")
        );
    }
}

#[test]
fn commands_need_run() {
    for version in ["0.1.0", "0.1.3"] {
        for exports in [r#"(export "other" (func $ping))"#, ""] {
            eprintln!("Checking exports {exports:?} at {version}");
            let mut files = Files::new();
            let text = command_interface(exports).replace("0.1.0", version);
            let id = files.add_packed(&wat::parse_str(text).unwrap(), COMMANDS);
            let (host, reports) = open(&files);
            assert_eq!(
                refused(&host, &reports, &id),
                format!(
                    "the module exports argone:core/commands@{version} without the function run"
                )
            );
        }
    }
}

#[test]
fn commands_at_another_version_are_not_a_contract() {
    let invalid = "the module exports argone:core/commands@0.2.0, which is not a contract name";
    let missing = "the module declares commands but does not export argone:core/commands@0.1";
    for (exports, expected) in [
        (r#"(export "run" (func $ping))"#, invalid),
        (r#"(export "other" (func $ping))"#, invalid),
        ("", missing),
    ] {
        eprintln!("Checking exports {exports:?}");
        let mut files = Files::new();
        let text = command_interface(exports).replace("commands@0.1.0", "commands@0.2.0");
        let id = files.add_packed(&wat::parse_str(text).unwrap(), COMMANDS);
        let (host, reports) = open(&files);
        assert_eq!(refused(&host, &reports, &id), expected, "{exports:?}");
    }
}

#[test]
fn an_async_run_allows_the_module_to_start() {
    let mut files = Files::new();
    let text = command_interface(r#"(export "run" (func $run))"#);
    let id = files.add_packed(&wat::parse_str(text).unwrap(), COMMANDS);
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}

#[test]
fn either_patch_can_provide_the_service() {
    let mut files = Files::new();
    let first = files.add_provider("first", &provider(&[PING_NAME]));
    let later = files.add_provider("later", &provider(&["argone:test/ping@0.1.3"]));
    let (host, reports) = open(&files);
    for id in [first, later] {
        starts(&host, &reports, &id);
    }
}

#[test]
fn two_exports_of_one_service_name_both_versions() {
    let mut files = Files::new();
    let id = files.add_provider("both", &provider(&[PING_NAME, "argone:test/ping@0.1.3"]));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports both argone:test/ping@0.1.0 and argone:test/ping@0.1.3"
    );
}

#[test]
fn a_missing_export_names_the_declared_service() {
    let mut files = Files::new();
    let id = files.add_provider("missing", PING);
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module declares argone:test/ping@0.1 but does not export it"
    );
}

#[test]
fn an_export_needs_a_declaration() {
    let mut files = Files::new();
    let id = files.add("extra", &provider(&[PING_NAME]));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports argone:test/ping@0.1 but does not declare it"
    );
}

#[test]
fn the_core_package_cannot_export_a_service() {
    let mut files = Files::new();
    let id = files.add("reserved", &provider(&["argone:core/ping@0.1.0"]));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports argone:core/ping@0.1.0, which is not a contract name"
    );
}

#[test]
fn an_interface_of_types_alone_needs_no_declaration() {
    let mut files = Files::new();
    let types = ping_with_exports(
        r#"
        (type $number u32)
        (instance $types (export "number" (type $number)))
        (export "argone:test/types@0.1.0" (instance $types))"#,
    );
    let id = files.add("types", &types);
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}

#[test]
fn a_service_can_export_a_resource_and_a_function() {
    let mut files = Files::new();
    let id = files.add_provider("handles", &contract_ping(PING_WITH_TYPES));
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}

#[test]
fn a_bare_function_is_not_an_interface() {
    let mut files = Files::new();
    let id = files.add("bare", &ping_with_exports(BARE_PING));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports argone:test/ping@0.1.0, which is not an interface"
    );
}

#[test]
fn a_function_in_a_nested_interface_is_refused() {
    let mut files = Files::new();
    let id = files.add("nested", &contract_ping(NESTED_PING));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports argone:test/ping@0.1.0, where inner is not a function or a type"
    );
}

#[test]
fn a_direct_function_does_not_hide_a_nested_interface() {
    let mut files = Files::new();
    let mixed = NESTED_PING.replace(
        "(instance $outer ",
        r#"(instance $outer (export "ping" (func $service)) "#,
    );
    let id = files.add_provider("mixed", &contract_ping(&mixed));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports argone:test/ping@0.1.0, where inner is not a function or a type"
    );
}

#[test]
fn a_core_module_or_type_is_not_an_interface() {
    for (kind, export) in [
        (
            "module",
            r#"(export "argone:test/ping@0.1.0" (core module $m))"#,
        ),
        (
            "type",
            r#"(type $number u32)
            (export "argone:test/ping@0.1.0" (type $number))"#,
        ),
    ] {
        eprintln!("Checking the {kind} export");
        let mut files = Files::new();
        let id = files.add(kind, &ping_with_exports(export));
        let (host, reports) = open(&files);
        assert_eq!(
            refused(&host, &reports, &id),
            "the module exports argone:test/ping@0.1.0, which is not an interface",
            "{kind}"
        );
    }
}

#[test]
fn a_core_module_in_an_interface_is_refused() {
    let mut files = Files::new();
    let component = contract_ping(
        r#"
        (instance $contract
            (export "ping" (func $service))
            (export "inner" (core module $m)))
        (export "argone:test/ping@0.1.0" (instance $contract))"#,
    );
    let id = files.add("inner", &component);
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports argone:test/ping@0.1.0, where inner is not a function or a type"
    );
}

#[test]
fn other_namespaces_need_no_declaration() {
    let mut files = Files::new();
    let id = files.add(
        "other",
        &provider(&["other:test/ping@0.1.0", "argone-x:test/ping@0.1.0"]),
    );
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}

#[test]
fn a_wrong_shape_comes_before_a_missing_service() {
    let mut files = Files::new();
    let id = files.add_provider("shape", &ping_with_exports(BARE_PING));
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module exports argone:test/ping@0.1.0, which is not an interface"
    );
}

#[test]
fn a_plain_export_cannot_claim_a_contract_with_implements() {
    let mut files = Files::new();
    let component = ping_with_exports(
        r#"
        (instance $contract (export "ping" (func $ping)))
        (export "plain" (implements "argone:test/ping@0.1.0") (instance $contract))"#,
    );
    let id = files.add("plain", &component);
    let (host, reports) = open(&files);
    refused(&host, &reports, &id);
}

#[test]
fn a_version_suffix_does_not_complete_a_short_name() {
    let mut files = Files::new();
    let component = ping_with_exports(
        r#"
        (instance $contract (export "ping" (func $ping)))
        (export "argone:test/ping@0.1" (version-suffix ".0") (instance $contract))"#,
    );
    let id = files.add_provider("short", &component);
    let (host, reports) = open(&files);
    refused(&host, &reports, &id);
}

#[test]
fn imports_can_share_a_short_name() {
    let mut files = Files::new();
    let component = ping_with_exports(&format!(
        r#"{CONTRACT_TYPES}
        (type $x (func async (param "who" (own $caller)) (result (result (error $refusal)))))
        (import "argone:test/x@0.1.0" (instance (export "x" (func (type $x)))))
        (import "argone:test/x@0.1.3" (instance (export "x" (func (type $x)))))"#
    ));
    let id = files.add("consumer", &component);
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), |linker| {
        linker.allow_shadowing(true);
        for name in ["argone:test/x@0.1.0", "argone:test/x@0.1.3"] {
            linker
                .instance(name)?
                .func_new_concurrent("x", |_, _, _, _| unreachable!())?;
        }
        Ok(())
    });
    starts(&host, &reports, &id);
}

#[test]
fn saved_code_still_needs_the_declared_export() {
    let mut files = Files::new();
    let id = files.add_provider("cached", PING);
    let folder = files.paths[&id].parent().unwrap().join("code");
    files.code = Some(folder.clone());
    let (host, reports) = open(&files);
    let missing = "the module declares argone:test/ping@0.1 but does not export it";
    assert_eq!(refused(&host, &reports, &id), missing);
    assert!(has_saved_code(&folder));
    assert_eq!(refused(&host, &reports, &id), missing);
}

const SERVICE: &str = r#"(instance $contract (export "ping" (func $service)))
    (export "argone:test/ping@0.1.0" (instance $contract))"#;
const CALLER: &str = r#"(param "who" (own $caller))"#;
const PONG_NAME: &str = "argone:test/pong@0.1.0";
const OUTCOME: &str = "(result (result (error $refusal)))";
const BYTES: &str = "(tuple (stream u8) (future (result (error $refusal))))";
const NEEDS_CALLER: &str = "does not take an owned caller first";

#[derive(Clone, Copy)]
enum Expected<'a> {
    Starts,
    Fails(&'a str),
    Invalid(&'a str),
}

use Expected::{Fails, Invalid, Starts};

fn both(types: &str, signature: &str, flat: &str, expected: Expected<'_>) {
    let import = format!(r#"(import "{PING_NAME}" (instance (export "ping" (func {signature}))))"#);
    let export = format!("{}{SERVICE}", service(signature, flat));
    let mut files = Files::new();
    let component = |body: &str| ping_with_exports(&format!("{CONTRACT_TYPES}{types}{body}"));
    let consumer = files.add("consumer", &component(&import));
    let provider = files.add_provider("provider", &component(&export));
    let (host, reports) = files.open(engine().unwrap(), Limits::default(), |linker| {
        linker.allow_shadowing(true);
        linker
            .instance(PING_NAME)?
            .func_new_concurrent("ping", |_, _, _, _| unreachable!())?;
        Ok(())
    });
    for id in [&consumer, &provider] {
        eprintln!("Checking {id} with {types} {signature}");
        match expected {
            Starts => starts(&host, &reports, id),
            Fails(reason) => assert_eq!(
                refused(&host, &reports, id),
                format!("{PING_NAME} ping {reason}"),
            ),
            Invalid(reason) => {
                let message = refused(&host, &reports, id);
                assert!(message.contains(reason), "{message}");
            }
        }
    }
}

fn named(name: &str, ty: &str) -> String {
    format!(r#"(type ${name}-type {ty}) (import "{name}" (type ${name} (eq ${name}-type)))"#)
}

fn assert_refused(component: &str, message: &str) {
    let mut files = Files::new();
    let id = files.add_provider("provider", component);
    let (host, reports) = open(&files);
    assert_eq!(refused(&host, &reports, &id), message);
}

#[test]
fn every_function_of_every_import_needs_a_caller() {
    let good = format!("(func async {CALLER} {OUTCOME})");
    let bad = format!("(func async {OUTCOME})");
    let later = ping_with_exports(&format!(
        r#"{CONTRACT_TYPES}
        (import "{PING_NAME}" (instance (export "ping" {good}) (export "later" {bad})))"#
    ));
    assert_refused(&later, &format!("{PING_NAME} later {NEEDS_CALLER}"));

    let pong = ping_with_exports(&format!(
        r#"{CONTRACT_TYPES}
        (import "{PING_NAME}" (instance (export "ping" {good})))
        (import "{PONG_NAME}" (instance (export "ping" {bad})))"#
    ));
    assert_refused(&pong, &format!("{PONG_NAME} ping {NEEDS_CALLER}"));
}

#[test]
fn a_package_starting_with_core_still_needs_a_caller() {
    let name = "argone:corex/ping@0.1.0";
    let component = ping_with_exports(&format!(
        r#"{CONTRACT_TYPES}
        (import "{name}" (instance (export "ping" (func async {OUTCOME}))))"#
    ));
    assert_refused(&component, &format!("{name} ping {NEEDS_CALLER}"));
}

#[test]
fn every_function_of_every_export_needs_a_caller() {
    let later = contract_ping(&format!(
        r#"(instance $contract (export "ping" (func $service)) (export "later" (func $ping)))
        (export "{PING_NAME}" (instance $contract))"#
    ));
    assert_refused(&later, &format!("{PING_NAME} later {NEEDS_CALLER}"));

    let pong = contract_ping(&format!(
        r#"{SERVICE}
        (instance $pong (export "ping" (func $ping)))
        (export "{PONG_NAME}" (instance $pong))"#
    ));
    assert_refused(&pong, &format!("{PONG_NAME} ping {NEEDS_CALLER}"));
}

#[test]
fn exports_are_checked_before_imports_and_declarations_come_last() {
    for (function, first) in [("$ping", PONG_NAME), ("$service", PING_NAME)] {
        let component = contract_ping(&format!(
            r#"(import "{PING_NAME}" (instance (export "ping" (func async {OUTCOME}))))
            (instance $pong (export "ping" (func {function})))
            (export "{PONG_NAME}" (instance $pong))"#
        ));
        assert_refused(&component, &format!("{first} ping {NEEDS_CALLER}"));
    }
}

#[test]
fn the_import_must_be_an_interface_before_its_name_is_checked() {
    let component = ping_with_exports(&format!(
        r#"{CONTRACT_TYPES} (import "argone:test/ping@0.0.1" (func))"#
    ));
    assert_refused(
        &component,
        "the module imports argone:test/ping@0.0.1, which is not an interface",
    );
}

#[test]
fn every_argument_must_be_able_to_cross() {
    both(
        "",
        &format!(r#"async {CALLER} (param "count" u32) (param "value" u8) {OUTCOME}"#),
        "i32 i32 i32",
        Fails("uses a type that cannot cross between modules: u8"),
    );
}

#[test]
fn a_contract_function_takes_the_caller_first() {
    both("", OUTCOME, "", Fails(NEEDS_CALLER));
    both("", &format!("async {OUTCOME}"), "", Fails(NEEDS_CALLER));
    both(
        "",
        &format!(r#"async (param "who" (borrow $caller)) {OUTCOME}"#),
        "i32",
        Fails(NEEDS_CALLER),
    );
    both(
        "",
        &format!(r#"async (param "id" u32) {CALLER} {OUTCOME}"#),
        "i32 i32",
        Fails(NEEDS_CALLER),
    );
    for (name, expected) in [
        ("other:core/callers@0.1.0", Fails(NEEDS_CALLER)),
        ("argone:core/callers@0.2.0", Fails(NEEDS_CALLER)),
        ("argone:core/callers@0.1.3", Starts),
    ] {
        let types = format!(
            r#"(import "{name}" (instance $second (export "caller" (type (sub resource)))))
            (alias export $second "caller" (type $other))"#
        );
        both(
            &types,
            &format!(r#"async (param "who" (own $other)) {OUTCOME}"#),
            "i32",
            expected,
        );
    }
}

#[test]
fn a_contract_function_is_async() {
    both(
        "",
        &format!("{CALLER} {OUTCOME}"),
        "i32",
        Fails("is not async"),
    );
}

#[test]
fn a_contract_function_can_return_a_refusal() {
    let refused = Fails("cannot return a refusal");
    for result in ["", "(result u32)", "(result (result u32))"] {
        both("", &format!("async {CALLER} {result}"), "i32", refused);
    }
    let first = r#""busy" "too-large" "unavailable" "not-allowed" "different-type" "unsupported-type" "interrupted""#;
    for (ty, expected) in [
        (format!(r#"(enum {first} "answer-lost")"#), refused),
        (
            format!(r#"(enum {first} "withheld" "answer-lost")"#),
            refused,
        ),
        (
            format!(r#"(enum {first} "answer-lost" "withheld" "more")"#),
            refused,
        ),
        (
            r#"(variant (case "empty") (case "problem" string))"#.into(),
            refused,
        ),
        (
            r#"(variant (case "empty") (case "problem" $refusal))"#.into(),
            Starts,
        ),
    ] {
        both(
            &named("failure", &ty),
            &format!("async {CALLER} (result (result (error $failure)))"),
            "i32",
            expected,
        );
    }
}

fn argument_and_success(types: &str, ty: &str, flat: &str, expected: Expected<'_>) {
    argument(types, ty, flat, expected);
    success(types, ty, expected);
}

fn argument(types: &str, ty: &str, flat: &str, expected: Expected<'_>) {
    both(
        types,
        &format!(r#"async {CALLER} (param "value" {ty}) {OUTCOME}"#),
        &format!("i32 {flat}"),
        expected,
    );
}

fn success(types: &str, ty: &str, expected: Expected<'_>) {
    both(
        types,
        &format!("async {CALLER} (result (result {ty} (error $refusal)))"),
        "i32",
        expected,
    );
}

fn in_error(types: &str, ty: &str, expected: Expected<'_>) {
    let error = named(
        "failure",
        &format!(r#"(variant (case "refused" $refusal) (case "other" {ty}))"#),
    );
    both(
        &format!("{types}{error}"),
        &format!("async {CALLER} (result (result (error $failure)))"),
        "i32",
        expected,
    );
}

fn deep(types: &str, ty: &str) -> String {
    let record = named(
        "entry",
        &format!(r#"(record (field "id" u32) (field "value" {ty}))"#),
    );
    let variant = named("item", r#"(variant (case "empty") (case "entry" $entry))"#);
    format!("{types}{record}{variant}")
}

#[test]
fn only_listed_types_can_cross() {
    both(ALL_TYPES, ALL_VALUES, "i32", Starts);
    for (ty, name) in [
        ("s8", "s8"),
        ("u8", "u8"),
        ("s16", "s16"),
        ("u16", "u16"),
        ("f32", "f32"),
        ("char", "char"),
        (r#"(flags "first" "second")"#, "flags"),
        ("(own $caller)", "own"),
        ("(borrow $caller)", "borrow"),
        ("(future u32)", "future"),
        ("(stream u32)", "stream"),
        ("(tuple u32 u32)", "tuple"),
        ("(list u8)", "list<u8>"),
        ("(map string u32)", "map"),
        ("(list u32 2)", "fixed-length list"),
        ("error-context", "error-context"),
    ] {
        let declarations = if name == "flags" {
            named("value", ty)
        } else {
            format!("(type $value {ty})")
        };
        let reason = format!("uses a type that cannot cross between modules: {name}");
        let expected = match name {
            "map" => Invalid("Maps require the component model map feature"),
            "fixed-length list" => {
                Invalid("Fixed-length lists require the component model fixed-length lists feature")
            }
            "error-context" => {
                Invalid("`error-context` requires the component model error-context feature")
            }
            _ => Fails(&reason),
        };
        let flat = match name {
            "tuple" | "list<u8>" | "map" | "fixed-length list" => "i32 i32",
            "f32" => "f32",
            _ => "i32",
        };
        let nested = deep(&declarations, "$value");
        for (types, value, flat) in [
            (&declarations, "$value", flat),
            (&nested, "(list $item)", "i32 i32"),
        ] {
            argument(types, value, flat, expected);
            let result = if name == "borrow" {
                Invalid("function result cannot contain a `borrow` type")
            } else {
                expected
            };
            success(types, value, result);
            in_error(types, value, result);
        }
    }
}

#[test]
fn a_stream_needs_its_final_result() {
    for (ty, flat, name) in [
        ("(stream u8)", "i32", "stream"),
        ("(tuple (stream u8) (future u32))", "i32 i32", "tuple"),
        (
            "(tuple (stream u8) (future (result (error string))))",
            "i32 i32",
            "tuple",
        ),
        (
            "(tuple (stream u8) (future (result u32 (error $refusal))))",
            "i32 i32",
            "tuple",
        ),
        (
            "(tuple (stream u32) (future (result (error $refusal))))",
            "i32 i32",
            "tuple",
        ),
        (
            "(tuple (stream u8) (future (result (error $refusal))) u32)",
            "i32 i32 i32",
            "tuple",
        ),
    ] {
        argument_and_success(
            &format!("(type $value {ty})"),
            "$value",
            flat,
            Fails(&format!(
                "uses a type that cannot cross between modules: {name}"
            )),
        );
    }
}

#[test]
fn a_stream_stands_alone() {
    argument_and_success("", BYTES, "i32 i32", Starts);
    both(
        "",
        &format!(r#"async {CALLER} (param "a" {BYTES}) (param "b" {BYTES}) {OUTCOME}"#),
        "i32 i32 i32 i32 i32",
        Starts,
    );
    let nested = Fails("uses a byte stream inside another type");
    let types = format!("(type $bytes {BYTES})");
    for (ty, flat) in [
        ("(list $bytes)", "i32 i32"),
        ("(option $bytes)", "i32 i32 i32"),
        ("(result $bytes)", "i32 i32 i32"),
        ("(result (error $bytes))", "i32 i32 i32"),
    ] {
        argument_and_success(&types, ty, flat, nested);
    }
    for (ty, flat) in [
        (r#"(record (field "data" $bytes))"#, "i32 i32"),
        (r#"(variant (case "data" $bytes))"#, "i32 i32 i32"),
    ] {
        argument_and_success(
            &format!("{types}{}", named("container", ty)),
            "$container",
            flat,
            nested,
        );
    }
    argument_and_success(&deep(&types, "$bytes"), "(list $item)", "i32 i32", nested);
    in_error(&types, "$bytes", nested);
}

#[test]
fn names_have_at_most_forty_bytes() {
    for name in ["a".repeat(40), "b".repeat(41), "é".repeat(20)] {
        let too_long = format!("uses a name longer than 40 bytes: {name}");
        let expected = if !name.is_ascii() {
            Invalid("is not in kebab case")
        } else if name.len() == 40 {
            Starts
        } else {
            Fails(&too_long)
        };
        for ty in [
            format!(r#"(record (field "{name}" u32))"#),
            format!(r#"(variant (case "{name}"))"#),
            format!(r#"(enum "{name}")"#),
        ] {
            argument_and_success(&named("value", &ty), "$value", "i32", expected);
        }
    }
}

#[test]
fn the_name_limit_applies_after_the_first_member() {
    let name = "b".repeat(41);
    let reason = format!("uses a name longer than 40 bytes: {name}");
    for (ty, flat) in [
        (
            format!(r#"(record (field "first" u32) (field "{name}" u32))"#),
            "i32 i32",
        ),
        (
            format!(r#"(variant (case "first") (case "{name}"))"#),
            "i32",
        ),
        (format!(r#"(enum "first" "{name}")"#), "i32"),
    ] {
        argument_and_success(&named("value", &ty), "$value", flat, Fails(&reason));
    }
}

#[test]
fn saved_code_is_checked_again() {
    let mut files = Files::new();
    let component = ping_with_exports(&format!(
        "{CONTRACT_TYPES}{}{SERVICE}",
        service(&format!("async {OUTCOME}"), "")
    ));
    let id = files.add_provider("cached", &component);
    let folder = files.paths[&id].parent().unwrap().join("code");
    files.code = Some(folder.clone());
    let (host, reports) = open(&files);
    let reason = format!("{PING_NAME} ping {NEEDS_CALLER}");
    assert_eq!(refused(&host, &reports, &id), reason);
    assert!(has_saved_code(&folder));
    assert_eq!(refused(&host, &reports, &id), reason);
}

#[test]
fn an_import_needs_a_short_name() {
    let mut files = Files::new();
    let component = ping_with_exports(&format!(
        r#"{CONTRACT_TYPES}
        (import "argone:test/ping@0.0.1" (instance (export "ping" (func async {CALLER} {OUTCOME}))))"#
    ));
    let id = files.add("consumer", &component);
    let (host, reports) = open(&files);
    assert_eq!(
        refused(&host, &reports, &id),
        "the module imports argone:test/ping@0.0.1, which is not a contract name"
    );
}

#[test]
fn an_import_must_be_an_interface_of_functions_and_types() {
    for (item, reason) in [
        ("(func)", "which is not an interface"),
        (
            r#"(instance (export "inner" (instance)))"#,
            "where inner is not a function or a type",
        ),
    ] {
        let mut files = Files::new();
        let text = ping_with_exports(&format!(r#"(import "{PING_NAME}" {item})"#));
        let id = files.add("consumer", &text);
        let (host, reports) = open(&files);
        assert_eq!(
            refused(&host, &reports, &id),
            format!("the module imports {PING_NAME}, {reason}")
        );
    }
}

#[test]
fn a_non_argone_interface_can_use_other_signatures() {
    let mut files = Files::new();
    let component = ping_with_exports(
        r#"
        (instance $plain (export "ping" (func $ping)))
        (export "other:test/ping@0.1.0" (instance $plain))"#,
    );
    let id = files.add("other", &component);
    let (host, reports) = open(&files);
    starts(&host, &reports, &id);
}
