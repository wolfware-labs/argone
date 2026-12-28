//! Run components against the host's system interfaces.

use super::support::{
    Files, Reports, WAIT, command, module, open, peer, random_component, report_while_ticking,
    run_guest, simple_request, test_permits, wait, without_caller,
};
use crate::host::{
    Answer, Ended, Host, Limits, RequestError, Source, engine, engine_with_manual_ticks,
};
use argone_policy::module::ModuleId;
use futures_util::FutureExt;
use std::time::{Duration, Instant, SystemTime};

#[test]
fn an_ordinary_program_runs() {
    let mut files = Files::new();
    let id = files.add_guest("ordinary");
    let (host, reports) = open(&files);
    let answer = wait(run_guest(&host, &id));
    assert_eq!(answer, Ok(()), "{:?}", reports.recv_timeout(WAIT));
}

#[test]
fn printed_text_reaches_the_log() {
    let mut files = Files::new();
    let id = files.add_guest("ordinary");
    let peer = files.add("peer", super::support::PING);
    let (host, _) = open(&files);
    assert!(host.output(&"test.unknown".parse().unwrap()).is_none());
    assert_eq!(wait(run_guest(&host, &id)), Ok(()));
    let output = host.output(&id).unwrap();
    assert!(
        output.text.starts_with("answer = 42\nelapsed = "),
        "{output:?}"
    );
    assert_eq!(output.dropped, 0);
    assert!(host.output(&peer).unwrap().text.is_empty());

    let limits = Limits {
        log: 1,
        ..Limits::default()
    };
    let (host, _) = files.open(engine().unwrap(), limits, |_| Ok(()));
    assert_eq!(wait(run_guest(&host, &id)), Ok(()));
    let output = host.output(&id).unwrap();
    assert_eq!(output.text, "\n");
    assert!(output.dropped > 0);
}

#[test]
fn a_program_that_prints_too_much_keeps_running() {
    let mut files = Files::new();
    let id = files.add_guest("print");
    let (host, reports) = open(&files);
    assert_eq!(
        wait(run_guest(&host, &id)),
        Ok(()),
        "{:?}",
        reports.recv_timeout(WAIT)
    );
    let output = host.output(&id).unwrap();
    assert_eq!(output.text.len(), 65_536);
    assert_eq!(output.dropped, 100_000 - 65_536);
    assert!(output.text.ends_with("000009999\n"));
}

#[test]
fn a_program_that_prints_without_end_is_stopped() {
    let mut files = Files::new();
    let id = files.add_guest("flood");
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let limits = Limits {
        ticks: 2,
        ..Limits::default()
    };
    let (host, reports) = files.open(engine, limits, |_| Ok(()));
    let answer = run_guest(&host, &id);
    let start = Instant::now();
    while host.output(&id).unwrap().text.is_empty() {
        assert!(start.elapsed() < WAIT, "the guest did not print");
        std::thread::sleep(Duration::from_millis(1));
    }

    assert_eq!(
        report_while_ticking(&reports, WAIT, tick),
        Ok((id, Ended::Overran)),
        "the guest kept printing"
    );
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
}

#[test]
fn the_log_survives_a_restart() {
    let mut files = Files::new();
    let id = files.add_guest("crash");
    let (host, reports) = open(&files);
    assert_eq!(wait(run_guest(&host, &id)), Err(RequestError::Interrupted));
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(module, id);
    assert!(matches!(end, Ended::Failed(_)), "{end:?}");
    let before = host.output(&id).unwrap();
    assert!(before.text.contains("guest panic"), "{before:?}");
    host.restart(&id);
    super::support::Caller::from_request(&host, &id, Source::Core);
    assert_eq!(host.output(&id).unwrap(), before);
}

