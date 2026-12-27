//! Check module files at workbench open and again before compilation.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use argone_policy::manifest::{self, ManifestError};
use argone_policy::module_file::{FileError, ModuleFile};
use argone_policy::signature::{PublicKey, SignatureError, attach, signed_message};
use argone_policy::signer::TrustedKeys;
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

mod support;

const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
const LIMIT: u64 = 64 << 20;
const ID: &str = "dev.example.editor";

fn path(test: &str) -> PathBuf {
    support::directory(Path::new(env!("CARGO_TARGET_TMPDIR")), test).join("module.wasm")
}

fn module(id: &str, interface: &str) -> Vec<u8> {
    let text = format!("id='{id}'\nname='Editor'\nversion='1.0.0'\ninterface='{interface}'\n");
    manifest::embed(COMPONENT, text.as_bytes()).unwrap()
}

fn signed(bytes: &[u8]) -> Vec<u8> {
    let key = SigningKey::from_bytes(&[1; 32]);
    let public = PublicKey(key.verifying_key().to_bytes());
    let signature = key.sign(&signed_message(bytes).unwrap());
    attach(bytes, public, &signature.to_bytes()).unwrap()
}

fn read(path: &Path, limit: u64) -> Result<ModuleFile, FileError> {
    ModuleFile::read(
        path.to_owned(),
        &ID.parse().unwrap(),
        &TrustedKeys::built_in(),
        limit,
    )
}

#[test]
fn accepts_a_signed_and_an_unsigned_module() {
    let path = path("module-file-identity");
    let unsigned = module(ID, "0.1.0");
    for bytes in [signed(&unsigned), unsigned] {
        fs::write(&path, &bytes).unwrap();
        let file = read(&path, LIMIT).unwrap();
        let signer = TrustedKeys::built_in().signer(&bytes).unwrap();
        let (identity, manifest) = manifest::identify(&bytes, signer).unwrap();
        assert_eq!(file.identity(), &identity);
        assert_eq!(file.manifest(), &manifest);
        let digest: [u8; 32] = Sha256::digest(&bytes).into();
        assert_eq!(file.digest(), &digest);
        assert_eq!(file.read_again(LIMIT).unwrap(), bytes);
    }
}

#[test]
fn refuses_another_module() {
    let path = path("module-file-id");
    for interface in ["0.1.0", "0.2.0"] {
        fs::write(&path, signed(&module("dev.example.other", interface))).unwrap();
        let error = read(&path, LIMIT).unwrap_err();
        assert!(matches!(error, FileError::WrongId { .. }));
        assert!(error.to_string().contains(ID));
        assert!(error.to_string().contains("dev.example.other"));
    }
}

#[test]
fn refuses_a_file_over_the_limit() {
    let path = path("module-file-size");
    File::create(&path).unwrap().set_len(LIMIT + 1).unwrap();
    let error = read(&path, LIMIT).unwrap_err();
    assert!(matches!(error, FileError::TooLarge));
    assert!(!error.to_string().is_empty());

    let bytes = module(ID, "0.1.0");
    fs::write(&path, &bytes).unwrap();
    let exact = bytes.len() as u64;
    let file = read(&path, exact).unwrap();
    assert_eq!(file.read_again(exact).unwrap(), bytes);
    assert!(matches!(read(&path, exact - 1), Err(FileError::TooLarge)));
    assert!(matches!(
        file.read_again(exact - 1),
        Err(FileError::TooLarge)
    ));
}

#[test]
fn refuses_a_damaged_signature() {
    let path = path("module-file-signature");
    let mut bytes = signed(&module("dev.example.other", "0.2.0"));
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&path, bytes).unwrap();
    let error = read(&path, LIMIT).unwrap_err();
    assert!(matches!(
        error,
        FileError::Signature(SignatureError::Invalid)
    ));
    assert_eq!(error.to_string(), SignatureError::Invalid.to_string());
}

#[test]
fn refuses_a_missing_manifest_and_an_unsigned_reserved_id() {
    let path = path("module-file-manifest");
    for (bytes, reason) in [
        (COMPONENT.to_vec(), ManifestError::Missing),
        (module("editor", "0.1.0"), ManifestError::ReservedId),
    ] {
        fs::write(&path, bytes).unwrap();
        let error = read(&path, LIMIT).unwrap_err();
        assert!(matches!(error, FileError::Manifest(ref e) if e == &reason));
        assert_eq!(error.to_string(), reason.to_string());
    }
}

#[test]
fn refuses_an_unsupported_interface() {
    let path = path("module-file-interface");
    for version in ["0.0.9", "0.2.0", "1.1.0"] {
        fs::write(&path, module(ID, version)).unwrap();
        let error = read(&path, LIMIT).unwrap_err();
        assert!(matches!(error, FileError::Interface(_)), "{version}");
        assert!(error.to_string().contains(version));
    }
    for version in ["0.1.0", "0.1.9"] {
        fs::write(&path, module(ID, version)).unwrap();
        assert_eq!(
            read(&path, LIMIT).unwrap().manifest().interface.to_string(),
            version
        );
    }
}

#[test]
fn refuses_a_file_that_changed() {
    let path = path("module-file-change");
    for sign in [false, true] {
        let bytes = |version| {
            let bytes = module(ID, version);
            if sign { signed(&bytes) } else { bytes }
        };
        let original = bytes("0.1.0");
        fs::write(&path, &original).unwrap();
        let file = read(&path, LIMIT).unwrap();
        assert_eq!(file.read_again(LIMIT).unwrap(), original);
        fs::write(&path, bytes("0.1.1")).unwrap();
        read(&path, LIMIT).unwrap();
        let error = file.read_again(LIMIT).unwrap_err();
        assert!(matches!(error, FileError::Changed));
        assert_eq!(error.to_string(), "the module file changed");
    }
}

#[test]
fn a_missing_file_is_an_error() {
    let path = path("module-file-missing");
    let error = read(&path, LIMIT).unwrap_err();
    assert!(matches!(&error, FileError::Io(e) if e.kind() == ErrorKind::NotFound));
    assert!(!error.to_string().is_empty());
    fs::write(&path, module(ID, "0.1.0")).unwrap();
    let file = read(&path, LIMIT).unwrap();
    fs::remove_file(path).unwrap();
    assert!(
        matches!(file.read_again(LIMIT), Err(FileError::Io(e)) if e.kind() == ErrorKind::NotFound)
    );
}
