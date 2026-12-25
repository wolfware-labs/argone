//! Check folder permissions and create private folders.

use std::fs;
use std::io::{self, ErrorKind};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;

#[cfg(target_os = "macos")]
#[expect(unsafe_code, reason = "macOS access list calls")]
mod macos;
#[cfg(windows)]
#[expect(unsafe_code, reason = "Windows security descriptor and token calls")]
mod windows;

/// Why a folder is not private.
#[derive(Debug, PartialEq, Eq)]
pub enum Exposure {
    /// The owner is missing or untrusted.
    Owner,
    /// The permissions do not rule out access by other users.
    Access,
}

/// Check the folder itself, following links. A private folder returns `None`.
///
/// # Errors
/// Returns the system error if the folder or its permissions cannot be read.
pub fn exposure(folder: &Path) -> io::Result<Option<Exposure>> {
    #[cfg(windows)]
    {
        Ok(judge(&windows::access(folder)?))
    }
    #[cfg(unix)]
    {
        let metadata = fs::metadata(folder)?;
        if metadata.uid() != nix::unistd::geteuid().as_raw() {
            return Ok(Some(Exposure::Owner));
        }
        if metadata.mode() & 0o077 != 0 {
            return Ok(Some(Exposure::Access));
        }
        #[cfg(target_os = "macos")]
        if !macos::denies_only(folder)? {
            return Ok(Some(Exposure::Access));
        }
        Ok(None)
    }
}

/// Create each missing folder with private permissions. Existing folders
/// keep their permissions. Check the result with [`exposure`] before use.
///
/// # Errors
/// Returns the first error finding, creating or protecting a folder.
pub fn create_private(folder: &Path) -> io::Result<()> {
    let mut missing = Vec::new();
    for path in folder.ancestors() {
        if path.as_os_str().is_empty() {
            break;
        }
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_dir() => break,
            Ok(_) => return Err(ErrorKind::NotADirectory.into()),
            Err(error) if error.kind() == ErrorKind::NotFound => missing.push(path),
            Err(error) => return Err(error),
        }
    }
    for path in missing.into_iter().rev() {
        #[cfg(windows)]
        let created = windows::create(path);
        #[cfg(unix)]
        let created = fs::DirBuilder::new().mode(0o700).create(path);
        match created {
            Ok(()) => {
                #[cfg(target_os = "macos")]
                macos::clear(path)?;
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists && path.is_dir() => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
struct Access {
    user: String,
    owner: Option<String>,
    entries: Option<Vec<Entry>>,
}

#[cfg(any(windows, test))]
enum Entry {
    Allow(String),
    Deny,
    Other,
}

#[cfg(any(windows, test))]
fn judge(access: &Access) -> Option<Exposure> {
    let trusted = |sid: &str| sid == access.user || matches!(sid, "S-1-5-18" | "S-1-5-32-544");
    if !access.owner.as_deref().is_some_and(trusted) {
        return Some(Exposure::Owner);
    }
    let Some(entries) = &access.entries else {
        return Some(Exposure::Access);
    };
    let private = entries.iter().all(|entry| match entry {
        Entry::Allow(sid) => trusted(sid) || matches!(sid.as_str(), "S-1-3-0" | "S-1-3-4"),
        Entry::Deny => true,
        Entry::Other => false,
    });
    (!private).then_some(Exposure::Access)
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = "S-1-5-21-1-2-3-1001";
    const OTHER: &str = "S-1-5-21-1-2-3-1002";

    fn access(owner: &str, entries: Vec<Entry>) -> Access {
        Access {
            user: USER.into(),
            owner: Some(owner.into()),
            entries: Some(entries),
        }
    }

    #[test]
    fn accepts_trusted_owners_and_grants() {
        for owner in [USER, "S-1-5-18", "S-1-5-32-544"] {
            let entries = vec![
                Entry::Allow(owner.into()),
                Entry::Allow("S-1-3-0".into()),
                Entry::Allow("S-1-3-4".into()),
                Entry::Deny,
            ];
            assert_eq!(judge(&access(owner, entries)), None, "{owner}");
        }
    }

    #[test]
    fn an_empty_list_denies_everyone_but_a_missing_one_grants_access() {
        let mut folder = access(USER, vec![]);
        assert_eq!(judge(&folder), None);
        folder.entries = None;
        assert_eq!(judge(&folder), Some(Exposure::Access));
    }

    #[test]
    fn refuses_untrusted_grants_and_unknown_entries() {
        for entry in [
            Entry::Allow("S-1-1-0".into()),
            Entry::Allow("S-1-5-11".into()),
            Entry::Allow("S-1-5-32-545".into()),
            Entry::Allow(OTHER.into()),
            Entry::Other,
        ] {
            let folder = access(USER, vec![Entry::Deny, entry]);
            assert_eq!(judge(&folder), Some(Exposure::Access));
        }
    }

    #[test]
    fn refuses_another_owner_or_no_owner() {
        for owner in [OTHER, "S-1-3-0", "S-1-3-4"] {
            let folder = access(owner, vec![]);
            assert_eq!(judge(&folder), Some(Exposure::Owner), "{owner}");
        }
        let mut folder = access(USER, vec![]);
        folder.owner = None;
        assert_eq!(judge(&folder), Some(Exposure::Owner));
    }

    #[cfg(unix)]
    #[test]
    fn creates_only_missing_folders_and_leaves_existing_ones_alone() -> std::io::Result<()> {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        let parent = std::env::temp_dir().join(format!("argone-folders-{}", std::process::id()));
        fs::create_dir(&parent)?;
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
}
