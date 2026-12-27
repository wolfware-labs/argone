//! Exercise Rust's standard library in a module.

use std::collections::HashMap;
use std::io::{self, Read};
use std::time::{Instant, SystemTime};

fn main() {
    let started = Instant::now();
    let values = HashMap::from([("answer", 42)]);
    let message = format!("answer = {}", values["answer"]);
    println!("{message}");
    eprintln!("elapsed = {:?}", started.elapsed());
    assert!(SystemTime::now() > SystemTime::UNIX_EPOCH);
    assert!(std::env::vars().next().is_none());
    assert!(std::env::args().next().is_none());
    assert_eq!(io::stdin().read(&mut [0]).unwrap(), 0);
}
