//! A stalled loop should fail the test before the mutation runner cuts it off.

use std::time::Duration;

pub const LOOP_WAIT: Duration = Duration::from_secs(10);
