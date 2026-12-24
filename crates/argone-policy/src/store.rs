//! TOML files shared by windows in separate processes.

use std::fs::{self, File};
use std::io::{self, Error, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::time::SystemTime;

use same_file::Handle;
use toml_edit::DocumentMut;

/// A store or a settings layer may contain at most 1 MiB of TOML.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// One window's copy of a file in a private folder outside the project.
pub struct Store {
    path: PathBuf,
    seen: Option<Seen>,
    document: DocumentMut,
}

/// Keeping the file open prevents its identity from being reused between checks.
#[derive(PartialEq, Eq)]
struct Seen {
    file: Handle,
    len: u64,
    modified: SystemTime,
}

impl Seen {
    fn new(file: File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        Ok(Self {
            file: Handle::from_file(file)?,
            len: metadata.len(),
            modified: metadata.modified()?,
        })
    }
}

impl Store {
    /// Start empty. Call [Self::refresh] for the first read.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: None,
            document: DocumentMut::new(),
        }
    }

    /// The last successful read or write, empty after a read error.
    pub fn document(&self) -> &DocumentMut {
        &self.document
    }

    /// Check for changes without locking. Refresh before relying on the contents.
    /// Returns true for a replacement, a change in length or modification time,
    /// or a deletion. A missing store counts as empty.
    ///
    /// # Errors
    /// A failed read clears the store. Treat it as a withdrawal of all permissions.
    pub fn refresh(&mut self) -> io::Result<bool> {
        let (seen, document) = self.load(false)?;
        let changed = self.seen != seen;
        self.seen = seen;
        self.document = document;
        Ok(changed)
    }

    /// Apply a change to the latest contents under an exclusive lock.
    /// Returns whether the store had changed *before* this update, as in [Self::refresh].
    /// Run off the UI thread. Updating the same path inside the callback would deadlock.
    ///
    /// # Errors
    /// A failed read clears the store and skips the callback. A lock or write error
    /// leaves this copy alone. If syncing the folder failed, the file may already
    /// have changed. Refresh before relying on it again.
    pub fn update(&mut self, change: impl FnOnce(&mut DocumentMut)) -> io::Result<bool> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_added_extension("lock"))?;
        lock.lock()?;
        let (seen, mut document) = self.load(true)?;
        let changed = self.seen != seen;
        change(&mut document);
        let text = document.to_string();
        if text.len() as u64 > MAX_BYTES {
            return Err(ErrorKind::FileTooLarge.into());
        }

        let draft = self.path.with_added_extension("new");
        {
            let mut file = File::create(&draft)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        let written = Seen::new(File::open(&draft)?)?;
        fs::rename(&draft, &self.path)?;
        #[cfg(unix)]
        {
            let parent = self.path.parent().filter(|p| !p.as_os_str().is_empty());
            File::open(parent.unwrap_or(std::path::Path::new(".")))?.sync_all()?;
        }
        self.seen = Some(written);
        self.document = document;
        Ok(changed)
    }

    fn load(&mut self, force: bool) -> io::Result<(Option<Seen>, DocumentMut)> {
        let result = (|| {
            let file = match File::open(&self.path) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    return Ok((None, DocumentMut::new()));
                }
                Err(error) => return Err(error),
            };
            let seen = Seen::new(file)?;
            let document = if !force && self.seen.as_ref() == Some(&seen) {
                std::mem::take(&mut self.document)
            } else {
                read(seen.file.as_file())?
            };
            Ok((Some(seen), document))
        })();
        result.inspect_err(|_| {
            self.seen = None;
            self.document = DocumentMut::new();
        })
    }
}

/// Read a TOML document off the UI thread, consuming at most [MAX_BYTES] plus one byte.
///
/// # Errors
/// Propagates I/O errors. Returns [ErrorKind::FileTooLarge] above the bound
/// and [ErrorKind::InvalidData] for invalid UTF-8 or TOML.
pub fn read(source: impl Read) -> io::Result<DocumentMut> {
    let mut bytes = Vec::new();
    source.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let text = str::from_utf8(&bytes).map_err(|error| Error::new(ErrorKind::InvalidData, error))?;
    text.parse()
        .map_err(|error| Error::new(ErrorKind::InvalidData, error))
}
