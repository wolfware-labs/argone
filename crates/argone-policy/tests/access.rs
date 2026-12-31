//! Check the declarations and grants of every module behind a request.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use argone_policy::access::{Access, AccessError};
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use argone_policy::manifest;
use argone_policy::module::{Identity, Owner};
use argone_policy::signature::PublicKey;
use argone_policy::signer::Signer;

#[path = "support/private.rs"]
mod private;
#[path = "support/manifest.rs"]
mod signed;
mod support;

fn store_path(test: &str) -> PathBuf {
    let folder = support::directory(Path::new(env!("CARGO_TARGET_TMPDIR")), test);
    private::make_private(&folder).unwrap();
    folder.join("access.toml")
}

fn module(id: &str, owner: Owner) -> Identity {
    Identity::new(id.parse().unwrap(), owner).unwrap()
}

fn plugin() -> Identity {
    module("dev.example.hello", Owner::Publisher(PublicKey([1; 32])))
}

fn network(host: &str) -> Capability {
    Capability::Network(host.into())
}

fn window(path: &Path, declared: &BTreeSet<Capability>) -> Access {
    let mut access = Access::new(path.to_owned());
    access.add(&plugin(), declared.clone());
    access
}

fn entry(names: &str) -> String {
    format!(
        "[[grants]]\nmodule = \"dev.example.hello\"\nowner = \"key:{}\"\ncapabilities = {names}\n",
        "01".repeat(32)
    )
}

#[test]
fn a_withdrawal_reaches_the_other_window() {
    let path = store_path("withdraw");
    let first = network("one.example");
    let second = network("two.example");
    let needed = BTreeSet::from([first.clone(), second.clone()]);
    let writer = window(&path, &needed);
    let reader = window(&path, &needed);
    let chain = Chain::begin(&plugin());
    writer.grant(&plugin(), &needed).unwrap();
    reader.check(&chain, &needed).unwrap();
    writer.withdraw(&plugin(), &first).unwrap();
    assert!(
        matches!(reader.check(&chain, &needed), Err(AccessError::Missing(id, name)) if id == plugin() && name == first)
    );
    reader.check(&chain, &BTreeSet::from([second])).unwrap();
}

#[test]
fn withdraws_from_every_entry_of_the_identity() {
    let path = store_path("duplicates");
    let needed = BTreeSet::from([Capability::Storage, Capability::Terminal]);
    let access = window(&path, &needed);
    let both = entry("['storage', 'terminal', 'terminal']");
    let one = entry("['terminal']");
    let another = format!(
        "{}{}{}",
        one.replace("key:", "file:"),
        entry("[]").replace("dev.example.hello", "dev.other"),
        entry("[]").replace("key:", "file:")
    );
    fs::write(&path, format!("{one}{both}{another}")).unwrap();
    let chain = Chain::begin(&plugin());
    access.check(&chain, &needed).unwrap();
    access.withdraw(&plugin(), &Capability::Terminal).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{}{another}", entry("['storage']"))
    );
    assert!(matches!(
        access.check(&chain, &needed),
        Err(AccessError::Missing(_, Capability::Terminal))
    ));
    access.withdraw(&plugin(), &Capability::Storage).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), another);
}

#[test]
fn distinct_grants_for_the_same_owner_add_up() {
    let path = store_path("union");
    let needed = BTreeSet::from([Capability::Storage, Capability::Terminal]);
    let access = window(&path, &needed);
    let first = entry("['terminal']");
    let second = entry("['storage']");
    fs::write(&path, format!("{first}{second}")).unwrap();
    access.check(&Chain::begin(&plugin()), &needed).unwrap();
    access.withdraw(&plugin(), &Capability::Terminal).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), second);
}

