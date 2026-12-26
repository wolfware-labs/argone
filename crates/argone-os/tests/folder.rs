//! Check private folder creation on the file system.

#![cfg(unix)]

use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;

use argone_os::{Exposure, create_private, exposure};

fn fresh_folder(test: &str) -> io::Result<PathBuf> {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
    if root.try_exists()? {
        fs::remove_dir_all(&root)?;
    }
    fs::create_dir_all(&root)?;
    Ok(root)
}

#[test]
fn creates_only_missing_folders_and_leaves_existing_ones_alone() -> io::Result<()> {
    let parent = fresh_folder("creates_only_missing_folders_and_leaves_existing_ones_alone")?;
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o750))?;
    let outer = parent.join("outer");
    let inner = outer.join("inner");
    create_private(&inner)?;
    create_private(&inner)?;
    for folder in [&outer, &inner] {
        assert_eq!(fs::metadata(folder)?.permissions().mode() & 0o777, 0o700);
        assert_eq!(exposure(folder)?, None);
    }
    assert_eq!(fs::metadata(&parent)?.permissions().mode() & 0o777, 0o750);
    assert_eq!(exposure(&parent)?, Some(Exposure::Access));
    let file = inner.join("file");
    fs::write(&file, "")?;
    assert!(create_private(&file).is_err());
    assert!(create_private(&file.join("child")).is_err());
    fs::remove_dir_all(parent)
}

#[test]
fn accepts_a_folder_that_appears_during_creation() -> io::Result<()> {
    let root = fresh_folder("accepts_a_folder_that_appears_during_creation")?;
    create_private(&root.join("missing/../inner"))?;
    let inner = root.join("inner");
    assert_eq!(fs::metadata(&inner)?.permissions().mode() & 0o777, 0o700);
    assert_eq!(exposure(&inner)?, None);
    Ok(())
}

#[test]
fn rejects_a_link_to_a_missing_folder() -> io::Result<()> {
    let root = fresh_folder("rejects_a_link_to_a_missing_folder")?;
    let link = root.join("link");
    symlink(root.join("missing"), &link)?;
    assert_eq!(
        create_private(&link).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    Ok(())
}

#[test]
fn reports_a_symlink_loop() -> io::Result<()> {
    let root = fresh_folder("reports_a_symlink_loop")?;
    let link = root.join("link");
    symlink("link", &link)?;
    let error = create_private(&link).unwrap_err();
    assert_eq!(error.raw_os_error(), Some(nix::libc::ELOOP), "{error}");
    Ok(())
}

/// Create a disk image, run `work` on its mounted folder and detach it.
#[cfg(target_os = "macos")]
fn on_disk_image<T>(
    test: &str,
    file_system: &str,
    attach_options: &[&str],
    work: impl FnOnce(&Path) -> T,
) -> io::Result<T> {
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

    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(test);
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
            "create",
            "-size",
            "10m",
            "-fs",
            file_system,
            "-volname",
            "argone",
            "-ov",
        ],
        &[&image],
    );
    let mut attach = vec!["attach"];
    attach.extend_from_slice(attach_options);
    attach.extend_from_slice(&["-nobrowse", "-mountpoint"]);
    hdiutil(&attach, &[&mount, &image]);
    let result = work(&mount);
    hdiutil(&["detach", "-force"], &[&mount]);
    Ok(result)
}

#[cfg(target_os = "macos")]
#[test]
fn creates_a_folder_on_a_volume_without_access_lists() -> io::Result<()> {
    let (created, checked) = on_disk_image(
        "creates_a_folder_on_a_volume_without_access_lists",
        "ExFAT",
        &[],
        |mount| {
            let folder = mount.join("outer/inner");
            (create_private(&folder), exposure(&folder))
        },
    )?;

    created.expect("create_private on exFAT");
    checked.expect("exposure on exFAT");
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn refuses_a_folder_on_a_volume_that_ignores_owners() -> io::Result<()> {
    // HFS+ keeps modes and access lists, so only ownership differs.
    let (mounted, mounts, created, checked) = on_disk_image(
        "refuses_a_folder_on_a_volume_that_ignores_owners",
        "HFS+",
        &["-owners", "off"],
        |mount| {
            let mounted = fs::canonicalize(mount);
            let mounts = Command::new("mount").output();
            let folder = mount.join("outer");
            (mounted, mounts, create_private(&folder), exposure(&folder))
        },
    )?;

    let mounts = mounts?;
    let mounts = String::from_utf8_lossy(&mounts.stdout);
    let at = format!(" on {} (", mounted?.display());
    let line = mounts
        .lines()
        .find(|line| line.contains(&at))
        .unwrap_or_else(|| panic!("no{at}in the mount list:\n{mounts}"));
    assert!(line.contains("noowners"), "{line}");
    created.expect("create_private on a volume that ignores owners");
    assert_eq!(checked?, Some(Exposure::Volume));
    Ok(())
}
