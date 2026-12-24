//! Create fresh test directories even after an interrupted run.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process;

pub fn directory(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(format!("{name}-{}", process::id()));
    if let Err(error) = fs::remove_dir_all(&dir) {
        assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    }
    fs::create_dir(&dir).unwrap();
    dir
}
