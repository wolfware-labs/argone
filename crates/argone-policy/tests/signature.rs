//! Check the signed component format through the policy crate's public API.

use argone_policy::signature::{PublicKey, SignatureError, attach, signed_message, verify};
use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";
const MODULE: &[u8] =
    b"\0asm\x0d\0\x01\0\0\x24\x08manifestid=ab;version=1;interface=2\0\x0a\x04codehello";
const SECTION: &[u8] = b"\0\x72\x10argone:signature\x01";

fn signed() -> Vec<u8> {
    let key = SigningKey::from_bytes(&[1; 32]);
    let signature = key.sign(&signed_message(MODULE).unwrap());
    attach(
        MODULE,
        PublicKey(key.verifying_key().to_bytes()),
        &signature.to_bytes(),
    )
    .unwrap()
}

#[test]
fn accepts_a_signed_module() {
    let key = SigningKey::from_bytes(&[1; 32]);
    let public = PublicKey(key.verifying_key().to_bytes());
    let mut message = b"argone-wasm-signature-1\0".to_vec();
    message.extend_from_slice(&Sha256::digest(MODULE));
    assert_eq!(signed_message(MODULE).unwrap().as_slice(), message);
    let mut expected = MODULE.to_vec();
    expected.extend_from_slice(SECTION);
    expected.extend_from_slice(&public.0);
    expected.extend_from_slice(&key.sign(&message).to_bytes());
    assert_eq!(signed(), expected);
    assert_eq!(verify(&expected), Ok(Some(public)));
}

#[test]
fn reports_an_unsigned_module() {
    assert_eq!(verify(COMPONENT), Ok(None));
    assert_eq!(verify(MODULE), Ok(None));
    for section in [
        &b"\0\x11\x10Argone:signature"[..],
        b"\0\x12\x11argone:signature ",
        b"\0\x81\0\0",
        b"\x01\x11\x10argone:signature",
        b"\x01\x13\0\x11\x10argone:signature",
    ] {
        assert_eq!(verify(&[COMPONENT, section].concat()), Ok(None));
    }
}

#[test]
fn covers_every_field() {
    let file = signed();
    for index in 0..MODULE.len() {
        let mut changed = file.clone();
        changed[index] ^= 1;
        assert!(
            matches!(
                verify(&changed),
                Err(SignatureError::Invalid | SignatureError::NotAComponent)
            ),
            "byte {index}"
        );
    }
}

#[test]
fn refuses_a_misplaced_or_second_signature() {
    let file = signed();
    for tail in [&b"\0\x01\0"[..], &file[MODULE.len()..]] {
        assert_eq!(
            verify(&[&file[..], tail].concat()),
            Err(SignatureError::Misplaced)
        );
    }
    assert_eq!(signed_message(&file), Err(SignatureError::Misplaced));
    assert_eq!(
        attach(&file, PublicKey([0; 32]), &[0; 64]),
        Err(SignatureError::Misplaced)
    );
}

#[test]
fn refuses_to_attach_inside_an_unfinished_section() {
    let unfinished = [COMPONENT, b"\0\x76\x01x"].concat();
    let section = [SECTION, &[0; 96]].concat();
    assert_eq!(verify(&[&unfinished[..], &section].concat()), Ok(None));
    assert_eq!(
        attach(&unfinished, PublicKey([0; 32]), &[0; 64]),
        Err(SignatureError::Invalid)
    );
}

#[test]
fn refuses_a_cut_file() {
    let file = signed();
    for end in MODULE.len() + 1..file.len() {
        assert!(verify(&file[..end]).is_err(), "cut at {end}");
    }
    assert_eq!(verify(&file[..MODULE.len()]), Ok(None));
}

#[test]
fn refuses_unknown_format_and_length() {
    let file = signed();
    let mut changed = file.clone();
    changed[MODULE.len() + SECTION.len() - 1] = 2;
    assert!(verify(&changed).is_err());
    let mut short = file.clone();
    short[MODULE.len() + 1] -= 1;
    short.pop();
    assert!(verify(&short).is_err());
    let mut long = file.clone();
    long[MODULE.len() + 1] += 1;
    long.push(0);
    assert!(verify(&long).is_err());
    for offset in [MODULE.len() + 1, MODULE.len() + 2] {
        let mut padded = file.clone();
        padded[offset] |= 0x80;
        padded.insert(offset + 1, 0);
        if offset == MODULE.len() + 2 {
            padded[MODULE.len() + 1] += 1;
        }
        assert!(verify(&padded).is_err());
    }
}

#[test]
fn refuses_invalid_section_boundaries() {
    for invalid in [&b""[..], b"\0asm\x01\0\0\0", b"\0asm\x0d\0\x01"] {
        assert_eq!(verify(invalid), Err(SignatureError::NotAComponent));
    }
    for tail in [
        &b"\x01\x80\x80\x80\x80\x10"[..],
        b"\x01\x80\x80\x80\x80\x80\0",
        b"\x01\xff\xff\xff\xff\x0f",
        b"\x01\x02\0",
        b"\0\0",
        b"\0\x01\x80",
        b"\0\x02\x02x",
    ] {
        let file = [COMPONENT, tail].concat();
        assert_eq!(verify(&file), Err(SignatureError::NotAComponent));
        assert_eq!(signed_message(&file), Err(SignatureError::NotAComponent));
    }
}

#[test]
fn refuses_a_message_for_another_purpose() {
    let key = SigningKey::from_bytes(&[2; 32]);
    let signature = key.sign(&Sha256::digest(MODULE));
    let public = PublicKey(key.verifying_key().to_bytes());
    assert_eq!(
        attach(MODULE, public, &signature.to_bytes()),
        Err(SignatureError::Invalid)
    );
}

#[test]
fn refuses_a_weak_key() {
    let mut identity = [0; 32];
    identity[0] = 1;
    let file = [MODULE, SECTION, &identity, &identity, &[0; 32]].concat();
    assert_eq!(verify(&file), Err(SignatureError::Invalid));
}

#[test]
fn reads_only_lowercase_hex_keys() {
    assert_eq!(
        PublicKey::from_hex(&"ab".repeat(32)),
        Ok(PublicKey([0xab; 32]))
    );
    for text in [
        "AB".repeat(32),
        "ag".repeat(32),
        "a".repeat(63),
        "1".repeat(65),
        "+1".repeat(32),
    ] {
        assert_eq!(PublicKey::from_hex(&text), Err(SignatureError::InvalidKey));
    }
}