#[test]
fn removing_a_module_clears_every_owner() {
    let path = store_path("remove");
    let needed = BTreeSet::from([Capability::Terminal]);
    let mut access = window(&path, &needed);
    access.grant(&plugin(), &needed).unwrap();
    let old = module("dev.example.hello", Owner::Content([1; 32]));
    access.add(&old, needed.clone());
    access.grant(&old, &needed).unwrap();
    let other = module("dev.other", plugin().owner());
    access.add(&other, needed.clone());
    access.grant(&other, &needed).unwrap();
    access.remove_grants(plugin().id()).unwrap();
    access.check(&Chain::begin(&other), &needed).unwrap();
    assert!(matches!(
        access.check(&Chain::begin(&old), &needed),
        Err(AccessError::Missing(..))
    ));
    access.add(&plugin(), needed.clone());
    assert!(matches!(
        access.check(&Chain::begin(&plugin()), &needed),
        Err(AccessError::Missing(..))
    ));
    access.remove_grants(other.id()).unwrap();
    assert!(fs::read_to_string(path).unwrap().is_empty());
}

#[test]
fn takes_access_from_entries_with_other_keys() {
    let path = store_path("other-keys");
    let access = Access::new(path.clone());
    let future = format!("{}project = 'other'\n", entry("['storage', 'terminal']"));
    let broken = entry("'terminal'");
    let unknown = broken.replace("dev.example.hello", "dev.other");
    fs::write(&path, format!("{future}{broken}{unknown}")).unwrap();
    access.withdraw(&plugin(), &Capability::Terminal).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{}{unknown}", future.replace(", 'terminal'", ""))
    );
    access.remove_grants(plugin().id()).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), unknown);
}

#[test]
fn a_failed_withdrawal_is_reported() {
    let path = store_path("failed-withdrawal");
    let needed = BTreeSet::from([Capability::Terminal]);
    let access = window(&path, &needed);
    access.grant(&plugin(), &needed).unwrap();
    fs::write(&path, "[").unwrap();
    assert!(matches!(
        access.withdraw(&plugin(), &Capability::Terminal),
        Err(AccessError::Store(_))
    ));
    assert!(matches!(
        access.check(&Chain::begin(&plugin()), &needed),
        Err(AccessError::Store(_))
    ));
    assert!(matches!(
        access.remove_grants(plugin().id()),
        Err(AccessError::Store(_))
    ));
    access
        .withdraw(&module("files", Owner::Argone), &Capability::Terminal)
        .unwrap();
}

#[test]
fn one_of_two_hosts() {
    let path = store_path("hosts");
    let one = network("api.example.org");
    let two = network("other.example.org");
    let both = BTreeSet::from([one.clone(), two.clone()]);
    let mut access = window(&path, &both);
    let chain = Chain::begin(&plugin());
    let first = BTreeSet::from([one]);
    access.grant(&plugin(), &first).unwrap();
    access.check(&chain, &first).unwrap();
    let error = access.check(&chain, &both).unwrap_err();
    assert!(matches!(error, AccessError::Missing(id, name) if id == plugin() && name == two));
    access.grant(&plugin(), &BTreeSet::from([two])).unwrap();
    access.grant(&plugin(), &first).unwrap();
    access.check(&chain, &both).unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        entry(r#"["network:api.example.org", "network:other.example.org"]"#)
    );
    access.add(&plugin(), BTreeSet::new());
    assert!(matches!(
        access.check(&chain, &first),
        Err(AccessError::Undeclared(..))
    ));
}

#[test]
fn a_new_owner_starts_without_grants() {
    let path = store_path("new-owner");
    let needed = BTreeSet::from([Capability::Terminal]);
    let mut access = Access::new(path.clone());
    for owner in [
        plugin().owner(),
        Owner::Publisher(PublicKey([2; 32])),
        Owner::Content([2; 32]),
        Owner::Content([0xab; 32]),
    ] {
        let id = module("dev.example.hello", owner);
        access.add(&id, needed.clone());
        let chain = Chain::begin(&id);
        assert!(
            matches!(access.check(&chain, &needed), Err(AccessError::Missing(..))),
            "{owner:?}"
        );
        access.grant(&id, &needed).unwrap();
        access.check(&chain, &needed).unwrap();
    }
    assert!(
        fs::read_to_string(path)
            .unwrap()
            .contains(&format!("file:{}", "ab".repeat(32)))
    );
}

