//! Check the benchmark records, timing loop and memory samples.

use std::io::ErrorKind;
use std::thread::sleep;
use std::time::Duration;

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../../../tools/bench/memory.rs"]
mod memory;

use memory::{Memory, parse_rollup, snapshot};

#[test]
fn writes_elapsed_time() {
    let mut output = Vec::new();
    let elapsed = bench::measure_to(&mut output, "sleep", 2, || {
        sleep(Duration::from_millis(5));
    })
    .unwrap();
    assert!(elapsed >= Duration::from_millis(10), "{elapsed:?}");
    let expected = format!("v1\ttiming\tsleep\t2\t{}\n", elapsed.as_nanos());
    assert_eq!(String::from_utf8(output).unwrap(), expected);
}

#[test]
fn writes_memory_record() {
    let sample = Memory {
        rss: 5,
        pss: 4,
        anon: 3,
        file: 2,
        shmem: 1,
    };
    let mut output = Vec::new();
    sample.write_record(&mut output, "sample").unwrap();
    assert_eq!(output, b"v1\tmemory\tsample\t5\t4\t3\t2\t1\n");

    output.clear();
    let err = sample.write_record(&mut output, "a\tb").unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
    assert!(output.is_empty());
}

#[test]
fn counts_operations() {
    let mut calls = 0;
    bench::measure(&"Ab.7-_cd".repeat(8), 1_000, || {
        calls += 1;
        calls.to_string()
    })
    .unwrap();
    assert_eq!(calls, 1_000);
}

#[test]
fn rejects_bad_samples() {
    for name in ["", "a b", "a\tb", "a\nb", "é", "a/b", &"a".repeat(65)] {
        let err = bench::measure(name, 1, || panic!("invalid workload ran")).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidInput, "{name:?}");
    }
    let err = bench::measure("empty", 0, || ()).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidInput);
}

const ROLLUP: &str = "\
1000-2000 ---p 00000000 00:00 0 [rollup]
Pss_File:    1 kB
SwapPss:    32 kB
Pss_Dirty:   7 kB
Rss:\t15 kB
Pss_Anon:  7 kB
Pss_Shmem: 0 kB
Pss: 9 kB
";

fn padded(bytes: usize) -> String {
    " ".repeat(bytes - ROLLUP.len()) + ROLLUP
}

#[test]
fn accepts_rollup_limits() {
    parse_rollup(padded(65_536).as_bytes()).unwrap();

    let equal = ROLLUP.replace("Pss: 9 kB", "Pss: 15 kB");
    let sample = parse_rollup(equal.as_bytes()).unwrap();
    assert_eq!(sample.pss, sample.rss);
}

#[test]
fn reads_memory_totals() {
    let sample = parse_rollup(ROLLUP.as_bytes()).unwrap();
    assert_eq!(
        sample,
        Memory {
            rss: 15_360,
            pss: 9_216,
            anon: 7_168,
            file: 1_024,
            shmem: 0,
        }
    );
}

#[test]
fn rejects_invalid_rollups() {
    for replacement in [
        "",
        "Pss: 9 kB\nPss: 9 kB",
        "Pss: 0 kB",
        "Pss: 16 kB",
        "Pss: +9 kB",
        "Pss: -9 kB",
        "Pss: 9 KiB",
        "Pss: 9 kB extra",
        "Pss: 18014398509481984 kB",
        "Pss: 18446744073709551616 kB",
        "Pss: 9 k",
    ] {
        let text = ROLLUP.replace("Pss: 9 kB", replacement);
        let err = parse_rollup(text.as_bytes()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::InvalidData, "{replacement:?}");
    }
    let too_long = padded(65_537);
    let invalid = [ROLLUP.as_bytes(), b"\xff\n"].concat();
    let missing = ROLLUP.replace("Pss_Shmem: 0 kB", "");
    for bytes in [too_long.as_bytes(), &invalid, missing.as_bytes()] {
        assert_eq!(
            parse_rollup(bytes).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
}

#[test]
fn samples_this_process() {
    let result = snapshot();
    if cfg!(target_os = "linux") {
        let sample = result.unwrap();
        assert!(sample.pss > 0 && sample.pss <= sample.rss);
    } else {
        assert_eq!(result.unwrap_err().kind(), ErrorKind::Unsupported);
    }
}
