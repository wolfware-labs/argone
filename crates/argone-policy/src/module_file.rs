//! Check module files before the workbench shows their declarations.

use std::fmt;
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::manifest::{self, Manifest, ManifestError};
use crate::module::{Identity, ModuleId, Owner};
use crate::signature::SignatureError;
use crate::signer::TrustedKeys;
use crate::store::read_bytes;
use crate::version::Version;

/// A checked module file, kept without its code until the module starts.
#[derive(Debug)]
pub struct ModuleFile {
    path: PathBuf,
    digest: [u8; 32],
    identity: Identity,
    manifest: Manifest,
}

/// Why the workbench could not open or start a module.
#[derive(Debug)]
pub enum FileError {
    /// A linked module already owns the configured ID.
    BuiltInId,
    /// Opening or reading the file failed.
    Io(io::Error),
    /// The file exceeds the host's byte limit.
    TooLarge,
    /// The component or its signature failed verification.
    Signature(SignatureError),
    /// The manifest or the signer's claim to the ID is invalid.
    Manifest(ManifestError),
    /// The file declares a different module.
    WrongId { expected: ModuleId, found: ModuleId },
    /// The module requires an unsupported interface version.
    Interface(Version),
    /// The file has changed since the workbench opened.
    Changed,
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BuiltInId => f.write_str("the module ID belongs to a built-in module"),
            Self::Io(error) => error.fmt(f),
            Self::TooLarge => f.write_str("the module file exceeds the size limit"),
            Self::Signature(error) => error.fmt(f),
            Self::Manifest(error) => error.fmt(f),
            Self::WrongId { expected, found } => {
                write!(f, "expected module {expected}, found {found}")
            }
            Self::Interface(version) => write!(f, "unsupported module interface {version}"),
            Self::Changed => f.write_str("the module file changed"),
        }
    }
}

impl std::error::Error for FileError {}

fn read(path: &Path, max_bytes: u64) -> Result<Vec<u8>, FileError> {
    let file = File::open(path).map_err(FileError::Io)?;
    read_bytes(file, max_bytes).map_err(|error| match error.kind() {
        ErrorKind::FileTooLarge => FileError::TooLarge,
        _ => FileError::Io(error),
    })
}

impl ModuleFile {
    /// Check the signature, manifest, expected ID and interface off the UI thread.
    pub fn read(
        path: PathBuf,
        id: &ModuleId,
        keys: &TrustedKeys<'_>,
        max_bytes: u64,
    ) -> Result<Self, FileError> {
        let bytes = read(&path, max_bytes)?;
        let signer = keys.signer(&bytes).map_err(FileError::Signature)?;
        let (identity, manifest) =
            manifest::identify(&bytes, signer).map_err(FileError::Manifest)?;
        if &manifest.id != id {
            return Err(FileError::WrongId {
                expected: id.clone(),
                found: manifest.id,
            });
        }
        if !manifest.is_supported() {
            return Err(FileError::Interface(manifest.interface));
        }
        let digest = match identity.owner() {
            Owner::Content(hash) => hash,
            Owner::Argone | Owner::Publisher(_) => Sha256::digest(&bytes).into(),
        };
        Ok(Self {
            path,
            digest,
            identity,
            manifest,
        })
    }

    /// Return the exact bytes that passed every check. Compile these bytes directly.
    pub fn read_again(&self, max_bytes: u64) -> Result<Vec<u8>, FileError> {
        let bytes = read(&self.path, max_bytes)?;
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        if digest != self.digest {
            return Err(FileError::Changed);
        }
        Ok(bytes)
    }

    /// The SHA-256 digest of the whole file checked at workbench open.
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// The module ID and its verified owner.
    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    /// The declarations the workbench can use before the module starts.
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}
