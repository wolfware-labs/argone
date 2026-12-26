//! Runs one reused crate's entry point, chosen by the first argument.

use std::fmt::Debug;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ide_core::NullSink;
use ide_jsonrpc::{Handler, Peer, framing};
use ide_search::{FileMask, SearchQuery, TextSource, WordQuery};
use ide_vcs::Repo;
use ide_vfs::Watcher;
use serde_json::{Value, json};

struct Quiet;

impl Handler for Quiet {
    fn on_notification(&self, _: &str, _: Value) {}

    fn on_request(&self, _: &str, _: Value) -> Result<Value, (i64, String)> {
        Ok(Value::Null)
    }
}

fn main() {
    let root = Path::new("/project");
    let project = || json!({"kind": "project"});
    let overlay = |_: &Path| None;
    let cancel = Default::default();
    let search = |scope| {
        ide_search::search(root, &query(scope), &overlay, &cancel, &|_| {})
            .map(|summary| summary.matches)
    };
    let list = |scope| {
        let mask = FileMask::new(&[], &[])?;
        ide_search::scope_files(root, &query(scope).scope, &mask, None, &cancel).map(|files| {
            files
                .into_iter()
                .map(|file| file.rel_path)
                .collect::<Vec<_>>()
        })
    };
    match std::env::args().nth(1).as_deref() {
        Some("match-text") => show(ide_search::match_ranges("a needle", &query(project()))),
        Some("search-files") => show(search(project())),
        Some("search-one-file") => show(search(json!({"kind": "files", "paths": ["a.txt"]}))),
        Some("search-filtered") => show(
            ide_search::search_filtered(root, &query(project()), None, &overlay, &cancel, &|_| {})
                .map(|summary| summary.matches),
        ),
        Some("search-in-context") => show(
            ide_search::search_in_context(
                root,
                &query(project()),
                None,
                None,
                TextSource::detected(&overlay),
                &cancel,
                &|_| {},
            )
            .map(|summary| summary.matches),
        ),
        Some("list-scope") => show(list(project())),
        Some("list-named-files") => show(list(
            json!({"kind": "files", "paths": ["a.txt", "gone.txt"]}),
        )),
        Some("find-word") => {
            let word = WordQuery {
                word: "needle".into(),
                dir: ".".into(),
                exclude: Vec::new(),
                limit: 10,
            };
            show(
                ide_search::files_with_word(root, &word, None, &overlay, &cancel)
                    .map(|found| found.files),
            );
        }
        Some("walk-folder") => {
            let files = AtomicUsize::new(0);
            ide_vfs::walk_files(root, &[], |_| {
                files.fetch_add(1, Ordering::Relaxed);
            });
            println!("{} files", files.into_inner());
        }
        Some("read-file") => show(ide_vfs::load_text(&root.join("a.txt")).map(|file| file.text)),
        Some("list-folder") => show(ide_vfs::read_dir(root, &[]).map(|entries| {
            entries
                .into_iter()
                .map(|entry| entry.name)
                .collect::<Vec<_>>()
        })),
        Some("delete-file") => show(ide_vfs::delete(&root.join("a.txt"))),
        Some("watch-files") => show(
            Watcher::start(root, vec![], Arc::new(NullSink), Box::new(|_| {})).map(|_| "watching"),
        ),
        Some("frame-message") => block_on(async {
            let mut bytes = Vec::new();
            framing::write_message(&mut bytes, br#"{"id":1}"#)
                .await
                .unwrap();
            let message = framing::read_message(&mut bytes.as_slice()).await;
            show(message.map(|body| body.map(|body| String::from_utf8(body).unwrap())));
        }),
        Some("connect-server") => block_on(async {
            let (stream, _server) = tokio::io::duplex(64);
            let (reader, writer) = tokio::io::split(stream);
            Peer::connect(reader, writer, Arc::new(Quiet));
        }),
        Some("read-head") => show(repo(root).head().map(|(branch, _)| branch)),
        Some("read-status") => show(repo(root).status().map(|files| files.len())),
        Some("start-process") => show(Command::new("git").spawn().map(|_| "started")),
        Some("start-thread") => show(std::thread::Builder::new().spawn(|| ()).map(|_| "started")),
        case => panic!("unknown case {case:?}"),
    }
}

fn show<T: Debug, E: Debug>(result: Result<T, E>) {
    println!("{result:?}");
}

fn block_on(work: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(work);
}

fn repo(root: &Path) -> Repo {
    Repo::discover(root).unwrap().unwrap()
}

fn query(scope: Value) -> SearchQuery {
    serde_json::from_value(json!({
        "pattern": "needle", "isRegex": false, "caseSensitive": true, "wholeWord": false,
        "include": [], "exclude": [], "scope": scope, "maxMatches": 0
    }))
    .unwrap()
}
