//! Embed manifests, prepare signing messages, attach signatures and check signed components.
#![forbid(unsafe_code)]

use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use argone_policy::manifest;
use argone_policy::signature::{PublicKey, SignatureError, attach, signed_message};
use argone_policy::signer::{Signer, TrustedKeys};

fn write_new(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let mut file = File::create_new(path)?;
    if let Err(error) = write(&mut file).and_then(|()| file.sync_all()) {
        drop(file);
        if let Err(cleanup) = fs::remove_file(path) {
            return Err(io::Error::other(format!(
                "{error}. Remove the partial file manually. Cleanup failed with {cleanup}"
            )));
        }
        return Err(error);
    }
    Ok(())
}

fn save(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_new(path, |file| file.write_all(bytes)).map_err(|error| format!("{path:?}: {error}"))
}

fn read_module(module: &Path) -> Result<Vec<u8>, String> {
    fs::read(module).map_err(|error| format!("{module:?}: {error}"))
}

fn embed_file(module: &Path, source: &Path, output: &Path) -> Result<(), String> {
    let file = read_module(module)?;
    let mut text = Vec::new();
    File::open(source)
        .and_then(|file| {
            file.take(manifest::MAX_BYTES as u64 + 1)
                .read_to_end(&mut text)
        })
        .map_err(|error| format!("{source:?}: {error}"))?;
    let packed = manifest::embed(&file, &text)
        .map_err(|error| format!("{module:?} with {source:?}: {error}"))?;
    save(output, &packed)
}

fn message(module: &Path, output: &Path) -> Result<(), String> {
    let file = read_module(module)?;
    let bytes = signed_message(&file).map_err(|error| format!("{module:?}: {error}"))?;
    save(output, &bytes)
}

fn read_key(path: &Path) -> Result<PublicKey, String> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(67).read_to_string(&mut text))
        .map_err(|error| format!("{path:?}: {error}"))?;
    let hex = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    PublicKey::from_hex(hex).map_err(|error| format!("{path:?}: {error}"))
}

fn read_signature(path: &Path) -> Result<[u8; 64], String> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(65).read_to_end(&mut bytes))
        .map_err(|error| format!("{path:?}: {error}"))?;
    bytes
        .try_into()
        .map_err(|_| format!("{path:?}: expected a 64-byte signature"))
}

fn attach_signature(
    module: &Path,
    key: &Path,
    signature: &Path,
    output: &Path,
) -> Result<(), String> {
    let file = read_module(module)?;
    let public_key = read_key(key)?;
    let bytes = read_signature(signature)?;
    let signed = attach(&file, public_key, &bytes).map_err(|error| match error {
        SignatureError::Invalid => format!("{signature:?}: {error} for {module:?} and {key:?}"),
        _ => format!("{module:?}: {error}"),
    })?;
    save(output, &signed)
}

fn require_argone(signer: Signer) -> Result<(), &'static str> {
    match signer {
        Signer::Argone => Ok(()),
        Signer::Publisher(_) => Err("signed by a key this build does not trust"),
        Signer::Unsigned => Err("not signed"),
    }
}

fn require_packaged(signer: Signer, file: &[u8]) -> Result<(), String> {
    require_argone(signer)?;
    manifest::read(file)
        .map(drop)
        .map_err(|error| error.to_string())
}

fn check(module: &Path) -> Result<(), String> {
    let file = read_module(module)?;
    let signer = TrustedKeys::built_in()
        .signer(&file)
        .map_err(|error| format!("{module:?}: {error}"))?;
    require_packaged(signer, &file).map_err(|error| format!("{module:?}: {error}"))
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).map(PathBuf::from).collect();
    let result = match args.as_slice() {
        [cmd, module, source, output] if cmd.as_os_str() == "embed" => {
            embed_file(module, source, output)
        }
        [cmd, module] if cmd.as_os_str() == "check" => check(module),
        [cmd, module, output] if cmd.as_os_str() == "message" => message(module, output),
        [cmd, module, key, signature, output] if cmd.as_os_str() == "attach" => {
            attach_signature(module, key, signature, output)
        }
        _ => {
            eprintln!(
                "usage: argone-sign embed <module.wasm> <manifest.toml> <packed.wasm> or \
                 argone-sign message <module.wasm> <message.bin> or \
                 argone-sign attach <module.wasm> <key.hex> <signature.bin> <signed.wasm> or \
                 argone-sign check <module.wasm>"
            );
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("argone-sign: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[path = "../../tests/support/mod.rs"]
mod support;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packaged_module_needs_a_manifest() {
        let component = b"\0asm\x0d\0\x01\0";
        let text = b"id='git'\nname='Git'\nversion='1.2.3'\ninterface='0.1.0'\n";
        let packed = manifest::embed(component, text).unwrap();
        assert_eq!(require_packaged(Signer::Argone, &packed), Ok(()));
        assert_eq!(
            require_packaged(Signer::Argone, component).unwrap_err(),
            "no manifest section"
        );
        assert_eq!(
            require_packaged(Signer::Unsigned, component).unwrap_err(),
            "not signed"
        );
    }

    #[test]
    fn accepts_only_argone() {
        assert_eq!(require_argone(Signer::Argone), Ok(()));
        assert_eq!(require_argone(Signer::Unsigned), Err("not signed"));
        assert_eq!(
            require_argone(Signer::Publisher(PublicKey([0; 32]))),
            Err("signed by a key this build does not trust")
        );
    }

    #[test]
    fn removes_partial_output_on_write_failure() {
        let exe = env::current_exe().unwrap();
        let dir = support::directory(exe.parent().unwrap(), "partial");
        let output = dir.join("out");
        let result = write_new(&output, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("simulated write failure"))
        });
        assert_eq!(result.unwrap_err().to_string(), "simulated write failure");
        assert!(!output.try_exists().unwrap());
        fs::remove_dir(dir).unwrap();
    }
}
