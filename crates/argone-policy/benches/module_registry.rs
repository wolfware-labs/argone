//! Measure registry construction, load transitions and service queries.

use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::io;

use argone_policy::module::ModuleId;
use argone_policy::registry::{Registry, Start};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let editor: ModuleId = "editor".parse().unwrap();
    let git: ModuleId = "git".parse().unwrap();
    let terminal: ModuleId = "terminal".parse().unwrap();
    let catalog = BTreeMap::from([
        (editor.clone(), BTreeSet::from(["text".into()])),
        (git.clone(), BTreeSet::from(["changes".into()])),
        (terminal.clone(), BTreeSet::from(["shell".into()])),
    ]);
    let enabled = BTreeSet::from([editor.clone(), git.clone()]);
    let create = || Registry::new(black_box(&catalog).clone(), black_box(&enabled));
    let mut registry = create();
    assert!(!registry.is_active(&editor));
    assert!(registry.has_provider("text"));
    assert_eq!(registry.begin_load(&editor), Start::Load);
    registry.finish_load(&editor, true);
    assert_eq!(registry.begin_load(&editor), Start::Active);
    assert_eq!(registry.begin_load(&terminal), Start::NotEnabled);
    for _ in 0..2 {
        assert_eq!(registry.begin_load(&git), Start::Load);
        registry.finish_load(&git, false);
    }
    assert!(registry.is_active(&editor));
    assert!(!registry.is_active(&git));
    assert!(registry.has_provider("text"));
    assert!(!registry.has_provider("changes"));
    let mut loading = create();
    assert_eq!(loading.begin_load(&editor), Start::Load);
    assert_eq!(loading.begin_load(&editor), Start::Loading);

    bench::measure("registry.new", 10_000, create)?;
    let mut fresh: Vec<_> = (0..10_000).map(|_| create()).collect();
    let mut entries = fresh.iter_mut();
    bench::measure("registry.begin", 10_000, || {
        let entry = entries.next().expect("one registry per begin");
        entry.begin_load(black_box(&editor))
    })?;
    let mut entries = fresh.iter_mut();
    bench::measure("registry.finish", 10_000, || {
        let entry = entries.next().expect("one registry per finish");
        entry.finish_load(black_box(&editor), black_box(true));
    })?;
    assert!(fresh.iter().all(|entry| entry.is_active(&editor)));

    bench::measure("registry.begin.loading", 100_000, || {
        loading.begin_load(black_box(&editor))
    })?;
    bench::measure("registry.begin.active", 100_000, || {
        registry.begin_load(black_box(&editor))
    })?;
    bench::measure("registry.begin.disabled", 100_000, || {
        registry.begin_load(black_box(&terminal))
    })?;
    bench::measure("registry.retry", 100_000, || {
        let start = registry.begin_load(black_box(&git));
        registry.finish_load(black_box(&git), black_box(false));
        start
    })?;
    bench::measure("registry.active.hit", 100_000, || {
        registry.is_active(black_box(&editor))
    })?;
    bench::measure("registry.active.miss", 100_000, || {
        registry.is_active(black_box(&git))
    })?;
    bench::measure("registry.provider.hit", 100_000, || {
        registry.has_provider(black_box("text"))
    })?;
    bench::measure("registry.provider.miss", 100_000, || {
        registry.has_provider(black_box("changes"))
    })
}