#[test]
fn a_grant_reaches_the_other_window() {
    let path = store_path("windows");
    let needed = BTreeSet::from([Capability::Terminal]);
    let first = window(&path, &needed);
    let mut other = window(&path, &needed);
    let chain = Chain::begin(&plugin());
    assert!(matches!(
        other.check(&chain, &needed),
        Err(AccessError::Missing(..))
    ));
    first.grant(&plugin(), &needed).unwrap();
    other.check(&chain, &needed).unwrap();

    let second = module("dev.other", plugin().owner());
    other.add(&second, needed.clone());
    let both = chain.pass_to(&second);
    let error = other.check(&both, &needed).unwrap_err();
    assert!(matches!(error, AccessError::Missing(id, _) if id == second));
    other.grant(&second, &needed).unwrap();
    other.check(&both, &needed).unwrap();
}

#[test]
fn refuses_to_grant_what_was_not_requested() {
    let path = store_path("refuse");
    let mut access = window(
        &path,
        &BTreeSet::from([Capability::Terminal, Capability::ReadFiles]),
    );
    let mixed = BTreeSet::from([Capability::Terminal, Capability::Storage]);
    assert!(
        matches!(access.grant(&plugin(), &mixed), Err(AccessError::Undeclared(id, Capability::Storage)) if id == plugin())
    );
    let project = BTreeSet::from([Capability::ReadFiles]);
    let error = access.grant(&plugin(), &project).unwrap_err();
    assert_eq!(
        error.to_string(),
        "dev.example.hello needs a project for read-files"
    );
    assert!(matches!(error, AccessError::Project(id, Capability::ReadFiles) if id == plugin()));
    let unknown = module("dev.example.hello", Owner::Content([1; 32]));
    assert!(
        matches!(access.grant(&unknown, &mixed), Err(AccessError::Unknown(id)) if id == unknown)
    );
    let files = module("files", Owner::Argone);
    access.add(&files, project.clone());
    access.grant(&files, &project).unwrap();
    access.add_built_in(files.id().clone());
    assert!(
        matches!(access.grant(&files, &mixed), Err(AccessError::Undeclared(id, Capability::Terminal)) if id == files)
    );
    let editor = module("editor", Owner::Argone);
    access.add_built_in(editor.id().clone());
    access.grant(&editor, &mixed).unwrap();
    access.grant(&plugin(), &BTreeSet::new()).unwrap();
    assert!(!path.exists());
}

#[test]
fn a_deleted_store_brings_no_grant_back() {
    let path = store_path("deleted");
    let needed = BTreeSet::from([Capability::Terminal]);
    let access = window(&path, &needed);
    let chain = Chain::begin(&plugin());
    access.grant(&plugin(), &needed).unwrap();
    access.check(&chain, &needed).unwrap();
    fs::write(&path, "[").unwrap();
    assert!(matches!(
        access.check(&chain, &needed),
        Err(AccessError::Store(_))
    ));
    fs::remove_file(path).unwrap();
    assert!(matches!(
        access.check(&chain, &needed),
        Err(AccessError::Missing(..))
    ));
}

#[test]
fn a_repaired_store_works_again() {
    let path = store_path("repaired");
    let needed = BTreeSet::from([Capability::Terminal]);
    let access = window(&path, &needed);
    let chain = Chain::begin(&plugin());
    access.grant(&plugin(), &needed).unwrap();
    access.check(&chain, &needed).unwrap();
    let valid = fs::read(&path).unwrap();
    fs::write(&path, "[").unwrap();
    assert!(matches!(
        access.check(&chain, &needed),
        Err(AccessError::Store(_))
    ));
    assert!(matches!(
        access.grant(&plugin(), &needed),
        Err(AccessError::Store(_))
    ));
    fs::write(path, valid).unwrap();
    access.check(&chain, &needed).unwrap();
}

