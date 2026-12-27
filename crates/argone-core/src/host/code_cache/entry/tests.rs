//! Check entry names, contents and eviction without a folder.

use super::{Key, Stored, clean, is_name};
use crate::host::code_cache::MAX_BYTES;
use crate::host::code_cache::tests::{DAY, entry, other_code};
use crate::host::engine;
use std::io::ErrorKind;
use std::time::SystemTime;
use wasmtime::Engine;

#[test]
fn another_file_engine_or_version_has_another_name() {
    let first = engine().unwrap();
    let name = Key::new(first.wasmtime(), &[0; 32]).name();
    assert!(is_name(&name));
    assert_eq!(
        name,
        Key::new(engine().unwrap().wasmtime(), &[0; 32]).name()
    );
    assert_ne!(name, Key::new(first.wasmtime(), &[1; 32]).name());
    assert_ne!(name, Key::new(&Engine::default(), &[0; 32]).name());
    let version = |v| Key::for_version(first.wasmtime(), &[0; 32], v).name();
    assert_ne!(version("1.0.0"), version("1.0.1"));
    assert_eq!(name, version(env!("CARGO_PKG_VERSION")));
}

#[test]
fn only_an_undamaged_entry_of_its_key_opens() {
    let engine = engine().unwrap();
    let key = Key::new(engine.wasmtime(), &[0; 32]);
    let other = Key::new(engine.wasmtime(), &[1; 32]);
    let code = other_code(engine.wasmtime());
    let good = entry(&key, &code);
    assert!(key.open(&good) == Some(code.as_slice()));
    let mut last = good.clone();
    *last.last_mut().unwrap() ^= 1;
    let mut digest = good.clone();
    digest[0] ^= 1;
    let mut longer = good.clone();
    longer.push(0);
    for bytes in [
        vec![],
        good[..31].to_vec(),
        good[..32].to_vec(),
        good[..good.len() / 2].to_vec(),
        last,
        digest,
        longer,
        entry(&other, &code),
        entry(&key, b"text"),
    ] {
        assert!(key.open(&bytes).is_none());
    }
}

#[test]
fn only_lowercase_digests_are_entry_names() {
    for digit in ["0", "9", "a", "f"] {
        assert!(is_name(&digit.repeat(64)));
    }
    for name in [
        String::new(),
        "lock".to_owned(),
        "draft".to_owned(),
        "1".repeat(63),
        "1".repeat(65),
        "E".repeat(64),
        "g".repeat(64),
        format!("{:064x}.new", 1),
    ] {
        assert!(!is_name(&name), "{name}");
    }
}

fn stored(name: &str, modified: SystemTime, size: u64) -> Stored {
    Stored {
        name: name.to_owned(),
        modified,
        size,
    }
}

#[test]
fn old_entries_go_then_the_longest_unused() {
    assert_eq!(MAX_BYTES, 536_870_912);
    let now = SystemTime::now();
    let removed = |space, size| {
        let listing = [
            stored("recent", now - 29 * DAY, size),
            stored("future", now + DAY, 1),
            stored("expired", now - 31 * DAY, 1),
            stored("boundary", now - 30 * DAY, size),
        ];
        let mut removed = Vec::new();
        clean(listing.into_iter().map(Ok), now, space, |name| {
            removed.push(name.to_owned());
            Ok(())
        })
        .unwrap();
        removed
    };
    assert_eq!(removed(4, 1), ["expired"]);
    assert_eq!(removed(3, 1), ["expired"]);
    assert_eq!(removed(2, 1), ["expired", "boundary"]);
    assert_eq!(removed(0, 1), ["expired", "boundary", "recent", "future"]);
    assert_eq!(
        removed(u64::MAX, u64::MAX),
        ["expired", "boundary", "recent"]
    );
}

#[test]
fn an_entry_that_stays_still_counts_and_the_first_error_returns() {
    let now = SystemTime::now();
    let listing = [
        stored("a", now - 3 * DAY, 1),
        stored("b", now - 2 * DAY, 1),
        stored("c", now - DAY, 1),
        stored("d", now, 1),
    ];
    let mut tried = Vec::new();
    let result = clean(listing.into_iter().map(Ok), now, 2, |name| {
        tried.push(name.to_owned());
        match name {
            "a" => Err(ErrorKind::PermissionDenied.into()),
            "b" => Err(ErrorKind::Other.into()),
            _ => Ok(()),
        }
    });
    assert_eq!(tried, ["a", "b", "c", "d"]);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
}

#[test]
fn an_unreadable_entry_does_not_stop_the_cleaning() {
    let now = SystemTime::now();
    let listing = [
        Err(ErrorKind::PermissionDenied.into()),
        Ok(stored("a", now, 1)),
        Err(ErrorKind::Other.into()),
    ];
    let mut tried = Vec::new();
    let result = clean(listing.into_iter(), now, 0, |name| {
        tried.push(name.to_owned());
        Ok(())
    });
    assert_eq!(tried, ["a"]);
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
}

#[test]
fn a_missing_entry_is_no_error_and_frees_its_space() {
    let now = SystemTime::now();
    let listing = [
        Err(ErrorKind::NotFound.into()),
        Ok(stored("a", now - DAY, 1)),
        Ok(stored("b", now, 1)),
    ];
    let mut tried = Vec::new();
    clean(listing.into_iter(), now, 1, |name| {
        tried.push(name.to_owned());
        Err(ErrorKind::NotFound.into())
    })
    .unwrap();
    assert_eq!(tried, ["a"]);
}
