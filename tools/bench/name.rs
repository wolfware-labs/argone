//! Benchmark names shared by timing and memory records.

use std::io::{self, Error, ErrorKind};

/// Accept 1 to 64 ASCII letters, digits, dots, underscores or hyphens.
pub(super) fn check(name: &str) -> io::Result<()> {
    if !(1..=64).contains(&name.len())
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "invalid benchmark name",
        ));
    }
    Ok(())
}
