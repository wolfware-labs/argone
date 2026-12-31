//! Identify a module's signer using only the keys built into Argone.

use crate::signature::{PublicKey, SignatureError, verify};

const RELEASE_KEYS: &[PublicKey] = &[];
const TEST_KEY: Option<PublicKey> = test_key(
    option_env!("ARGONE_TEST_PUBLIC_KEY"),
    cfg!(debug_assertions),
);

const fn test_key(value: Option<&str>, debug: bool) -> Option<PublicKey> {
    let Some(text) = value else {
        return None;
    };
    assert!(debug, "ARGONE_TEST_PUBLIC_KEY is for debug builds only");
    match PublicKey::from_hex(text) {
        Ok(key) => Some(key),
        Err(_) => panic!("ARGONE_TEST_PUBLIC_KEY requires 64 lowercase hexadecimal digits"),
    }
}

/// The signing keys this build recognizes as Argone's.
#[derive(Clone, Copy, Debug)]
pub struct TrustedKeys<'a> {
    keys: &'a [PublicKey],
}

/// A module with [`Signer::Argone`] needs declared capabilities but no stored grant. A removed key
/// identifies a publisher. [`crate::manifest::identify`] refuses reserved
/// module IDs from publishers and unsigned modules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Signer {
    /// A signature from one of this build's trusted keys.
    Argone,
    /// A valid signature from another key.
    Publisher(PublicKey),
    /// A component without a signature section.
    Unsigned,
}

impl TrustedKeys<'static> {
    /// A debug build with a test key trusts that key alone.
    pub fn built_in() -> Self {
        let keys = if TEST_KEY.is_some() {
            TEST_KEY.as_slice()
        } else {
            RELEASE_KEYS
        };
        Self { keys }
    }
}

impl TrustedKeys<'_> {
    /// Verifies the signature before identifying the signer.
    /// Compile only the bytes that passed this check. For a later read, use
    /// [`ModuleFile`](crate::module_file::ModuleFile) to compare the file digest.
    pub fn signer(&self, file: &[u8]) -> Result<Signer, SignatureError> {
        Ok(match verify(file)? {
            None => Signer::Unsigned,
            Some(key) if self.keys.contains(&key) => Signer::Argone,
            Some(key) => Signer::Publisher(key),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signature::{attach, signed_message};
    use ed25519_dalek::{Signer as _, SigningKey, VerifyingKey};

    const COMPONENT: &[u8] = b"\0asm\x0d\0\x01\0";

    fn signed(seed: u8) -> (PublicKey, Vec<u8>) {
        let key = SigningKey::from_bytes(&[seed; 32]);
        let public = PublicKey(key.verifying_key().to_bytes());
        let signature = key.sign(&signed_message(COMPONENT).unwrap());
        let file = attach(COMPONENT, public, &signature.to_bytes()).unwrap();
        (public, file)
    }

    #[test]
    fn knows_argone_a_publisher_and_an_unsigned_module() {
        let (a, mut first) = signed(1);
        let (b, second) = signed(2);
        let trusted = TrustedKeys { keys: &[a] };
        assert_eq!(trusted.signer(&first), Ok(Signer::Argone));
        assert_eq!(trusted.signer(&second), Ok(Signer::Publisher(b)));
        assert_eq!(trusted.signer(COMPONENT), Ok(Signer::Unsigned));
        assert_eq!(
            TrustedKeys { keys: &[] }.signer(&first),
            Ok(Signer::Publisher(a))
        );
        first.pop();
        assert!(trusted.signer(&first).is_err());
    }

    #[test]
    fn replaces_and_revokes_a_key() {
        let (a, first) = signed(1);
        let (b, second) = signed(2);
        let (c, third) = signed(3);
        let original = TrustedKeys { keys: &[a, b] };
        let updated = TrustedKeys { keys: &[b, c] };
        assert_eq!(original.signer(&first), Ok(Signer::Argone));
        assert_eq!(updated.signer(&first), Ok(Signer::Publisher(a)));
        assert_eq!(updated.signer(&second), Ok(Signer::Argone));
        assert_eq!(updated.signer(&third), Ok(Signer::Argone));
    }

    #[test]
    fn lists_distinct_usable_keys() {
        for (index, key) in RELEASE_KEYS.iter().enumerate() {
            assert!(!VerifyingKey::from_bytes(&key.0).unwrap().is_weak());
            assert!(!RELEASE_KEYS[..index].contains(key));
        }
        let trusted = TrustedKeys::built_in();
        match option_env!("ARGONE_TEST_PUBLIC_KEY") {
            Some(text) => assert_eq!(trusted.keys, &[PublicKey::from_hex(text).unwrap()]),
            None => assert_eq!(trusted.keys, RELEASE_KEYS),
        }
    }

    #[test]
    fn accepts_a_test_key_in_a_debug_build() {
        let text = "07".repeat(32);
        assert_eq!(test_key(Some(&text), true), Some(PublicKey([7; 32])));
        assert_eq!(test_key(None, false), None);
        assert_eq!(test_key(None, true), None);
    }

    #[test]
    #[should_panic(expected = "is for debug builds only")]
    fn refuses_a_test_key_in_a_release_build() {
        test_key(Some(&"07".repeat(32)), false);
    }

    #[test]
    #[should_panic(expected = "64 lowercase hexadecimal digits")]
    fn refuses_an_invalid_test_key() {
        test_key(Some(""), true);
    }
}
