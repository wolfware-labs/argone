//! Measure parsing a module ID and pairing it with an owner.

use std::hint::black_box;
use std::io;

use argone_policy::module::{Identity, ModuleId, Owner};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let text = "dev.example.hello";
    let parse = || black_box(text).parse::<ModuleId>().expect("valid ID");
    let id = parse();
    assert_eq!(id.as_str(), text);

    let owner = Owner::Content([1; 32]);
    let identify = || Identity::new(black_box(&id).clone(), black_box(owner)).expect("plugin ID");
    let identity = identify();
    assert_eq!(identity.id(), &id);
    assert_eq!(identity.owner(), owner);

    bench::measure("module.id.parse", 100_000, parse)?;
    bench::measure("module.identity.new", 100_000, identify)
}