#[test]
fn a_waiting_grant_holds_up_no_check() {
    let path = store_path("waiting");
    let first = BTreeSet::from([Capability::Terminal]);
    let both = BTreeSet::from([Capability::Terminal, Capability::RunPrograms]);
    let mut access = window(&path, &both);
    let git = module("git", Owner::Argone);
    access.add(&git, both.clone());
    access.grant(&plugin(), &first).unwrap();
    let (started, ready) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    let (checked, result) = mpsc::channel();
    thread::scope(|scope| {
        let lock = fs::File::options()
            .write(true)
            .open(path.with_added_extension("lock"))
            .unwrap();
        lock.lock().unwrap();
        scope.spawn(|| {
            started.send(()).unwrap();
            access.grant(&plugin(), &both).unwrap();
            finished.send(()).unwrap();
        });
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(
            done.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        scope.spawn(|| {
            access.check(&Chain::begin(&plugin()), &first).unwrap();
            access.check(&Chain::begin(&git), &both).unwrap();
            checked.send(()).unwrap();
        });
        result.recv_timeout(Duration::from_secs(10)).unwrap();
        drop(lock);
        done.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    access.check(&Chain::begin(&plugin()), &both).unwrap();
}

#[test]
fn an_entry_it_cannot_read_grants_nothing() {
    let path = store_path("malformed");
    let needed = BTreeSet::from([Capability::Terminal]);
    let access = window(&path, &needed);
    let chain = Chain::begin(&plugin());
    let valid = entry("['terminal']");
    for text in [
        "grants = 1".into(),
        valid.replace("[[grants]]", "[grants]"),
        format!(
            "grants = [{{module = 'dev.example.hello', owner = 'key:{}', capabilities = ['terminal']}}]",
            "01".repeat(32)
        ),
        format!("{valid}project = 'other'\n"),
        valid.replace("dev.example", "Dev.example"),
        valid.replace("key:", ""),
        valid.replace("key:", "KEY:"),
        valid.replace("key:", "file:"),
        valid.replace("capabilities", "future"),
        valid.replace("owner", "future"),
        valid.replace("module", "future"),
        entry("'terminal'"),
        entry("['future', 1]"),
    ] {
        fs::write(&path, &text).unwrap();
        assert!(
            matches!(access.check(&chain, &needed), Err(AccessError::Missing(..))),
            "{text}"
        );
        access.grant(&plugin(), &needed).unwrap();
        access
            .check(&chain, &needed)
            .unwrap_or_else(|error| panic!("{text}: {error}"));
    }
}

#[test]
fn keeps_names_and_entries_it_does_not_know() {
    let path = store_path("future");
    let original = format!(
        "{}project = 'other'\n{}",
        entry("['terminal']"),
        entry("['future', 'storage', 'read-files']")
    );
    fs::write(&path, &original).unwrap();
    let needed = BTreeSet::from([
        Capability::Storage,
        Capability::Terminal,
        Capability::ReadFiles,
    ]);
    let mut access = window(&path, &needed);
    let other = module("dev.other", plugin().owner());
    let terminal = BTreeSet::from([Capability::Terminal]);
    access.add(&other, terminal.clone());
    access.grant(&other, &terminal).unwrap();
    let other_entry = entry(r#"["terminal"]"#).replace("dev.example.hello", "dev.other");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        format!("{original}\n{other_entry}")
    );
    let chain = Chain::begin(&plugin());
    access
        .check(&chain, &BTreeSet::from([Capability::Storage]))
        .unwrap();
    assert!(matches!(
        access.check(&chain, &terminal),
        Err(AccessError::Missing(..))
    ));
    assert!(matches!(
        access.check(&chain, &BTreeSet::from([Capability::ReadFiles])),
        Err(AccessError::Missing(..))
    ));
    access.grant(&plugin(), &terminal).unwrap();
    access.check(&chain, &terminal).unwrap();
    let expected = original.replace("'read-files']", "'read-files', \"terminal\"]");
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        format!("{expected}\n{other_entry}")
    );
}

#[test]
fn an_argone_module_gets_what_its_manifest_declares() {
    let mut access = Access::new(store_path("signed"));
    for capabilities in ["'read-files'", ""] {
        let file = signed::signed(&format!(
            "id = 'files'\nname = 'Files'\nversion = '1.0.0'\ninterface = '0.1.0'\ncapabilities = [{capabilities}]"
        ));
        let (files, manifest) = manifest::identify(&file, Signer::Argone).unwrap();
        access.add(&files, manifest.capabilities);
        let chain = Chain::begin(&files);
        let read = access.check(&chain, &BTreeSet::from([Capability::ReadFiles]));
        if capabilities.is_empty() {
            assert!(
                matches!(read, Err(AccessError::Undeclared(id, Capability::ReadFiles)) if id == files)
            );
        } else {
            read.unwrap();
        }
        let error = access
            .check(&chain, &BTreeSet::from([Capability::WriteFiles]))
            .unwrap_err();
        assert_eq!(error.to_string(), "files did not declare write-files");
    }
}

#[test]
fn an_id_alone_grants_nothing() {
    let mut access = Access::new(store_path("owners"));
    let needed = BTreeSet::from([Capability::Storage]);
    access.add(&module("dev.example.hello", Owner::Argone), needed.clone());
    for other in [
        plugin(),
        module("dev.example.hello", Owner::Content([1; 32])),
    ] {
        let error = access.check(&Chain::begin(&other), &needed).unwrap_err();
        assert_eq!(error.to_string(), "unknown module dev.example.hello");
        assert!(matches!(error, AccessError::Unknown(id) if id == other));
    }
}

#[test]
fn the_editor_needs_no_declaration() {
    let editor = module("editor", Owner::Argone);
    let path = store_path("editor");
    let mut access = Access::new(path.clone());
    access.add_built_in(editor.id().clone());
    access
        .check(
            &Chain::begin(&editor),
            &BTreeSet::from([Capability::ReadFiles]),
        )
        .unwrap();
    assert!(!path.exists());
}

#[test]
fn a_built_in_cannot_override_the_declarations_of_an_argone_module() {
    let files = module("files", Owner::Argone);
    let mut access = Access::new(store_path("built-in-declarations"));
    let read = BTreeSet::from([Capability::ReadFiles]);
    access.add(&files, read.clone());
    access.add_built_in(files.id().clone());

    let chain = Chain::begin(&files);
    access.check(&chain, &read).unwrap();
    let write = BTreeSet::from([Capability::WriteFiles]);
    let request = access.check(&chain, &write);
    assert!(
        matches!(request, Err(AccessError::Undeclared(id, Capability::WriteFiles)) if id == files)
    );
}

#[test]
fn a_module_file_replaces_built_in_rights_with_its_declarations() {
    let files = module("files", Owner::Argone);
    let mut access = Access::new(store_path("replace-built-in"));
    access.add_built_in(files.id().clone());
    let read = BTreeSet::from([Capability::ReadFiles]);
    access.add(&files, read.clone());

    let chain = Chain::begin(&files);
    access.check(&chain, &read).unwrap();
    let write = BTreeSet::from([Capability::WriteFiles]);
    let error = access.check(&chain, &write).unwrap_err();
    assert!(matches!(error, AccessError::Undeclared(id, Capability::WriteFiles) if id == files));
}

#[test]
fn a_built_in_cannot_replace_a_plugin() {
    let needed = BTreeSet::from([Capability::Terminal]);
    let mut access = window(&store_path("built-in-owner"), &needed);
    let built_in = module(plugin().id().as_str(), Owner::Argone);
    access.add_built_in(built_in.id().clone());

    let request = access.check(&Chain::begin(&built_in), &needed);
    assert!(matches!(request, Err(AccessError::Unknown(id)) if id == built_in));
    let request = access.check(&Chain::begin(&plugin()), &needed);
    assert!(
        matches!(request, Err(AccessError::Missing(id, Capability::Terminal)) if id == plugin())
    );
}

#[test]
fn every_module_in_the_chain_needs_access() {
    let modules = ["one", "two", "three"].map(|id| module(id, Owner::Argone));
    let chain = Chain::begin(&modules[0])
        .pass_to(&modules[1])
        .pass_to(&modules[2]);
    let needed = BTreeSet::from([Capability::Storage, Capability::Terminal]);
    let mut access = Access::new(store_path("chain"));
    for refused in &modules {
        for id in &modules {
            access.add(
                id,
                if id == refused {
                    BTreeSet::from([Capability::Terminal])
                } else {
                    needed.clone()
                },
            );
        }
        let error = access.check(&chain, &needed).unwrap_err();
        assert!(
            matches!(error, AccessError::Undeclared(id, Capability::Storage) if &id == refused)
        );
    }
}

#[test]
fn a_trusted_module_does_not_vouch_for_a_plugin() {
    let needed = BTreeSet::from([Capability::Terminal]);
    let mut access = window(&store_path("mixed-chain"), &needed);
    let editor = module("editor", Owner::Argone);
    access.add_built_in(editor.id().clone());
    let git = module("git", Owner::Argone);
    access.add(&git, needed.clone());

    for trusted in [&editor, &git] {
        for chain in [
            Chain::begin(trusted).pass_to(&plugin()),
            Chain::begin(&plugin()).pass_to(trusted),
        ] {
            let result = access.check(&chain, &needed);
            assert!(
                matches!(&result, Err(AccessError::Missing(id, Capability::Terminal)) if *id == plugin()),
                "{chain:?} before the grant returned {result:?}"
            );
            access.grant(&plugin(), &needed).unwrap();
            access
                .check(&chain, &needed)
                .unwrap_or_else(|error| panic!("{chain:?} after the grant returned {error}"));
            access.withdraw(&plugin(), &Capability::Terminal).unwrap();
        }
    }
}

#[test]
fn needing_nothing_still_requires_a_known_module() {
    let access = Access::new(store_path("unknown"));
    let error = access
        .check(&Chain::begin(&plugin()), &BTreeSet::new())
        .unwrap_err();
    assert!(matches!(error, AccessError::Unknown(id) if id == plugin()));
}

#[test]
fn a_plugin_has_nothing_until_you_grant_it() {
    let mut access = Access::new(store_path("missing"));
    let needed = BTreeSet::from([network("example.org")]);
    access.add(&plugin(), needed.clone());
    let error = access.check(&Chain::begin(&plugin()), &needed).unwrap_err();
    assert_eq!(
        error.to_string(),
        "dev.example.hello needs a grant for network:example.org"
    );
    assert!(
        matches!(error, AccessError::Missing(id, name) if id == plugin() && name == network("example.org"))
    );
}

#[test]
fn an_unknown_module_takes_priority_over_a_broken_store() {
    let path = store_path("unknown-before-store");
    fs::write(&path, "[").unwrap();
    let needed = BTreeSet::from([Capability::Terminal]);
    let declared = window(&path, &needed);
    let undeclared = window(&path, &BTreeSet::new());
    let caller = Chain::begin(&plugin());
    let other = module("dev.other", plugin().owner());
    let changed = module("dev.example.hello", Owner::Content([1; 32]));
    for unknown in [other, changed] {
        let chain = caller.pass_to(&unknown);
        for access in [&declared, &undeclared] {
            let error = access.check(&chain, &needed).unwrap_err();
            assert!(
                matches!(&error, AccessError::Unknown(id) if *id == unknown),
                "{chain:?} returned {error:?}"
            );
        }
    }
    let error = undeclared.check(&caller, &needed).unwrap_err();
    assert!(matches!(error, AccessError::Store(_)), "{error:?}");
}

#[test]
fn an_unreadable_store_refuses_plugins_only() {
    let path = store_path("broken");
    fs::write(&path, "[").unwrap();
    let mut access = Access::new(path.clone());
    let needed = BTreeSet::from([Capability::Terminal]);
    let git = module("git", Owner::Argone);
    access.add(&git, needed.clone());
    access.add(&plugin(), needed.clone());
    let chain = Chain::begin(&git);
    access.check(&chain, &needed).unwrap();
    let both = chain.pass_to(&plugin());
    access.check(&both, &BTreeSet::new()).unwrap();
    let error = access.check(&both, &needed).unwrap_err();
    let AccessError::Store(ref cause) = error else {
        panic!("{error}")
    };
    assert_eq!(error.to_string(), cause.to_string());
    fs::write(path, "").unwrap();
    assert!(
        matches!(access.check(&both, &needed), Err(AccessError::Missing(id, Capability::Terminal)) if id == plugin())
    );
}
