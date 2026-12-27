//! Project paths shared by modules and host services. See `docs/paths.md`.

use std::fmt;
use std::str::FromStr;

/// Maximum size of a whole path, in bytes.
pub const MAX_BYTES: usize = 4096;
/// Maximum size of one name in a portable path, in bytes.
pub const MAX_NAME_BYTES: usize = 255;

/// A path relative to the project root, with names separated by a slash.
/// The empty path names the root.
///
/// Parsing checks only the spelling. A path can name nothing, or a link
/// that leaves the project. It is unsafe to join a parsed path directly
/// to a folder. On Windows a nonportable path can name another drive,
/// a stream, a device or a different file.
/// Any path, portable or not, can reach a file under another spelling.
/// Check access against the stored name of the opened file, never
/// against this text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProjectPath(String);

/// Why the parser refused a project path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PathError {
    /// The path exceeds [`MAX_BYTES`].
    TooLong,
    /// The path contains a backslash.
    Backslash,
    /// The path contains a control character.
    Control,
    /// A slash is at either end or next to another slash.
    EmptyPart,
    /// A part names the current folder or its parent.
    DotPart,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => write!(f, "project path exceeds {MAX_BYTES} bytes"),
            Self::Backslash => f.write_str("project path contains a backslash"),
            Self::Control => f.write_str("project path contains a control character"),
            Self::EmptyPart => f.write_str("project path contains an empty part"),
            Self::DotPart => f.write_str("project path contains a . or .. part"),
        }
    }
}

impl std::error::Error for PathError {}

impl FromStr for ProjectPath {
    type Err = PathError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() > MAX_BYTES {
            return Err(PathError::TooLong);
        }
        if text.contains('\\') {
            return Err(PathError::Backslash);
        }
        if text.chars().any(char::is_control) {
            return Err(PathError::Control);
        }
        if !text.is_empty() {
            for part in text.split('/') {
                match part {
                    "" => return Err(PathError::EmptyPart),
                    "." | ".." => return Err(PathError::DotPart),
                    _ => {}
                }
            }
        }
        Ok(Self(text.to_owned()))
    }
}

impl ProjectPath {
    /// The exact spelling accepted by the parser.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Whether every name meets Argone's rules for Linux, macOS and Windows.
    /// The answer is the same on each of them. The root is portable.
    /// macOS may still refuse a name if its version of Unicode does not
    /// recognize a character. A system can also refuse a long path because
    /// its length limit includes the project's folder.
    pub fn is_portable(&self) -> bool {
        self.0.split('/').all(is_portable_name)
    }
}

impl fmt::Display for ProjectPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

fn is_portable_name(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES
        && !name.contains(['<', '>', ':', '"', '|', '?', '*'])
        && !name.ends_with(['.', ' '])
        && !is_device_name(name)
}

/// Whether Windows reserves this name for a device, in any ASCII letter case.
/// An extension, or spaces before it, make no difference: `NUL .txt` names
/// the same device as `nul`.
pub(crate) fn is_device_name(name: &str) -> bool {
    let stem = name
        .split_once('.')
        .map_or(name, |(stem, _)| stem)
        .trim_end_matches(' ');
    if let Some((port, number)) = stem.split_at_checked(3)
        && (port.eq_ignore_ascii_case("com") || port.eq_ignore_ascii_case("lpt"))
    {
        // Windows also reads the superscripts 1, 2 and 3 as port numbers.
        return matches!(number.as_bytes(), [b'0'..=b'9'])
            || matches!(number, "\u{b9}" | "\u{b2}" | "\u{b3}");
    }
    ["con", "prn", "aux", "nul", "conin$", "conout$"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_device_in_a_whole_name() {
        for name in ["NUL .txt", "nul.tar.gz", "com1.rs", "LPT².txt"] {
            assert!(is_device_name(name), "{name:?}");
        }
        for name in ["x.aux", "console.txt", "com10.rs"] {
            assert!(!is_device_name(name), "{name:?}");
        }
    }
}
