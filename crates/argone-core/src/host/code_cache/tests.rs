//! Check saved components through module starts and the cache on disk.

use super::{CodeCache, Key, MAX_BYTES, acquired, record_scan_error, renew, unless_missing};
use crate::host::tests::support::{Files, PING, command, wait, within};
use crate::host::{Host, Limits, TimedEngine, engine};
use argone_policy::folder::{self, Contents};
use argone_policy::module::ModuleId;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File, TryLockError};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Barrier, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};
use wasmtime::Engine;
use wasmtime::component::Component;

struct Sample {
    files: Files,
    id: ModuleId,
    engine: TimedEngine,
    folder: PathBuf,
    key: Key,
}

impl Sample {
    fn new() -> Self {
        let mut files = Files::new();
        let id = files.add("sample", PING);
        let path = &files.paths[&id];
        let folder = path.with_file_name("code");
        let engine = engine().unwrap();
        let digest = Sha256::digest(fs::read(path).unwrap());
        let key = Key::new(engine.wasmtime(), &digest.into());
        Self {
            files,
            id,
            engine,
            folder,
            key,
        }
    }

    fn path(&self) -> PathBuf {
        self.folder.join(self.key.name())
    }

    fn add_file(&self, name: &str, time: SystemTime) -> PathBuf {
        let path = self.folder.join(name);
        fs::write(&path, [0]).unwrap();
        touch(&path, time);
        path
    }

    fn cache(&self) -> CodeCache {
        CodeCache::new(self.folder.clone(), |error| panic!("{error}"))
    }

    fn open(&self, cache: CodeCache) -> Host {
        let (host, errors) = Host::new(
            self.engine.clone(),
            self.files.paths.clone(),
            &self.files.paths.keys().cloned().collect(),
            Limits::default(),
            Some(cache),
            |_| Ok(()),
            |_, _| {},
        );
        assert!(errors.is_empty(), "{errors:?}");
        host
    }

    fn answer(&self) -> u32 {
        wait(command(&self.open(self.cache()), &self.id)).unwrap()
    }
}

fn reporting_cache(folder: PathBuf) -> (CodeCache, mpsc::Receiver<ErrorKind>) {
    let (send, errors) = mpsc::channel();
    let cache = CodeCache::new(folder, move |error| send.send(error.kind()).unwrap());
    (cache, errors)
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    names
}

fn entry(key: &Key, code: &[u8]) -> Vec<u8> {
    let mut bytes = key.digest(code).to_vec();
    bytes.extend_from_slice(code);
    bytes
}

fn other_code(engine: &Engine) -> Vec<u8> {
    let other = wat::parse_str(PING.replace("42", "43")).unwrap();
    Component::from_binary(engine, &other)
        .unwrap()
        .serialize()
        .unwrap()
}

#[test]
fn the_second_start_does_not_compile() {
    let sample = Sample::new();
    assert_eq!(sample.answer(), 42);
    assert!(sample.path().is_file());
    assert_eq!(
        names(&sample.folder),
        [sample.key.name(), "lock".to_owned()]
    );

    let code = other_code(sample.engine.wasmtime());
    fs::write(sample.path(), entry(&sample.key, &code)).unwrap();
    assert_eq!(sample.answer(), 43);
}

#[test]
fn damage_and_foreign_entries_are_compiled_again() {
    let sample = Sample::new();
    assert_eq!(sample.answer(), 42);
    let path = sample.path();
    let good = fs::read(&path).unwrap();
    let mut last = good.clone();
    *last.last_mut().unwrap() ^= 1;
    let mut digest = good.clone();
    digest[0] ^= 1;
    let mut longer = good.clone();
    longer.push(0);
    let engine = sample.engine.wasmtime();
    let other = Key::new(engine, &[1; 32]);
    for bytes in [
        vec![],
        good[..31].to_vec(),
        good[..32].to_vec(),
        good[..good.len() / 2].to_vec(),
        last,
        digest,
        longer,
        entry(&other, &other_code(engine)),
        entry(&sample.key, b"text"),
    ] {
        fs::write(&path, bytes).unwrap();
        assert!(
            sample
                .cache()
                .read(engine, &sample.key, MAX_BYTES)
                .unwrap()
                .is_none()
        );
        assert_eq!(sample.answer(), 42);
        assert!(
            sample
                .cache()
                .read(engine, &sample.key, MAX_BYTES)
                .unwrap()
                .is_some()
        );
    }
}

