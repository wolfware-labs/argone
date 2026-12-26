//! Fresh folders for file system tests.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn fresh_folder(test: &str) -> io::Result<PathBuf> {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    if root.try_exists()? {
        fs::remove_dir_all(&root)?;
    }
    fs::create_dir_all(&root)?;
    Ok(root)
}
