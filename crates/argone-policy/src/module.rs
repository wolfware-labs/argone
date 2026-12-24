//! Module IDs and the owners to which grants and storage belong.

use std::fmt;
use std::str::FromStr;

use crate::signature::PublicKey;

/// A module ID of at most 64 bytes. Each dot-separated part starts with
/// a lowercase ASCII letter and continues with those letters, digits or hyphens.
/// The first part cannot be `core` or a Windows device name on any platform.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct ModuleId(String);

/// Why a module ID or its owner was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleError {
    /// The ID has an invalid spelling or a forbidden first part.
    InvalidId,
    /// Only Argone can claim an ID without a dot.
    ReservedId,
}

impl fmt::Display for ModuleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidId => "invalid module ID",
            Self::ReservedId => "module IDs without a dot belong to Argone",
        })
    }
}

impl std::error::Error for ModuleError {}

const MAX_ID_BYTES: usize = 64;

pub(crate) fn is_part(text: &str) -> bool {
    let mut bytes = text.bytes();
    text.len() <= MAX_ID_BYTES
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl FromStr for ModuleId {
    type Err = ModuleError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() > MAX_ID_BYTES {
            return Err(ModuleError::InvalidId);
        }
        let mut parts = text.split('.');
        let first = parts.next().ok_or(ModuleError::InvalidId)?;
        if matches!(
            first.as_bytes(),
            b"core"
                | b"con"
                | b"prn"
                | b"aux"
                | b"nul"
                | [b'c', b'o', b'm', b'0'..=b'9']
                | [b'l', b'p', b't', b'0'..=b'9']
        ) || !is_part(first)
            || !parts.all(is_part)
        {
            return Err(ModuleError::InvalidId);
        }
        Ok(Self(text.to_owned()))
    }
}

impl ModuleId {
    /// The exact spelling accepted by the parser.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What distinguishes modules that use the same ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Owner {
    /// A linked-in module or one signed by Argone.
    Argone,
    /// A plugin signed by this publisher.
    Publisher(PublicKey),
    /// The SHA-256 hash of the entire unsigned plugin file.
    Content([u8; 32]),
}

/// A module ID together with the owner that claimed it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Identity {
    id: ModuleId,
    owner: Owner,
}

impl Identity {
    /// Construct an identity for a linked-in module or a test.
    /// For a module file, use [`crate::manifest::identify`].
    ///
    /// # Errors
    /// Returns [`ModuleError::ReservedId`] if a plugin claims an ID without a dot.
    pub fn new(id: ModuleId, owner: Owner) -> Result<Self, ModuleError> {
        if owner != Owner::Argone && !id.as_str().contains('.') {
            return Err(ModuleError::ReservedId);
        }
        Ok(Self { id, owner })
    }

    /// The module's declared ID.
    pub fn id(&self) -> &ModuleId {
        &self.id
    }

    /// The owner of this module.
    pub fn owner(&self) -> Owner {
        self.owner
    }
}