#[test]
fn another_file_or_engine_has_its_own_entry() {
    let first = engine().unwrap();
    let name = Key::new(first.wasmtime(), &[0; 32]).name();
    assert_eq!(name.len(), 64);
    assert!(name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    assert_eq!(
        name,
        Key::new(engine().unwrap().wasmtime(), &[0; 32]).name()
    );
    assert_ne!(name, Key::new(first.wasmtime(), &[1; 32]).name());
    assert_ne!(name, Key::new(&Engine::default(), &[0; 32]).name());
    let version = |v| Key::for_version(first.wasmtime(), &[0; 32], v).name();
    assert_ne!(version("1.0.0"), version("1.0.1"));
    assert_eq!(name, version(env!("CARGO_PKG_VERSION")));
}

#[test]
fn the_read_limit_includes_the_digest() {
    assert_eq!(MAX_BYTES, 536_870_912);
    let sample = Sample::new();
    assert_eq!(sample.answer(), 42);
    let size = fs::metadata(sample.path()).unwrap().len();
    let cache = sample.cache();
    let read = |limit| cache.read(sample.engine.wasmtime(), &sample.key, limit);
    assert!(read(size).unwrap().is_some());
    assert_eq!(
        read(size - 1).err().unwrap().kind(),
        ErrorKind::FileTooLarge
    );
}

#[test]
fn an_oversized_entry_is_reported_and_replaced() {
    let sample = Sample::new();
    assert_eq!(sample.answer(), 42);
    let path = sample.path();
    let limit = fs::metadata(&path).unwrap().len();
    let bytes = fs::read(&sample.files.paths[&sample.id]).unwrap();
    let digest = Sha256::digest(&bytes).into();
    let engine = sample.engine.wasmtime();
    let (cache, errors) = reporting_cache(sample.folder.clone());

    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(limit + 1)
        .unwrap();
    cache.load(engine, &digest, &bytes, limit).unwrap();
    assert_eq!(
        errors.recv_timeout(Duration::ZERO),
        Ok(ErrorKind::FileTooLarge)
    );
    assert!(cache.read(engine, &sample.key, limit).unwrap().is_some());
}

#[test]
fn a_new_process_finds_the_entry() {
    const EXPECTED: &str = "ARGONE_TEST_CACHE_ENTRY";
    let mut sample = Sample::new();
    if let Some(expected) = env::var_os(EXPECTED) {
        let entry = PathBuf::from(expected);
        assert_eq!(entry.file_name().unwrap(), sample.key.name().as_str());
        sample.folder = entry.parent().unwrap().to_owned();
        let hit = sample
            .cache()
            .read(sample.engine.wasmtime(), &sample.key, MAX_BYTES)
            .unwrap();
        assert!(hit.is_some(), "cache miss for {}", entry.display());
        return;
    }

    assert_eq!(sample.answer(), 42);
    let log = sample.folder.with_extension("log");
    let output = File::create_new(&log).unwrap();
    let mut child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "host::code_cache::tests::a_new_process_finds_the_entry",
        ])
        .env(EXPECTED, sample.path())
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the cache reader did not finish in 30 seconds");
        }
        thread::sleep(Duration::from_millis(10));
    };
    let report = fs::read_to_string(log).unwrap();
    assert!(
        status.success() && report.contains("1 passed"),
        "{status}\n{report}"
    );
}

