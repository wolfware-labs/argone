use std::hint::black_box;
use std::io::{self, Write};

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../../../tools/bench/memory.rs"]
mod memory;

use memory::{Memory, parse_rollup, snapshot};

const FIXTURE: &[u8] = b"\
Rss: 12 kB
Pss: 9 kB
Pss_Anon: 7 kB
Pss_File: 2 kB
Pss_Shmem: 0 kB
";

fn main() -> io::Result<()> {
    let sample = snapshot()?;
    assert_eq!(
        parse_rollup(FIXTURE)?,
        Memory {
            rss: 12_288,
            pss: 9_216,
            anon: 7_168,
            file: 2_048,
            shmem: 0,
        }
    );
    bench::measure("harness.parse_rollup", 10_000, || {
        parse_rollup(black_box(FIXTURE)).expect("validated rollup fixture")
    })?;

    let mut output = io::stdout().lock();
    writeln!(
        output,
        "v1\tmemory\tharness\t{}\t{}\t{}\t{}\t{}",
        sample.rss, sample.pss, sample.anon, sample.file, sample.shmem
    )?;
    output.flush()
}
