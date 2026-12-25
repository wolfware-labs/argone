//! Check module loading and service availability through the public registry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, mpsc};
use std::thread;

use argone_policy::module::ModuleId;
use argone_policy::registry::{Registry, Start};

fn id(text: &str) -> ModuleId {
    text.parse().unwrap()
}

#[test]
fn loads_only_enabled_modules() {
    let catalog = BTreeMap::from([
        (id("editor"), BTreeSet::new()),
        (id("git"), BTreeSet::new()),
    ]);
    let enabled = BTreeSet::from([id("editor"), id("unknown")]);
    let mut registry = Registry::new(catalog.clone(), &enabled);
    assert!(!registry.is_active(&id("editor")));

    for id in ["git", "unknown"].map(id) {
        assert_eq!(registry.begin_load(&id), Start::NotEnabled, "{id}");
        assert!(!registry.is_active(&id));
    }
    assert_eq!(registry.begin_load(&id("editor")), Start::Load);
    assert!(!registry.is_active(&id("editor")));
    assert_eq!(registry.begin_load(&id("editor")), Start::Loading);
    registry.finish_load(&id("editor"), true);
    assert!(registry.is_active(&id("editor")));
    assert_eq!(registry.begin_load(&id("editor")), Start::Active);

    let mut empty = Registry::new(catalog, &BTreeSet::new());
    assert_eq!(empty.begin_load(&id("editor")), Start::NotEnabled);
}

#[test]
fn ignores_a_finish_without_a_begin() {
    let catalog = BTreeMap::from([
        (id("editor"), BTreeSet::from(["text".into()])),
        (id("git"), BTreeSet::new()),
    ]);
    let mut registry = Registry::new(catalog, &BTreeSet::from([id("editor")]));
    for id in ["editor", "git", "unknown"].map(id) {
        registry.finish_load(&id, true);
        assert!(!registry.is_active(&id), "{id}");
    }
    registry.finish_load(&id("editor"), false);
    assert!(registry.has_provider("text"));

    assert_eq!(registry.begin_load(&id("editor")), Start::Load);
    registry.finish_load(&id("editor"), false);
    registry.finish_load(&id("editor"), true);
    assert!(!registry.is_active(&id("editor")));
    assert!(!registry.has_provider("text"));
    assert_eq!(registry.begin_load(&id("editor")), Start::Load);
    registry.finish_load(&id("editor"), true);
    registry.finish_load(&id("editor"), false);
    assert!(registry.is_active(&id("editor")));
    assert!(registry.has_provider("text"));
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
        assert_eq!(current.begin_load(&id("editor")), Start::Load);
        current.finish_load(&id("editor"), true);
    }
    assert_eq!(render(&absent), ("document", None));
    assert_eq!(render(&disabled), ("document", None));
    assert_eq!(render(&registry), ("document", Some('+')));

    assert_eq!(registry.begin_load(&id("git")), Start::Load);
    assert!(!registry.is_active(&id("git")));
    assert_eq!(render(&registry), ("document", Some('+')));
    assert!(registry.has_provider("blame"));
    registry.finish_load(&id("git"), false);
    assert!(!registry.is_active(&id("git")));
    assert_eq!(render(&registry), ("document", None));
    assert!(!registry.has_provider("blame"));
    assert_eq!(registry.begin_load(&id("git")), Start::Load);
    assert!(registry.has_provider("changes"));
    assert!(registry.has_provider("blame"));
    registry.finish_load(&id("git"), true);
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
    assert_eq!(multiple.begin_load(&id("a")), Start::Load);
    multiple.finish_load(&id("a"), false);
    assert!(multiple.has_provider("changes"));
    assert_eq!(multiple.begin_load(&id("b")), Start::Load);
    multiple.finish_load(&id("b"), false);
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
            let start = shared.lock().unwrap().begin_load(&id("git"));
            assert_eq!(start, Start::Load);
            started.send(()).unwrap();
            wait_for_resume.recv().unwrap();
            shared.lock().unwrap().finish_load(&id("git"), true);
        });

        wait_for_start.recv().unwrap();
        {
            let mut current = registry.try_lock().unwrap();
            assert!(!current.is_active(&id("git")));
            assert!(current.has_provider("changes"));
            assert_eq!(current.begin_load(&id("git")), Start::Loading);
        }
        resume.send(()).unwrap();
    });
    let registry = registry.into_inner().unwrap();
    assert!(registry.is_active(&id("git")));
    assert!(registry.has_provider("changes"));
}
