use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::io;

use argone_core::registry::Registry;

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let catalog = BTreeMap::from([
        ("editor".into(), BTreeSet::from(["text".into()])),
        ("git".into(), BTreeSet::from(["changes".into()])),
        ("terminal".into(), BTreeSet::from(["shell".into()])),
    ]);
    let enabled = BTreeSet::from(["editor".into(), "git".into()]);
    let create = || Registry::new(black_box(&catalog).clone(), black_box(&enabled));
    let mut registry = create();
    assert!(!registry.is_active("editor"));
    assert!(!registry.has_provider("text"));
    let mut calls = 0;
    for (id, loaded, expected) in [
        ("editor", true, true),
        ("editor", true, false),
        ("terminal", true, false),
        ("git", false, false),
    ] {
        let activated = registry.activate(id, || {
            calls += 1;
            loaded
        });
        assert_eq!(activated, expected, "{id}");
    }
    assert_eq!(calls, 2);
    assert!(registry.is_active("editor"));
    assert!(!registry.is_active("git"));
    assert!(registry.has_provider("text"));
    assert!(!registry.has_provider("changes"));

    bench::measure("registry.new", 10_000, create)?;
    let mut fresh: Vec<_> = (0..10_000).map(|_| create()).collect();
    let mut entries = fresh.iter_mut();
    bench::measure("registry.activate", 10_000, || {
        let entry = entries.next().expect("one registry per activation");
        entry.activate(black_box("editor"), || black_box(true))
    })?;
    assert!(fresh.iter().all(|entry| entry.is_active("editor")));

    for (name, id, loaded) in [
        ("registry.repeat", "editor", true),
        ("registry.disabled", "terminal", true),
        ("registry.refused", "git", false),
    ] {
        bench::measure(name, 100_000, || {
            registry.activate(black_box(id), || black_box(loaded))
        })?;
    }
    bench::measure("registry.active.hit", 100_000, || {
        registry.is_active(black_box("editor"))
    })?;
    bench::measure("registry.active.miss", 100_000, || {
        registry.is_active(black_box("git"))
    })?;
    bench::measure("registry.provider.hit", 100_000, || {
        registry.has_provider(black_box("text"))
    })?;
    bench::measure("registry.provider.miss", 100_000, || {
        registry.has_provider(black_box("changes"))
    })
}
