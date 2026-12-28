//! Measure the cost of checking the modules behind a request.

use std::collections::BTreeSet;
use std::hint::black_box;
use std::io;
use std::path::PathBuf;

use argone_policy::access::{Access, AccessError};
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use argone_policy::module::{Identity, Owner};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("access-bench/access.toml");
    let mut access = Access::new(path);
    let git = Identity::new("git".parse().unwrap(), Owner::Argone).unwrap();
    let files = Identity::new("files".parse().unwrap(), Owner::Argone).unwrap();
    let chain = Chain::begin(&git).pass_to(&files);
    let read = BTreeSet::from([Capability::ReadFiles]);
    let write = BTreeSet::from([Capability::WriteFiles]);
    access.add(&git, read.union(&write).cloned().collect());
    access.add(&files, read.clone());
    let check = |needed| black_box(&access).check(black_box(&chain), black_box(needed));
    check(&read).unwrap();
    assert!(
        matches!(check(&write), Err(AccessError::Undeclared(id, Capability::WriteFiles)) if id == files)
    );
    bench::measure("access.check.argone", 100_000, || check(&read))?;
    bench::measure("access.check.refused", 100_000, || check(&write))
}
