//! Short names for service and event contracts.

use std::fmt;
use std::str::FromStr;

use crate::version::Version;

/// Maximum length of the short contract name in bytes.
const MAX_SHORT_BYTES: usize = 128;

/// An Argone package and interface with their compatible version.
/// The `argone:core` package is reserved for the core.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ContractName(String);

/// Why a contract name was refused.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContractError {
    /// The name or version has no allowed spelling, or the name uses
    /// the reserved package `argone:core`.
    Invalid,
    /// The manifest gave a full version. Use this short name instead.
    FullVersion(ContractName),
}

impl fmt::Display for ContractError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => f.write_str("invalid contract name"),
            Self::FullVersion(short) => write!(f, "use {short} instead of a full version"),
        }
    }
}

impl std::error::Error for ContractError {}

impl ContractName {
    /// The short spelling used in manifests.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Map a component's full WIT name to the compatible version.
    /// Below 1.0, each minor release starts a new contract.
    ///
    /// # Errors
    /// Returns [`ContractError::Invalid`] for an invalid name, the reserved
    /// package `argone:core`, a version other than major.minor.patch, a
    /// release below 0.1.0 or a short name longer than 128 bytes.
    pub fn from_interface(text: &str) -> Result<Self, ContractError> {
        let (name, version) = parts(text)?;
        Self::compatible(name, version)
    }

    fn compatible(name: &str, version: &str) -> Result<Self, ContractError> {
        let Version { major, minor, .. } = version.parse().map_err(|_| ContractError::Invalid)?;
        let short = match (major, minor) {
            (0, 0) => return Err(ContractError::Invalid),
            (0, _) => format!("{name}@0.{minor}"),
            _ => format!("{name}@{major}"),
        };
        if short.len() > MAX_SHORT_BYTES {
            return Err(ContractError::Invalid);
        }
        Ok(Self(short))
    }
}

impl fmt::Display for ContractName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ContractName {
    type Err = ContractError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (name, version) = parts(text)?;
        let number = version.strip_prefix("0.").unwrap_or(version);
        if matches!(number.as_bytes().first(), Some(b'1'..=b'9')) && number.parse::<u64>().is_ok() {
            if text.len() > MAX_SHORT_BYTES {
                return Err(ContractError::Invalid);
            }
            return Ok(Self(text.to_owned()));
        }
        Err(ContractError::FullVersion(Self::compatible(name, version)?))
    }
}

fn parts(text: &str) -> Result<(&str, &str), ContractError> {
    let (name, version) = text.split_once('@').ok_or(ContractError::Invalid)?;
    let (package, interface) = name
        .strip_prefix("argone:")
        .and_then(|path| path.split_once('/'))
        .ok_or(ContractError::Invalid)?;
    if package == "core" || !is_word(package) || !is_word(interface) {
        return Err(ContractError::Invalid);
    }
    Ok((name, version))
}

fn is_word(text: &str) -> bool {
    text.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && text.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
