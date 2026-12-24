//! Measure reads, refreshes and updates of a shared store.

use std::fs;
use std::hint::black_box;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use argone_policy::store::{MAX_BYTES, Store, read, watch};
use toml_edit::value;

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn main() -> io::Result<()> {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("store-bench");
    fs::create_dir_all(&folder)?;
    let path = folder.join("settings.toml");
    let text: String = (0..200).map(|i| format!("k{i} = {i}\n")).collect();
    fs::write(&path, &text)?;

    let first = || {
        let mut store = Store::new(black_box(path.clone()));
        store.refresh().expect("read the benchmark store");
        store
    };
    let mut reader = first();
    assert_eq!(reader.document().len(), 200);
    assert!(!reader.refresh()?);
    bench::measure("store.refresh.first", 500, first)?;
    bench::measure("store.refresh.same", 10_000, || {
        black_box(&mut reader).refresh().expect("check the store")
    })?;

    let mut copies: Vec<_> = (0..500).map(|_| first()).collect();
    let mut writer = first();
    let update = |store: &mut Store| store.update(|doc| doc["k0"] = value(black_box(42)));
    assert!(!update(&mut writer)?);
    assert!(reader.refresh()?);
    assert_eq!(reader.document()["k0"].as_integer(), Some(42));
    let mut stores = copies.iter_mut();
    bench::measure("store.refresh.replaced", 500, || {
        let store = stores.next().expect("one store per refresh");
        black_box(store).refresh().expect("reread the store")
    })?;
    assert!(
        copies
            .iter()
            .all(|s| s.document()["k0"].as_integer() == Some(42))
    );
    drop(copies);
    bench::measure("store.update", 100, || {
        update(&mut writer).expect("write the store")
    })?;

    let mut windows = Vec::new();
    for i in 0..=20 {
        let directory = folder.join(format!("window{i}"));
        fs::create_dir_all(&directory)?;
        let path = directory.join("settings.toml");
        fs::write(&path, &text)?;
        let (send, receive) = mpsc::channel();
        let guard = watch(
            std::slice::from_ref(&path),
            Duration::from_secs(3600),
            move || {
                let _ = send.send(());
            },
        )?;
        windows.push((guard, Store::new(path), receive));
    }
    let mut samples = windows.iter_mut();
    let mut until_wake = || {
        let (_, writer, events) = samples.next().expect("one window per sample");
        update(writer).expect("write the watched store");
        events
            .recv_timeout(Duration::from_secs(10))
            .expect("wake after the update");
    };
    until_wake();
    bench::measure("store.watch.wake", 20, until_wake)?;
    drop(windows);

    let large: String = (0..65_536).map(|i| format!("k{i:05} = 100000\n")).collect();
    assert_eq!(large.len() as u64, MAX_BYTES);
    let parse = || read(black_box(large.as_bytes()), MAX_BYTES).expect("read 1 MiB of TOML");
    assert_eq!(parse().len(), 65_536);
    bench::measure("store.read.1mib", 10, parse)
}
