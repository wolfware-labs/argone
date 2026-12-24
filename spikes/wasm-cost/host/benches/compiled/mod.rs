//! Share the formatter input and compiled file paths between the startup benchmarks.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use wasmtime::{Result, ensure};

pub const SOURCE: &str = include_str!("../../../guest/src/lib.rs");

pub fn paths() -> Result<[PathBuf; 8]> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let paths = std::array::from_fn(|i| dir.join(format!("module-{}.cwasm", i + 1)));
    for path in &paths {
        match fs::symlink_metadata(path) {
            Ok(metadata) => ensure!(metadata.is_file(), "expected a regular file at {path:?}"),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(paths)
}
