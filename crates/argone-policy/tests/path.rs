//! Check the spelling of project paths and the names that work on every system.

use std::fs;
use std::path::Path;

use argone_policy::path::{MAX_BYTES, MAX_NAME_BYTES, PathError, ProjectPath};

mod support;

#[test]
fn keeps_the_exact_text() {
    assert_eq!(MAX_BYTES, 4096);
    for text in [
        "",
        "src/main.rs",
        "aux.c",
        "a:b",
        "C:/a",
        "D:x",
        "...",
        "a ",
        "café",
        "cafe\u{301}",
        "א\u{200f}",
        "a\u{2028}b",
        "%2e%2e",
        "a\u{2215}b",
        &"a".repeat(4096),
        &"é".repeat(2048),
    ] {
        let path = text.parse::<ProjectPath>().unwrap();
        assert_eq!(path.as_str(), text);
        assert_eq!(path.to_string(), text);
    }
    for (a, b) in [("Readme.md", "README.md"), ("café", "cafe\u{301}")] {
        assert_ne!(
            a.parse::<ProjectPath>().unwrap(),
            b.parse::<ProjectPath>().unwrap()
        );
    }
}

#[test]
fn refuses_every_other_form() {
    let cases: &[(PathError, &[&str])] = &[
        (
            PathError::EmptyPart,
            &["/a", "//server/share", "a/", "a//b", "/"],
        ),
        (
            PathError::DotPart,
            &[".", "..", "./a", "a/../..", "a/./b", "a/.."],
        ),
        (PathError::Backslash, &[r"C:\a", r"..\a", r"a\b", "a\\\n"]),
        (
            PathError::Control,
            &["\0", "a\nb", "\u{1f}", "\u{7f}", "\u{85}", "\u{9f}", "/\t"],
        ),
        (
            PathError::TooLong,
            &[
                &"a".repeat(4097),
                &format!("{}a", "é".repeat(2048)),
                &format!("\\{}", "a".repeat(4096)),
            ],
        ),
    ];
    for &(error, paths) in cases {
        for text in paths {
            assert_eq!(text.parse::<ProjectPath>(), Err(error), "{text:?}");
        }
    }
}

#[test]
fn explains_each_refusal() {
    for (error, message) in [
        (PathError::TooLong, "project path exceeds 4096 bytes"),
        (PathError::Backslash, "project path contains a backslash"),
        (
            PathError::Control,
            "project path contains a control character",
        ),
        (PathError::EmptyPart, "project path contains an empty part"),
        (PathError::DotPart, "project path contains a . or .. part"),
    ] {
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn finds_names_that_some_system_cannot_store() {
    assert_eq!(MAX_NAME_BYTES, 255);
    let check = |name: &str| {
        for text in [name, &format!("src/{name}/a")] {
            assert!(
                !text.parse::<ProjectPath>().unwrap().is_portable(),
                "{text:?}"
            );
        }
    };
    for name in [
        "<",
        ">",
        ":",
        "\"",
        "|",
        "?",
        "*",
        "a:b",
        "C:",
        "a.",
        "...",
        "a ",
        "CON",
        "con",
        "Prn",
        "aux.c",
        "nul.tar.gz",
        "NUL .txt",
        "CONIN$",
        "conout$.txt",
        &"a".repeat(256),
        &"é".repeat(128),
    ] {
        check(name);
    }
    for port in ["COM", "LPT"] {
        for digit in "0123456789¹²³".chars() {
            check(&format!("{port}{digit}"));
        }
    }
    check("src/com1.rs");
    check("LpT².txt");
    check("aux/file");
}

#[test]
fn every_system_stores_portable_names_as_written() {
    assert!("".parse::<ProjectPath>().unwrap().is_portable());
    let dir = support::directory(Path::new(env!("CARGO_TARGET_TMPDIR")), "portable-names");
    let mut names = [
        ".gitignore",
        " leading",
        "a..b",
        "..a",
        "~$draft",
        "console",
        "con-1",
        "conin",
        "com",
        "com10",
        "com⁴",
        "lpté",
        "xcom1",
        "auxiliary.rs",
        "x.aux",
        "日本語",
        "\u{1f980}",
        "a\u{378}",
        &"a".repeat(255),
        &"€".repeat(85),
    ];
    assert!("src/main.rs".parse::<ProjectPath>().unwrap().is_portable());
    let joined = names.join("/");
    assert!(joined.parse::<ProjectPath>().unwrap().is_portable());
    for name in names {
        let path = name.parse::<ProjectPath>().unwrap();
        assert!(path.is_portable(), "{name:?}");
        fs::write(dir.join(path.as_str()), []).unwrap_or_else(|error| panic!("{name:?}: {error}"));
    }
    let mut stored: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    stored.sort_unstable();
    assert_eq!(stored, names);
}
