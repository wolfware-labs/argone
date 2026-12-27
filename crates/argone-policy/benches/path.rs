//! Measure parsing project paths and checking whether every name is portable.

use std::hint::black_box;
use std::io;

use argone_policy::path::{MAX_BYTES, PathError, ProjectPath};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let text = "crates/argone-policy/src/path.rs";
    let parse = || black_box(text).parse::<ProjectPath>().unwrap();
    let path = parse();
    assert_eq!(path.as_str(), text);

    let prefix = "a/".repeat(2047);
    let longest = format!("{prefix}ab");
    assert_eq!(longest.len(), MAX_BYTES);
    let parse_longest = || black_box(&longest).parse::<ProjectPath>().unwrap();
    let long = parse_longest();
    assert_eq!(long.as_str(), longest);

    let refused = format!("{prefix}..");
    assert_eq!(refused.len(), MAX_BYTES);
    let refuse = || black_box(&refused).parse::<ProjectPath>().unwrap_err();
    assert_eq!(refuse(), PathError::DotPart);

    let device = "crates/argone-policy/src/com1.rs"
        .parse::<ProjectPath>()
        .unwrap();
    let portable = || black_box(&path).is_portable();
    let portable_longest = || black_box(&long).is_portable();
    let portable_device = || black_box(&device).is_portable();
    assert!(portable());
    assert!(portable_longest());
    assert!(!portable_device());

    bench::measure("path.parse", 100_000, parse)?;
    bench::measure("path.parse.longest", 100, parse_longest)?;
    bench::measure("path.parse.refused", 100, refuse)?;
    bench::measure("path.portable", 100_000, portable)?;
    bench::measure("path.portable.longest", 100, portable_longest)?;
    bench::measure("path.portable.device", 100_000, portable_device)
}
