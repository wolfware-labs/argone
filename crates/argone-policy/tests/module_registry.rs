//! Check module loading and service availability through the public registry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, mpsc};
use std::thread;

use Cause::{Background, User};
use argone_policy::module::ModuleId;
use argone_policy::registry::{Cause, LoadId, Registry, Start};

fn id(text: &str) -> ModuleId {
    text.parse().unwrap()
}

fn registry(names: &[&str]) -> Registry {
    let catalog = names
        .iter()
        .map(|name| (id(name), BTreeSet::from(["text".into()])))
        .collect();
    let enabled = names.iter().map(|name| id(name)).collect();
    Registry::new(catalog, &enabled)
}

fn begin(registry: &mut Registry, module: &ModuleId, cause: Cause) -> LoadId {
    let Start::Load(load) = registry.begin_load(module, cause) else {
        panic!("expected to load {module} for {cause:?}");
    };
    load
}

#[test]
fn loads_only_enabled_modules() {
    let catalog = BTreeMap::from([
        (id("editor"), BTreeSet::new()),
        (id("git"), BTreeSet::new()),
    ]);
    let editor = id("editor");
    let enabled = BTreeSet::from([editor.clone(), id("unknown")]);
    let mut registry = Registry::new(catalog.clone(), &enabled);
    assert!(!registry.is_active(&editor));

    for id in ["git", "unknown"].map(id) {
        for cause in [User, Background] {
            assert_eq!(registry.begin_load(&id, cause), Start::NotEnabled, "{id}");
        }
        assert!(!registry.is_active(&id));
        assert!(!registry.stop(&id));
    }
    let load = begin(&mut registry, &editor, User);
    assert!(!registry.is_active(&editor));
    assert_eq!(registry.begin_load(&editor, User), Start::Loading);
    assert!(registry.loaded(&editor, load));
    assert!(registry.is_active(&editor));
    assert_eq!(registry.begin_load(&editor, User), Start::Active);

    let mut empty = Registry::new(catalog, &BTreeSet::new());
    assert_eq!(empty.begin_load(&editor, User), Start::NotEnabled);
}

#[test]
fn enabled_modules_include_stopped_and_failed_ones_in_id_order() {
    let mut registry = registry(&["shell", "git", "editor", "off"]);
    registry.set_enabled(&BTreeSet::from(["shell", "git", "editor"].map(id)));
    begin(&mut registry, &id("git"), User);
    assert!(registry.stop(&id("git")));
    let load = begin(&mut registry, &id("shell"), User);
    assert!(registry.ended(&id("shell"), load));
    assert_eq!(
        registry.enabled().cloned().collect::<Vec<_>>(),
        ["editor", "git", "shell"].map(id)
    );
}

#[test]
fn ignores_a_finish_without_a_begin() {
    let mut registry = registry(&["editor", "git", "shell"]);
    let editor = id("editor");
    let load = begin(&mut registry, &editor, User);
    let git = begin(&mut registry, &id("git"), User);
    assert_ne!(load, git);
    for id in ["git", "shell", "unknown"].map(id) {
        assert!(!registry.loaded(&id, load), "{id}");
        assert!(!registry.ended(&id, load), "{id}");
        assert!(!registry.is_active(&id), "{id}");
    }
    assert!(registry.loaded(&id("git"), git));
    assert!(registry.ended(&editor, load));
    assert!(!registry.loaded(&editor, load));
    assert!(!registry.ended(&editor, load));
    assert!(!registry.is_active(&editor));
    assert!(registry.has_provider("text"));
}

#[test]
fn a_late_result_of_a_stopped_load_is_ignored() {
    let mut registry = registry(&["editor"]);
    let editor = id("editor");
    let first = begin(&mut registry, &editor, Background);
    assert!(registry.stop(&editor));
    let next = begin(&mut registry, &editor, User);
    assert_ne!(first, next);
    assert!(!registry.loaded(&editor, first));
    assert!(!registry.ended(&editor, first));
    assert_eq!(registry.begin_load(&editor, Background), Start::Loading);
    assert!(registry.loaded(&editor, next));
}

