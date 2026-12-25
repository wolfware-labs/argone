//! Write the start and end of a benchmark event.

use std::io::{self, Error, ErrorKind, Write};
use std::time::Duration;

#[allow(
    clippy::duplicate_mod,
    reason = "a target can include several benchmark writers"
)]
mod name;

/// Write one event with a positive ID and two nanosecond timestamps from the same clock.
pub(crate) fn write_record(
    mut output: impl Write,
    name: &str,
    id: u64,
    start: Duration,
    end: Duration,
) -> io::Result<()> {
    name::check(name)?;
    let start = start.as_nanos();
    let end = end.as_nanos();
    if id == 0 || end < start || end > u128::from(u64::MAX) {
        return Err(Error::new(ErrorKind::InvalidInput, "invalid latency event"));
    }
    writeln!(output, "v1\tlatency\t{name}\t{id}\t{start}\t{end}")?;
    output.flush()
}
