//! Folders for settings and grants, and permissions for shared stores.

use std::env;
use std::io::{self, Error, ErrorKind};
use std::path::{Path, PathBuf};

use argone_os::{Exposure, exposure};

#[cfg(windows)]
const SETTINGS: (Option<&str>, Option<&str>) = (Some("LOCALAPPDATA"), None);
#[cfg(target_os = "macos")]
const SETTINGS: (Option<&str>, Option<&str>) = (None, Some("Library/Application Support"));
#[cfg(all(unix, not(target_os = "macos")))]
const SETTINGS: (Option<&str>, Option<&str>) = (Some("XDG_CONFIG_HOME"), Some(".config"));

#[cfg(any(windows, target_os = "macos"))]
const ACCESS: (Option<&str>, Option<&str>) = SETTINGS;
#[cfg(all(unix, not(target_os = "macos")))]
const ACCESS: (Option<&str>, Option<&str>) = (Some("XDG_STATE_HOME"), Some(".local/state"));

/// Return the absolute settings folder without opening or creating it.
///
/// # Errors
/// Returns [`ErrorKind::NotFound`] if no absolute location is available.
pub fn settings() -> io::Result<PathBuf> {
    store_folder(SETTINGS, "settings")
}

/// Return the absolute folder for grants without opening or creating it.
/// This is the local state folder on Linux and the settings folder on
/// macOS and Windows.
///
/// # Errors
/// Returns [`ErrorKind::NotFound`] if no absolute location is available.
pub fn access() -> io::Result<PathBuf> {
    store_folder(ACCESS, "grants")
}

fn store_folder(
    (variable, fallback): (Option<&str>, Option<&str>),
    name: &str,
) -> io::Result<PathBuf> {
    let base = variable.and_then(env::var_os).map(PathBuf::from);
    let home = fallback.and_then(|_| env::home_dir());
    locate(base, home, fallback).ok_or_else(|| {
        Error::new(
            ErrorKind::NotFound,
            format!("cannot locate your {name} folder"),
        )
    })
}

fn locate(base: Option<PathBuf>, home: Option<PathBuf>, fallback: Option<&str>) -> Option<PathBuf> {
    let mut folder = match base {
        Some(path) if path.is_absolute() => path,
        _ => home.filter(|path| path.is_absolute())?.join(fallback?),
    };
    folder.push("argone");
    Some(folder)
}

/// Which files to keep if the folder is open to other users.
#[derive(Clone, Copy)]
pub enum Contents {
    /// Your files. Move the folder away and copy back only files you have checked.
    Yours,
    /// Files Argone can make again. Delete the folder.
    Rebuilt,
}

fn absolute(folder: &Path) -> io::Result<()> {
    if !folder.is_absolute() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            format!("{}: expected an absolute folder path", folder.display()),
        ));
    }
    Ok(())
}

/// Create missing folders with private permissions and check the result.
///
/// # Errors
/// Returns a creation error or any error from [`check`].
pub fn create(folder: &Path, contents: Contents) -> io::Result<()> {
    absolute(folder)?;
    argone_os::create_private(folder)?;
    check(folder, contents)
}

/// Check the current permissions of the folder itself, following links.
/// Choose trusted parents and link targets.
///
/// # Errors
/// Returns [`ErrorKind::InvalidInput`] for a relative path and
/// [`ErrorKind::PermissionDenied`] for an exposed folder. Propagates
/// errors reading the folder or its permissions.
pub fn check(folder: &Path, contents: Contents) -> io::Result<()> {
    absolute(folder)?;
    match exposure(folder)? {
        None => Ok(()),
        Some(reason) => Err(refusal(folder, reason, contents)),
    }
}

fn refusal(folder: &Path, reason: Exposure, contents: Contents) -> Error {
    let folder = folder.display();
    let recreate = match contents {
        Contents::Yours => {
            "move it away, let Argone create a new one and copy back only files you have checked"
        }
        Contents::Rebuilt => "delete it; Argone makes its files again",
    };
    let message = match reason {
        Exposure::Volume => {
            let advice = match contents {
                Contents::Yours => {
                    "move the folder away, turn ownership on for the disk or choose another one, \
                     let Argone create a new folder and copy back only files you have checked"
                }
                Contents::Rebuilt => {
                    "delete the folder first, then turn ownership on for the disk \
                     or keep the folder on another one"
                }
            };
            format!("{folder}: this disk ignores file ownership; {advice}")
        }
        Exposure::Owner => format!(
            "{folder}: you must own the folder; if you started Argone with sudo, start it without sudo, otherwise {recreate}"
        ),
        Exposure::Access => format!("{folder}: only you may open this folder; {recreate}"),
    };
    Error::new(ErrorKind::PermissionDenied, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = if cfg!(windows) { "C:/" } else { "/" };

    #[test]
    fn a_rebuilt_folder_is_deleted_not_copied_back() {
        let folder = Path::new(ROOT).join("code");
        let name = folder.display();
        for (contents, advice) in [
            (Contents::Rebuilt, "delete it; Argone makes its files again"),
            (
                Contents::Yours,
                "move it away, let Argone create a new one and copy back only files you have checked",
            ),
        ] {
            let error = refusal(&folder, Exposure::Owner, contents);
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            assert_eq!(
                error.to_string(),
                format!(
                    "{name}: you must own the folder; if you started Argone with sudo, start it without sudo, otherwise {advice}"
                )
            );
            let error = refusal(&folder, Exposure::Access, contents);
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            assert_eq!(
                error.to_string(),
                format!("{name}: only you may open this folder; {advice}")
            );
        }
    }

    #[test]
    fn explains_how_to_use_a_disk_that_ignores_ownership() {
        let folder = Path::new(ROOT).join("settings");
        for (contents, advice) in [
            (
                Contents::Yours,
                "move the folder away, turn ownership on for the disk or choose another one, \
                 let Argone create a new folder and copy back only files you have checked",
            ),
            (
                Contents::Rebuilt,
                "delete the folder first, then turn ownership on for the disk \
                 or keep the folder on another one",
            ),
        ] {
            let error = refusal(&folder, Exposure::Volume, contents);
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            assert_eq!(
                error.to_string(),
                format!(
                    "{}: this disk ignores file ownership; {advice}",
                    folder.display()
                )
            );
        }
    }

    #[test]
    fn an_absolute_variable_wins_even_without_a_home_folder() {
        let root = Path::new(ROOT);
        for home in [None, Some(root.join("home"))] {
            assert_eq!(
                locate(Some(root.join("config")), home, Some(".config")),
                Some(root.join("config/argone"))
            );
        }
    }

    #[test]
    fn an_unset_empty_or_relative_variable_uses_the_home_folder() {
        let root = Path::new(ROOT);
        for variable in [None, Some("".into()), Some("config".into())] {
            assert_eq!(
                locate(variable, Some(root.join("home")), Some(".config")),
                Some(root.join("home/.config/argone"))
            );
        }
    }

    #[test]
    fn never_uses_the_working_directory_as_a_fallback() {
        assert_eq!(locate(None, Some(ROOT.into()), None), None);
        assert_eq!(locate(None, None, Some(".config")), None);
        assert_eq!(locate(None, Some("home".into()), Some(".config")), None);
    }
}
