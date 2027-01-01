//! Build Rust guests once and compile them before timing a request.

use super::{Files, without_caller};
use crate::host::{Answer, Host, Limits, Source, engine};
use argone_policy::module::ModuleId;
use futures_executor::block_on;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const BUILD_LIMIT: Duration = Duration::from_secs(120);
const TARGET: &str = "wasm32-wasip3";

pub const COMMANDS: &str = r#"
id = "test.commands"
name = "Commands"
version = "1.0.0"
interface = "0.1.0"
commands = [
    { id = "count", label = "Count", requires = [], reveals = [] },
    { id = "fail", label = "Fail", requires = [], reveals = [] },
    { id = "panic", label = "Panic", requires = [], reveals = [] },
    { id = "keep", label = "Keep", requires = [], reveals = [] },
    { id = "use-kept", label = "Use kept", requires = [], reveals = [] },
    { id = "copy", label = "Copy", requires = [], reveals = [] },
    { id = "begin", label = "Begin", requires = [], reveals = [] },
]
"#;

pub const TABS: &str = r#"
id = "test.tabs"
name = "Tabs"
version = "1.0.0"
interface = "0.1.0"
commands = [
    { id = "open", label = "Open", requires = [], reveals = [] },
    { id = "rename", label = "Rename", requires = [], reveals = [] },
    { id = "mark", label = "Mark", requires = [], reveals = [] },
    { id = "unmark", label = "Unmark", requires = [], reveals = [] },
    { id = "close", label = "Close", requires = [], reveals = [] },
    { id = "unknown", label = "Unknown", requires = [], reveals = [] },
    { id = "panic", label = "Panic", requires = [], reveals = [] },
    { id = "update", label = "Update", requires = [], reveals = [] },
    { id = "fill", label = "Fill", requires = [], reveals = [] },
    { id = "last", label = "Last", requires = [], reveals = [] },
    { id = "hundred", label = "Hundred", requires = [], reveals = [] },
    { id = "extra", label = "Extra", requires = [], reveals = [] },
    { id = "many", label = "Many", requires = [], reveals = [] },
    { id = "crash", label = "Crash", requires = [], reveals = [] },
    { id = "hold", label = "Hold", requires = [], reveals = [] },
    { id = "wake", label = "Wake", requires = [], reveals = [] },
]
"#;

pub fn guest(name: &str) -> Vec<u8> {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    let folder = BUILT.get_or_init(|| {
        let target = std::env::current_exe().unwrap().with_file_name("guests");
        let mut cargo = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args(["build", "--release", "--locked", "-p", "argone-guests"])
            .args(["-p", "argone-sample", "--lib", "--bins", "--examples"])
            .args(["--target", TARGET, "--target-dir"])
            .arg(&target)
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .env_remove("RUSTC_WRAPPER")
            .env_remove("RUSTC_WORKSPACE_WRAPPER")
            .spawn()
            .unwrap();
        let start = Instant::now();
        loop {
            if let Some(status) = cargo.try_wait().unwrap() {
                assert!(status.success(), "guest build failed: {status}");
                break;
            }
            if start.elapsed() >= BUILD_LIMIT {
                let _ = cargo.kill();
                let _ = cargo.wait();
                panic!("guest build timed out");
            }
            thread::sleep(Duration::from_millis(20));
        }
        target.join(TARGET).join("release")
    });
    let file = format!("{name}.wasm");
    match fs::read(folder.join(&file)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::read(folder.join("examples").join(file)).unwrap()
        }
        result => result.unwrap(),
    }
}

pub fn has_saved_code(folder: &Path) -> bool {
    fs::read_dir(folder).unwrap().any(|entry| {
        let entry = entry.unwrap();
        let name = entry.file_name();
        let bytes = name.as_encoded_bytes();
        bytes.len() == 64
            && bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && entry.file_type().unwrap().is_file()
    })
}

impl Files {
    pub fn add_guest(&mut self, name: &str) -> ModuleId {
        let id = self.add_bytes(name, &guest(name), &[]);
        self.warm_guest(&id, name);
        id
    }

