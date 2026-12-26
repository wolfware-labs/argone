//! Run components against the host's system interfaces.

use super::support::{Files, Reports, WAIT, command, random_bytes, run_guest, wait};
use crate::host::{Host, Limits, engine};

fn open(files: &Files) -> (Host, Reports) {
    files.open(engine().unwrap(), Limits::default(), |_| Ok(()))
}

#[test]
fn an_ordinary_program_runs() {
    let mut files = Files::new();
    let id = files.add_guest("ordinary");
    let (host, reports) = open(&files);
    let answer = wait(run_guest(&host, &id));
    assert_eq!(answer, Ok(()), "{:?}", reports.recv_timeout(WAIT));
}

#[test]
fn random_bytes_are_limited() {
    for (requested, expected) in [(u64::MAX, 65_536), (0, 0), (127, 127)] {
        let mut files = Files::new();
        let component = random_bytes(requested);
        let insecure = component
            .replace("random/random", "random/insecure")
            .replace("get-random-bytes", "get-insecure-random-bytes");
        let first = files.add("random", &component);
        let second = files.add("insecure", &insecure);
        let (host, _) = open(&files);
        for id in [first, second] {
            assert_eq!(wait(command(&host, &id)), Ok(expected), "{id}, {requested}");
        }
    }
}