#[test]
fn a_late_end_does_not_stop_the_next_run() {
    let mut registry = registry(&["editor"]);
    let editor = id("editor");
    let first = begin(&mut registry, &editor, User);
    assert!(registry.loaded(&editor, first));
    assert!(registry.stop(&editor));
    let next = begin(&mut registry, &editor, User);
    assert!(registry.loaded(&editor, next));
    assert!(!registry.loaded(&editor, first));
    assert!(!registry.ended(&editor, first));
    assert!(registry.is_active(&editor));
    assert!(registry.ended(&editor, next));
}

#[test]
fn a_stopped_module_provides_nothing_until_it_starts() {
    let editor = id("editor");
    for active in [false, true] {
        let mut registry = registry(&["editor"]);
        let load = begin(&mut registry, &editor, Background);
        if active {
            assert!(registry.loaded(&editor, load));
        }
        assert!(registry.has_provider("text"));
        assert!(registry.stop(&editor));
        assert!(!registry.stop(&editor));
        assert!(!registry.loaded(&editor, load));
        assert!(!registry.ended(&editor, load));
        assert!(!registry.is_active(&editor));
        assert!(!registry.has_provider("text"));
        assert_eq!(registry.begin_load(&editor, Background), Start::Down);
        begin(&mut registry, &editor, User);
        assert!(registry.has_provider("text"));
    }
}

#[test]
fn only_you_restart_a_failed_module() {
    let mut registry = registry(&["editor"]);
    let editor = id("editor");
    let failed = begin(&mut registry, &editor, Background);
    assert!(registry.ended(&editor, failed));
    assert_eq!(registry.begin_load(&editor, Background), Start::Down);
    let crashed = begin(&mut registry, &editor, User);
    assert!(registry.loaded(&editor, crashed));
    assert!(registry.ended(&editor, crashed));
    assert!(!registry.has_provider("text"));
    assert_eq!(registry.begin_load(&editor, Background), Start::Down);
    begin(&mut registry, &editor, User);
    assert!(registry.stop(&editor));
    assert_eq!(registry.begin_load(&editor, Background), Start::Down);
    begin(&mut registry, &editor, User);
}

#[test]
fn a_first_start_needs_no_user() {
    let editor = id("editor");
    for cause in [Background, User] {
        let mut registry = registry(&["editor"]);
        assert!(!registry.stop(&editor));
        begin(&mut registry, &editor, cause);
    }
}

#[test]
fn turning_modules_off_returns_the_running_ones() {
    let mut registry = registry(&["loading", "active", "inactive", "down", "kept"]);
    let loading = begin(&mut registry, &id("loading"), User);
    let active = begin(&mut registry, &id("active"), User);
    assert!(registry.loaded(&id("active"), active));
    let failed = begin(&mut registry, &id("down"), User);
    assert!(registry.ended(&id("down"), failed));
    let kept = begin(&mut registry, &id("kept"), User);
    let enabled = BTreeSet::from([id("kept"), id("unknown")]);
    assert_eq!(
        registry.set_enabled(&enabled),
        [id("active"), id("loading")]
    );
    assert!(registry.set_enabled(&enabled).is_empty());
    assert!(registry.loaded(&id("kept"), kept));
    assert!(!registry.loaded(&id("loading"), loading));
    assert!(!registry.ended(&id("active"), active));
    for id in ["loading", "active", "inactive", "down", "unknown"].map(id) {
        assert!(!registry.is_active(&id));
        assert_eq!(registry.begin_load(&id, User), Start::NotEnabled);
    }
}

#[test]
fn turning_a_failed_module_on_again_is_a_first_start() {
    let editor = id("editor");
    let enabled = BTreeSet::from([editor.clone()]);
    for cause in [Background, User] {
        let mut registry = registry(&["editor"]);
        let failed = begin(&mut registry, &editor, User);
        assert!(registry.ended(&editor, failed));
        assert!(registry.set_enabled(&enabled).is_empty());
        assert_eq!(registry.begin_load(&editor, Background), Start::Down);
        assert!(registry.set_enabled(&BTreeSet::new()).is_empty());
        assert_eq!(registry.begin_load(&editor, User), Start::NotEnabled);
        assert!(registry.set_enabled(&enabled).is_empty());
        assert!(registry.has_provider("text"));
        begin(&mut registry, &editor, cause);
        assert!(!registry.ended(&editor, failed));
    }
}

