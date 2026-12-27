//! Check private folders and the settings path in each environment.

use std::env;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;

use argone_policy::folder::{self, Contents};

mod support;

#[test]
fn create_makes_a_private_folder_and_refuses_others() -> io::Result<()> {
    let root = support::directory(Path::new(env!("CARGO_TARGET_TMPDIR")), "private-folder");
    let private = root.join("code");
    for contents in [Contents::Rebuilt, Contents::Yours] {
        folder::create(&private, contents)?;
        folder::check(&private, contents)?;
    }

    let relative = Path::new("relative-cache");
    for operation in [folder::check, folder::create] {
        let error = operation(relative, Contents::Rebuilt).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert!(error.to_string().contains("expected an absolute"));
    }
    assert!(!relative.try_exists()?);

    #[cfg(unix)]
    {
        use std::fs::{self, Permissions};
        use std::os::unix::fs::PermissionsExt;

        fs::set_permissions(&private, Permissions::from_mode(0o755))?;
        for operation in [folder::check, folder::create] {
            let error = operation(&private, Contents::Rebuilt).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
            assert!(error.to_string().contains("delete it"));
        }
    }
    Ok(())
}

#[test]
fn selects_the_settings_folder() -> io::Result<()> {
    const EXPECTED: &str = "ARGONE_TEST_EXPECTED_SETTINGS_FOLDER";
    if let Some(expected) = env::var_os(EXPECTED) {
        assert_eq!(folder::settings()?, PathBuf::from(expected));
        return Ok(());
    }

    let mut child = Command::new(env::current_exe()?);
    child.args(["--exact", "selects_the_settings_folder", "--nocapture"]);
    let check = |command: &mut Command, expected: &str| -> io::Result<()> {
        let output = command.env(EXPECTED, expected).output()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{command:?} returned {}\n{stdout}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr),
        );
        Ok(())
    };

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        child.env("HOME", "/home/you");
        check(child.env("XDG_CONFIG_HOME", "/config"), "/config/argone")?;
        check(
            child.env("XDG_CONFIG_HOME", "config"),
            "/home/you/.config/argone",
        )?;
        check(
            child.env_remove("XDG_CONFIG_HOME"),
            "/home/you/.config/argone",
        )?;
    }
    #[cfg(target_os = "macos")]
    check(
        child
            .env("HOME", "/Users/you")
            .env("XDG_CONFIG_HOME", "/config"),
        "/Users/you/Library/Application Support/argone",
    )?;
    #[cfg(windows)]
    check(
        child
            .env("LOCALAPPDATA", r"C:\local")
            .env("APPDATA", r"C:\roaming"),
        r"C:\local\argone",
    )?;
    Ok(())
}
