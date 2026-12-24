//! TOML files shared by windows in separate processes.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Error, ErrorKind, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, SystemTime};

#[cfg(unix)]
use nix::unistd::geteuid;
use notify::{Config, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use same_file::Handle;
use toml_edit::DocumentMut;

/// Shared stores, including your settings, may contain up to 1 MiB of TOML.
pub const MAX_BYTES: u64 = 1024 * 1024;

/// Project and workbench files may each contain up to 64 KiB of TOML.
pub const MAX_UNTRUSTED_BYTES: u64 = 64 * 1024;

/// Check every shared store at least once every two seconds.
pub const REREAD_INTERVAL: Duration = Duration::from_secs(2);

/// One window's copy of a file in a private folder outside the project.
pub struct Store {
    path: PathBuf,
    seen: Option<Seen>,
    document: DocumentMut,
}

#[derive(Debug, PartialEq, Eq)]
enum Reread {
    IfChanged,
    Always,
}

#[cfg(unix)]
fn check_folder(folder: &Path) -> io::Result<()> {
    let metadata = fs::metadata(folder)?;
    let reason = if metadata.uid() != geteuid().as_raw() {
        "you must own the folder"
    } else if metadata.mode() & 0o022 != 0 {
        "others could change the files in this folder"
    } else if metadata.mode() & 0o077 != 0 {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            format!(
                "{}: only you may open the folder (chmod 700)",
                folder.display()
            ),
        ));
    } else {
        return Ok(());
    };
    Err(Error::new(
        ErrorKind::PermissionDenied,
        format!(
            "{}: {reason}; move it away, let Argone create a new one and copy back only files you have checked",
            folder.display()
        ),
    ))
}

#[cfg(windows)]
fn check_folder(_folder: &Path) -> io::Result<()> {
    Ok(())
}

/// Keeping the file open prevents its identity from being reused between checks.
#[derive(PartialEq, Eq)]
struct Seen {
    #[cfg(windows)]
    id: file_id::FileId,
    file: Handle,
    len: u64,
    modified: SystemTime,
}

impl Seen {
    /// Read the Windows ID first. A replacement between opens then pairs
    /// an older ID with newer text, triggering another read on the next check.
    fn open(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        let id = file_id::get_file_id(path)?;
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        Ok(Self {
            #[cfg(windows)]
            id,
            file: Handle::from_file(file)?,
            len: metadata.len(),
            modified: metadata.modified()?,
        })
    }
}

impl Store {
    /// Start empty. Supply an absolute file path in a private folder.
    /// On Unix you must own the folder and only you may write to it.
    /// Call [`Self::refresh`] for the first read.
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            seen: None,
            document: DocumentMut::new(),
        }
    }

    fn folder(&self) -> io::Result<&Path> {
        self.path
            .parent()
            .filter(|_| self.path.is_absolute())
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidInput,
                    format!("{}: expected an absolute file path", self.path.display()),
                )
            })
    }

    /// The last successful read or write, empty after a read error.
    pub fn document(&self) -> &DocumentMut {
        &self.document
    }

    /// Check for changes without locking. Refresh before relying on the contents.
    /// Returns true for a replacement, a change in length or modification time,
    /// or a deletion. A missing store or folder counts as empty.
    ///
    /// # Errors
    /// Checks the path and folder described in [`Self::new`]. The store must be
    /// a regular file or a link to one. On Unix you or root must own the file
    /// and only its owner may write to it. A failed check or read clears the
    /// store. Treat it as a withdrawal of all permissions.
    pub fn refresh(&mut self) -> io::Result<bool> {
        let (seen, document) = self.load(Reread::IfChanged)?;
        let changed = self.seen != seen;
        self.seen = seen;
        self.document = document;
        Ok(changed)
    }

    /// Apply a change to the latest contents under an exclusive lock.
    /// Returns whether the store had changed *before* this update, as in [`Self::refresh`].
    /// Run off the UI thread. Updating the same path inside the callback would deadlock.
    ///
    /// # Errors
    /// Requires an existing folder as in [`Self::new`] and checks the store
    /// as in [`Self::refresh`]. An existing lock must be a regular file.
    /// A folder or lock error leaves this copy alone.
    /// A failed read clears the store and skips the callback. If the reader
    /// rejects the changed text, the update returns an error and writes nothing.
    /// A write error leaves this copy alone. If syncing the folder failed,
    /// the file may already have changed. Refresh before relying on it again.
    pub fn update(&mut self, change: impl FnOnce(&mut DocumentMut)) -> io::Result<bool> {
        let folder = self.folder()?;
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        builder.mode(0o700);
        builder.create(folder)?;
        check_folder(folder)?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.path.with_added_extension("lock"))?;
        lock.lock()?;
        let (seen, mut document) = self.load(Reread::Always)?;
        let changed = self.seen != seen;
        change(&mut document);
        let text = document.to_string();
        let document = read(text.as_bytes(), MAX_BYTES)?;

        let draft = self.path.with_added_extension("new");
        if let Err(error) = fs::remove_file(&draft)
            && error.kind() != ErrorKind::NotFound
        {
            return Err(error);
        }
        {
            let mut options = File::options();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            let mut file = options.open(&draft)?;
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
        }
        let written = Seen::open(&draft)?;
        fs::rename(&draft, &self.path)?;
        #[cfg(unix)]
        File::open(self.folder()?)?.sync_all()?;
        self.seen = Some(written);
        self.document = document;
        Ok(changed)
    }

    fn load(&mut self, reread: Reread) -> io::Result<(Option<Seen>, DocumentMut)> {
        let result = (|| {
            let opened = check_folder(self.folder()?).and_then(|_| Seen::open(&self.path));
            let seen = match opened {
                Ok(seen) => seen,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    return Ok((None, DocumentMut::new()));
                }
                Err(error) => return Err(error),
            };
            let document = if reread == Reread::IfChanged && self.seen.as_ref() == Some(&seen) {
                std::mem::take(&mut self.document)
            } else {
                read(seen.file.as_file(), MAX_BYTES)?
            };
            Ok((Some(seen), document))
        })();
        result.inspect_err(|_| {
            self.seen = None;
            self.document = DocumentMut::new();
        })
    }
}

