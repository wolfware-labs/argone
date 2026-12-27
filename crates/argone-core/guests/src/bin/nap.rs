//! Check that a short sleep reaches its deadline.

use std::time::{Duration, Instant};

fn main() {
    let delay = Duration::from_millis(300);
    let start = Instant::now();
    std::thread::sleep(delay);
    assert!(start.elapsed() >= delay);
}
