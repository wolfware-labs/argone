//! Check the contracts a module exports at each start.

use super::support::{
    BARE_PING, Files, NESTED_PING, PING, PING_NAME, PING_WITH_TYPES, Reports, WAIT, command,
    has_saved_code, open, ping_with_exports, provider, wait,
};
use super::support::{COMMANDS, CONTRACT_TYPES, command_interface, contract_ping};
use crate::host::{Ended, Host, Limits, RequestError, engine};
use argone_policy::module::ModuleId;

fn starts(host: &Host, reports: &Reports, id: &ModuleId) {
    assert_eq!(wait(command(host, id)), Ok(42));
    host.stop(id);
    assert_eq!(reports.recv_timeout(WAIT), Ok((id.clone(), Ended::Stopped)));
}

fn refused(host: &Host, reports: &Reports, id: &ModuleId) -> String {
    assert_eq!(wait(command(host, id)), Err(RequestError::Unavailable));
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(&module, id);
    let Ended::Failed(message) = end else {
        panic!("expected a load failure, got {end:?}");
    };
    message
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
