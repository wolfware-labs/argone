//! Check private folder creation on a mounted volume.

#![cfg(target_os = "macos")]

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use argone_os::{create_private, exposure};

#[test]
fn creates_a_folder_on_a_volume_without_access_lists() -> io::Result<()> {
    fn hdiutil(args: &[&str], paths: &[&Path]) {
        let mut command = Command::new("hdiutil");
        command.args(args).args(paths);
        let output = command
            .output()
            .unwrap_or_else(|error| panic!("could not run {command:?}: {error}"));
        assert!(
            output.status.success(),
            "{command:?} failed with {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("creates_a_folder_on_a_volume_without_access_lists");
    let mount = root.join("mount");
    let image = root.join("argone.dmg");
    if mount.try_exists()? {
        fs::remove_dir(&mount)?;
    }
    if image.try_exists()? {
        fs::remove_file(&image)?;
    }
    fs::create_dir_all(&mount)?;

    hdiutil(
        &[
            "create", "-size", "10m", "-fs", "ExFAT", "-volname", "argone", "-ov",
        ],
        &[&image],
    );
    hdiutil(&["attach", "-nobrowse", "-mountpoint"], &[&mount, &image]);
    let folder = mount.join("outer/inner");
    let created = create_private(&folder);
    let checked = exposure(&folder);
    hdiutil(&["detach", "-force"], &[&mount]);

    created.expect("create_private on exFAT");
    checked.expect("exposure on exFAT");
    Ok(())
}