#[test]
fn system_values_come_from_the_host() {
    type Reading = (u64, u64, (u64, u64), i64, u32, u8, u8, u8, u8);
    let mut files = Files::new();
    let id = files.add(
        "values",
        r#"(component
        (import "wasi:random/random@0.3.0" (instance $random
            (export "get-random-u64" (func (result u64)))))
        (import "wasi:random/insecure@0.3.0" (instance $insecure
            (export "get-insecure-random-u64" (func (result u64)))))
        (import "wasi:random/insecure-seed@0.3.0" (instance $seed
            (export "get-insecure-seed" (func (result (tuple u64 u64))))))
        (import "wasi:clocks/system-clock@0.3.0" (instance $clock
            (type $time (record (field "seconds" s64) (field "nanoseconds" u32)))
            (export "instant" (type $instant (eq $time)))
            (export "now" (func (result $instant)))))
        (import "wasi:cli/environment@0.3.0" (instance $env
            (export "get-initial-cwd" (func (result (option string))))))
        (import "wasi:cli/terminal-input@0.3.0" (instance $input
            (export "terminal-input" (type (sub resource)))))
        (import "wasi:cli/terminal-output@0.3.0" (instance $output
            (export "terminal-output" (type (sub resource)))))
        (alias export $input "terminal-input" (type $input))
        (alias export $output "terminal-output" (type $output))
        (import "wasi:cli/terminal-stdin@0.3.0" (instance $stdin
            (export "get-terminal-stdin" (func (result (option (own $input)))))))
        (import "wasi:cli/terminal-stdout@0.3.0" (instance $stdout
            (export "get-terminal-stdout" (func (result (option (own $output)))))))
        (import "wasi:cli/terminal-stderr@0.3.0" (instance $stderr
            (export "get-terminal-stderr" (func (result (option (own $output)))))))
        (core module $storage
            (memory (export "memory") 1)
            (func (export "allocate") (param i32 i32 i32 i32) (result i32) i32.const 128))
        (core instance $storage (instantiate $storage))
        (alias core export $storage "memory" (core memory $memory))
        (alias core export $storage "allocate" (core func $allocate))
        (core func $random (canon lower (func $random "get-random-u64")))
        (core func $insecure (canon lower (func $insecure "get-insecure-random-u64")))
        (core func $seed (canon lower (func $seed "get-insecure-seed") (memory $memory)))
        (core func $now (canon lower (func $clock "now") (memory $memory)))
        (core func $cwd (canon lower (func $env "get-initial-cwd")
            (memory $memory) (realloc $allocate)))
        (core func $stdin (canon lower (func $stdin "get-terminal-stdin") (memory $memory)))
        (core func $stdout (canon lower (func $stdout "get-terminal-stdout") (memory $memory)))
        (core func $stderr (canon lower (func $stderr "get-terminal-stderr") (memory $memory)))
        (core module $m
            (import "" "memory" (memory 1))
            (import "" "random" (func $random (result i64)))
            (import "" "insecure" (func $insecure (result i64)))
            (import "" "seed" (func $seed (param i32)))
            (import "" "now" (func $now (param i32)))
            (import "" "cwd" (func $cwd (param i32)))
            (import "" "stdin" (func $stdin (param i32)))
            (import "" "stdout" (func $stdout (param i32)))
            (import "" "stderr" (func $stderr (param i32)))
            (func (export "read") (result i32)
                (memory.fill (i32.const 0) (i32.const 255) (i32.const 128))
                (i64.store (i32.const 0) (call $random))
                (i64.store (i32.const 8) (call $insecure))
                (call $seed (i32.const 16))
                (call $now (i32.const 32))
                (call $cwd (i32.const 48))
                (call $stdin (i32.const 60))
                (call $stdout (i32.const 68))
                (call $stderr (i32.const 76))
                (i32.store8 (i32.const 44) (i32.load8_u (i32.const 48)))
                (i32.store8 (i32.const 45) (i32.load8_u (i32.const 60)))
                (i32.store8 (i32.const 46) (i32.load8_u (i32.const 68)))
                (i32.store8 (i32.const 47) (i32.load8_u (i32.const 76)))
                i32.const 0))
        (core instance $i (instantiate $m (with "" (instance
            (export "memory" (memory $memory))
            (export "random" (func $random))
            (export "insecure" (func $insecure))
            (export "seed" (func $seed))
            (export "now" (func $now))
            (export "cwd" (func $cwd))
            (export "stdin" (func $stdin))
            (export "stdout" (func $stdout))
            (export "stderr" (func $stderr))))))
        (func (export "read") (result (tuple u64 u64 (tuple u64 u64) s64 u32 u8 u8 u8 u8))
            (canon lift (core func $i "read") (memory $memory))))"#,
    );
    let (host, reports) = open(&files);
    let read = || {
        let call = without_caller(Box::new(|cx, instance| {
            Box::pin(async move {
                let read = cx.with(|ctx| instance.get_typed_func::<(), (Reading,)>(ctx, "read"))?;
                let (values,) = read.call_concurrent(cx, ()).await?;
                Ok((values, 48))
            })
        }));
        let before = SystemTime::now();
        let values = wait(host.request(&id, Source::User, 0, call))
            .unwrap_or_else(|error| panic!("{error}: {:?}", reports.recv_timeout(WAIT)));
        let after = SystemTime::now();
        let (secure, insecure, (low, high), seconds, nanos, cwd, stdin, stdout, stderr) = values;
        assert_ne!(secure, 0);
        assert_ne!(insecure, 0);
        assert_ne!(low, 0);
        assert_ne!(high, 0);
        assert!(nanos < 1_000_000_000);
        let now = SystemTime::UNIX_EPOCH + Duration::new(seconds.try_into().unwrap(), nanos);
        assert!(
            (before..=after).contains(&now),
            "{before:?} {now:?} {after:?}"
        );
        assert_eq!((cwd, stdin, stdout, stderr), (0, 0, 0, 0));
        (secure, insecure)
    };
    let (secure, insecure) = read();
    let (next_secure, next_insecure) = read();
    assert_ne!(secure, next_secure);
    assert_ne!(insecure, next_insecure);
}

