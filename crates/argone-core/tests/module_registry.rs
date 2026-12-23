use std::collections::{BTreeMap, BTreeSet};

use argone_core::registry::Registry;

#[test]
fn loads_only_enabled_modules() {
    let catalog = BTreeMap::from([
        ("editor".into(), BTreeSet::new()),
        ("git".into(), BTreeSet::new()),
    ]);
    let enabled = BTreeSet::from(["editor".into(), "unknown".into(), "Git".into()]);
    let mut registry = Registry::new(catalog.clone(), &enabled);
    assert!(!registry.is_active("editor"));

    let mut calls = Vec::new();
    for (id, expected) in [
        ("git", false),
        ("unknown", false),
        ("editor", true),
        ("editor", false),
    ] {
        let activated = registry.activate(id, || {
            calls.push(id);
            true
        });
        assert_eq!(activated, expected, "{id}");
    }
    assert_eq!(calls, ["editor"]);
    assert!(registry.is_active("editor"));
    assert!(!registry.is_active("git"));
    assert!(!registry.is_active("unknown"));

    let mut empty = Registry::new(catalog, &BTreeSet::new());
    assert!(!empty.activate("editor", || panic!("disabled editor loaded")));
}

#[test]
fn keeps_the_consumer_working() {
    let editor = ("editor".into(), BTreeSet::new());
    let git = ("git".into(), BTreeSet::from(["changes".into()]));
    let enabled = BTreeSet::from(["editor".into(), "git".into()]);
    let render = |registry: &Registry| {
        assert!(registry.is_active("editor"));
        let marker = registry.has_provider("changes").then_some('+');
        ("document", marker)
    };

    let mut absent = Registry::new(BTreeMap::from([editor.clone()]), &enabled);
    assert!(absent.activate("editor", || true));
    assert_eq!(render(&absent), ("document", None));

    let catalog = BTreeMap::from([editor, git]);
    let mut disabled = Registry::new(catalog.clone(), &BTreeSet::from(["editor".into()]));
    assert!(disabled.activate("editor", || true));
    assert_eq!(render(&disabled), ("document", None));

    let mut registry = Registry::new(catalog, &enabled);
    assert!(registry.activate("editor", || true));
    assert_eq!(render(&registry), ("document", None));
    let mut attempts = 0;
    let mut load = || {
        attempts += 1;
        attempts == 2
    };
    assert!(!registry.activate("git", &mut load));
    assert!(!registry.is_active("git"));
    assert_eq!(render(&registry), ("document", None));
    assert!(registry.activate("git", load));
    assert_eq!(attempts, 2);
    assert_eq!(render(&registry), ("document", Some('+')));
    assert!(!registry.has_provider("Changes"));
    assert!(!registry.has_provider("diagnostics"));

    let providers = BTreeMap::from([
        ("a".into(), BTreeSet::from(["changes".into()])),
        ("b".into(), BTreeSet::from(["changes".into()])),
    ]);
    let mut multiple = Registry::new(providers, &BTreeSet::from(["a".into(), "b".into()]));
    assert!(!multiple.activate("a", || false));
    assert!(multiple.activate("b", || true));
    assert!(multiple.has_provider("changes"));
}
