//! Exercise the signing tool with an in-memory test key.

use std::fmt::Write;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use argone_policy::signature::{PublicKey, attach, signed_message, verify};
use ed25519_dalek::{Signer, SigningKey};

mod support;

const MODULE: &[u8] = b"\0asm\x0d\0\x01\0";

fn directory(name: &str) -> PathBuf {
    support::directory(Path::new(env!("CARGO_TARGET_TMPDIR")), name)
}

fn run(dir: &Path, args: &[&str], code: i32, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_argone-sign"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(code), "{args:?} {stderr}");
    assert!(output.stdout.is_empty());
    if code == 0 {
        assert!(stderr.is_empty());
    } else {
        assert_eq!(stderr.lines().count(), 1, "{stderr}");
        assert!(stderr.contains(expected), "{stderr}");
    }
}

fn public_hex(key: &SigningKey) -> String {
    let mut hex = String::new();
    for byte in key.verifying_key().as_bytes() {
        write!(hex, "{byte:02x}").unwrap();
    }
    hex
}

#[test]
fn reuses_a_test_directory_after_interruption() {
    let dir = directory("interrupted");
    fs::write(dir.join("partial"), b"unfinished").unwrap();
    assert_eq!(directory("interrupted"), dir);
    fs::remove_dir(dir).unwrap();
}

#[test]
fn signs_a_component_and_preserves_existing_files() {
    let dir = directory("sign");
    let key = SigningKey::from_bytes(&[1; 32]);
    fs::write(dir.join("module"), MODULE).unwrap();
    run(&dir, &["message", "module", "message"], 0, "");
    let message = fs::read(dir.join("message")).unwrap();
    assert_eq!(message, signed_message(MODULE).unwrap());
    fs::write(dir.join("sig"), key.sign(&message).to_bytes()).unwrap();
    let attach = ["attach", "module", "key", "sig", "out"];
    for ending in ["", "\n", "\r\n"] {
        fs::write(dir.join("key"), public_hex(&key) + ending).unwrap();
        run(&dir, &attach, 0, "");
        let signed = fs::read(dir.join("out")).unwrap();
        assert_eq!(
            verify(&signed),
            Ok(Some(PublicKey(key.verifying_key().to_bytes())))
        );
        run(&dir, &attach, 1, "out");
        assert_eq!(fs::read(dir.join("out")).unwrap(), signed);
        run(&dir, &["message", "out", "twice"], 1, "out");
        run(&dir, &["attach", "out", "key", "sig", "twice"], 1, "out");
        assert!(!dir.join("twice").try_exists().unwrap());
        fs::remove_file(dir.join("out")).unwrap();
    }
    run(&dir, &["message", "module", "module"], 1, "module");
    assert_eq!(fs::read(dir.join("module")).unwrap(), MODULE);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn checks_who_signed_a_module() {
    let dir = directory("check");
    fs::write(dir.join("unsigned"), MODULE).unwrap();
    run(&dir, &["check", "unsigned"], 1, r#""unsigned": not signed"#);

    let key = [1, 2]
        .map(|seed| SigningKey::from_bytes(&[seed; 32]))
        .into_iter()
        .find(|key| option_env!("ARGONE_TEST_PUBLIC_KEY") != Some(public_hex(key).as_str()))
        .unwrap();
    let public = PublicKey(key.verifying_key().to_bytes());
    let signature = key.sign(&signed_message(MODULE).unwrap());
    let mut signed = attach(MODULE, public, &signature.to_bytes()).unwrap();
    fs::write(dir.join("publisher"), &signed).unwrap();
    run(
        &dir,
        &["check", "publisher"],
        1,
        r#""publisher": signed by a key this build does not trust"#,
    );
    *signed.last_mut().unwrap() ^= 1;
    fs::write(dir.join("damaged"), signed).unwrap();
    run(
        &dir,
        &["check", "damaged"],
        1,
        r#""damaged": invalid module signature"#,
    );
    run(&dir, &["check", "missing"], 1, r#""missing":"#);
    run(&dir, &["check"], 2, "usage");
    run(&dir, &["check", "unsigned", "extra"], 2, "usage");
    run(&dir, &["unknown", "unsigned"], 2, "usage");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn refuses_bad_inputs_without_creating_an_output() {
    let dir = directory("refuse");
    let key = SigningKey::from_bytes(&[1; 32]);
    let other = SigningKey::from_bytes(&[2; 32]);
    let message = signed_message(MODULE).unwrap();
    let signature = key.sign(&message).to_bytes();
    fs::write(dir.join("module"), MODULE).unwrap();
    fs::write(dir.join("sig"), signature).unwrap();
    let attach = ["attach", "module", "key", "sig", "out"];
    run(&dir, &["message", "missing", "out"], 1, "missing");
    run(&dir, &attach, 1, "key");
    for invalid in [
        public_hex(&key) + "\n\n",
        public_hex(&key) + "\r\nx",
        "00".repeat(31),
        "AA".repeat(32),
    ] {
        fs::write(dir.join("key"), invalid).unwrap();
        run(&dir, &attach, 1, "key");
    }
    fs::write(dir.join("key"), public_hex(&other)).unwrap();
    run(&dir, &attach, 1, r#""sig": invalid module signature"#);
    fs::write(dir.join("key"), public_hex(&key)).unwrap();
    for invalid in [
        other.sign(&message).to_bytes().to_vec(),
        vec![0; 63],
        [&signature[..], &[0]].concat(),
    ] {
        fs::write(dir.join("sig"), invalid).unwrap();
        run(&dir, &attach, 1, r#""sig":"#);
    }
    run(&dir, &["unknown", "module", "out"], 2, "usage");
    run(
        &dir,
        &["unknown", "module", "key", "sig", "out"],
        2,
        "usage",
    );
    run(&dir, &["attach", "module", "out"], 2, "usage");
    run(&dir, &["message", "module", "out", "extra"], 2, "usage");
    assert!(!dir.join("out").try_exists().unwrap());
    fs::remove_dir_all(dir).unwrap();
}
