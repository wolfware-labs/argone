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

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = if cfg!(windows) { "C:/" } else { "/" };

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

    #[cfg(windows)]
    #[test]
    fn uses_a_settings_folder_in_your_profile() {
        let folder = settings().unwrap();
        assert!(folder.starts_with(std::env::home_dir().unwrap()));
        assert!(folder.ends_with("argone"));
    }
}
