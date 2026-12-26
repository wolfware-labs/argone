//! Check folder access lists on macOS and Windows.

#![cfg(any(windows, target_os = "macos"))]

#[cfg(windows)]
use std::fs;
use std::io;
use std::process::Command;

use argone_os::{Exposure, create_private, exposure};

mod support;
use support::fresh_folder;

#[test]
fn creates_a_folder_that_inherits_nothing() -> io::Result<()> {
    let parent = fresh_folder("inheritable_grant")?;
    let folder = parent.join("inner");
    #[cfg(windows)]
    let grant = Command::new("icacls")
        .arg(&parent)
        .args(["/grant", "*S-1-1-0:(OI)(CI)(RX)"])
        .status()?;
    #[cfg(target_os = "macos")]
    let grant = Command::new("chmod")
        .args(["+a", "everyone allow list,file_inherit,directory_inherit"])
        .arg(&parent)
        .status()?;
    assert!(grant.success());

    create_private(&folder)?;
    assert_eq!(exposure(&folder)?, None);
    #[cfg(windows)]
    {
        let saved = parent.join("acl.txt");
        let status = Command::new("icacls")
            .arg(&folder)
            .arg("/save")
            .arg(&saved)
            .status()?;
        assert!(status.success());
        let bytes = fs::read(saved)?;
        let (pairs, rest) = bytes.as_chunks::<2>();
        assert!(rest.is_empty());
        let words: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
        let acl = String::from_utf16(&words).unwrap();
        assert!(acl.contains("D:P"), "{acl}");
        assert!(!acl.contains(";;;WD)"), "{acl}");
    }
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("ls").arg("-lde").arg(&folder).output()?;
        assert!(output.status.success());
        let acl = String::from_utf8_lossy(&output.stdout);
        assert!(!acl.contains(" allow "), "{acl}");
    }
    Ok(())
}

#[test]
fn refuses_a_folder_an_access_list_opens() -> io::Result<()> {
    let folder = fresh_folder("open_access_list")?.join("inner");
    create_private(&folder)?;
    assert_eq!(exposure(&folder)?, None);

    #[cfg(windows)]
    {
        let grant = Command::new("icacls")
            .arg(&folder)
            .args(["/grant", "*S-1-1-0:(RX)"])
            .status()?;
        assert!(grant.success());
    }
    #[cfg(target_os = "macos")]
    for (position, entry) in [
        ("0", "everyone deny chown"),
        ("1", "everyone deny writeextattr"),
        ("2", "everyone allow list"),
    ] {
        let status = Command::new("chmod")
            .args(["+a#", position, entry])
            .arg(&folder)
            .status()?;
        assert!(status.success(), "chmod failed for {entry}");
    }
    assert_eq!(exposure(&folder)?, Some(Exposure::Access));
    Ok(())
}

#[test]
fn accepts_an_access_list_that_only_denies() -> io::Result<()> {
    let folder = fresh_folder("deny_access_list")?.join("inner");
    create_private(&folder)?;
    #[cfg(windows)]
    let deny = Command::new("icacls")
        .arg(&folder)
        .args(["/deny", "*S-1-5-32-546:(RX)"])
        .status()?;
    #[cfg(target_os = "macos")]
    let deny = Command::new("chmod")
        .args(["+a", "everyone deny chown"])
        .arg(&folder)
        .status()?;
    assert!(deny.success());
    assert_eq!(exposure(&folder)?, None);
    Ok(())
}

#[cfg(windows)]
#[test]
fn accepts_a_folder_you_made_in_your_profile() -> io::Result<()> {
    let folder = std::env::temp_dir().join(format!("argone-profile-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let result = exposure(&folder);
    fs::remove_dir(folder)?;
    assert_eq!(result?, None);
    Ok(())
}
