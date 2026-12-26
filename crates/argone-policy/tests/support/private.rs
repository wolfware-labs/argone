//! Set up a private store folder for tests and benchmarks.

use std::io;
use std::path::Path;

#[cfg(unix)]
pub fn make_private(folder: &Path) -> io::Result<()> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fs::set_permissions(folder, fs::Permissions::from_mode(0o700))
}

#[cfg(windows)]
pub fn make_private(folder: &Path) -> io::Result<()> {
    use std::env;
    use std::process::Command;

    let domain = env::var("USERDOMAIN").expect("Windows user domain");
    let name = env::var("USERNAME").expect("Windows user name");
    let status = Command::new("icacls")
        .arg(folder)
        .args([
            "/inheritance:r",
            "/grant:r",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
        ])
        .arg(format!(r"{domain}\{name}:(OI)(CI)F"))
        .status()?;
    assert!(status.success(), "icacls failed for {}", folder.display());
    Ok(())
}
