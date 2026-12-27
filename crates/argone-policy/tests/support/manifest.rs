//! Embed and sign real component manifests for policy tests.

use argone_policy::manifest::embed;
use argone_policy::signature::{PublicKey, attach, signed_message};
use ed25519_dalek::{Signer, SigningKey};

pub const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";

pub fn signed(text: &str) -> Vec<u8> {
    let file = embed(COMPONENT, text.as_bytes()).unwrap();
    sign_component(&file)
}

pub fn sign_component(file: &[u8]) -> Vec<u8> {
    let key = SigningKey::from_bytes(&[1; 32]);
    let signature = key.sign(&signed_message(file).unwrap());
    attach(
        file,
        PublicKey(key.verifying_key().to_bytes()),
        &signature.to_bytes(),
    )
    .unwrap()
}
