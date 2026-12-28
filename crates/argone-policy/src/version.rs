//! Full versions shared by manifests and component interfaces.

use std::fmt;
use std::str::FromStr;

/// Three decimal numbers in major.minor.patch order.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl FromStr for Version {
    type Err = VersionError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let mut parts = text.split('.');
        let mut number = || {
            parts
                .next()
                .and_then(|part| part.parse().ok())
                .ok_or(VersionError)
        };
        let version = Self {
            major: number()?,
            minor: number()?,
            patch: number()?,
        };
        if version.to_string() != text {
            return Err(VersionError);
        }
        Ok(version)
    }
}

/// The version has no canonical major.minor.patch spelling.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VersionError;

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected a version in major.minor.patch form")
    }
}

impl std::error::Error for VersionError {}
