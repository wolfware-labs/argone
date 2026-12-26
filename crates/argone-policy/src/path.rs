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

    /// Whether Linux, macOS and Windows can all store every name in this path.
    /// The answer is the same on each of them. The root is portable.
    /// This checks each name. A system can still refuse a long path because
    /// its own length limit includes the project's folder.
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
    let stem = name.split_once('.').map_or(name, |(stem, _)| stem);
    name.len() <= MAX_NAME_BYTES
        && !name.contains(['<', '>', ':', '"', '|', '?', '*'])
        && !name.ends_with(['.', ' '])
        && !is_device_name(stem.trim_end_matches(' '))
}

/// Whether Windows reserves this name for a device, in any ASCII letter case.
/// Pass the text before the first dot, since `nul.txt` also names the device.
pub(crate) fn is_device_name(stem: &str) -> bool {
    if let Some((port, number)) = stem.split_at_checked(3)
        && (port.eq_ignore_ascii_case("com") || port.eq_ignore_ascii_case("lpt"))
    {
        // Windows also reads the superscripts 1, 2 and 3 as port numbers.
        return matches!(number.as_bytes(), [b'0'..=b'9'])
            || matches!(number, "\u{b9}" | "\u{b2}" | "\u{b3}");
    }
    ["con", "prn", "aux", "nul", "conin$", "conout$"]
        .iter()
        .any(|name| stem.eq_ignore_ascii_case(name))
}
