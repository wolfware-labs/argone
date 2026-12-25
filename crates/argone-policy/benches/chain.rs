//! Measure starting a request and passing it to a new or returning module.

use std::hint::black_box;
use std::io;

use argone_policy::chain::Chain;
use argone_policy::module::{Identity, Owner};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn argone(id: &str) -> Identity {
    Identity::new(id.parse().expect("valid ID"), Owner::Argone).expect("Argone module")
}

fn main() -> io::Result<()> {
    let terminal = argone("terminal");
    let git = argone("git");
    let history = argone("history");
    let begin = || Chain::begin(black_box(&terminal));
    let sender = begin();
    assert_eq!(sender.modules(), [argone("terminal")]);

    let pass = || black_box(&sender).pass_to(black_box(&git));
    let pair = pass();
    assert_eq!(pair.modules(), [argone("terminal"), argone("git")]);
    let present = || black_box(&pair).pass_to(black_box(&terminal));
    assert_eq!(present(), pair);

    let mut long = pair.clone();
    for index in 2..16 {
        long = long.pass_to(&argone(&format!("module{index}")));
    }
    let pass_long = || black_box(&long).pass_to(black_box(&history));
    let result = pass_long();
    assert_eq!(result.modules().len(), 17);
    assert_eq!(&result.modules()[..16], long.modules());
    assert_eq!(result.modules()[16], history);

    bench::measure("chain.begin", 100_000, begin)?;
    bench::measure("chain.pass.2", 100_000, pass)?;
    bench::measure("chain.pass.2.present", 100_000, present)?;
    bench::measure("chain.pass.17", 100_000, pass_long)
}