#[test]
fn a_refused_folder_is_neither_read_nor_written() {
    let sample = Sample::new();
    let relative = PathBuf::from("relative-code-cache");
    let (cache, errors) = reporting_cache(relative.clone());
    let result = cache.read(sample.engine.wasmtime(), &sample.key, MAX_BYTES);
    assert_eq!(result.err().unwrap().kind(), ErrorKind::InvalidInput);
    let host = sample.open(cache);
    for _ in 0..2 {
        assert_eq!(wait(command(&host, &sample.id)), Ok(42));
        host.stop(&sample.id);
    }
    assert_eq!(
        errors.recv_timeout(Duration::ZERO),
        Ok(ErrorKind::InvalidInput)
    );
    assert_eq!(
        errors.recv_timeout(Duration::ZERO),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert!(!relative.try_exists().unwrap());
}

#[test]
fn a_refused_folder_should_be_deleted() {
    let exe = env::current_exe().unwrap();
    let root = exe.ancestors().last().unwrap();
    let cache = CodeCache::new(root.to_owned(), |error| panic!("{error}"));
    let engine = engine().unwrap();
    let key = Key::new(engine.wasmtime(), &[0; 32]);
    let error = cache
        .read(engine.wasmtime(), &key, MAX_BYTES)
        .err()
        .unwrap();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    let message = error.to_string();
    assert!(message.contains("delete it"), "{message}");
    assert!(!message.contains("copy back"), "{message}");
}

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn touch(path: &Path, time: SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

#[test]
fn a_hit_renews_its_entry() {
    let sample = Sample::new();
    assert_eq!(sample.answer(), 42);
    let now = SystemTime::now();
    touch(&sample.path(), now - 30 * DAY);
    assert_eq!(sample.answer(), 42);
    assert!(fs::metadata(sample.path()).unwrap().modified().unwrap() > now - DAY);
}

#[test]
fn a_failed_renewal_still_uses_the_entry() {
    let sample = Sample::new();
    assert_eq!(sample.answer(), 42);
    let path = sample.path();
    let original = fs::metadata(&path).unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    let refused = File::options().write(true).open(&path).is_err();
    let (cache, errors) = reporting_cache(sample.folder.clone());
    let hit = cache.read(sample.engine.wasmtime(), &sample.key, MAX_BYTES);
    fs::set_permissions(&path, original).unwrap();
    assert!(hit.unwrap().is_some());
    if refused {
        assert_eq!(
            errors.recv_timeout(Duration::ZERO),
            Ok(ErrorKind::PermissionDenied)
        );
    }
}

#[test]
fn modules_of_one_window_take_turns() {
    within(move || {
        let sample = Sample::new();
        folder::create(&sample.folder, Contents::Rebuilt).unwrap();
        let cache = sample.cache();
        let turn = cache.saving.lock().unwrap();
        let lock = File::create_new(sample.folder.join("lock")).unwrap();
        lock.try_lock().unwrap();
        let start = Barrier::new(2);
        let (send, done) = mpsc::channel();
        thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                cache
                    .save(&sample.key, b"code", MAX_BYTES, |path| {
                        fs::remove_file(path)
                    })
                    .unwrap();
                send.send(()).unwrap();
            });
            start.wait();
            assert_eq!(
                done.recv_timeout(Duration::from_millis(200)),
                Err(mpsc::RecvTimeoutError::Timeout)
            );
            lock.unlock().unwrap();
            drop(turn);
        });
        assert_eq!(
            fs::read(sample.path()).unwrap(),
            entry(&sample.key, b"code")
        );
    });
}

