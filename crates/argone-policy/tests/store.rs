//! Windows share one TOML file.

use std::fs::{self, File};
use std::io::{self, ErrorKind};
#[cfg(unix)]
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
#[cfg(any(windows, target_os = "macos"))]
use std::process::Command;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use argone_policy::store::{
    MAX_BYTES, MAX_UNTRUSTED_BYTES, REREAD_INTERVAL, Store, Watch, read, watch,
};
use toml_edit::{Array, value};

#[path = "support/private.rs"]
mod private;

fn store_path(test: &str) -> io::Result<PathBuf> {
    let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(test);
    if folder.try_exists()? {
        fs::remove_dir_all(&folder)?;
    }
    fs::create_dir_all(&folder)?;
    private::make_private(&folder)?;
    Ok(folder.join("settings.toml"))
}

fn write_store(path: &Path, text: impl AsRef<[u8]>) -> io::Result<()> {
    fs::write(path, text)?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o666))?;
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn refuses_a_folder_an_access_list_opens() -> io::Result<()> {
    let path = store_path("refuses_a_folder_an_access_list_opens")?;
    let folder = path.parent().unwrap();
    write_store(&path, "k = 1")?;
    let mut store = Store::new(path.clone());
    assert!(store.refresh()?);

    #[cfg(windows)]
    let grant = Command::new("icacls")
        .arg(folder)
        .args(["/grant", "*S-1-1-0:(RX)"])
        .status()?;
    #[cfg(target_os = "macos")]
    {
        let deny = Command::new("chmod")
            .args(["+a", "everyone deny chown"])
            .arg(folder)
            .status()?;
        assert!(
            deny.success(),
            "chmod deny chown failed for {}",
            folder.display()
        );
    }
    #[cfg(target_os = "macos")]
    let grant = Command::new("chmod")
        .args(["+a", "everyone allow list"])
        .arg(folder)
        .status()?;
    assert!(grant.success());
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("ls").arg("-lde").arg(folder).output()?;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let acl = String::from_utf8_lossy(&output.stdout);
        let deny = acl.find(" deny ").expect("deny entry");
        let allow = acl.find(" allow ").expect("allow entry");
        assert!(deny < allow, "{acl}");
    }
    assert_eq!(
        store.refresh().map_err(|error| error.kind()),
        Err(ErrorKind::PermissionDenied)
    );
    assert!(store.document().is_empty());
    assert_eq!(
        store.update(|_| {}).map_err(|error| error.kind()),
        Err(ErrorKind::PermissionDenied)
    );
    assert!(!path.with_added_extension("lock").try_exists()?);
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
#[test]
fn creates_a_folder_that_inherits_nothing() -> io::Result<()> {
    let folder = store_path("creates_a_folder_that_inherits_nothing")?.with_file_name("inner");
    let parent = folder.parent().unwrap();
    #[cfg(windows)]
    let grant = Command::new("icacls")
        .arg(parent)
        .args(["/grant", "*S-1-1-0:(OI)(CI)(RX)"])
        .status()?;
    #[cfg(target_os = "macos")]
    let grant = Command::new("chmod")
        .args(["+a", "everyone allow list,file_inherit,directory_inherit"])
        .arg(parent)
        .status()?;
    assert!(grant.success());

    let path = folder.join("settings.toml");
    Store::new(path.clone()).update(|doc| doc["k"] = value(1))?;
    #[cfg(windows)]
    {
        let saved = parent.join("acl.txt");
        let status = Command::new("icacls")
            .arg(&folder)
            .arg("/save")
            .arg(&saved)
            .status()?;
        assert!(status.success());
        let bytes = fs::read(saved)?;
        let (pairs, rest) = bytes.as_chunks::<2>();
        assert!(rest.is_empty());
        let words: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
        let acl = String::from_utf16(&words).unwrap();
        assert!(acl.contains("D:P"), "{acl}");
        assert!(!acl.contains(";;;WD)"), "{acl}");
    }
    #[cfg(target_os = "macos")]
    {
        let output = Command::new("ls").arg("-lde").arg(&folder).output()?;
        assert!(output.status.success());
        let acl = String::from_utf8_lossy(&output.stdout);
        assert!(!acl.contains(" allow "), "{acl}");
    }
    assert!(Store::new(path).refresh()?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn accepts_a_folder_with_a_deny_entry() -> io::Result<()> {
    let path = store_path("accepts_a_folder_with_a_deny_entry")?;
    let folder = path.parent().unwrap();
    let deny = Command::new("icacls")
        .arg(folder)
        .args(["/deny", "*S-1-5-32-546:(RX)"])
        .status()?;
    assert!(
        deny.success(),
        "icacls deny failed for {}",
        folder.display()
    );
    assert!(!Store::new(path).refresh()?);
    Ok(())
}

#[cfg(windows)]
#[test]
fn accepts_a_folder_you_made_in_your_profile() -> io::Result<()> {
    let folder = std::env::temp_dir().join(format!("argone-profile-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let result = Store::new(folder.join("settings.toml")).refresh();
    fs::remove_dir(folder)?;
    assert!(!result?);
    Ok(())
}

#[cfg(target_os = "macos")]
#[test]
fn accepts_an_access_list_that_only_denies() -> io::Result<()> {
    let path = store_path("accepts_an_access_list_that_only_denies")?;
    let folder = path.parent().unwrap();
    let deny = |action: &str| {
        Command::new("chmod")
            .args([action, "everyone deny delete"])
            .arg(folder)
            .status()
    };
    assert!(deny("+a")?.success());
    let result = Store::new(path.clone()).refresh();
    assert!(deny("-a")?.success());
    assert!(!result?);
    Ok(())
}

#[test]
fn refuses_the_text_that_stopped_the_parser() {
    let text = format!("k={{{},b}}\n[t]\n", vec!["a"; 81].join("."));
    let error = read(text.as_bytes(), MAX_BYTES).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
}

#[cfg(unix)]
#[test]
fn creates_an_owner_only_folder_and_store() -> io::Result<()> {
    let outer = store_path("creates_an_owner_only_folder_and_store")?.with_file_name("outer");
    let inner = outer.join("inner");
    let path = inner.join("settings.toml");
    Store::new(path.clone()).update(|doc| doc["k"] = value(1))?;
    for folder in [outer, inner] {
        assert_eq!(fs::metadata(folder)?.permissions().mode() & 0o777, 0o700);
    }
    assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

#[cfg(unix)]
#[test]
fn keeps_an_existing_store_owner_only() -> io::Result<()> {
    let path = store_path("keeps_an_existing_store_owner_only")?;
    write_store(&path, "k = 1")?;
    Store::new(path.clone()).update(|doc| doc["k"] = value(2))?;
    assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

#[cfg(unix)]
#[test]
fn makes_a_leftover_draft_owner_only() -> io::Result<()> {
    let path = store_path("makes_a_leftover_draft_owner_only")?;
    let draft = path.with_added_extension("new");
    fs::write(&draft, "unfinished")?;
    fs::set_permissions(&draft, fs::Permissions::from_mode(0o644))?;
    Store::new(path.clone()).update(|doc| doc["k"] = value(1))?;
    assert_eq!(fs::read_to_string(&path)?, "k = 1\n");
    assert_eq!(fs::metadata(path)?.permissions().mode() & 0o777, 0o600);
    Ok(())
}

#[cfg(unix)]
#[test]
fn replaces_a_linked_draft_without_following_it() -> io::Result<()> {
    let path = store_path("replaces_a_linked_draft_without_following_it")?;
    let draft = path.with_added_extension("new");
    let other = path.with_file_name("other");
    write_store(&other, "original")?;
    for link in [symlink, fs::hard_link] {
        link(&other, &draft)?;
        Store::new(path.clone()).update(|doc| doc["k"] = value(1))?;
        assert_eq!(fs::read_to_string(&other)?, "original");
        assert!(fs::symlink_metadata(&path)?.is_file());
        assert_eq!(fs::read_to_string(&path)?, "k = 1\n");
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn reads_a_linked_store() -> io::Result<()> {
    let path = store_path("reads_a_linked_store")?;
    let target = path.with_file_name("original");
    write_store(&target, "k = 1\n")?;
    symlink(&target, &path)?;
    let mut store = Store::new(path.clone());
    assert!(store.refresh()?);
    assert_eq!(store.document()["k"].as_integer(), Some(1));
    store.update(|doc| doc["k"] = value(2))?;
    assert_eq!(fs::read_to_string(target)?, "k = 1\n");
    assert!(fs::symlink_metadata(&path)?.is_file());
    assert_eq!(fs::read_to_string(path)?, "k = 2\n");
    Ok(())
}

#[cfg(unix)]
#[test]
fn checks_the_target_of_a_linked_folder() -> io::Result<()> {
    let path = store_path("checks_the_target_of_a_linked_folder")?;
    let target = path.with_file_name("target");
    let link = path.with_file_name("link");
    fs::create_dir(&target)?;
    fs::set_permissions(&target, fs::Permissions::from_mode(0o700))?;
    symlink(&target, &link)?;
    let path = link.join("settings.toml");
    let mut writer = Store::new(path.clone());
    let mut reader = Store::new(path);
    writer.update(|doc| doc["k"] = value(1))?;
    assert!(reader.refresh()?);
    assert_eq!(reader.document()["k"].as_integer(), Some(1));

    fs::set_permissions(&target, fs::Permissions::from_mode(0o770))?;
    let error = writer.update(|_| panic!()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    let error = reader.refresh().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert!(reader.document().is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuses_a_folder_others_can_open() -> io::Result<()> {
    let path = store_path("refuses_a_folder_others_can_open")?;
    let folder = path.parent().unwrap();
    fs::write(&path, "k = 1")?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    for mode in [0o740, 0o710, 0o704, 0o701, 0o720, 0o702] {
        let mut store = Store::new(path.clone());
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
        assert!(store.refresh()?);
        fs::set_permissions(folder, fs::Permissions::from_mode(mode))?;
        let error = store.update(|_| {}).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        let message = error.to_string();
        assert!(message.starts_with(&format!("{}: ", folder.display())));
        assert!(
            message.contains("only you may open this folder"),
            "{mode:o}: {message}"
        );
        assert!(message.contains("move it away"), "{mode:o}: {message}");
        assert!(!message.contains("chmod"), "{mode:o}: {message}");
        assert!(!path.with_added_extension("lock").try_exists()?);
        assert_eq!(store.document()["k"].as_integer(), Some(1));
        assert_eq!(
            store.refresh().unwrap_err().kind(),
            ErrorKind::PermissionDenied
        );
        assert!(store.document().is_empty());
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuses_a_folder_of_another_user() {
    if nix::unistd::geteuid().is_root() {
        eprintln!("Skipping the owner check because root owns /");
        return;
    }
    let mut store = Store::new(PathBuf::from("/settings.toml"));
    let error = store.refresh().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    let message = error.to_string();
    assert!(message.contains('/'));
    assert!(message.contains("you must own the folder"));
    let restart = message.find("start it without sudo").unwrap();
    let move_folder = message.find("move it away").unwrap();
    assert!(restart < move_folder, "{message}");
}

#[test]
fn refuses_a_relative_path() {
    for path in ["settings.toml", "folder/settings.toml"] {
        let mut store = Store::new(PathBuf::from(path));
        assert_eq!(store.refresh().unwrap_err().kind(), ErrorKind::InvalidInput);
        assert_eq!(
            store.update(|_| {}).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert!(!Path::new("folder").try_exists().unwrap());
}

#[test]
fn reads_a_missing_folder_as_empty_without_creating_it() -> io::Result<()> {
    let folder = store_path("reads_a_missing_folder_as_empty_without_creating_it")?
        .with_file_name("missing");
    let mut store = Store::new(folder.join("settings.toml"));
    assert!(!store.refresh()?);
    assert!(store.document().is_empty());
    assert!(!folder.try_exists()?);
    Ok(())
}

#[test]
fn updates_a_store_at_the_size_limit() -> io::Result<()> {
    let path = store_path("updates_a_store_at_the_size_limit")?;
    let text = "a".repeat(MAX_BYTES as usize - 7);
    Store::new(path.clone()).update(|doc| doc["k"] = value(text))?;
    assert_eq!(fs::metadata(path)?.len(), MAX_BYTES);
    Ok(())
}

#[test]
fn reads_again_after_an_error() -> io::Result<()> {
    let path = store_path("reads_again_after_an_error")?;
    let mut store = Store::new(path.clone());
    assert!(!store.refresh()?);
    write_store(&path, "k = 1")?;
    assert!(store.refresh()?);

    let saved = path.with_added_extension("saved");
    fs::rename(&path, &saved)?;
    fs::create_dir(&path)?;
    assert!(store.refresh().is_err());
    assert!(store.document().is_empty());

    fs::remove_dir(&path)?;
    fs::rename(&saved, &path)?;
    assert!(store.refresh()?);
    assert_eq!(store.document()["k"].as_integer(), Some(1));
    fs::remove_file(path)?;
    assert!(store.refresh()?);
    assert!(store.document().is_empty());
    assert!(!store.refresh()?);
    Ok(())
}

#[test]
fn keeps_changes_of_every_window() -> io::Result<()> {
    let path = store_path("keeps_changes_of_every_window")?;
    thread::scope(|scope| {
        for window in 0..4 {
            let mut store = Store::new(path.clone());
            scope.spawn(move || {
                for i in 0..20 {
                    let key = format!("window{window}_{i}");
                    store.update(|doc| doc[&key] = value(i)).unwrap();
                }
            });
        }
    });
    let doc = read(File::open(path)?, MAX_BYTES)?;
    assert_eq!(doc.len(), 80);
    for window in 0..4 {
        for i in 0..20 {
            assert_eq!(doc[&format!("window{window}_{i}")].as_integer(), Some(i));
        }
    }
    Ok(())
}

#[test]
fn keeps_a_removed_key_gone() -> io::Result<()> {
    let path = store_path("keeps_a_removed_key_gone")?;
    let mut first = Store::new(path.clone());
    let mut second = Store::new(path.clone());
    assert!(!first.update(|doc| doc["old"] = value(true))?);
    assert!(second.refresh()?);
    assert!(!first.update(|doc| {
        doc.remove("old");
    })?);
    assert!(second.update(|doc| doc["new"] = value(true))?);
    let doc = read(File::open(path)?, MAX_BYTES)?;
    assert!(doc.get("old").is_none());
    assert_eq!(doc["new"].as_bool(), Some(true));
    Ok(())
}

#[test]
fn notices_two_quick_replacements() -> io::Result<()> {
    let path = store_path("notices_two_quick_replacements")?;
    let mut writer = Store::new(path.clone());
    let mut reader = Store::new(path.clone());
    writer.update(|doc| doc["k"] = value(1))?;
    assert!(reader.refresh()?);
    for latest in 3..=8 {
        let time = fs::metadata(&path)?.modified()?;
        writer.update(|doc| doc["k"] = value(2))?;
        writer.update(|doc| doc["k"] = value(latest))?;
        assert!(!writer.refresh()?);
        File::options()
            .write(true)
            .open(&path)?
            .set_modified(time)?;
        assert!(reader.refresh()?);
        assert_eq!(reader.document()["k"].as_integer(), Some(latest));
        assert!(!reader.refresh()?);
    }
    Ok(())
}

#[test]
fn notices_an_edit_in_place() -> io::Result<()> {
    let path = store_path("notices_an_edit_in_place")?;
    write_store(&path, "k = 1")?;
    let mut store = Store::new(path.clone());
    store.refresh()?;
    thread::sleep(Duration::from_millis(20));
    write_store(&path, "k = 2")?;
    assert!(store.refresh()?);
    assert_eq!(store.document()["k"].as_integer(), Some(2));

    let time = fs::metadata(&path)?.modified()?;
    write_store(&path, "k = 3")?;
    File::options().write(true).open(path)?.set_modified(time)?;
    assert!(store.refresh()?);
    assert_eq!(store.document()["k"].as_integer(), Some(3));
    Ok(())
}

#[test]
fn update_keeps_an_edit_in_place() -> io::Result<()> {
    let path = store_path("update_keeps_an_edit_in_place")?;
    write_store(&path, "k = 1\n")?;
    let mut store = Store::new(path.clone());
    store.refresh()?;
    thread::sleep(Duration::from_millis(20));
    write_store(&path, "k = 2\n")?;
    assert!(store.update(|doc| doc["x"] = value(4))?);
    let doc = read(File::open(&path)?, MAX_BYTES)?;
    assert_eq!(doc["k"].as_integer(), Some(2));
    assert_eq!(doc["x"].as_integer(), Some(4));

    let time = fs::metadata(&path)?.modified()?;
    write_store(&path, "k = 3\nx = 4\n")?;
    File::options()
        .write(true)
        .open(&path)?
        .set_modified(time)?;
    assert!(store.update(|doc| doc["x"] = value(5))?);
    let doc = read(File::open(path)?, MAX_BYTES)?;
    assert_eq!(doc["k"].as_integer(), Some(3));
    assert_eq!(doc["x"].as_integer(), Some(5));
    Ok(())
}

#[test]
fn keeps_comments_and_unknown_keys() -> io::Result<()> {
    let path = store_path("keeps_comments_and_unknown_keys")?;
    let text = "# keep this\nfuture = 42 # extra\n";
    write_store(&path, text)?;
    fs::write(path.with_added_extension("new"), "unfinished")?;
    Store::new(path.clone()).update(|doc| doc["k"] = value(2))?;
    assert_eq!(fs::read_to_string(path)?, format!("{text}k = 2\n"));
    Ok(())
}

#[test]
fn refuses_an_update_the_reader_cannot_parse() -> io::Result<()> {
    let path = store_path("refuses_an_update_the_reader_cannot_parse")?;
    let mut store = Store::new(path.clone());
    store.update(|doc| doc["k"] = value(1))?;
    let before = fs::read(&path)?;
    let mut nested = Array::new();
    for _ in 1..200 {
        let mut outer = Array::new();
        outer.push(nested);
        nested = outer;
    }
    let error = store.update(|doc| doc["k"] = value(nested)).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidData);
    assert_eq!(fs::read(&path)?, before);
    assert_eq!(store.document()["k"].as_integer(), Some(1));
    assert!(!path.with_added_extension("new").try_exists()?);

    let mut other = Store::new(path);
    assert!(other.refresh()?);
    assert_eq!(other.document()["k"].as_integer(), Some(1));
    store.update(|doc| doc["k"] = value(2))?;
    assert!(other.refresh()?);
    assert_eq!(other.document()["k"].as_integer(), Some(2));
    Ok(())
}

#[test]
fn reports_a_replacement_after_a_failed_update() -> io::Result<()> {
    let path = store_path("reports_a_replacement_after_a_failed_update")?;
    let mut first = Store::new(path.clone());
    let mut second = Store::new(path.clone());
    first.update(|doc| doc["k"] = value(1))?;
    second.refresh()?;
    first.update(|doc| doc["k"] = value(2))?;
    let error = second
        .update(|doc| doc["k"] = value("a".repeat(MAX_BYTES as usize)))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::FileTooLarge);
    assert_eq!(second.document()["k"].as_integer(), Some(1));
    assert!(second.refresh()?);
    assert_eq!(second.document()["k"].as_integer(), Some(2));
    assert_eq!(
        read(File::open(path)?, MAX_BYTES)?["k"].as_integer(),
        Some(2)
    );
    Ok(())
}

#[test]
fn keeps_its_copy_after_a_failed_write() -> io::Result<()> {
    let path = store_path("keeps_its_copy_after_a_failed_write")?;
    let mut first = Store::new(path.clone());
    let mut second = Store::new(path.clone());
    first.update(|doc| doc["k"] = value(1))?;
    second.update(|doc| doc["k"] = value(2))?;

    let draft = path.with_added_extension("new");
    fs::create_dir(&draft)?;
    assert!(first.update(|doc| doc["k"] = value(3)).is_err());
    assert_eq!(first.document()["k"].as_integer(), Some(1));
    assert_eq!(fs::read_to_string(&path)?, "k = 2\n");

    fs::remove_dir(draft)?;
    assert!(first.refresh()?);
    assert_eq!(first.document()["k"].as_integer(), Some(2));
    first.update(|doc| doc["k"] = value(3))?;
    assert_eq!(fs::read_to_string(path)?, "k = 3\n");
    Ok(())
}

#[test]
fn limits_project_and_workbench_text() -> io::Result<()> {
    assert_eq!(MAX_UNTRUSTED_BYTES, 65_536);
    let mut text = b"k = 1\n#".to_vec();
    text.resize(65_536, b'a');
    let doc = read(text.as_slice(), MAX_UNTRUSTED_BYTES)?;
    assert_eq!(doc["k"].as_integer(), Some(1));

    text.push(b'a');
    let error = read(text.as_slice(), MAX_UNTRUSTED_BYTES).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::FileTooLarge);
    text.push(b'a');
    let mut source = text.as_slice();
    let error = read(&mut source, MAX_UNTRUSTED_BYTES).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::FileTooLarge);
    assert_eq!(source.len(), 1);
    let doc = read(text.as_slice(), u64::MAX)?;
    assert_eq!(doc["k"].as_integer(), Some(1));
    Ok(())
}

#[test]
fn unreadable_stores_are_empty() -> io::Result<()> {
    assert_eq!(MAX_BYTES, 1024 * 1024);
    let path = store_path("unreadable_stores_are_empty")?;
    let mut store = Store::new(path.clone());
    let mut exact = b"k = 1\n#".to_vec();
    exact.resize(MAX_BYTES as usize, b'a');
    let oversized = vec![b' '; MAX_BYTES as usize + 2];
    let mut input = oversized.as_slice();
    assert_eq!(
        read(&mut input, MAX_BYTES).unwrap_err().kind(),
        ErrorKind::FileTooLarge
    );
    assert_eq!(input.len(), 1);
    for (bytes, kind) in [
        (&b"k = ["[..], ErrorKind::InvalidData),
        (&b"#\xff"[..], ErrorKind::InvalidData),
        (&oversized[1..], ErrorKind::FileTooLarge),
    ] {
        write_store(&path, &exact)?;
        assert!(store.refresh()?);
        assert_eq!(store.document()["k"].as_integer(), Some(1));
        write_store(&path, bytes)?;
        for _ in 0..2 {
            assert_eq!(store.refresh().unwrap_err().kind(), kind);
            assert!(store.document().is_empty());
        }
        write_store(&path, "k = 2")?;
        assert!(store.refresh()?);
        write_store(&path, bytes)?;
        assert_eq!(store.update(|_| panic!()).unwrap_err().kind(), kind);
        assert!(store.document().is_empty());
        assert_eq!(fs::read(&path)?, bytes);
    }
    Ok(())
}

const WAIT: Duration = Duration::from_secs(10);
const QUIET: Duration = Duration::from_millis(300);

fn watch_events(paths: &[PathBuf], every: Duration) -> io::Result<(Watch, Receiver<()>)> {
    let (send, receive) = mpsc::channel();
    let guard = watch(paths, every, move || {
        let _ = send.send(());
    })?;
    Ok((guard, receive))
}

fn wait_for_quiet(events: &Receiver<()>) {
    let start = Instant::now();
    loop {
        match events.recv_timeout(QUIET) {
            Err(RecvTimeoutError::Timeout) => return,
            Err(RecvTimeoutError::Disconnected) => panic!("watch stopped"),
            Ok(()) => assert!(start.elapsed() < WAIT, "watch never settled"),
        }
    }
}

#[test]
fn wakes_after_a_replacement() -> io::Result<()> {
    let first = store_path("wakes_after_a_replacement")?;
    let other = first.with_file_name("other");
    fs::create_dir(&other)?;
    private::make_private(&other)?;
    let second = other.join("trust.toml");
    let missing = first.with_file_name("missing").join("grants.toml");
    let paths = [first, missing, second];
    let (_guard, events) = watch_events(&paths, Duration::from_secs(3600))?;
    for path in [&paths[0], &paths[2]] {
        Store::new(path.clone()).update(|doc| doc["k"] = value(1))?;
        events
            .recv_timeout(WAIT)
            .expect("replacement should wake the window");
        wait_for_quiet(&events);
    }

    write_store(&paths[0], "k = 2")?;
    events
        .recv_timeout(WAIT)
        .expect("an edit in place should wake the window");
    wait_for_quiet(&events);
    fs::remove_file(&paths[0])?;
    events
        .recv_timeout(WAIT)
        .expect("deletion should wake the window");
    Ok(())
}

#[test]
fn stays_quiet_when_nothing_changed() -> io::Result<()> {
    let path = store_path("stays_quiet_when_nothing_changed")?;
    let (guard, events) = watch_events(std::slice::from_ref(&path), Duration::from_secs(3600))?;
    let mut store = Store::new(path.clone());
    store.update(|doc| doc["k"] = value(1))?;
    events
        .recv_timeout(WAIT)
        .expect("initial update should wake the window");
    wait_for_quiet(&events);

    for _ in 0..10 {
        assert!(!store.refresh()?);
    }
    fs::write(path.with_added_extension("lock"), "lock")?;
    assert_eq!(events.recv_timeout(QUIET), Err(RecvTimeoutError::Timeout));
    drop(guard);
    assert_eq!(
        events.recv_timeout(WAIT),
        Err(RecvTimeoutError::Disconnected)
    );
    Ok(())
}

#[test]
fn wakes_at_the_interval() -> io::Result<()> {
    assert_eq!(REREAD_INTERVAL, Duration::from_secs(2));
    let path = store_path("wakes_at_the_interval")?.join("missing.toml");
    let (_guard, events) = watch_events(&[path], Duration::from_millis(20))?;
    for _ in 0..3 {
        events
            .recv_timeout(WAIT)
            .expect("the timer should wake the window");
    }
    assert!(
        matches!(watch(&[], Duration::ZERO, || {}), Err(e) if e.kind() == ErrorKind::InvalidInput)
    );
    Ok(())
}
