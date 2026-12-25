//! Check the settings path in a separate process for each environment.

use std::env;
use std::io;
use std::path::PathBuf;
use std::process::Command;

use argone_policy::folder;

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
