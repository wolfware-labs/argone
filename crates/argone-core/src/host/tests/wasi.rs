//! Run components against the host's system interfaces.

use super::support::{
    Files, Reports, WAIT, command, module, random_bytes, run_guest, simple_request, test_permits,
    wait,
};
use crate::host::{Ended, Host, Limits, RequestError, engine};

fn open(files: &Files) -> (Host, Reports) {
    files.open(engine().unwrap(), Limits::default(), |_| Ok(()))
}

#[test]
fn an_ordinary_program_runs() {
    let mut files = Files::new();
    let id = files.add_guest("ordinary");
    let (host, reports) = open(&files);
    let answer = wait(run_guest(&host, &id));
    assert_eq!(answer, Ok(()), "{:?}", reports.recv_timeout(WAIT));
}

#[test]
fn random_bytes_are_limited() {
    for (requested, expected) in [(u64::MAX, 65_536), (0, 0), (127, 127)] {
        let mut files = Files::new();
        let component = random_bytes(requested);
        let insecure = component
            .replace("random/random", "random/insecure")
            .replace("get-random-bytes", "get-insecure-random-bytes");
        let first = files.add("random", &component);
        let second = files.add("insecure", &insecure);
        let (host, _) = open(&files);
        for id in [first, second] {
            assert_eq!(wait(command(&host, &id)), Ok(expected), "{id}, {requested}");
        }
    }
}

#[test]
fn a_program_that_uses_files_does_not_load() {
    let mut files = Files::new();
    let id = files.add_guest("files");
    let (host, reports) = open(&files);
    assert_eq!(wait(run_guest(&host, &id)), Err(RequestError::Unavailable));
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(module, id);
    assert!(
        matches!(&end, Ended::Failed(text) if text.contains("wasi:filesystem/")),
        "{end:?}"
    );
}

fn load(imports: &str) -> Ended {
    let (module, reports) = module(imports, |_| Ok(()));
    let answer = simple_request(
        &module,
        test_permits(Limits::default()).take(0, 0).unwrap(),
        Box::new(|_, _| Box::pin(async { Ok(((), 0)) })),
    );
    if wait(answer).is_ok() {
        module.stop();
    }
    reports.recv_timeout(WAIT).unwrap()
}

#[test]
fn every_function_of_the_list_is_there() {
    let component = r#"(component
    (import "wasi:cli/environment@0.3.0" (instance
        (export "get-environment" (func (result (list (tuple string string)))))
        (export "get-arguments" (func (result (list string))))
        (export "get-initial-cwd" (func (result (option string))))))
    (import "wasi:cli/exit@0.3.0" (instance
        (export "exit" (func (param "status" (result))))
        (export "exit-with-code" (func (param "status-code" u8)))))
    (import "wasi:cli/types@0.3.0" (instance $cli
        (type $code (enum "io" "illegal-byte-sequence" "pipe"))
        (export "error-code" (type (eq $code)))))
    (alias export $cli "error-code" (type $code))
    (type $done (future (result (error $code))))
    (import "wasi:cli/stdin@0.3.0" (instance
        (export "read-via-stream" (func (result (tuple (stream u8) $done))))))
    (type $out (instance
        (export "write-via-stream" (func (param "data" (stream u8)) (result $done)))))
    (import "wasi:cli/stdout@0.3.0" (instance (type $out)))
    (import "wasi:cli/stderr@0.3.0" (instance (type $out)))
    (import "wasi:cli/terminal-input@0.3.0" (instance $input
        (export "terminal-input" (type (sub resource)))))
    (import "wasi:cli/terminal-output@0.3.0" (instance $output
        (export "terminal-output" (type (sub resource)))))
    (alias export $input "terminal-input" (type $input))
    (alias export $output "terminal-output" (type $output))
    (import "wasi:cli/terminal-stdin@0.3.0" (instance
        (export "get-terminal-stdin" (func (result (option (own $input)))))))
    (import "wasi:cli/terminal-stdout@0.3.0" (instance
        (export "get-terminal-stdout" (func (result (option (own $output)))))))
    (import "wasi:cli/terminal-stderr@0.3.0" (instance
        (export "get-terminal-stderr" (func (result (option (own $output)))))))
    (import "wasi:clocks/monotonic-clock@0.3.0" (instance
        (export "now" (func (result u64)))
        (export "get-resolution" (func (result u64)))
        (export "wait-until" (func async (param "when" u64)))
        (export "wait-for" (func async (param "how-long" u64)))))
    (import "wasi:clocks/system-clock@0.3.0" (instance
        (type $time (record (field "seconds" s64) (field "nanoseconds" u32)))
        (export "instant" (type $instant (eq $time)))
        (export "now" (func (result $instant)))
        (export "get-resolution" (func (result u64)))))
    (import "wasi:random/random@0.3.0" (instance
        (export "get-random-bytes" (func (param "max-len" u64) (result (list u8))))
        (export "get-random-u64" (func (result u64)))))
    (import "wasi:random/insecure@0.3.0" (instance
        (export "get-insecure-random-bytes" (func (param "max-len" u64) (result (list u8))))
        (export "get-insecure-random-u64" (func (result u64)))))
    (import "wasi:random/insecure-seed@0.3.0" (instance
        (export "get-insecure-seed" (func (result (tuple u64 u64)))))))"#;
    assert_eq!(load(component), Ended::Stopped);
}

#[test]
fn other_system_interfaces_are_refused() {
    let environment = r#"(export "get-environment" (func (result (list (tuple string string)))))"#;
    for (name, exports) in [
        (
            "wasi:sockets/types@0.3.0",
            r#"(export "tcp-socket" (type $socket (sub resource)))
            (export "[method]tcp-socket.get-is-listening"
                (func (param "self" (borrow $socket)) (result bool)))"#,
        ),
        (
            "wasi:filesystem/preopens@0.3.0",
            r#"(export "descriptor" (type $descriptor (sub resource)))
            (export "get-directories" (func (result (list (tuple (own $descriptor) string)))))"#,
        ),
        (
            "wasi:clocks/timezone@0.3.0",
            r#"(export "iana-id" (func (result (option string))))"#,
        ),
        ("wasi:cli/environment@0.2.12", environment),
    ] {
        let component = format!(r#"(component (import "{name}" (instance {exports})))"#);
        let end = load(&component);
        assert!(
            matches!(&end, Ended::Failed(text) if text.contains(name)),
            "{name}: {end:?}"
        );
    }
    let component =
        format!(r#"(component (import "wasi:cli/environment@0.3.1" (instance {environment})))"#);
    assert_eq!(load(&component), Ended::Stopped);
}
