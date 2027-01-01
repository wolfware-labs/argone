//! Check module loading and service availability through the public registry.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, mpsc};
use std::thread;

use Cause::{Background, User};
use argone_policy::contract::ContractName;
use argone_policy::module::ModuleId;
use argone_policy::registry::{Cause, LoadId, Registry, Selection, Start};

fn id(text: &str) -> ModuleId {
    text.parse().unwrap()
}

fn service(name: &str) -> ContractName {
    format!("argone:test/{name}@0.1").parse().unwrap()
}

fn selection(names: &[&str]) -> Selection {
    Selection {
        enabled: names.iter().map(|name| id(name)).collect(),
        ..Selection::default()
    }
}

fn registry(names: &[&str]) -> Registry {
    let catalog = names
        .iter()
        .map(|name| (id(name), BTreeSet::from([service("text")])))
        .collect();
    Registry::new(catalog, &selection(names))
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
    let enabled = selection(&["editor", "unknown"]);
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

    let mut empty = Registry::new(catalog, &Selection::default());
    assert_eq!(empty.begin_load(&editor, User), Start::NotEnabled);
}

#[test]
fn enabled_modules_include_stopped_and_failed_ones_in_id_order() {
    let mut registry = registry(&["shell", "git", "editor", "off"]);
    registry.select(&selection(&["shell", "git", "editor"]));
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
    let mut choice = selection(&["editor", "git", "shell"]);
    choice.providers.insert(service("text"), id("git"));
    registry.select(&choice);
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
    assert!(registry.has_provider(&service("text")));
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
        assert!(registry.has_provider(&service("text")));
        assert!(registry.stop(&editor));
        assert!(!registry.stop(&editor));
        assert!(!registry.loaded(&editor, load));
        assert!(!registry.ended(&editor, load));
        assert!(!registry.is_active(&editor));
        assert!(!registry.has_provider(&service("text")));
        assert_eq!(registry.begin_load(&editor, Background), Start::Down);
        begin(&mut registry, &editor, User);
        assert!(registry.has_provider(&service("text")));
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
    assert!(!registry.has_provider(&service("text")));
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
    let enabled = selection(&["kept", "unknown"]);
    assert_eq!(registry.select(&enabled), [id("active"), id("loading")]);
    assert!(registry.select(&enabled).is_empty());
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
    let enabled = selection(&["editor"]);
    for cause in [Background, User] {
        let mut registry = registry(&["editor"]);
        let failed = begin(&mut registry, &editor, User);
        assert!(registry.ended(&editor, failed));
        assert!(registry.select(&enabled).is_empty());
        assert_eq!(registry.begin_load(&editor, Background), Start::Down);
        assert!(registry.select(&Selection::default()).is_empty());
        assert_eq!(registry.begin_load(&editor, User), Start::NotEnabled);
        assert!(registry.select(&enabled).is_empty());
        assert!(registry.has_provider(&service("text")));
        begin(&mut registry, &editor, cause);
        assert!(!registry.ended(&editor, failed));
    }
}

#[test]
fn providers_are_listed_in_id_order() {
    let mut registry = registry(&["idle", "off", "loading", "down", "active"]);
    let enabled = selection(&["idle", "loading", "down", "active"]);
    assert!(registry.select(&enabled).is_empty());
    let load = begin(&mut registry, &id("active"), Background);
    assert!(registry.loaded(&id("active"), load));
    begin(&mut registry, &id("loading"), Background);
    begin(&mut registry, &id("down"), Background);
    assert!(registry.stop(&id("down")));
    assert_eq!(
        registry
            .providers(&service("text"))
            .cloned()
            .collect::<Vec<_>>(),
        ["active", "idle", "loading"].map(id)
    );
    assert!(registry.providers(&service("texts")).next().is_none());
    assert_eq!(
        registry.available().cloned().collect::<Vec<_>>(),
        ["active", "idle", "loading"].map(id)
    );
}

#[test]
fn a_service_needs_a_choice_only_when_two_providers_are_enabled() {
    let mut registry = registry(&["a", "b"]);
    registry.select(&selection(&["a"]));
    assert_eq!(registry.provider(&service("text")), Some(&id("a")));
    assert!(registry.conflicts().is_empty());

    let mut both = selection(&["a", "b"]);
    both.providers.insert(service("text"), id("b"));
    registry.select(&both);
    assert_eq!(registry.provider(&service("text")), Some(&id("b")));
    assert!(registry.conflicts().is_empty());

    both.providers.clear();
    registry.select(&both);
    assert_eq!(registry.provider(&service("text")), None);
    assert!(!registry.has_provider(&service("text")));
    assert_eq!(
        registry.providers(&service("text")).collect::<Vec<_>>(),
        [&id("a"), &id("b")]
    );
    assert_eq!(registry.conflicts(), [&service("text")]);

    let load = begin(&mut registry, &id("a"), Background);
    assert!(registry.ended(&id("a"), load));
    assert_eq!(
        registry.providers(&service("text")).collect::<Vec<_>>(),
        [&id("b")]
    );
    assert_eq!(registry.provider(&service("text")), None);
    assert_eq!(registry.conflicts(), [&service("text")]);

    registry.select(&selection(&["b"]));
    assert!(registry.conflicts().is_empty());
    assert_eq!(registry.provider(&service("text")), Some(&id("b")));
}

