//! Measure the cost of checking the modules behind a request.

use std::collections::BTreeSet;
use std::fs;
use std::hint::black_box;
use std::io;
use std::path::PathBuf;

use argone_policy::access::{Access, AccessError};
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use argone_policy::module::{Identity, Owner};

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../tests/support/private.rs"]
mod private;

fn main() -> io::Result<()> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("access-bench/access.toml");
    let mut access = Access::new(path.clone());
    let git = Identity::new("git".parse().unwrap(), Owner::Argone).unwrap();
    let files = Identity::new("files".parse().unwrap(), Owner::Argone).unwrap();
    let chain = Chain::begin(&git).pass_to(&files);
    let read = BTreeSet::from([Capability::ReadFiles]);
    let write = BTreeSet::from([Capability::WriteFiles]);
    let editor = Identity::new("editor".parse().unwrap(), Owner::Argone).unwrap();
    let register = || {
        let mut window = Access::new(path.clone());
        window.add(&files, read.clone());
        window.add_built_in(black_box(editor.id().clone()));
        window.add_built_in(black_box(files.id().clone()));
        window
    };
    let registered = register();
    registered.check(&Chain::begin(&editor), &write).unwrap();
    let request = registered.check(&Chain::begin(&files), &write);
    assert!(
        matches!(request, Err(AccessError::Undeclared(id, Capability::WriteFiles)) if id == files)
    );
    bench::measure("access.add_built_in", 100_000, register)?;

    access.add(&git, read.union(&write).cloned().collect());
    access.add(&files, read.clone());
    let check = |needed| black_box(&access).check(black_box(&chain), black_box(needed));
    check(&read).unwrap();
    assert!(
        matches!(check(&write), Err(AccessError::Undeclared(id, Capability::WriteFiles)) if id == files)
    );
    bench::measure("access.check.argone", 100_000, || check(&read))?;
    bench::measure("access.check.refused", 100_000, || check(&write))?;

    let folder = path.parent().unwrap();
    fs::create_dir_all(folder)?;
    private::make_private(folder)?;
    let owner = Owner::Content([1; 32]);
    let plugin = Identity::new("dev.example.p199".parse().unwrap(), owner).unwrap();
    let chain = Chain::begin(&plugin);
    let needed = BTreeSet::from([Capability::Terminal]);
    let text: String = (0..200).map(|i| format!(
        "[[grants]]\nmodule = 'dev.example.p{i}'\nowner = 'file:{}'\ncapabilities = ['terminal']\n",
        "01".repeat(32)
    )).collect();
    let open = || {
        let mut window = Access::new(path.clone());
        window.add(&plugin, needed.clone());
        window
    };
    let window = open();
    let other = Identity::new("dev.other".parse().unwrap(), owner).unwrap();
    let unknown = chain.pass_to(&other);
    fs::write(&path, "[")?;
    let check_unknown = || black_box(&window).check(black_box(&unknown), black_box(&needed));
    assert!(matches!(check_unknown(), Err(AccessError::Unknown(id)) if id == other));
    bench::measure("access.check.unknown", 100_000, check_unknown)?;

    fs::write(&path, text)?;
    let check = |window: &Access| black_box(window).check(black_box(&chain), black_box(&needed));
    check(&window).unwrap();
    bench::measure("access.check.plugin", 1_000, || check(&window).unwrap())?;

    let windows: Vec<_> = (0..20).map(|_| open()).collect();
    for window in &windows {
        check(window).unwrap();
    }
    access.add(&other, needed.clone());
    access.grant(&other, &needed).unwrap();
    let mut readers = windows.iter();
    bench::measure("access.check.changed", 20, || {
        check(readers.next().unwrap()).unwrap()
    })?;

    let both = BTreeSet::from([Capability::Storage, Capability::Terminal]);
    let mut writers = Vec::new();
    for i in 0..20 {
        let id = Identity::new(format!("dev.writer{i}").parse().unwrap(), owner).unwrap();
        access.add(&id, both.clone());
        writers.push(id);
    }
    let mut modules = writers.iter();
    bench::measure("access.grant", 20, || {
        access
            .grant(black_box(modules.next().unwrap()), &both)
            .unwrap();
    })?;
    let last = Chain::begin(writers.last().unwrap());
    access.check(&last, &both).unwrap();
    let mut modules = writers.iter();
    bench::measure("access.withdraw", 20, || {
        access
            .withdraw(black_box(modules.next().unwrap()), &Capability::Terminal)
            .unwrap();
    })?;
    assert!(matches!(
        access.check(&last, &needed),
        Err(AccessError::Missing(..))
    ));
    let storage = BTreeSet::from([Capability::Storage]);
    access.check(&last, &storage).unwrap();
    let mut modules = writers.iter();
    bench::measure("access.remove_grants", 20, || {
        access
            .remove_grants(black_box(modules.next().unwrap().id()))
            .unwrap();
    })?;
    assert!(matches!(
        access.check(&last, &storage),
        Err(AccessError::Missing(..))
    ));
    Ok(())
}
