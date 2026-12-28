//! Measure folder lookup and shared store operations.

use std::fs;
use std::hint::black_box;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use argone_policy::store::{MAX_BYTES, Store, read, watch};
use toml_edit::value;

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../tests/support/private.rs"]
mod private;

fn prepare_store(folder: &Path, text: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    private::make_private(folder)?;
    let path = folder.join("settings.toml");
    fs::write(&path, text)?;
    #[cfg(unix)]
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    Ok(path)
}

fn main() -> io::Result<()> {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("store-bench");
    let text: String = (0..200).map(|i| format!("k{i} = {i}\n")).collect();
    let path = prepare_store(&folder, &text)?;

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
        let path = prepare_store(&folder.join(format!("window{i}")), &text)?;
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
    bench::measure("store.read.1mib", 10, parse)?;

    let mut reader = Store::new(prepare_store(&folder.join("large"), &large)?);
    assert!(reader.refresh()?);
    assert!(!reader.refresh()?);
    bench::measure("store.refresh.same.1mib", 500, || {
        black_box(&mut reader)
            .refresh()
            .expect("check the large store")
    })?;

    let parent = folder.join("new-folder");
    if parent.try_exists()? {
        fs::remove_dir_all(&parent)?;
    }
    fs::create_dir(&parent)?;
    let count = 100;
    let path = |i| parent.join(format!("{i}/settings.toml"));
    let mut fresh: Vec<_> = (0..count).map(|i| Store::new(path(i))).collect();
    let mut stores = fresh.iter_mut();
    bench::measure("store.update.new-folder", count, || {
        let store = stores.next().expect("one store per update");
        update(black_box(store)).expect("write the store in a new folder")
    })?;
    for i in 0..count {
        assert!(path(i).is_file(), "missing store {i}");
    }
    fs::remove_dir_all(parent)?;

    bench::measure("folder.settings", 10_000, || {
        argone_policy::folder::settings().expect("locate the settings folder")
    })?;
    bench::measure("folder.access", 10_000, || {
        argone_policy::folder::access().expect("locate the grants folder")
    })
}
