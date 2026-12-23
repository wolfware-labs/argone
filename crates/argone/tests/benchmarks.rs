use std::io::ErrorKind;

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../../../tools/bench/memory.rs"]
mod memory;

use memory::{Memory, parse_rollup, snapshot};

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
    let too_long = format!("{}{}", " ".repeat(65_536), ROLLUP);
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
