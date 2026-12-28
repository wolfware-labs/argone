//! Read the steps of the standard clocks.

use std::io;
use std::time::Duration;

#[cfg(unix)]
use nix::time::ClockId;

/// The step of the clock behind [`SystemTime::now`](std::time::SystemTime::now).
///
/// # Errors
/// Returns the system error if the clock resolution cannot be read.
pub fn system_resolution() -> io::Result<Duration> {
    #[cfg(unix)]
    {
        Ok(ClockId::CLOCK_REALTIME.res()?.into())
    }
    #[cfg(windows)]
    {
        Ok(Duration::from_nanos(100))
    }
}

/// The step of the clock behind [`Instant::now`](std::time::Instant::now),
/// rounded up to a whole nanosecond.
///
/// # Errors
/// Returns the system error if the clock resolution cannot be read.
#[cfg_attr(
    windows,
    expect(unsafe_code, reason = "Windows performance counter frequency")
)]
pub fn monotonic_resolution() -> io::Result<Duration> {
    #[cfg(unix)]
    {
        // On macOS Instant uses the uptime clock, which stops during sleep.
        #[cfg(target_os = "macos")]
        let clock = ClockId::from_raw(nix::libc::CLOCK_UPTIME_RAW);
        #[cfg(not(target_os = "macos"))]
        let clock = ClockId::CLOCK_MONOTONIC;
        Ok(clock.res()?.into())
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Performance::QueryPerformanceFrequency;

        let mut frequency = 0;
        // SAFETY: The call writes one i64 to the live, writable frequency.
        if unsafe { QueryPerformanceFrequency(&mut frequency) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(period(frequency as u64))
    }
}

#[cfg(any(windows, test))]
fn period(frequency: u64) -> Duration {
    Duration::from_nanos(1_000_000_000_u64.div_ceil(frequency))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_nanosecond_rounds_up() {
        for (frequency, nanos) in [
            (10_000_000, 100),
            (3_125_000, 320),
            (3_000_000, 334),
            (1_000_000_000, 1),
            (3_000_000_000, 1),
        ] {
            assert_eq!(
                period(frequency),
                Duration::from_nanos(nanos),
                "{frequency}"
            );
        }
    }
}