#[test]
fn providers_are_listed_in_id_order() {
    let mut registry = registry(&["idle", "off", "loading", "down", "active"]);
    let enabled = BTreeSet::from(["idle", "loading", "down", "active"].map(id));
    assert!(registry.set_enabled(&enabled).is_empty());
    let load = begin(&mut registry, &id("active"), Background);
    assert!(registry.loaded(&id("active"), load));
    begin(&mut registry, &id("loading"), Background);
    begin(&mut registry, &id("down"), Background);
    assert!(registry.stop(&id("down")));
    assert_eq!(
        registry.providers("text").cloned().collect::<Vec<_>>(),
        ["active", "idle", "loading"].map(id)
    );
    assert!(registry.providers("Text").next().is_none());
    assert_eq!(
        registry.available().cloned().collect::<Vec<_>>(),
        ["active", "idle", "loading"].map(id)
    );
}

#[test]
fn keeps_the_consumer_working() {
    let editor = (id("editor"), BTreeSet::new());
    let git = (
        id("git"),
        BTreeSet::from(["changes".into(), "blame".into()]),
    );
    let enabled = BTreeSet::from([id("editor"), id("git")]);
    let render = |registry: &Registry| {
        assert!(registry.is_active(&id("editor")));
        let marker = registry.has_provider("changes").then_some('+');
        ("document", marker)
    };

    let mut absent = Registry::new(BTreeMap::from([editor.clone()]), &enabled);
    let catalog = BTreeMap::from([editor, git]);
    let mut disabled = Registry::new(catalog.clone(), &BTreeSet::from([id("editor")]));
    let mut registry = Registry::new(catalog, &enabled);
    for current in [&mut absent, &mut disabled, &mut registry] {
        let load = begin(current, &id("editor"), User);
        assert!(current.loaded(&id("editor"), load));
    }
    assert_eq!(render(&absent), ("document", None));
    assert_eq!(render(&disabled), ("document", None));
    assert_eq!(render(&registry), ("document", Some('+')));

    let load = begin(&mut registry, &id("git"), User);
    assert!(!registry.is_active(&id("git")));
    assert_eq!(render(&registry), ("document", Some('+')));
    assert!(registry.has_provider("blame"));
    assert!(registry.ended(&id("git"), load));
    assert!(!registry.is_active(&id("git")));
    assert_eq!(render(&registry), ("document", None));
    assert!(!registry.has_provider("blame"));
    let load = begin(&mut registry, &id("git"), User);
    assert!(registry.has_provider("changes"));
    assert!(registry.has_provider("blame"));
    assert!(registry.loaded(&id("git"), load));
    assert!(registry.has_provider("changes"));
    assert!(registry.has_provider("blame"));
    assert_eq!(render(&registry), ("document", Some('+')));
    assert!(!registry.has_provider("Changes"));
    assert!(!registry.has_provider("diagnostics"));

    let providers = BTreeMap::from([
        (id("a"), BTreeSet::from(["changes".into()])),
        (id("b"), BTreeSet::from(["changes".into()])),
    ]);
    let mut multiple = Registry::new(providers, &BTreeSet::from([id("a"), id("b")]));
    let load = begin(&mut multiple, &id("a"), User);
    assert!(multiple.ended(&id("a"), load));
    assert!(multiple.has_provider("changes"));
    let load = begin(&mut multiple, &id("b"), User);
    assert!(multiple.ended(&id("b"), load));
    assert!(!multiple.has_provider("changes"));
}

#[test]
fn answers_while_a_module_loads() {
    let catalog = BTreeMap::from([(id("git"), BTreeSet::from(["changes".into()]))]);
    let registry = Mutex::new(Registry::new(catalog, &BTreeSet::from([id("git")])));
    thread::scope(|scope| {
        let (started, wait_for_start) = mpsc::channel();
        let (resume, wait_for_resume) = mpsc::channel();
        let shared = &registry;
        scope.spawn(move || {
            let load = begin(&mut shared.lock().unwrap(), &id("git"), User);
            started.send(()).unwrap();
            wait_for_resume.recv().unwrap();
            assert!(shared.lock().unwrap().loaded(&id("git"), load));
        });

        wait_for_start.recv().unwrap();
        {
            let mut current = registry.try_lock().unwrap();
            assert!(!current.is_active(&id("git")));
            assert!(current.has_provider("changes"));
            assert_eq!(current.begin_load(&id("git"), Background), Start::Loading);
        }
        resume.send(()).unwrap();
    });
    let registry = registry.into_inner().unwrap();
    assert!(registry.is_active(&id("git")));
    assert!(registry.has_provider("changes"));
}
