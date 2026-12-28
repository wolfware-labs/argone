//! Run declared commands in plugins.

use super::support::{COMMANDS, Files, WAIT, command_interface, open, wait};
use crate::host::{Ended, Limits, RequestError, engine};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

#[test]
fn the_sample_plugin_runs_its_command() {
    let mut files = Files::new();
    let manifest = include_str!("../../../../../sdk/sample/manifest.toml");
    let id = files.add_plugin("argone_sample", manifest);
    let (host, _) = open(&files);
    assert_eq!(wait(host.run_command(&id, "greet")), Ok(Ok(())));
    assert_eq!(
        host.output(&id).unwrap().text,
        "Hello from the sample plugin\n"
    );
}

#[test]
fn an_undeclared_command_starts_nothing() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let (host, _) = open(&files);
    let unknown = "test.unknown".parse().unwrap();
    for (module, command) in [(&id, "unknown"), (&unknown, "count")] {
        assert_eq!(
            wait(host.run_command(module, command)),
            Err(RequestError::Unavailable)
        );
        assert!(host.running().is_empty());
    }
}

#[test]
fn a_command_error_is_one_line_and_the_module_goes_on() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let (host, _) = open(&files);
    let run = |command| wait(host.run_command(&id, command)).unwrap();
    assert_eq!(run("count"), Err("1".into()));
    assert_eq!(run("fail"), Err(format!("a {}", "x".repeat(1022))));
    assert_eq!(run("count"), Err("2".into()));
}

#[test]
fn a_command_charges_the_id_and_the_uncut_answer() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let mut limits = Limits::default();
    limits.requests.bytes_per_peer = 4;
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    assert_eq!(
        wait(host.run_command(&id, "count")),
        Err(RequestError::TooLarge)
    );
    assert_eq!(wait(host.run_command(&id, "copy")), Ok(Ok(())));
    limits.requests.bytes_per_peer = 1028;
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    assert_eq!(
        wait(host.run_command(&id, "fail")),
        Err(RequestError::AnswerDropped)
    );
}

#[test]
fn a_kept_handle_works_in_a_later_command() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let (host, _) = open(&files);
    assert_eq!(wait(host.run_command(&id, "keep")), Ok(Ok(())));
    assert_eq!(wait(host.run_command(&id, "use-kept")), Ok(Ok(())));
}

#[test]
fn a_plugin_can_begin_its_own_chain() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let (host, _) = open(&files);
    assert_eq!(wait(host.run_command(&id, "begin")), Ok(Ok(())));
}

#[test]
fn a_panic_in_a_command_ends_the_module_until_the_next_command() {
    let mut files = Files::new();
    let id = files.add_plugin("argone_guests", COMMANDS);
    let (host, reports) = open(&files);
    let count = || wait(host.run_command(&id, "count"));
    assert_eq!(count(), Ok(Err("1".into())));
    assert_eq!(
        wait(host.run_command(&id, "panic")),
        Err(RequestError::Interrupted)
    );
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(module, id);
    assert!(matches!(end, Ended::Failed(_)), "{end:?}");
    assert_eq!(count(), Ok(Err("1".into())));
    assert_eq!(
        reports.recv_timeout(Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
}

#[test]
fn a_later_patch_is_found_and_a_wrong_type_ends_the_module() {
    let mut files = Files::new();
    let text = command_interface(r#"(export "run" (func $run))"#)
        .replace("commands@0.1.0", "commands@0.1.3");
    let id = files.add_packed(&wat::parse_str(text).unwrap(), COMMANDS);
    let (host, reports) = open(&files);
    assert_eq!(
        wait(host.run_command(&id, "count")),
        Err(RequestError::Interrupted)
    );
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(module, id);
    assert!(
        matches!(&end, Ended::Failed(text) if text.contains("type mismatch")),
        "{end:?}"
    );
}
