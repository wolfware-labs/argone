//! Check clock steps against the platform and real readings.

use std::io;
use std::time::{Duration, Instant};

use argone_os::{monotonic_resolution, system_resolution};

#[test]
fn the_system_clock_reports_the_step_of_its_platform() -> io::Result<()> {
    let step = system_resolution()?;
    #[cfg(windows)]
    assert_eq!(step, Duration::from_nanos(100));
    #[cfg(target_os = "macos")]
    assert_eq!(step, Duration::from_nanos(1_000));
    #[cfg(target_os = "linux")]
    assert_eq!(step, Duration::from_nanos(1));
    Ok(())
}

#[test]
fn the_monotonic_clock_never_moves_by_less_than_its_step() -> io::Result<()> {
    let step = monotonic_resolution()?;
    let nanosecond = Duration::from_nanos(1);
    #[cfg(target_os = "linux")]
    assert_eq!(step, nanosecond);
    #[cfg(any(windows, all(target_os = "macos", target_arch = "aarch64")))]
    assert!(step > nanosecond, "{step:?}");

    let smallest = (0..100_000)
        .map(|_| Instant::now().elapsed())
        .filter(|elapsed| !elapsed.is_zero())
        .min()
        .expect("the monotonic clock did not advance");
    // The step rounds up to whole nanoseconds and readings round down.
    assert!(smallest + nanosecond >= step, "{smallest:?} < {step:?}");
    Ok(())
}