#[test]
fn only_a_free_lock_lets_a_save_go_on() {
    assert!(acquired(Ok(())).unwrap());
    assert!(!acquired(Err(TryLockError::WouldBlock)).unwrap());
    let unsupported = TryLockError::Error(ErrorKind::Unsupported.into());
    assert_eq!(
        acquired(Err(unsupported)).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn a_deleted_cache_is_no_error() {
    let sample = Sample::new();
    let cache = sample.cache();
    cache
        .save(&sample.key, b"code", MAX_BYTES, |path| {
            fs::remove_file(path)
        })
        .unwrap();
    renew(&sample.path()).unwrap();
    assert!(
        cache
            .read(sample.engine.wasmtime(), &sample.key, MAX_BYTES)
            .unwrap()
            .is_none()
    );
    assert!(!sample.folder.try_exists().unwrap());
    assert_eq!(unless_missing(Ok(42)).unwrap(), 42);
    let denied = unless_missing::<()>(Err(ErrorKind::PermissionDenied.into()));
    assert_eq!(denied.unwrap_err().kind(), ErrorKind::PermissionDenied);
}

#[test]
fn a_save_never_waits_for_another_window() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    let old = "a".repeat(64);
    sample.add_file(&old, SystemTime::now() - 31 * DAY);
    let lock = File::create_new(sample.folder.join("lock")).unwrap();
    lock.try_lock().unwrap();
    let (cache, errors) = reporting_cache(sample.folder.clone());
    let host = sample.open(cache);
    assert_eq!(wait(command(&host, &sample.id)), Ok(42));
    assert_eq!(
        errors.recv_timeout(Duration::ZERO),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    assert_eq!(names(&sample.folder), [old, "lock".to_owned()]);

    lock.unlock().unwrap();
    assert_eq!(sample.answer(), 42);
    assert_eq!(
        names(&sample.folder),
        [sample.key.name(), "lock".to_owned()]
    );
}

#[test]
fn a_failed_lock_is_reported_and_nothing_is_saved() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    fs::create_dir(sample.folder.join("lock")).unwrap();
    let (cache, errors) = reporting_cache(sample.folder.clone());
    let host = sample.open(cache);
    assert_eq!(wait(command(&host, &sample.id)), Ok(42));
    assert!(errors.recv_timeout(Duration::ZERO).is_ok());
    assert_eq!(
        errors.recv_timeout(Duration::ZERO),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!(names(&sample.folder), ["lock"]);
}

#[test]
fn a_leftover_draft_is_replaced() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    let code = other_code(sample.engine.wasmtime());
    let larger = vec![7; 32 + code.len() + 1];
    let other = sample.folder.join("other");
    fs::write(&other, &larger).unwrap();
    let draft = sample.folder.join("draft");
    fs::hard_link(&other, &draft).unwrap();
    sample.cache().write(&sample.key, &code, MAX_BYTES).unwrap();
    assert_eq!(fs::read(sample.path()).unwrap(), entry(&sample.key, &code));
    assert!(!draft.try_exists().unwrap());
    assert_eq!(fs::read(other).unwrap(), larger);
}

#[test]
fn an_open_entry_can_be_replaced_and_removed() {
    let sample = Sample::new();
    let cache = sample.cache();
    cache.write(&sample.key, b"old", MAX_BYTES).unwrap();
    let mut reader = File::open(sample.path()).unwrap();
    cache.write(&sample.key, b"new", MAX_BYTES).unwrap();
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, entry(&sample.key, b"old"));
    drop(reader);

    let mut reader = File::open(sample.path()).unwrap();
    let other = Key::new(sample.engine.wasmtime(), &[1; 32]);
    cache.write(&other, b"code", 36).unwrap();
    bytes.clear();
    reader.read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, entry(&sample.key, b"new"));
    drop(reader);
    assert_eq!(names(&sample.folder), [other.name(), "lock".to_owned()]);
}

#[test]
fn a_failed_rename_removes_the_draft() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    fs::create_dir(sample.path()).unwrap();
    let file = sample.path().join("notes");
    fs::write(&file, b"keep").unwrap();
    let cache = sample.cache();
    assert!(cache.write(&sample.key, b"code", MAX_BYTES).is_err());
    assert_eq!(fs::read(file).unwrap(), b"keep");
    assert_eq!(
        names(&sample.folder),
        [sample.key.name(), "lock".to_owned()]
    );

    let other = Key::new(sample.engine.wasmtime(), &[1; 32]);
    cache.write(&other, b"next", MAX_BYTES).unwrap();
    assert_eq!(
        fs::read(sample.folder.join(other.name())).unwrap(),
        entry(&other, b"next")
    );
}

#[test]
fn a_folder_deleted_during_cleanup_stays_gone() {
    within(move || {
        let sample = Sample::new();
        let cache = sample.cache();
        cache
            .trim(&sample.path(), MAX_BYTES, |path| fs::remove_file(path))
            .unwrap();
        cache
            .save(&sample.key, b"code", MAX_BYTES, |path| {
                fs::remove_file(path)
            })
            .unwrap();
        assert!(!sample.folder.try_exists().unwrap());
    });
}

#[test]
fn trim_reports_a_file_in_place_of_the_folder() {
    let sample = Sample::new();
    fs::write(&sample.folder, b"file").unwrap();
    let result = sample
        .cache()
        .trim(&sample.path(), MAX_BYTES, |path| fs::remove_file(path));
    assert!(result.is_err());
}

#[test]
fn a_scan_keeps_the_first_error_except_for_missing_entries() {
    let mut first = None;
    record_scan_error(&mut first, ErrorKind::NotFound.into());
    assert!(first.is_none());

    record_scan_error(&mut first, ErrorKind::PermissionDenied.into());
    assert_eq!(first.as_ref().unwrap().kind(), ErrorKind::PermissionDenied);

    record_scan_error(&mut first, ErrorKind::Other.into());
    assert_eq!(first.unwrap().kind(), ErrorKind::PermissionDenied);
}

