//! Measure registry construction, load transitions and service queries.

use std::collections::{BTreeMap, BTreeSet};
use std::hint::black_box;
use std::io;

use argone_policy::contract::ContractName;
use argone_policy::module::ModuleId;
use argone_policy::registry::{Cause, LoadId, Registry, Selection, Start};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn service(name: &str) -> ContractName {
    format!("argone:test/{name}@0.1").parse().unwrap()
}

fn begin(registry: &mut Registry, id: &ModuleId) -> LoadId {
    let Start::Load(load) = registry.begin_load(id, Cause::User) else {
        panic!("expected to load {id}");
    };
    load
}

fn main() -> io::Result<()> {
    let editor: ModuleId = "editor".parse().unwrap();
    let git: ModuleId = "git".parse().unwrap();
    let terminal: ModuleId = "terminal".parse().unwrap();
    let text = service("text");
    let changes = service("changes");
    let shell = service("shell");
    let catalog = BTreeMap::from([
        (editor.clone(), BTreeSet::from([text.clone()])),
        (git.clone(), BTreeSet::from([changes.clone(), text.clone()])),
        (terminal.clone(), BTreeSet::from([shell.clone()])),
    ]);
    let selection = Selection {
        enabled: BTreeSet::from([editor.clone(), git.clone()]),
        providers: BTreeMap::from([(text.clone(), editor.clone())]),
    };
    let create = || Registry::new(black_box(&catalog).clone(), black_box(&selection));
    let mut registry = create();
    assert!(!registry.is_active(&editor));
    assert!(registry.has_provider(&text));
    let load = begin(&mut registry, &editor);
    assert!(registry.loaded(&editor, load));
    assert_eq!(registry.begin_load(&editor, Cause::User), Start::Active);
    assert_eq!(
        registry.begin_load(&terminal, Cause::User),
        Start::NotEnabled
    );
    for _ in 0..2 {
        let failed = begin(&mut registry, &git);
        assert!(registry.ended(&git, failed));
    }
    assert_eq!(registry.begin_load(&git, Cause::Background), Start::Down);
    assert!(registry.is_active(&editor));
    assert!(!registry.is_active(&git));
    assert!(registry.has_provider(&text));
    assert!(!registry.has_provider(&changes));
    let mut loading = create();
    begin(&mut loading, &editor);
    assert_eq!(loading.begin_load(&editor, Cause::User), Start::Loading);
    assert_eq!(
        loading.providers(&text).collect::<Vec<_>>(),
        [&editor, &git]
    );

    bench::measure("registry.new", 10_000, create)?;
    let mut fresh: Vec<_> = (0..10_000).map(|_| (create(), None)).collect();
    let mut entries = fresh.iter_mut();
    bench::measure("registry.begin", 10_000, || {
        let (entry, load) = entries.next().expect("one registry per begin");
        *load = Some(begin(entry, black_box(&editor)));
    })?;
    let mut entries = fresh.iter_mut();
    bench::measure("registry.finish", 10_000, || {
        let (entry, load) = entries.next().expect("one registry per finish");
        entry.loaded(black_box(&editor), black_box(load.unwrap()))
    })?;
    assert!(fresh.iter().all(|(entry, _)| entry.is_active(&editor)));

    let mut entries = fresh.iter_mut();
    bench::measure("registry.stop", 10_000, || {
        let (entry, _) = entries.next().expect("one registry per stop");
        entry.stop(black_box(&editor))
    })?;
    let next = Selection {
        enabled: BTreeSet::from([terminal.clone()]),
        ..Selection::default()
    };
    let prepare = |entry: &mut Registry| {
        begin(entry, &editor);
        let load = begin(entry, &git);
        assert!(entry.loaded(&git, load));
    };
    for (entry, _) in &mut fresh {
        assert_eq!(entry.begin_load(&editor, Cause::Background), Start::Down);
        prepare(entry);
    }
    let mut check = create();
    prepare(&mut check);
    assert_eq!(check.select(&next), [editor.clone(), git.clone()]);
    let mut entries = fresh.iter_mut();
    bench::measure("registry.enable", 10_000, || {
        let (entry, _) = entries.next().expect("one registry per selection");
        entry.select(black_box(&next))
    })?;
    assert!(
        fresh
            .iter()
            .all(|(entry, _)| entry.has_provider(&shell) && !entry.has_provider(&text))
    );

    let stale = load;
    assert!(registry.stop(&editor));
    let next = begin(&mut registry, &editor);
    assert!(registry.loaded(&editor, next));
    assert!(!registry.ended(&editor, stale));
    bench::measure("registry.end.late", 100_000, || {
        registry.ended(black_box(&editor), black_box(stale))
    })?;
    bench::measure("registry.begin.loading", 100_000, || {
        loading.begin_load(black_box(&editor), Cause::User)
    })?;
    bench::measure("registry.begin.active", 100_000, || {
        registry.begin_load(black_box(&editor), Cause::User)
    })?;
    bench::measure("registry.begin.disabled", 100_000, || {
        registry.begin_load(black_box(&terminal), Cause::User)
    })?;
    bench::measure("registry.begin.down", 100_000, || {
        registry.begin_load(black_box(&git), Cause::Background)
    })?;
    bench::measure("registry.retry", 100_000, || {
        let load = begin(&mut registry, black_box(&git));
        registry.ended(black_box(&git), load)
    })?;
    bench::measure("registry.active.hit", 100_000, || {
        registry.is_active(black_box(&editor))
    })?;
    bench::measure("registry.active.miss", 100_000, || {
        registry.is_active(black_box(&git))
    })?;
    bench::measure("registry.provider.hit", 100_000, || {
        registry.has_provider(black_box(&text))
    })?;
    bench::measure("registry.provider.miss", 100_000, || {
        registry.has_provider(black_box(&changes))
    })?;
    let list = || black_box(&registry).enabled().collect::<Vec<_>>();
    assert_eq!(list(), [&editor, &git]);
    bench::measure("registry.enabled", 100_000, list)?;
    let available = || black_box(&registry).available().collect::<Vec<_>>();
    assert_eq!(available(), [&editor]);
    bench::measure("registry.available", 100_000, available)?;
    bench::measure("registry.providers", 100_000, || {
        loading.providers(black_box(&text)).collect::<Vec<_>>()
    })?;
    choices()
}

fn choices() -> io::Result<()> {
    let shared = service("shared");
    let chosen = service("chosen");
    let mut catalog = BTreeMap::new();
    for index in 0..128 {
        let id = format!("module{index}").parse().unwrap();
        let mut services = BTreeSet::from([service(&format!("service{index}"))]);
        if index < 2 {
            services.extend([shared.clone(), chosen.clone()]);
        }
        catalog.insert(id, services);
    }
    let first: ModuleId = "module0".parse().unwrap();
    let selection = Selection {
        enabled: catalog.keys().cloned().collect(),
        providers: BTreeMap::from([(chosen.clone(), first.clone())]),
    };
    let registry = Registry::new(catalog, &selection);
    let single = service("service0");
    let resolve = || black_box([&single, &shared, &chosen]).map(|name| registry.provider(name));
    assert_eq!(resolve(), [Some(&first), None, Some(&first)]);
    bench::measure("registry.provider", 10_000, resolve)?;
    let conflicts = || black_box(&registry).conflicts();
    assert_eq!(conflicts(), [&shared]);
    bench::measure("registry.conflicts", 1_000, conflicts)
}
