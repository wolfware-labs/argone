//! Build Rust guests once and compile them before timing a request.

use super::routes::NETWORK;
use super::{Files, in_background, while_changing, without_caller};
use crate::host::{Answer, Host, Limits, Source, engine};
use argone_policy::module::ModuleId;
use futures_executor::block_on;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Duration;

/// The longest wait for one step of a build. Each step takes longer on a busy machine.
const STEP_LIMIT: Duration = Duration::from_secs(300);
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

pub fn publisher(guarded: bool) -> String {
    let needs = if guarded { &[NETWORK][..] } else { &[] };
    let mut manifest = format!(
        r#"
id = "test.publisher"
name = "Publisher"
version = "1.0.0"
interface = "0.1.0"
capabilities = {needs:?}
events = [{{ name = "argone:test/changed@0.1", requires = {needs:?}, reveals = [] }}]
"#
    );
    for command in [
        "edit", "hold", "close", "refuse", "trap", "exact", "over", "list",
    ] {
        manifest.push_str(&format!(
            "[[commands]]\nid='{command}'\nlabel='{command}'\nrequires=[]\nreveals=[]\n"
        ));
    }
    manifest
}

pub fn subscriber(name: &str, guarded: bool) -> String {
    let needs = if guarded { &[NETWORK][..] } else { &[] };
    format!(
        r#"
id = "test.{name}"
name = "Subscriber"
version = "1.0.0"
interface = "0.1.0"
capabilities = {needs:?}
subscriptions = ["argone:test/changed@0.1"]
commands = [{{ id = "received", label = "Received", requires = [], reveals = [] }}]
"#
    )
}

pub fn guest(name: &str) -> Vec<u8> {
    static BUILT: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    let folder = BUILT
        .get_or_init(build)
        .as_ref()
        .unwrap_or_else(|error| panic!("{error}"));
    let file = format!("{name}.wasm");
    match fs::read(folder.join(&file)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::read(folder.join("examples").join(file)).unwrap()
        }
        result => result.unwrap(),
    }
}

fn build() -> Result<PathBuf, String> {
    let target = std::env::current_exe().unwrap().with_file_name("guests");
    let cargo = stoppable(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["build", "--release", "--locked", "-p", "argone-guests"])
        .args(["-p", "argone-sample", "--lib", "--bins", "--examples"])
        .args(["--message-format", "json-render-diagnostics"])
        .args(["--target", TARGET, "--target-dir"])
        .arg(&target)
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTC_WRAPPER")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    finish(cargo, STEP_LIMIT)?;
    Ok(target.join(TARGET).join("release"))
}

/// Closing the pipe ends the group when `finish` gives up or the test process exits.
/// Ctrl+C does not reach the group itself.
#[cfg(unix)]
fn stoppable(program: &str) -> Command {
    use std::os::unix::process::CommandExt;

    // The shell becomes `program`. Its background job waits for the pipe to close.
    const SCRIPT: &str = r#"
        exec 3<&0 </dev/null
        { read -r _ <&3; kill -s KILL 0; } >/dev/null 2>&1 &
        exec "$@" 3<&-
    "#;
    let mut command = Command::new("sh");
    command
        .args(["-c", SCRIPT, "sh", program])
        .stdin(Stdio::piped())
        .process_group(0);
    command
}

/// Cargo's job object ends its children with it, and Ctrl+C reaches every process of the console.
#[cfg(not(unix))]
fn stoppable(program: &str) -> Command {
    Command::new(program)
}

/// Cargo prints a line for each finished step, so a slow build goes on and a hung one ends.
fn finish(mut cargo: Child, limit: Duration) -> Result<(), String> {
    let output = BufReader::new(cargo.stdout.take().unwrap());
    let steps = Arc::new(AtomicUsize::new(0));
    let finished = steps.clone();
    thread::spawn(move || {
        for _ in output.split(b'\n').map_while(Result::ok) {
            finished.fetch_add(1, Ordering::Relaxed);
        }
    });
    let poll = || {
        thread::sleep(Duration::from_millis(20));
        cargo.try_wait().unwrap()
    };
    match while_changing(limit, poll, || steps.load(Ordering::Relaxed)) {
        Some(status) if status.success() => Ok(()),
        Some(status) => Err(format!("guest build failed: {status}")),
        None => {
            let _ = cargo.kill();
            // Waiting closes stdin, which ends the rest of the group.
            let _ = cargo.wait();
            Err(format!("guest build made no progress for {limit:?}"))
        }
    }
}

#[test]
fn a_hung_build_is_stopped() {
    // Without a file, rustc waits for source text.
    let mut rustc = Command::new("rustc")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let open = rustc.stdin.take().unwrap();
    let error = finish(rustc, Duration::ZERO).unwrap_err();
    assert_eq!(error, "guest build made no progress for 0ns");
    // On Windows, a second process that rustup starts can keep the pipe open.
    #[cfg(unix)]
    assert!(std::io::Write::write_all(&mut &open, b"x").is_err());
    drop(open);
}

#[test]
fn a_failed_build_is_reported() {
    let rustc = stoppable("rustc")
        .arg("--unknown")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let error = finish(rustc, STEP_LIMIT).unwrap_err();
    assert!(error.starts_with("guest build failed: "), "{error}");
}

#[cfg(unix)]
#[test]
fn a_hung_compiler_ends_with_its_build() {
    use std::io::Read;

    let stop: fn(Child) = |build| drop(finish(build, Duration::ZERO).unwrap_err());
    // An interrupted test run closes the same pipe, and kills nothing itself.
    let interrupt: fn(Child) = drop;
    for end in [stop, interrupt] {
        let mut build = stoppable("sh")
            .args(["-c", "sleep 120 & echo started >&2; wait"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut errors = build.stderr.take().unwrap();
        errors.read_exact(&mut [0; 8]).unwrap();
        end(build);
        // The pipe ends when the last process that holds it does.
        let ended = in_background(move || errors.read_to_end(&mut Vec::new()).unwrap());
        ended.recv_timeout(super::WAIT).unwrap();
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
        // A refused import still leaves compiled code in the cache.
        let _ = in_background(move || block_on(answer))
            .recv_timeout(STEP_LIMIT)
            .unwrap_or_else(|error| panic!("compiling {id}: {error}"));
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
