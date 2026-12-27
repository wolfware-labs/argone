//! Sleep long enough for the host to stop the program.

use std::time::Duration;

fn main() {
    std::thread::sleep(Duration::from_secs(3600));
}