#[test]
fn a_save_cleans_up_other_old_entries_and_returns_the_first_error() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    let now = SystemTime::now();
    let oldest = sample.add_file(&"a".repeat(64), now - 33 * DAY);
    let next = sample.add_file(&"b".repeat(64), now - 32 * DAY);
    let last = sample.add_file(&"c".repeat(64), now - 31 * DAY);
    let result = sample
        .cache()
        .save(&sample.key, b"code", MAX_BYTES, |path| {
            if path == oldest {
                Err(ErrorKind::PermissionDenied.into())
            } else if path == last {
                Err(ErrorKind::Other.into())
            } else {
                fs::remove_file(path)
            }
        });
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert!(oldest.is_file());
    assert!(!next.try_exists().unwrap());
    assert!(last.is_file());
    assert!(sample.path().is_file());
}

#[test]
fn an_entry_that_cannot_be_removed_still_counts_toward_the_limit() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    let now = SystemTime::now();
    let oldest = sample.add_file(&"a".repeat(64), now - 3 * DAY);
    let next = sample.add_file(&"b".repeat(64), now - 2 * DAY);
    let last = sample.add_file(&"c".repeat(64), now - DAY);
    let result = sample.cache().trim(&sample.path(), 2, |path| {
        if path == oldest {
            Err(ErrorKind::PermissionDenied.into())
        } else {
            fs::remove_file(path)
        }
    });
    assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
    assert!(oldest.is_file());
    assert!(!next.try_exists().unwrap());
    assert!(last.is_file());
}

#[test]
fn a_concurrent_removal_frees_space_without_an_error() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    let now = SystemTime::now();
    let oldest = sample.add_file(&"a".repeat(64), now - 2 * DAY);
    let next = sample.add_file(&"b".repeat(64), now - DAY);
    sample
        .cache()
        .trim(&sample.path(), 1, |path| {
            if path == oldest {
                fs::remove_file(path)?;
            }
            fs::remove_file(path)
        })
        .unwrap();
    assert!(!oldest.try_exists().unwrap());
    assert!(next.is_file());
}

#[test]
fn old_entries_go_first_and_other_files_stay() {
    let sample = Sample::new();
    let cache = sample.cache();
    let folder = &sample.folder;
    let key = &sample.key;
    let code = other_code(sample.engine.wasmtime());
    let size = 32 + code.len() as u64;
    cache.write(key, &code, size - 1).unwrap();
    assert!(!sample.path().try_exists().unwrap());

    folder::create(folder, Contents::Rebuilt).unwrap();
    let now = SystemTime::now();
    let old = sample.add_file(&"a".repeat(64), now - 31 * DAY);
    let recent = sample.add_file(&"b".repeat(64), now - 29 * DAY);
    let future = sample.add_file(&"c".repeat(64), now + DAY);
    let subfolder = folder.join("d".repeat(64));
    fs::create_dir(&subfolder).unwrap();
    let other = [
        "notes.txt".to_owned(),
        "E".repeat(64),
        "g".repeat(64),
        "1".repeat(63),
        format!("{:064x}.0.new", 1),
        format!("{:064x}.old", 2),
        format!("{:064x}..new", 3),
        format!("{:064x}.x.new", 4),
    ]
    .map(|name| sample.add_file(&name, now - 31 * DAY));

    cache.write(key, &code, MAX_BYTES).unwrap();
    assert!(!old.try_exists().unwrap());
    assert!(recent.is_file());
    assert!(future.is_file());
    assert!(sample.path().is_file());

    cache.write(key, &code, size + 1).unwrap();
    assert!(!recent.try_exists().unwrap());
    assert!(future.is_file());
    assert!(sample.path().is_file());

    cache.write(key, &code, size).unwrap();
    assert!(!future.try_exists().unwrap());
    assert_eq!(fs::read(sample.path()).unwrap(), entry(key, &code));
    assert!(subfolder.is_dir());
    for path in other {
        assert_eq!(fs::read(&path).unwrap(), [0], "{}", path.display());
    }
}

#[test]
fn a_saved_entry_cannot_start_a_changed_file() {
    let mut sample = Sample::new();
    assert_eq!(sample.answer(), 42);
    let host = sample.open(sample.cache());
    sample.files.add("sample", &PING.replace("42", "43"));
    assert_eq!(
        wait(command(&host, &sample.id)),
        Err(crate::host::RequestError::Unavailable)
    );
}
