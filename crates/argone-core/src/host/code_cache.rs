//! Keep compiled components in a private folder between starts.

use argone_policy::folder::{self, Contents};
use argone_policy::store::read_bytes;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use wasmtime::component::Component;
use wasmtime::{Engine, Precompiled};

const MAX_BYTES: u64 = 512 << 20;
const MAX_AGE: Duration = Duration::from_secs(30 * 24 * 60 * 60);

struct Key([u8; 32]);

impl Key {
    fn new(engine: &Engine, file: &[u8; 32]) -> Self {
        // Deserialization checks only Wasmtime's major version. This hash
        // includes the full version but misses Cranelift updates. A release
        // that takes a Cranelift fix must raise Argone's version.
        let mut settings = DefaultHasher::new();
        engine.precompile_compatibility_hash().hash(&mut settings);
        let hash = Sha256::new_with_prefix(file)
            .chain_update(settings.finish().to_le_bytes())
            .chain_update(env!("CARGO_PKG_VERSION"))
            .finalize();
        Self(hash.into())
    }

    fn name(&self) -> String {
        let mut name = String::with_capacity(64);
        for byte in self.0 {
            write!(name, "{byte:02x}").unwrap();
        }
        name
    }

    fn digest(&self, code: &[u8]) -> [u8; 32] {
        Sha256::new_with_prefix(self.0)
            .chain_update(code)
            .finalize()
            .into()
    }
}

type Report = Box<dyn FnOnce(io::Error) + Send>;

/// Compiled WebAssembly components shared by project windows.
pub struct CodeCache {
    folder: PathBuf,
    report: Mutex<Option<Report>>,
}

impl CodeCache {
    /// Keep compiled modules in an absolute, private folder.
    /// Code found there runs as you. Its digest detects damage but cannot
    /// identify who wrote it. Choose a folder that
    ///
    /// - only Argone uses, outside every project,
    /// - has trusted parents and link targets, and
    /// - was never open to other users. Delete one that was.
    ///
    /// A module thread calls `report` on the first cache failure.
    /// Modules can start without the cache.
    pub fn new(folder: PathBuf, report: impl FnOnce(io::Error) + Send + 'static) -> Self {
        Self {
            folder,
            report: Mutex::new(Some(Box::new(report))),
        }
    }

    fn report(&self, error: io::Error) {
        let report = self.report.lock().unwrap().take();
        if let Some(report) = report {
            report(error);
        }
    }

    pub(super) fn component(
        &self,
        engine: &Engine,
        file: &[u8; 32],
        bytes: &[u8],
    ) -> wasmtime::Result<Component> {
        let key = Key::new(engine, file);
        match self.read(engine, &key) {
            Ok(Some(component)) => return Ok(component),
            Ok(None) => {}
            Err(error) => self.report(error),
        }
        let component = Component::from_binary(engine, bytes)?;
        let saved = component
            .serialize()
            .map_err(|error| io::Error::other(error.to_string()))
            .and_then(|code| self.write(&key, &code, MAX_BYTES));
        if let Err(error) = saved {
            self.report(error);
        }
        Ok(component)
    }

    fn read(&self, engine: &Engine, key: &Key) -> io::Result<Option<Component>> {
        let path = self.folder.join(key.name());
        let opened = folder::check(&self.folder, Contents::Rebuilt).and_then(|_| File::open(&path));
        let file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let bytes = read_bytes(file, MAX_BYTES)?;
        let Some((digest, code)) = bytes.split_at_checked(32) else {
            return Ok(None);
        };
        if digest != key.digest(code)
            || Engine::detect_precompiled(code) != Some(Precompiled::Component)
        {
            return Ok(None);
        }

        #[expect(unsafe_code, reason = "load a component serialized by this host")]
        // SAFETY: The folder chosen under CodeCache::new's conditions and
        // checked above keeps other users out. The digest detects damage
        // only, since anyone who can write here can compute it. It covers
        // the key for this file and engine and the unchanged output of
        // Component::serialize. Load these checked bytes. Never use
        // deserialize_file, which maps a file that can change later.
        let loaded = unsafe { Component::deserialize(engine, code) };
        let Ok(component) = loaded else {
            return Ok(None);
        };
        let renewed = File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(SystemTime::now()));
        if let Err(error) = renewed
            && error.kind() != ErrorKind::NotFound
        {
            self.report(error);
        }
        Ok(Some(component))
    }

    fn write(&self, key: &Key, code: &[u8], limit: u64) -> io::Result<()> {
        let size = 32 + code.len() as u64;
        if size > limit {
            return Ok(());
        }
        folder::create(&self.folder, Contents::Rebuilt)?;
        let path = self.folder.join(key.name());
        let (draft, mut file) = create_draft(&path)?;
        let written = file
            .write_all(&key.digest(code))
            .and_then(|_| file.write_all(code));
        drop(file);
        let result = written.and_then(|_| fs::rename(&draft, &path));
        if let Err(error) = result {
            if error.kind() == ErrorKind::NotFound {
                return Ok(());
            }
            let _ = fs::remove_file(draft);
            return Err(error);
        }
        self.trim(&path, limit - size)
    }

    fn trim(&self, keep: &Path, space: u64) -> io::Result<()> {
        let now = SystemTime::now();
        let mut entries = Vec::new();
        let mut total = 0u128;
        for entry in fs::read_dir(&self.folder)? {
            let entry = entry?;
            if !entry.file_name().to_str().is_some_and(cache_name) || entry.path() == keep {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(metadata) if metadata.is_file() => metadata,
                Ok(_) => continue,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let modified = metadata.modified()?;
            let size = u128::from(metadata.len());
            total += size;
            entries.push((modified, entry.path(), size));
        }
        entries.sort_unstable_by_key(|&(modified, _, _)| modified);
        for (modified, path, size) in entries {
            if now.duration_since(modified).unwrap_or_default() <= MAX_AGE
                && total <= u128::from(space)
            {
                break;
            }
            if let Err(error) = fs::remove_file(path)
                && error.kind() != ErrorKind::NotFound
            {
                return Err(error);
            }
            total -= size;
        }
        Ok(())
    }
}

fn create_draft(path: &Path) -> io::Result<(PathBuf, File)> {
    for number in 0..=u64::MAX {
        let draft = path.with_added_extension(format!("{number}.new"));
        match File::create_new(&draft) {
            Ok(file) => return Ok((draft, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

fn cache_name(name: &str) -> bool {
    let key = match name.split_once('.') {
        Some((key, suffix)) => {
            let Some(number) = suffix.strip_suffix(".new") else {
                return false;
            };
            if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            key
        }
        None => name,
    };
    key.len() == 64 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests;
