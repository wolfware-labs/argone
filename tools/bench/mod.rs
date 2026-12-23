use std::hint::black_box;
use std::io::{self, Error, ErrorKind, Write};
use std::time::Instant;

pub(crate) fn measure<T>(
    name: &str,
    iterations: u64,
    mut operation: impl FnMut() -> T,
) -> io::Result<()> {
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

    let mut output = io::stdout().lock();
    writeln!(
        output,
        "v1\ttiming\t{name}\t{iterations}\t{}",
        elapsed.as_nanos()
    )?;
    output.flush()
}
