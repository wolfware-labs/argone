//! Write the byte count and elapsed time of a benchmark round.

use std::io::{self, Error, ErrorKind, Write};
use std::time::Duration;

#[allow(
    clippy::duplicate_mod,
    reason = "a target can include several benchmark writers"
)]
mod name;

/// Write the positive byte count and elapsed nanoseconds of one round.
pub(crate) fn write_record(
    mut output: impl Write,
    name: &str,
    bytes: u64,
    elapsed: Duration,
) -> io::Result<()> {
    name::check(name)?;
    let ns = elapsed.as_nanos();
    if bytes == 0 || ns == 0 || ns > u128::from(u64::MAX) {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "invalid throughput sample",
        ));
    }
    writeln!(output, "v1\tthroughput\t{name}\t{bytes}\t{ns}")?;
    output.flush()
}