fn resolution_component(clock: &str) -> String {
    format!(
        r#"(component
            (import "wasi:clocks/{clock}-clock@0.3.0" (instance $clock
                (export "get-resolution" (func (result u64)))))
            (core func $step (canon lower (func $clock "get-resolution")))
            (core module $m
                (import "" "step" (func $step (result i64)))
                (func (export "ping") (result i32) (i32.wrap_i64 (call $step))))
            (core instance $i (instantiate $m (with "" (instance
                (export "step" (func $step))))))
            (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#
    )
}

#[test]
fn clocks_report_their_steps() {
    let mut files = Files::new();
    let system = files.add("system", &resolution_component("system"));
    let monotonic = files.add("monotonic", &resolution_component("monotonic"));
    let (host, _) = open(&files);
    for (id, step) in [
        (system, argone_os::system_resolution()),
        (monotonic, argone_os::monotonic_resolution()),
    ] {
        let expected = u32::try_from(step.unwrap().as_nanos()).unwrap();
        assert_eq!(wait(command(&host, &id)), Ok(expected), "{id}");
    }
}

#[test]
fn random_bytes_are_limited() {
    for (requested, expected) in [(u64::MAX, 65_536), (0, 0), (127, 127)] {
        let mut files = Files::new();
        let component = random_component(requested);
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

fn check_input_limit(after_read: &str, reason: &str) {
    let component = format!(
        r#"(component
        (import "wasi:cli/types@0.3.0" (instance $types
            (type $code (enum "io" "illegal-byte-sequence" "pipe"))
            (export "error-code" (type (eq $code)))))
        (alias export $types "error-code" (type $code))
        (type $done (future (result (error $code))))
        (import "wasi:cli/stdin@0.3.0" (instance $in
            (export "read-via-stream" (func (result (tuple (stream u8) $done))))))
        (import "wasi:cli/stdout@0.3.0" (instance $out
            (export "write-via-stream" (func (param "data" (stream u8)) (result $done)))))
        (alias export $in "read-via-stream" (func $read))
        (alias export $out "write-via-stream" (func $write))
        (core module $storage (memory (export "memory") 1))
        (core instance $storage (instantiate $storage))
        (alias core export $storage "memory" (core memory $memory))
        (core func $read (canon lower (func $read) (memory $memory)))
        (core func $write (canon lower (func $write)))
        (core func $drop (canon future.drop-readable $done))
        (core module $m
            (import "" "memory" (memory 1))
            (import "" "read" (func $read (param i32)))
            (import "" "write" (func $write (param i32) (result i32)))
            (import "" "drop" (func $drop (param i32)))
            (func (export "ping") (result i32) (local $count i32)
                (loop $next
                    (call $read (i32.const 0))
                    {after_read}
                    (local.set $count (i32.add (local.get $count) (i32.const 1)))
                    (br_if $next (i32.lt_u (local.get $count) (i32.const 10000))))
                local.get $count))
        (core instance $i (instantiate $m (with "" (instance
            (export "memory" (memory $memory))
            (export "read" (func $read))
            (export "write" (func $write))
            (export "drop" (func $drop))))))
        (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#
    );
    let mut files = Files::new();
    let id = files.add("input", &component);
    let (host, reports) = open(&files);
    assert_eq!(wait(command(&host, &id)), Err(RequestError::Interrupted));
    let (module, end) = reports.recv_timeout(WAIT).unwrap();
    assert_eq!(module, id);
    assert!(
        matches!(&end, Ended::Failed(text) if text.contains(reason)),
        "{end:?}"
    );
}

#[test]
fn piped_input_cannot_outgrow_the_limit() {
    check_input_limit(
        "(call $drop (i32.load (i32.const 4)))
         (call $drop (call $write (i32.load (i32.const 0))))",
        "resource table has no free keys",
    );
}

#[test]
fn keeping_both_input_handles_reaches_the_handle_limit_first() {
    check_input_limit("", "store handle limit exceeded");
}

fn load(imports: &str) -> Ended {
    let (module, reports) = module(imports, |_| Ok(()));
    let answer = simple_request(
        &module,
        test_permits(Limits::default()).take(peer(0), 0).unwrap(),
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

#[test]
fn a_program_can_sleep() {
    let mut files = Files::new();
    let id = files.add_guest("nap");
    let (host, reports) = open(&files);
    let start = Instant::now();
    assert_eq!(
        wait(run_guest(&host, &id)),
        Ok(()),
        "{:?}",
        reports.recv_timeout(WAIT)
    );
    assert!(start.elapsed() >= Duration::from_secs(1));
}

fn start_sleep(host: &Host, id: &ModuleId, reports: &Reports) -> Answer<()> {
    let read = without_caller(Box::new(|cx, _| {
        Box::pin(async move { Ok((cx.with(|mut ctx| ctx.data_mut().timers.clone()), 0)) })
    }));
    let timers = wait(host.request(id, Source::User, 0, read)).unwrap();
    let mut answer = run_guest(host, id);
    let start = Instant::now();
    while !timers.sleeping() {
        assert!(
            answer.as_mut().now_or_never().is_none(),
            "{:?}",
            reports.recv_timeout(WAIT)
        );
        assert!(start.elapsed() < WAIT, "the guest did not start sleeping");
        std::thread::sleep(Duration::from_millis(1));
    }
    answer
}

#[test]
fn a_sleeping_program_can_be_stopped() {
    let mut files = Files::new();
    let id = files.add_guest("sleep");
    let (host, reports) = open(&files);
    let answer = start_sleep(&host, &id, &reports);
    host.stop(&id);
    assert_eq!(reports.recv_timeout(WAIT), Ok((id, Ended::Stopped)));
    assert_eq!(wait(answer), Err(RequestError::Interrupted));
}

#[test]
fn sleeping_does_not_count_as_computing() {
    let mut files = Files::new();
    let id = files.add_guest("nap");
    let (engine, tick) = engine_with_manual_ticks().unwrap();
    let limits = Limits {
        ticks: 2,
        ..Limits::default()
    };
    let (host, reports) = files.open(engine, limits, |_| Ok(()));
    let answer = start_sleep(&host, &id, &reports);
    for _ in 0..20 {
        tick();
    }
    assert_eq!(wait(answer), Ok(()), "{:?}", reports.recv_timeout(WAIT));
}

#[test]
fn zero_and_past_waits_return_and_a_future_mark_is_reached() {
    let mut files = Files::new();
    let id = files.add(
        "marks",
        r#"(component
    (import "wasi:clocks/monotonic-clock@0.3.0" (instance $clock
        (export "now" (func (result u64)))
        (export "wait-for" (func async (param "how-long" u64)))
        (export "wait-until" (func async (param "when" u64)))))
    (alias export $clock "wait-for" (func $wait))
    (alias export $clock "wait-until" (func $until))
    (alias export $clock "now" (func $now))
    (core func $wait (canon lower (func $wait)))
    (core func $until (canon lower (func $until)))
    (core func $now (canon lower (func $now)))
    (core func $return (canon task.return (result u32)))
    (core module $m
        (import "" "return" (func $return (param i32)))
        (import "" "wait" (func $wait (param i64)))
        (import "" "until" (func $until (param i64)))
        (import "" "now" (func $now (result i64)))
        (func (export "ping") (result i32) (local $mark i64)
            (call $wait (i64.const 0))
            (call $until (i64.const 0))
            (local.set $mark (i64.add (call $now) (i64.const 20000000)))
            (call $until (local.get $mark))
            (i64.ge_u (call $now) (local.get $mark))
            call $return i32.const 0)
        (func (export "callback") (param i32 i32 i32) (result i32) unreachable))
    (core instance $i (instantiate $m (with "" (instance
        (export "return" (func $return))
        (export "wait" (func $wait))
        (export "until" (func $until))
        (export "now" (func $now))))))
    (func (export "ping") async (result u32)
        (canon lift (core func $i "ping") async (callback (core func $i "callback")))))"#,
    );
    let (host, reports) = open(&files);
    assert_eq!(
        wait(command(&host, &id)),
        Ok(1),
        "{:?}",
        reports.recv_timeout(WAIT)
    );
}

#[test]
fn a_program_that_exits_ends_only_itself() {
    let mut files = Files::new();
    let id = files.add_guest("exit");
    let peer = files.add("peer", super::support::PING);
    let (host, reports) = open(&files);
    assert_eq!(wait(command(&host, &peer)), Ok(42));
    assert_eq!(wait(run_guest(&host, &id)), Err(RequestError::Interrupted));
    assert_eq!(reports.recv_timeout(WAIT), Ok((id, Ended::Exited(3))));
    assert_eq!(wait(command(&host, &peer)), Ok(42));
}

#[test]
fn both_exit_calls_report_the_code() {
    for (name, parameter, value, expected) in [
        ("exit", "(result)", 0, 0),
        ("exit", "(result)", 1, 1),
        ("exit-with-code", "u8", 0, 0),
        ("exit-with-code", "u8", 255, 255),
    ] {
        let component = format!(
            r#"(component
            (import "wasi:cli/exit@0.3.0" (instance $exit
                (export "{name}" (func (param "status" {parameter})))))
            (alias export $exit "{name}" (func $exit))
            (core func $exit (canon lower (func $exit)))
            (core module $m
                (import "" "exit" (func $exit (param i32)))
                (func (export "ping") (result i32)
                    (call $exit (i32.const {value}))
                    i32.const 42))
            (core instance $i (instantiate $m (with "" (instance (export "exit" (func $exit))))))
            (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#
        );
        let (module, reports) = module(&component, |_| Ok(()));
        assert_eq!(
            wait(super::support::ping(&module)),
            Err(RequestError::Interrupted)
        );
        assert_eq!(
            reports.recv_timeout(WAIT),
            Ok(Ended::Exited(expected)),
            "{name}, {value}"
        );
    }
}
