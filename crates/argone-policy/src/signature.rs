//! Attach and verify a final signature section on a WebAssembly component.

use std::fmt;

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
const SECTION: &[u8] = b"\0\x72\x10argone:signature\x01";

/// An Ed25519 public key. Its presence alone says nothing about trust.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PublicKey(pub [u8; 32]);

const fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

impl PublicKey {
    /// Decodes exactly 64 lowercase hexadecimal digits.
    pub const fn from_hex(text: &str) -> Result<Self, SignatureError> {
        let mut bytes = text.as_bytes();
        if bytes.len() != 64 {
            return Err(SignatureError::InvalidKey);
        }
        let mut key = [0; 32];
        let mut i = 0;
        while let [high, low, rest @ ..] = bytes {
            let (Some(high), Some(low)) = (hex_digit(*high), hex_digit(*low)) else {
                return Err(SignatureError::InvalidKey);
            };
            key[i] = high * 16 + low;
            bytes = rest;
            i += 1;
        }
        Ok(Self(key))
    }
}

/// Why the file or a signing input was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignatureError {
    /// The component header or a top-level section boundary is invalid.
    NotAComponent,
    /// The signature section is repeated, is out of place or already exists.
    Misplaced,
    /// The signature format, key or signature failed verification.
    Invalid,
    /// The key does not use the required hexadecimal spelling.
    InvalidKey,
}

impl fmt::Display for SignatureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAComponent => "invalid WebAssembly component header or section",
            Self::Misplaced => "unexpected or misplaced signature section",
            Self::Invalid => "invalid module signature",
            Self::InvalidKey => "expected 64 lowercase hexadecimal digits for the public key",
        })
    }
}

impl std::error::Error for SignatureError {}

/// Reads an unsigned 32-bit WebAssembly length, including padded encodings.
fn read_length(bytes: &mut &[u8]) -> Result<usize, SignatureError> {
    let mut value = 0u32;
    for shift in (0..=28).step_by(7) {
        let (&byte, rest) = bytes.split_first().ok_or(SignatureError::NotAComponent)?;
        *bytes = rest;
        let payload = byte & 0x7f;
        if shift == 28 && payload > 0x0f {
            return Err(SignatureError::NotAComponent);
        }
        value |= u32::from(payload) << shift;
        if byte & 0x80 == 0 {
            return Ok(value as usize);
        }
    }
    Err(SignatureError::NotAComponent)
}

/// Splits off the final signature section, leaving nested sections opaque.
fn split_signature(file: &[u8]) -> Result<(&[u8], &[u8]), SignatureError> {
    use SignatureError::NotAComponent;

    let mut remaining = file.strip_prefix(COMPONENT).ok_or(NotAComponent)?;
    while let Some((&id, mut body)) = remaining.split_first() {
        let size = read_length(&mut body)?;
        let (mut section, rest) = body.split_at_checked(size).ok_or(NotAComponent)?;
        if id == 0 {
            let len = read_length(&mut section)?;
            let (name, _) = section.split_at_checked(len).ok_or(NotAComponent)?;
            if name == b"argone:signature" {
                if !rest.is_empty() {
                    return Err(SignatureError::Misplaced);
                }
                return Ok(file.split_at(file.len() - remaining.len()));
            }
        }
        remaining = rest;
    }
    Ok((file, &[]))
}

fn message(component: &[u8]) -> [u8; 56] {
    let mut bytes = [0; 56];
    bytes[..24].copy_from_slice(b"argone-wasm-signature-1\0");
    bytes[24..].copy_from_slice(&Sha256::digest(component));
    bytes
}

/// Returns the exact message to sign for an unsigned component.
pub fn signed_message(file: &[u8]) -> Result<[u8; 56], SignatureError> {
    let (component, section) = split_signature(file)?;
    if !section.is_empty() {
        return Err(SignatureError::Misplaced);
    }
    Ok(message(component))
}

/// Returns the verified key, or `None` if the component has no signature.
/// Checks section boundaries without interpreting the manifest or WebAssembly code.
pub fn verify(file: &[u8]) -> Result<Option<PublicKey>, SignatureError> {
    let (component, section) = split_signature(file)?;
    if section.is_empty() {
        return Ok(None);
    }
    let (key, bytes) = section
        .strip_prefix(SECTION)
        .and_then(|data| data.split_first_chunk::<32>())
        .ok_or(SignatureError::Invalid)?;
    let signature = Signature::from_slice(bytes).map_err(|_| SignatureError::Invalid)?;
    let verifying = VerifyingKey::from_bytes(key).map_err(|_| SignatureError::Invalid)?;
    verifying
        .verify_strict(&message(component), &signature)
        .map_err(|_| SignatureError::Invalid)?;
    Ok(Some(PublicKey(*key)))
}

/// Appends a signature and returns the signed component only if it verifies.
pub fn attach(
    file: &[u8],
    key: PublicKey,
    signature: &[u8; 64],
) -> Result<Vec<u8>, SignatureError> {
    let mut signed = Vec::with_capacity(file.len() + SECTION.len() + key.0.len() + signature.len());
    signed.extend_from_slice(file);
    signed.extend_from_slice(SECTION);
    signed.extend_from_slice(&key.0);
    signed.extend_from_slice(signature);
    if verify(&signed)? != Some(key) {
        return Err(SignatureError::Invalid);
    }
    Ok(signed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_largest_section_length() {
        let mut bytes = &b"\xff\xff\xff\xff\x0f!"[..];
        assert_eq!(read_length(&mut bytes), Ok(u32::MAX as usize));
        assert_eq!(bytes, b"!");
    }
}
