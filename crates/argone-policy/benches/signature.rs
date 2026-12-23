//! Measure verification of one component or a set of eight on the same thread.

use std::hint::black_box;
use std::io;

use argone_policy::signature::{PublicKey, attach, signed_message, verify};
use ed25519_dalek::{Signer, SigningKey};

#[path = "../../../tools/bench/mod.rs"]
mod bench;

fn component(mib: usize, fill: u8) -> Vec<u8> {
    let mut file = b"\0asm\x0d\0\x01\0".to_vec();
    let size = mib * 1024 * 1024;
    let unsigned = size - 116;
    let payload = unsigned - file.len() - 5;
    file.push(0);
    for shift in [0, 7, 14] {
        file.push((payload >> shift) as u8 | 0x80);
    }
    file.push((payload >> 21) as u8);
    file.push(0);
    file.resize(unsigned, fill);

    let key = SigningKey::from_bytes(&[1; 32]);
    let public = PublicKey(key.verifying_key().to_bytes());
    let signature = key.sign(&signed_message(&file).expect("unsigned component"));
    let signed = attach(&file, public, &signature.to_bytes()).expect("valid signature");
    assert_eq!(signed.len(), size);
    assert_eq!(verify(&signed), Ok(Some(public)));
    signed
}

fn main() -> io::Result<()> {
    for (name, mib, count) in [
        ("signature.verify.1mib", 1, 1),
        ("signature.verify.3mib", 3, 1),
        ("signature.verify.16mib", 16, 1),
        ("signature.verify.eight.3mib", 3, 8),
    ] {
        let files: Vec<_> = (0..count).map(|i| component(mib, i)).collect();
        bench::measure(name, 10, || {
            for file in &files {
                black_box(
                    verify(black_box(file))
                        .expect("valid signature")
                        .expect("signed"),
                );
            }
        })?;
    }
    Ok(())
}
