use std::hint::black_box;
use std::io::{self, Error, ErrorKind, Write};
use std::time::{Duration, Instant};

#[allow(
    clippy::duplicate_mod,
    reason = "a target can include the timer and the memory probe"
)]
mod name;

pub(crate) fn measure<T>(
    name: &str,
    iterations: u64,
    operation: impl FnMut() -> T,
) -> io::Result<()> {
    measure_to(io::stdout(), name, iterations, operation).map(drop)
}

pub(crate) fn measure_to<T>(
    mut output: impl Write,
    name: &str,
    iterations: u64,
    mut operation: impl FnMut() -> T,
) -> io::Result<Duration> {
    name::check(name)?;
    if iterations == 0 {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "no iterations requested",
        ));
    }

    let start = Instant::now();
    for _ in 0..iterations {
        black_box(operation());
    }
    let elapsed = Instant::now()
        .checked_duration_since(start)
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| Error::other("benchmark clock did not advance"))?;

    writeln!(
        output,
        "v1\ttiming\t{name}\t{iterations}\t{}",
        elapsed.as_nanos()
    )?;
    output.flush()?;
    Ok(elapsed)
}
