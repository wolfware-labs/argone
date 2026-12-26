//! The settings folder and permissions for shared stores.

use std::env;
use std::io::{self, Error, ErrorKind};
use std::path::{Path, PathBuf};

use argone_os::{Exposure, exposure};

#[cfg(windows)]
const LOCATION: (Option<&str>, Option<&str>) = (Some("LOCALAPPDATA"), None);
#[cfg(target_os = "macos")]
const LOCATION: (Option<&str>, Option<&str>) = (None, Some("Library/Application Support"));
#[cfg(all(unix, not(target_os = "macos")))]
const LOCATION: (Option<&str>, Option<&str>) = (Some("XDG_CONFIG_HOME"), Some(".config"));

/// Return the absolute path without opening or creating it.
/// This names the folder for your settings only. Trust, grants and the other
/// shared stores choose their place when they are added.
///
/// # Errors
/// Returns [`ErrorKind::NotFound`] if no absolute location is available.
pub fn settings() -> io::Result<PathBuf> {
    let (variable, fallback) = LOCATION;
    let base = variable.and_then(env::var_os).map(PathBuf::from);
    let home = fallback.and_then(|_| env::home_dir());
    settings_in(base, home, fallback)
        .ok_or_else(|| Error::new(ErrorKind::NotFound, "cannot locate your settings folder"))
}

fn settings_in(
    base: Option<PathBuf>,
    home: Option<PathBuf>,
    fallback: Option<&str>,
) -> Option<PathBuf> {
    let mut folder = match base {
        Some(path) if path.is_absolute() => path,
        _ => home.filter(|path| path.is_absolute())?.join(fallback?),
    };
    folder.push("argone");
    Some(folder)
}

pub(crate) fn check(folder: &Path) -> io::Result<()> {
    match exposure(folder)? {
        None => Ok(()),
        Some(reason) => Err(refusal(folder, reason)),
    }
}

fn refusal(folder: &Path, reason: Exposure) -> Error {
    let folder = folder.display();
    let recreate =
        "move it away, let Argone create a new one and copy back only files you have checked";
    let message = match reason {
        Exposure::Volume => format!(
            "{folder}: this disk ignores file ownership; turn ownership on for the disk or keep the folder on another one"
        ),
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
    fn explains_how_to_use_a_disk_that_ignores_ownership() {
        let folder = Path::new(ROOT).join("settings");
        let error = refusal(&folder, Exposure::Volume);
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert_eq!(
            error.to_string(),
            format!(
                "{}: this disk ignores file ownership; turn ownership on for the disk or keep the folder on another one",
                folder.display()
            )
        );
    }

    #[test]
    fn an_absolute_variable_wins_even_without_a_home_folder() {
        let root = Path::new(ROOT);
        for home in [None, Some(root.join("home"))] {
            assert_eq!(
                settings_in(Some(root.join("config")), home, Some(".config")),
                Some(root.join("config/argone"))
            );
        }
    }

    #[test]
    fn an_unset_empty_or_relative_variable_uses_the_home_folder() {
        let root = Path::new(ROOT);
        for variable in [None, Some("".into()), Some("config".into())] {
            assert_eq!(
                settings_in(variable, Some(root.join("home")), Some(".config")),
                Some(root.join("home/.config/argone"))
            );
        }
    }

    #[test]
    fn never_uses_the_working_directory_as_a_fallback() {
        assert_eq!(settings_in(None, Some(ROOT.into()), None), None);
        assert_eq!(settings_in(None, None, Some(".config")), None);
        assert_eq!(
            settings_in(None, Some("home".into()), Some(".config")),
            None
        );
    }
}
