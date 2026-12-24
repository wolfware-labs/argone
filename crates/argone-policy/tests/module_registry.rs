//! Check module loading and service availability through the public registry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, mpsc};
use std::thread;

use argone_policy::registry::{Registry, Start};

#[test]
fn loads_only_enabled_modules() {
    let catalog = BTreeMap::from([
        ("editor".into(), BTreeSet::new()),
        ("git".into(), BTreeSet::new()),
    ]);
    let enabled = BTreeSet::from(["editor".into(), "unknown".into(), "Git".into()]);
    let mut registry = Registry::new(catalog.clone(), &enabled);
    assert!(!registry.is_active("editor"));

    for id in ["git", "unknown"] {
        assert_eq!(registry.begin_load(id), Start::NotEnabled, "{id}");
        assert!(!registry.is_active(id));
    }
    assert_eq!(registry.begin_load("editor"), Start::Load);
    assert!(!registry.is_active("editor"));
    assert_eq!(registry.begin_load("editor"), Start::Loading);
    registry.finish_load("editor", true);
    assert!(registry.is_active("editor"));
    assert_eq!(registry.begin_load("editor"), Start::Active);

    let mut empty = Registry::new(catalog, &BTreeSet::new());
    assert_eq!(empty.begin_load("editor"), Start::NotEnabled);
}

#[test]
fn ignores_a_finish_without_a_begin() {
    let catalog = BTreeMap::from([
        ("editor".into(), BTreeSet::from(["text".into()])),
        ("git".into(), BTreeSet::new()),
    ]);
    let mut registry = Registry::new(catalog, &BTreeSet::from(["editor".into()]));
    for id in ["editor", "git", "unknown"] {
        registry.finish_load(id, true);
        assert!(!registry.is_active(id), "{id}");
    }
    registry.finish_load("editor", false);
    assert!(registry.has_provider("text"));

    assert_eq!(registry.begin_load("editor"), Start::Load);
    registry.finish_load("editor", false);
    registry.finish_load("editor", true);
    assert!(!registry.is_active("editor"));
    assert!(!registry.has_provider("text"));
    assert_eq!(registry.begin_load("editor"), Start::Load);
    registry.finish_load("editor", true);
    registry.finish_load("editor", false);
    assert!(registry.is_active("editor"));
    assert!(registry.has_provider("text"));
}

#[test]
fn keeps_the_consumer_working() {
    let editor = ("editor".into(), BTreeSet::new());
    let git = (
        "git".into(),
        BTreeSet::from(["changes".into(), "blame".into()]),
    );
    let enabled = BTreeSet::from(["editor".into(), "git".into()]);
    let render = |registry: &Registry| {
        assert!(registry.is_active("editor"));
        let marker = registry.has_provider("changes").then_some('+');
        ("document", marker)
    };

    let mut absent = Registry::new(BTreeMap::from([editor.clone()]), &enabled);
    let catalog = BTreeMap::from([editor, git]);
    let mut disabled = Registry::new(catalog.clone(), &BTreeSet::from(["editor".into()]));
    let mut registry = Registry::new(catalog, &enabled);
    for current in [&mut absent, &mut disabled, &mut registry] {
        assert_eq!(current.begin_load("editor"), Start::Load);
        current.finish_load("editor", true);
    }
    assert_eq!(render(&absent), ("document", None));
    assert_eq!(render(&disabled), ("document", None));
    assert_eq!(render(&registry), ("document", Some('+')));

    assert_eq!(registry.begin_load("git"), Start::Load);
    assert!(!registry.is_active("git"));
    assert_eq!(render(&registry), ("document", Some('+')));
    assert!(registry.has_provider("blame"));
    registry.finish_load("git", false);
    assert!(!registry.is_active("git"));
    assert_eq!(render(&registry), ("document", None));
    assert!(!registry.has_provider("blame"));
    assert_eq!(registry.begin_load("git"), Start::Load);
    assert!(registry.has_provider("changes"));
    assert!(registry.has_provider("blame"));
    registry.finish_load("git", true);
    assert!(registry.has_provider("changes"));
    assert!(registry.has_provider("blame"));
    assert_eq!(render(&registry), ("document", Some('+')));
    assert!(!registry.has_provider("Changes"));
    assert!(!registry.has_provider("diagnostics"));

    let providers = BTreeMap::from([
        ("a".into(), BTreeSet::from(["changes".into()])),
        ("b".into(), BTreeSet::from(["changes".into()])),
    ]);
    let mut multiple = Registry::new(providers, &BTreeSet::from(["a".into(), "b".into()]));
    assert_eq!(multiple.begin_load("a"), Start::Load);
    multiple.finish_load("a", false);
    assert!(multiple.has_provider("changes"));
    assert_eq!(multiple.begin_load("b"), Start::Load);
    multiple.finish_load("b", false);
    assert!(!multiple.has_provider("changes"));
}

#[test]
fn answers_while_a_module_loads() {
    let catalog = BTreeMap::from([("git".into(), BTreeSet::from(["changes".into()]))]);
    let registry = Mutex::new(Registry::new(catalog, &BTreeSet::from(["git".into()])));
    thread::scope(|scope| {
        let (started, wait_for_start) = mpsc::channel();
        let (resume, wait_for_resume) = mpsc::channel();
        let shared = &registry;
        scope.spawn(move || {
            let start = shared.lock().unwrap().begin_load("git");
            assert_eq!(start, Start::Load);
            started.send(()).unwrap();
            wait_for_resume.recv().unwrap();
            shared.lock().unwrap().finish_load("git", true);
        });

        wait_for_start.recv().unwrap();
        {
            let mut current = registry.try_lock().unwrap();
            assert!(!current.is_active("git"));
            assert!(current.has_provider("changes"));
            assert_eq!(current.begin_load("git"), Start::Loading);
        }
        resume.send(()).unwrap();
    });
    let registry = registry.into_inner().unwrap();
    assert!(registry.is_active("git"));
    assert!(registry.has_provider("changes"));
}
