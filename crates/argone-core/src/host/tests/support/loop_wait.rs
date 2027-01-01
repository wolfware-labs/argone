//! Stopping a looping module can be slow on a busy machine. Only a stuck test waits this long.

use std::time::Duration;

pub const LOOP_WAIT: Duration = Duration::from_secs(60);
