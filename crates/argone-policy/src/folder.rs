//! Permissions for folders that hold shared stores.

use std::io::{self, Error, ErrorKind};
use std::path::Path;

use argone_os::{Exposure, exposure};

pub(crate) fn check(folder: &Path) -> io::Result<()> {
    let reason = match exposure(folder)? {
        None => return Ok(()),
        Some(Exposure::Owner) => {
            "you must own the folder; if you started Argone with sudo, start it without sudo, otherwise"
        }
        Some(Exposure::Access) => "only you may open this folder;",
    };
    Err(Error::new(
        ErrorKind::PermissionDenied,
        format!(
            "{}: {reason} move it away, let Argone create a new one and copy back only files you have checked",
            folder.display()
        ),
    ))
}
