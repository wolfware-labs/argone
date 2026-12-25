//! Runs each reused crate inside WASI with one project folder and nothing else.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;

use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Engine, Store};
use wasmtime_wasi::p2::bindings::sync::Command as Guest;
use wasmtime_wasi::p2::{add_to_linker_sync, pipe::MemoryOutputPipe};
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

static GUEST: LazyLock<(Engine, Component)> = LazyLock::new(|| {
    let engine = Engine::default();
    let file = std::env::var_os("REUSED_CRATES_GUEST").expect("REUSED_CRATES_GUEST is not set");
    let component = Component::from_file(&engine, file).unwrap();
    (engine, component)
});

struct State {
    ctx: WasiCtx,
    table: ResourceTable,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.ctx,
            table: &mut self.table,
        }
    }
}

fn case_folder(case: &str) -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join(case)
}

/// Whether the guest ended normally, and what it wrote.
fn run(case: &str) -> (bool, String) {
    let folder = case_folder(case);
    if folder.exists() {
        fs::remove_dir_all(&folder).unwrap();
    }
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("a.txt"), "a needle").unwrap();
    let made = Command::new("git")
        .args(["init", "--quiet", "--initial-branch", "main"])
        .arg(&folder)
        .status()
        .unwrap();
    assert!(made.success());

    let (engine, component) = &*GUEST;
    let mut linker = Linker::new(engine);
    add_to_linker_sync(&mut linker).unwrap();
    let output = MemoryOutputPipe::new(1 << 16);
    let ctx = WasiCtxBuilder::new()
        .args(&["guest", case])
        .stdout(output.clone())
        .stderr(output.clone())
        .preopened_dir(&folder, "/project", FsPerms::ReadWrite)
        .unwrap()
        .build();
    let state = State {
        ctx,
        table: ResourceTable::new(),
    };
    let mut store = Store::new(engine, state);
    let guest = Guest::instantiate(&mut store, component, &linker).unwrap();
    let ended = matches!(guest.wasi_cli_run().call_run(&mut store), Ok(Ok(())));
    let output = String::from_utf8(output.contents().to_vec()).unwrap();
    println!("{case}: ended normally: {ended}\n{output}");
    (ended, output.trim().to_owned())
}

#[track_caller]
fn prints(case: &str, expected: &str) {
    assert_eq!(run(case), (true, expected.to_owned()));
}

#[track_caller]
fn refuses(case: &str, reason: &str) {
    let (ended, output) = run(case);
    assert!(
        ended && output.starts_with("Err(") && output.contains(reason),
        "{output}"
    );
}

#[test]
fn matches_text() {
    prints("match-text", "Ok([(2, 8)])");
}

#[test]
fn reads_a_file() {
    prints("read-file", r#"Ok("a needle")"#);
}

#[test]
fn lists_a_folder() {
    prints("list-folder", r#"Ok([".git", "a.txt"])"#);
}

#[test]
fn delete_skips_the_trash() {
    let case = "delete-file";
    prints(case, "Ok(())");
    assert!(!case_folder(case).join("a.txt").try_exists().unwrap());
}

#[test]
fn reads_the_branch() {
    prints("read-head", r#"Ok(Some("main"))"#);
}

#[test]
fn frames_a_message() {
    prints("frame-message", r#"Ok(Some("{\"id\":1}"))"#);
}

#[test]
fn folder_search_misses_the_match() {
    prints("search-files", "Ok(0)");
}

#[test]
fn file_search_misses_the_match() {
    prints("search-one-file", "Ok(0)");
}

#[test]
fn filtered_search_misses_the_match() {
    prints("search-filtered", "Ok(0)");
}

#[test]
fn context_search_misses_the_match() {
    prints("search-in-context", "Ok(0)");
}

#[test]
fn scope_listing_finds_no_files() {
    prints("list-scope", "Ok([])");
}

#[test]
fn scope_listing_keeps_only_a_missing_file() {
    prints("list-named-files", r#"Ok(["gone.txt"])"#);
}

#[test]
fn word_search_finds_no_files() {
    prints("find-word", "Ok([])");
}

#[test]
fn folder_walk_finds_no_files() {
    prints("walk-folder", "0 files");
}

#[test]
fn cannot_watch_files() {
    refuses("watch-files", "cannot start file watcher");
}

#[test]
fn server_connection_panics() {
    let (ended, output) = run("connect-server");
    assert!(
        !ended && output.contains("spawn jsonrpc notification thread"),
        "{output}"
    );
}

#[test]
fn status_needs_the_git_program() {
    refuses("read-status", "git executable not found");
}

#[test]
fn cannot_start_a_process() {
    refuses("start-process", "Unsupported");
}

#[test]
fn cannot_start_a_thread() {
    refuses("start-thread", "Unsupported");
}
