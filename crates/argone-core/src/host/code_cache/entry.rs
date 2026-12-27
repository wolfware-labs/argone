//! Identify and validate entries and decide which ones to remove.

use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, ErrorKind};
use std::time::{Duration, SystemTime};
use wasmtime::{Engine, Precompiled};

const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

pub struct Key([u8; 32]);

impl Key {
    pub const DIGEST: u64 = 32;

    pub fn new(engine: &Engine, file: &[u8; 32]) -> Self {
        Self::for_version(engine, file, env!("CARGO_PKG_VERSION"))
    }

    fn for_version(engine: &Engine, file: &[u8; 32], version: &str) -> Self {
        // Deserialization checks only Wasmtime's major version. This hash
        // includes the full version but misses Cranelift updates. A release
        // that takes a Cranelift fix must raise Argone's version.
        let mut settings = DefaultHasher::new();
        engine.precompile_compatibility_hash().hash(&mut settings);
        let hash = Sha256::new_with_prefix(file)
            .chain_update(settings.finish().to_le_bytes())
            .chain_update(version)
            .finalize();
        Self(hash.into())
    }

    pub fn name(&self) -> String {
        let mut name = String::with_capacity(64);
        for byte in self.0 {
            write!(name, "{byte:02x}").unwrap();
        }
        name
    }

    pub fn digest(&self, code: &[u8]) -> [u8; 32] {
        Sha256::new_with_prefix(self.0)
            .chain_update(code)
            .finalize()
            .into()
    }

    /// Return the code of an undamaged entry written for this key.
    pub fn open<'a>(&self, entry: &'a [u8]) -> Option<&'a [u8]> {
        let (digest, code) = entry.split_at_checked(Self::DIGEST as usize)?;
        if digest != self.digest(code)
            || Engine::detect_precompiled(code) != Some(Precompiled::Component)
        {
            return None;
        }
        Some(code)
    }
}

pub fn is_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub struct Stored {
    pub name: String,
    pub modified: SystemTime,
    pub size: u64,
}

pub fn clean(
    listing: impl Iterator<Item = io::Result<Stored>>,
    now: SystemTime,
    space: u64,
    mut remove: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<()> {
    let mut first_error = None;
    let mut entries = Vec::new();
    let mut total = 0u128;
    for item in listing {
        match unless_missing(item.map(Some)) {
            Ok(Some(entry)) => {
                total += u128::from(entry.size);
                entries.push(entry);
            }
            Ok(None) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    entries.sort_unstable_by_key(|entry| entry.modified);
    for entry in entries {
        if now.duration_since(entry.modified).unwrap_or_default() <= MAX_AGE
            && total <= u128::from(space)
        {
            break;
        }
        if let Err(error) = unless_missing(remove(&entry.name)) {
            first_error.get_or_insert(error);
            continue;
        }
        total -= u128::from(entry.size);
    }
    first_error.map_or(Ok(()), Err)
}

pub fn unless_missing<T: Default>(result: io::Result<T>) -> io::Result<T> {
    match result {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(T::default()),
        other => other,
    }
}

#[cfg(test)]
mod tests;
