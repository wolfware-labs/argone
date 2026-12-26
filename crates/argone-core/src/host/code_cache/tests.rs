//! Check saved components through module starts and the cache on disk.

use super::{CodeCache, Key, MAX_BYTES};
use crate::host::tests::support::{Files, PING, command, wait};
use crate::host::{Host, Limits, TimedEngine, engine};
use argone_policy::folder::{self, Contents};
use argone_policy::module::ModuleId;
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime};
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
    assert_eq!(fs::read_dir(&sample.folder).unwrap().count(), 1);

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
        assert!(sample.cache().read(engine, &sample.key).unwrap().is_none());
        assert_eq!(sample.answer(), 42);
        assert!(sample.cache().read(engine, &sample.key).unwrap().is_some());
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
}

#[test]
fn a_new_process_finds_the_entry() {
    const EXPECTED: &str = "ARGONE_TEST_CACHE_ENTRY";
    let name = Key::new(engine().unwrap().wasmtime(), &[2; 32]).name();
    if let Some(expected) = env::var_os(EXPECTED) {
        assert_eq!(expected, name.as_str());
        return;
    }
    let output = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            "host::code_cache::tests::a_new_process_finds_the_entry",
        ])
        .env(EXPECTED, name)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_refused_folder_is_neither_read_nor_written() {
    let sample = Sample::new();
    let relative = PathBuf::from("relative-code-cache");
    let (send, errors) = mpsc::channel();
    let cache = CodeCache::new(relative.clone(), move |error| {
        send.send(error.kind()).unwrap()
    });
    let result = cache.read(sample.engine.wasmtime(), &sample.key);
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
    let error = cache.read(engine.wasmtime(), &key).err().unwrap();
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
    let (send, errors) = mpsc::channel();
    let cache = CodeCache::new(sample.folder.clone(), move |error| {
        send.send(error.kind()).unwrap()
    });
    let hit = cache.read(sample.engine.wasmtime(), &sample.key);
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
fn a_leftover_draft_does_not_block_a_write() {
    let sample = Sample::new();
    folder::create(&sample.folder, Contents::Rebuilt).unwrap();
    let drafts = ["0.new", "1.new"].map(|suffix| sample.path().with_added_extension(suffix));
    for path in &drafts {
        fs::write(path, b"unfinished").unwrap();
    }
    assert_eq!(sample.answer(), 42);
    assert!(
        sample
            .cache()
            .read(sample.engine.wasmtime(), &sample.key)
            .unwrap()
            .is_some()
    );
    for path in &drafts {
        assert_eq!(fs::read(path).unwrap(), b"unfinished");
    }
    assert_eq!(fs::read_dir(&sample.folder).unwrap().count(), 3);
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
    let add = |name: &str, time| {
        let path = folder.join(name);
        fs::write(&path, [0]).unwrap();
        touch(&path, time);
        path
    };
    let old = add(&"a".repeat(64), now - 31 * DAY);
    let draft = add(&format!("{:064x}.0.new", 1), now - 31 * DAY);
    let recent = add(&"b".repeat(64), now - 29 * DAY);
    let future = add(&"c".repeat(64), now + DAY);
    let other = [
        "notes.txt".to_owned(),
        "A".repeat(64),
        "1".repeat(63),
        format!("{:064x}.old", 2),
    ]
    .map(|name| add(&name, now - 31 * DAY));

    cache.write(key, &code, MAX_BYTES).unwrap();
    assert!(!old.try_exists().unwrap());
    assert!(!draft.try_exists().unwrap());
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
    for path in other {
        assert_eq!(fs::read(path).unwrap(), [0]);
    }
}

#[test]
fn windows_can_write_and_read_at_once() {
    let sample = Sample::new();
    let engine = sample.engine.wasmtime();
    let code = other_code(engine);
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let cache = sample.cache();
                for _ in 0..20 {
                    cache.write(&sample.key, &code, MAX_BYTES).unwrap();
                    assert!(cache.read(engine, &sample.key).unwrap().is_some());
                }
            });
        }
    });
    assert_eq!(fs::read_dir(&sample.folder).unwrap().count(), 1);
    assert_eq!(fs::read(sample.path()).unwrap(), entry(&sample.key, &code));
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