    pub fn add_plugin(&mut self, name: &str, manifest: &str) -> ModuleId {
        self.add_component(name, &guest(name), manifest)
    }

    pub fn add_component(&mut self, name: &str, bytes: &[u8], manifest: &str) -> ModuleId {
        let id = self.add_packed(bytes, manifest);
        self.warm_guest(&id, name);
        id
    }

    pub fn warm_guest(&mut self, id: &ModuleId, name: impl AsRef<Path>) {
        let folder = std::env::current_exe()
            .unwrap()
            .with_file_name("guest-code")
            .join(name);
        self.code.get_or_insert(folder);
        self.compile_guest(id);
        let saved = has_saved_code(self.code.as_ref().unwrap());
        assert!(saved, "no compiled code for {id}");
    }

    fn compile_guest(&self, id: &ModuleId) {
        static WARMING: Mutex<()> = Mutex::new(());
        let _turn = WARMING.lock().unwrap();
        let (host, _) = self.open(engine().unwrap(), Limits::default(), |_| Ok(()));
        let noop = without_caller(Box::new(|_, _| Box::pin(async { Ok(((), 0)) })));
        let answer = host.request(id, Source::User, 0, noop);
        let (send, receive) = mpsc::channel();
        thread::spawn(move || {
            let _ = send.send(block_on(answer));
        });
        // A refused import still leaves compiled code in the cache.
        let _ = receive.recv_timeout(BUILD_LIMIT).unwrap();
    }
}

#[test]
#[should_panic(expected = "no compiled code for test.exit")]
fn a_skipped_warm_up_is_reported() {
    use argone_policy::folder::{self, Contents};

    let mut files = Files::new();
    let id = files.add_bytes("exit", &guest("exit"), &[]);
    let folder = files.paths[&id].with_file_name("code");
    folder::create(&folder, Contents::Rebuilt).unwrap();
    let lock = fs::File::create_new(folder.join("lock")).unwrap();
    lock.try_lock().unwrap();
    files.warm_guest(&id, folder);
}

pub fn run_guest(host: &Host, id: &ModuleId) -> Answer<()> {
    let run = without_caller(Box::new(|accessor, instance| {
        Box::pin(async move {
            let run = accessor.with(|mut cx| {
                let interface = instance
                    .get_export_index(&mut cx, None, "wasi:cli/run@0.3.0")
                    .unwrap();
                let run = instance
                    .get_export_index(&mut cx, Some(&interface), "run")
                    .unwrap();
                instance.get_typed_func::<(), (Result<(), ()>,)>(cx, &run)
            })?;
            let (status,) = run.call_concurrent(accessor, ()).await?;
            wasmtime::ensure!(status.is_ok(), "guest returned an error");
            Ok(((), 0))
        })
    }));
    host.request(id, Source::User, 0, run)
}

pub fn random_component(requested: u64) -> String {
    format!(
        r#"(component
            (import "wasi:random/random@0.3.0" (instance $random
                (export "get-random-bytes" (func (param "max-len" u64) (result (list u8))))))
            (alias export $random "get-random-bytes" (func $bytes))
            (core module $storage
                (memory (export "memory") 2)
                (func (export "allocate") (param i32 i32 i32 i32) (result i32) i32.const 8))
            (core instance $storage (instantiate $storage))
            (alias core export $storage "memory" (core memory $memory))
            (alias core export $storage "allocate" (core func $allocate))
            (core func $bytes (canon lower (func $bytes)
                (memory $memory) (realloc $allocate)))
            (core module $m
                (import "" "memory" (memory 2))
                (import "" "bytes" (func $bytes (param i64 i32)))
                (func (export "ping") (result i32)
                    (call $bytes (i64.const {requested}) (i32.const 0))
                    (i32.load (i32.const 4))))
            (core instance $i (instantiate $m (with "" (instance
                (export "memory" (memory $memory))
                (export "bytes" (func $bytes))))))
            (func (export "ping") (result u32) (canon lift (core func $i "ping"))))"#
    )
}
