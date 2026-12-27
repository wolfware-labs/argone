//! Keep compiled components in a private folder between starts.

mod entry;

use argone_policy::folder::{self, Contents};
use argone_policy::store::read_bytes;
use entry::{Key, Stored, clean, is_name, unless_missing};
use std::fs::{self, File, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;
use wasmtime::Engine;
use wasmtime::component::Component;

const MAX_BYTES: u64 = 512 << 20;

type ReportFailure = Box<dyn FnOnce(io::Error) + Send>;

/// Compiled WebAssembly components shared by project windows.
pub struct CodeCache {
    folder: PathBuf,
    limit: u64,
    saving: Mutex<()>,
    report: Mutex<Option<ReportFailure>>,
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
            limit: MAX_BYTES,
            saving: Mutex::new(()),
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
            .and_then(|code| self.write(&key, &code));
        if let Err(error) = saved {
            self.report(error);
        }
        Ok(component)
    }

    fn read(&self, engine: &Engine, key: &Key) -> io::Result<Option<Component>> {
        let path = self.folder.join(key.name());
        let opened = folder::check(&self.folder, Contents::Rebuilt).and_then(|_| File::open(&path));
        let Some(file) = unless_missing(opened.map(Some))? else {
            return Ok(None);
        };
        let bytes = read_bytes(file, self.limit)?;
        let Some(code) = key.open(&bytes) else {
            return Ok(None);
        };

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
        if let Err(error) = renew(&path) {
            self.report(error);
        }
        Ok(Some(component))
    }

    fn write(&self, key: &Key, code: &[u8]) -> io::Result<()> {
        let size = Key::DIGEST + code.len() as u64;
        if size > self.limit {
            return Ok(());
        }
        // Report NotFound here too. A missing drive can prevent every save.
        folder::create(&self.folder, Contents::Rebuilt)?;
        self.save(key, code, self.limit - size, |path| fs::remove_file(path))
    }

    fn save(
        &self,
        key: &Key,
        code: &[u8],
        space: u64,
        remove: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        unless_missing(self.save_alone(key, code, space, remove))
    }

    fn save_alone(
        &self,
        key: &Key,
        code: &[u8],
        space: u64,
        remove: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let _turn = self.saving.lock().unwrap();
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.folder.join("lock"))?;
        if !acquired(lock.try_lock())? {
            return Ok(());
        }
        let saved = self.replace(key, code, space, remove);
        // Windows can release a lock late on close. Unlock before the next module takes its turn.
        saved.and(lock.unlock())
    }

    fn replace(
        &self,
        key: &Key,
        code: &[u8],
        space: u64,
        remove: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let name = key.name();
        let path = self.folder.join(&name);
        let draft = self.folder.join("draft");
        if let Err(error) = write_draft(&draft, key, code).and_then(|_| fs::rename(&draft, &path)) {
            let _ = fs::remove_file(draft);
            return Err(error);
        }
        self.trim(&name, space, remove)
    }

    fn trim(
        &self,
        keep: &str,
        space: u64,
        mut remove: impl FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let folder = fs::read_dir(&self.folder)?;
        let listing = folder.filter_map(|file| stored(file, keep).transpose());
        clean(listing, SystemTime::now(), space, |name| {
            remove(&self.folder.join(name))
        })
    }
}

fn acquired(tried: Result<(), TryLockError>) -> io::Result<bool> {
    match tried {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn renew(path: &Path) -> io::Result<()> {
    unless_missing(
        File::options()
            .write(true)
            .open(path)
            .and_then(|file| file.set_modified(SystemTime::now())),
    )
}

fn stored(file: io::Result<fs::DirEntry>, keep: &str) -> io::Result<Option<Stored>> {
    let file = file?;
    let Ok(name) = file.file_name().into_string() else {
        return Ok(None);
    };
    if name == keep || !is_name(&name) {
        return Ok(None);
    }
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Ok(None);
    }
    Ok(Some(Stored {
        name,
        modified: metadata.modified()?,
        size: metadata.len(),
    }))
}

fn write_draft(draft: &Path, key: &Key, code: &[u8]) -> io::Result<()> {
    unless_missing(fs::remove_file(draft))?;
    let mut file = File::create_new(draft)?;
    file.write_all(&key.digest(code))?;
    file.write_all(code)
}

#[cfg(test)]
mod tests;
