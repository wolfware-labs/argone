//! The capabilities a module can request.

use std::fmt;
use std::str::FromStr;

/// A request for permission. A declaration alone grants nothing.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Capability {
    /// Read files under the project root.
    ReadFiles,
    /// Write project files outside `.git` and `.argone`.
    WriteFiles,
    /// Write files in the project's `.git` directory.
    WriteGit,
    /// Write files in the project's `.argone` directory.
    WriteArgone,
    /// Watch project files for changes.
    WatchFiles,
    /// Search the project.
    Search,
    /// Read toolchain and dependency sources under roots the core selects.
    ReadSources,
    /// Start programs without a shell.
    RunPrograms,
    /// Open a shell in a pseudoterminal.
    Terminal,
    /// Use the declaring module's private storage.
    Storage,
    /// A single lowercase ASCII DNS name.
    Network(String),
}

impl Capability {
    /// Whether a grant for this capability belongs to one project.
    pub fn is_for_project(&self) -> bool {
        match self {
            Self::ReadFiles
            | Self::WriteFiles
            | Self::WriteGit
            | Self::WriteArgone
            | Self::WatchFiles
            | Self::Search => true,
            Self::ReadSources
            | Self::RunPrograms
            | Self::Terminal
            | Self::Storage
            | Self::Network(_) => false,
        }
    }
}

impl FromStr for Capability {
    type Err = CapabilityError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "read-files" => Ok(Self::ReadFiles),
            "write-files" => Ok(Self::WriteFiles),
            "write-git" => Ok(Self::WriteGit),
            "write-argone" => Ok(Self::WriteArgone),
            "watch-files" => Ok(Self::WatchFiles),
            "search" => Ok(Self::Search),
            "read-sources" => Ok(Self::ReadSources),
            "run-programs" => Ok(Self::RunPrograms),
            "terminal" => Ok(Self::Terminal),
            "storage" => Ok(Self::Storage),
            _ => text
                .strip_prefix("network:")
                .filter(|host| is_host(host))
                .map(|host| Self::Network(host.to_owned()))
                .ok_or(CapabilityError),
        }
    }
}

impl fmt::Display for Capability {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ReadFiles => "read-files",
            Self::WriteFiles => "write-files",
            Self::WriteGit => "write-git",
            Self::WriteArgone => "write-argone",
            Self::WatchFiles => "watch-files",
            Self::Search => "search",
            Self::ReadSources => "read-sources",
            Self::RunPrograms => "run-programs",
            Self::Terminal => "terminal",
            Self::Storage => "storage",
            Self::Network(host) => return write!(f, "network:{host}"),
        })
    }
}

/// The capability name is unknown or its network host is invalid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CapabilityError;

impl fmt::Display for CapabilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid capability")
    }
}

impl std::error::Error for CapabilityError {}

fn is_host(host: &str) -> bool {
    if host.len() > 253 {
        return false;
    }
    let last = host.rsplit_once('.').map_or(host, |(_, label)| label);
    last.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
