//! Test resource limits during component instantiation.

use crate::host::{Allowance, Limits, engine};
use wasmtime::Result;
use wasmtime::component::{Component, Linker};

fn instantiate(text: &str, limits: Limits) -> Result<()> {
    let engine = engine()?;
    let component = Component::from_binary(engine.wasmtime(), &wat::parse_str(text).unwrap())?;
    let mut store = limits.store(engine.wasmtime(), crate::host::table::Origin::isolated());
    Linker::new(engine.wasmtime()).instantiate(&mut store, &component)?;
    Ok(())
}

#[test]
fn memories_and_tables_share_one_budget() -> Result<()> {
    let limits = Limits {
        memory: 3 * 65536 + 2 * 16,
        ..Limits::default()
    };
    instantiate(
        r#"(component
            (core module $m
                (memory $a 1 1)
                (memory $b 1)
                (table 1 funcref)
                (func $check
                    (if (i32.ne (memory.grow $a (i32.const 1)) (i32.const -1)) (then unreachable))
                    (if (i32.ne (memory.grow $b (i32.const 1)) (i32.const 1)) (then unreachable))
                    (if (i32.ne (table.grow (ref.null func) (i32.const 2)) (i32.const -1)) (then unreachable))
                    (if (i32.ne (table.grow (ref.null func) (i32.const 1)) (i32.const 1)) (then unreachable))
                    (if (i32.ne (memory.grow $b (i32.const 1)) (i32.const -1)) (then unreachable)))
                (start $check))
            (core instance (instantiate $m)))"#,
        limits,
    )
}

#[test]
fn one_request_can_fill_the_message_limit() {
    assert_eq!(
        Limits::default().requests.bytes_per_peer,
        argone_abi::MESSAGE_BYTES
    );
}

#[test]
fn default_limits_are_the_documented_ones() {
    assert_eq!(
        Limits::default(),
        Limits {
            file: 64 << 20,
            log: 64 << 10,
            memory: 256 << 20,
            ticks: 50,
            handles: 4096,
            async_entries: 16_384,
            callers: 1024,
            tabs: 256,
            unfinished: 512,
            total_bytes: 512 << 20,
            total_event_bytes: 128 << 20,
            events: Allowance {
                requests: 512,
                requests_per_peer: 64,
                bytes: 32 << 20,
                bytes_per_peer: 4 << 20,
            },
            requests: Allowance {
                requests: 256,
                requests_per_peer: 64,
                bytes: 128 << 20,
                bytes_per_peer: 32 << 20,
            },
        }
    );
}

#[test]
fn refuses_too_many_of_each() -> Result<()> {
    for (kind, limit, item) in [
        ("memory", 16, "(memory 0)"),
        ("table", 64, "(table 0 funcref)"),
        ("instance", 256, "(core instance (instantiate $m))"),
    ] {
        let component = |n| {
            let items = item.repeat(n);
            if kind == "instance" {
                format!("(component (core module $m) {items})")
            } else {
                format!("(component (core module $m {items}) (core instance (instantiate $m)))")
            }
        };
        instantiate(&component(limit), Limits::default())?;
        let error = instantiate(&component(limit + 1), Limits::default()).unwrap_err();
        assert!(
            format!("{error:#}").contains(&format!("{kind} count too high")),
            "{error:#}"
        );
    }
    Ok(())
}

#[test]
fn refuses_too_many_handles() -> Result<()> {
    let handles = |total: u32| {
        const START_THREAD_HANDLES: u32 = 1;
        let n = total - START_THREAD_HANDLES;
        format!(
            r#"(component
            (type $r (resource (rep i32)))
            (core func $new (canon resource.new $r))
            (core module $m
                (import "host" "new" (func $new (param i32) (result i32)))
                (func $fill (local $i i32)
                    (loop $again
                        (drop (call $new (local.get $i)))
                        (local.set $i (i32.add (local.get $i) (i32.const 1)))
                        (br_if $again (i32.lt_u (local.get $i) (i32.const {n})))))
                (start $fill))
            (core instance (instantiate $m (with "host" (instance (export "new" (func $new)))))))"#
        )
    };
    instantiate(&handles(4096), Limits::default())?;
    let error = instantiate(&handles(4097), Limits::default()).unwrap_err();
    assert!(
        format!("{error:#}").contains("store handle limit exceeded"),
        "{error:#}"
    );
    Ok(())
}
