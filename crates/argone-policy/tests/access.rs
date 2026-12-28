//! Check the declarations and grants of every module behind a request.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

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