#[test]
fn a_choice_never_falls_back_to_another_provider() {
    let catalog = BTreeMap::from([
        (id("editor"), BTreeSet::new()),
        (id("git"), BTreeSet::from([service("changes")])),
        (id("other"), BTreeSet::from([service("changes")])),
    ]);
    let mut selection = selection(&["editor", "git"]);
    let mut registry = Registry::new(catalog, &selection);
    for choice in ["unknown", "editor", "other"] {
        selection.providers.insert(service("changes"), id(choice));
        registry.select(&selection);
        assert_eq!(registry.provider(&service("changes")), None, "{choice}");
    }
    selection.enabled.insert(id("other"));
    registry.select(&selection);
    assert_eq!(registry.provider(&service("changes")), Some(&id("other")));
    let load = begin(&mut registry, &id("other"), Background);
    assert!(registry.ended(&id("other"), load));
    assert_eq!(registry.provider(&service("changes")), None);
    assert!(registry.conflicts().is_empty());
}

#[test]
fn conflicts_list_each_undecided_service_once_in_name_order() {
    let catalog = BTreeMap::from([
        (id("a"), BTreeSet::from([service("text"), service("edits")])),
        (id("b"), BTreeSet::from([service("text"), service("blame")])),
        (
            id("c"),
            BTreeSet::from([service("text"), service("edits"), service("blame")]),
        ),
    ]);
    let mut selection = selection(&["a", "b", "c"]);
    let mut registry = Registry::new(catalog, &selection);
    assert_eq!(
        registry.conflicts(),
        [&service("blame"), &service("edits"), &service("text")]
    );
    selection.providers.insert(service("edits"), id("a"));
    registry.select(&selection);
    assert_eq!(registry.conflicts(), [&service("blame"), &service("text")]);
}

#[test]
fn keeps_the_consumer_working() {
    let editor = (id("editor"), BTreeSet::new());
    let git = (
        id("git"),
        BTreeSet::from([service("changes"), service("blame")]),
    );
    let enabled = selection(&["editor", "git"]);
    let render = |registry: &Registry| {
        assert!(registry.is_active(&id("editor")));
        let marker = registry.has_provider(&service("changes")).then_some('+');
        ("document", marker)
    };

    let mut absent = Registry::new(BTreeMap::from([editor.clone()]), &enabled);
    let catalog = BTreeMap::from([editor, git]);
    let mut disabled = Registry::new(catalog.clone(), &selection(&["editor"]));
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
    assert!(registry.has_provider(&service("blame")));
    assert!(registry.ended(&id("git"), load));
    assert!(!registry.is_active(&id("git")));
    assert_eq!(render(&registry), ("document", None));
    assert!(!registry.has_provider(&service("blame")));
    let load = begin(&mut registry, &id("git"), User);
    assert!(registry.has_provider(&service("changes")));
    assert!(registry.has_provider(&service("blame")));
    assert!(registry.loaded(&id("git"), load));
    assert!(registry.has_provider(&service("changes")));
    assert!(registry.has_provider(&service("blame")));
    assert_eq!(render(&registry), ("document", Some('+')));
    assert!(!registry.has_provider(&service("change")));
    assert!(!registry.has_provider(&service("diagnostics")));

    let providers = BTreeMap::from([
        (id("a"), BTreeSet::from([service("changes")])),
        (id("b"), BTreeSet::from([service("changes")])),
    ]);
    let mut choice = selection(&["a", "b"]);
    choice.providers.insert(service("changes"), id("a"));
    let mut multiple = Registry::new(providers, &choice);
    assert_eq!(multiple.provider(&service("changes")), Some(&id("a")));
    let load = begin(&mut multiple, &id("a"), User);
    assert!(multiple.ended(&id("a"), load));
    assert!(!multiple.has_provider(&service("changes")));
    let load = begin(&mut multiple, &id("b"), User);
    assert!(multiple.ended(&id("b"), load));
    assert!(!multiple.has_provider(&service("changes")));
}

#[test]
fn answers_while_a_module_loads() {
    let catalog = BTreeMap::from([(id("git"), BTreeSet::from([service("changes")]))]);
    let registry = Mutex::new(Registry::new(catalog, &selection(&["git"])));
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
            assert!(current.has_provider(&service("changes")));
            assert_eq!(current.begin_load(&id("git"), Background), Start::Loading);
        }
        resume.send(()).unwrap();
    });
    let registry = registry.into_inner().unwrap();
    assert!(registry.is_active(&id("git")));
    assert!(registry.has_provider(&service("changes")));
}