/// Read TOML off the UI thread. Pass [`MAX_BYTES`] for a shared store or
/// [`MAX_UNTRUSTED_BYTES`] for project or workbench text. The reader consumes
/// at most one byte beyond `max_bytes` to detect oversized files.
///
/// # Errors
/// Propagates I/O errors. Returns [`ErrorKind::FileTooLarge`] above the bound
/// and [`ErrorKind::InvalidData`] for invalid UTF-8 or TOML.
pub fn read(source: impl Read, max_bytes: u64) -> io::Result<DocumentMut> {
    let mut bytes = Vec::new();
    source
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let text = str::from_utf8(&bytes).map_err(|error| Error::new(ErrorKind::InvalidData, error))?;
    text.parse()
        .map_err(|error| Error::new(ErrorKind::InvalidData, error))
}

/// A window's watch. Dropping it stops the timer and the system watch.
/// One last wake may still run.
#[must_use]
pub struct Watch {
    _keep_alive: Arc<SyncSender<()>>,
    _watcher: Option<RecommendedWatcher>,
}

/// Watch the absolute paths of a window's stores before their first refresh.
/// Start a new watch when the set changes. On a file event or after `every`
/// without one, a dedicated thread calls `wake`. Have it request a refresh
/// of all stores and return promptly. Events may be combined.
///
/// Use [`REREAD_INTERVAL`] to cover missed events or unavailable system watches.
///
/// # Errors
/// Returns an error if the interval is zero or the thread cannot start.
pub fn watch(
    paths: &[PathBuf],
    every: Duration,
    wake: impl Fn() + Send + 'static,
) -> io::Result<Watch> {
    if every.is_zero() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let names: BTreeSet<_> = paths
        .iter()
        .filter_map(|p| p.file_name().map(ToOwned::to_owned))
        .collect();
    let folders: BTreeSet<_> = paths.iter().filter_map(|p| p.parent()).collect();
    let (send, receive) = mpsc::sync_channel(1);
    let keep_alive = Arc::new(send);
    let sender = Arc::downgrade(&keep_alive);
    let config = Config::default().with_event_kinds(EventKindMask::CORE);
    let mut watcher = RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| {
            let relevant = match event {
                Err(_) => true,
                Ok(event) => {
                    event.need_rescan()
                        || event
                            .paths
                            .iter()
                            .any(|path| path.file_name().is_some_and(|name| names.contains(name)))
                }
            };
            if relevant && let Some(send) = sender.upgrade() {
                let _ = send.try_send(());
            }
        },
        config,
    )
    .ok();
    if let Some(watcher) = &mut watcher {
        for folder in folders {
            let _ = watcher.watch(folder, RecursiveMode::NonRecursive);
        }
    }
    thread::Builder::new()
        .name("store-watch".into())
        .spawn(move || {
            while !matches!(
                receive.recv_timeout(every),
                Err(RecvTimeoutError::Disconnected)
            ) {
                wake();
            }
        })?;
    Ok(Watch {
        _keep_alive: keep_alive,
        _watcher: watcher,
    })
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    #[cfg(windows)]
    use std::path::Path;
    use std::{fs, io};

    use super::{Reread, Store};

    #[test]
    fn rereads_an_unchanged_file_only_when_forced() -> io::Result<()> {
        let folder =
            std::env::current_exe()?.with_file_name(format!("argone-store-{}", std::process::id()));
        #[cfg(unix)]
        fs::DirBuilder::new().mode(0o700).create(&folder)?;
        #[cfg(not(unix))]
        fs::create_dir(&folder)?;
        let mut store = Store::new(folder.join("settings.toml"));
        store.update(|doc| doc["k"] = toml_edit::value(1))?;
        store.refresh()?;
        let original = store.document.to_string();
        assert!(!original.is_empty());
        store.document = toml_edit::DocumentMut::new();

        let (_, cached) = store.load(Reread::IfChanged)?;
        assert!(cached.is_empty());
        let (_, latest) = store.load(Reread::Always)?;
        assert_eq!(latest.to_string(), original);
        drop(store);
        fs::remove_dir_all(folder)?;
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn compares_all_128_bits_of_the_file_id() -> io::Result<()> {
        use file_id::FileId;

        use super::Seen;

        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let first = Seen::open(&path)?;
        let mut second = Seen::open(&path)?;
        assert!(first == second);
        let FileId::HighRes {
            volume_serial_number,
            file_id,
        } = second.id
        else {
            panic!("expected the full file ID on the Windows test volume");
        };
        second.id = FileId::new_high_res(volume_serial_number, file_id ^ (1_u128 << 127));
        assert!(first != second);
        Ok(())
    }
}
