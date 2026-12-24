# Signing WebAssembly modules

Use `argone-sign` to prepare a message and check the result from an external
signer. Only the signer needs the private key.

1. `argone-sign message module.wasm message.bin` writes the 56 bytes to sign.
2. Sign that file with Ed25519. Save the 64 raw signature bytes in
   `signature.bin`. Put the 32-byte public key in `key.hex` as 64 lowercase
   hexadecimal digits with an optional final newline.
3. `argone-sign attach module.wasm key.hex signature.bin signed.wasm` checks
   the signature against the module and public key before writing the result.

Both commands refuse signed inputs and existing outputs. A command exits
with 2 for incorrect arguments or 1 for a file or signature error. If a
write fails, the tool tries to remove the partial file and reports any
cleanup failure. Discard that file before trying again.

## What the signature covers

The message starts with the ASCII bytes of `argone-wasm-signature-1` and a
zero byte. The remaining 32 bytes are the SHA-256 digest of the entire
unsigned component. That includes the code and the embedded manifest with
the module ID, version and interface version.

The last top-level section is a custom section named `argone:signature`.
Its 97 bytes after the name are the format byte `01`, the public key and
the signature, in that order. The complete section takes 116 bytes.
The [verifier](../crates/argone-policy/src/signature.rs) checks section
boundaries and the signature. The host must validate the manifest and
WebAssembly separately and compile the same bytes it checked.

## Try a test key

Run this in Bash on Linux from the workspace root with OpenSSL and
`wasm-tools`. For an Ed25519 public key, the last 32 bytes of the DER
encoding are the raw key. Store the throwaway private key only in the
temporary directory.

```bash
set -e -o pipefail
umask 077
D="$(mktemp -d)"
cargo build --locked -p argone-minimal --target wasm32-wasip2
W="${CARGO_TARGET_DIR:-target}/wasm32-wasip2/debug/argone_minimal.wasm"
openssl genpkey -algorithm ed25519 -out "$D/test.pem"
openssl pkey -in "$D/test.pem" -pubout -outform DER |
  tail -c 32 | od -An -v -tx1 | tr -d ' \n' > "$D/test.hex"
cargo run --locked -p argone-policy --bin argone-sign -- \
  message "$W" "$D/message.bin"
openssl pkeyutl -sign -rawin -inkey "$D/test.pem" \
  -in "$D/message.bin" -out "$D/signature.bin"
cargo run --locked -p argone-policy --bin argone-sign -- \
  attach "$W" "$D/test.hex" "$D/signature.bin" "$D/signed.wasm"
wasm-tools validate --features all "$D/signed.wasm"
```

To trust this test key alone, build in the same shell.

```bash
ARGONE_TEST_PUBLIC_KEY="$(cat "$D/test.hex")" \
  cargo build --locked --workspace
```

The compiler reads `ARGONE_TEST_PUBLIC_KEY`. Setting it at runtime has no
effect. A build with debug assertions accepts exactly 64 lowercase
hexadecimal digits. A build without debug assertions, including the
standard release profile, rejects any value, even an empty string.
Delete the temporary directory when you finish testing.

Pass `Signer::Argone` directly to tests of host policy. For an end-to-end
test that needs a signed component, use a separate CI step to build with
the test key. Keep the test key out of the release list.

## Release key and offline spare

Packaging (#35) will create both keys and add their public halves to
[`RELEASE_KEYS`](../crates/argone-policy/src/signer.rs). Until then the
list is empty.

Generate the release key in [AWS KMS](https://docs.aws.amazon.com/kms/latest/developerguide/symmetric-asymmetric.html)
with key spec `ECC_NIST_EDWARDS25519` and usage `SIGN_VERIFY`. KMS performs
the signing operation. The release job cannot export the private key.
Grant `kms:Sign` only to the release signing role. A maintainer must approve
the release job before it can use that role.

Use [`ED25519_SHA_512` with message type `RAW`](https://docs.aws.amazon.com/kms/latest/developerguide/symm-asymm-choose-key-spec.html).
Send the 56-byte message directly. The prehashed variant
`ED25519_PH_SHA_512` produces a different signature that `attach` rejects.

**The KMS commands have not run yet.** Packaging will test them. Set `KEY`
to the release key alias. Use the module path `W` and directory `D` from
the message step above. The AWS CLI returns a Base64-encoded
[DER public key](https://docs.aws.amazon.com/cli/latest/reference/kms/get-public-key.html)
and a Base64-encoded [signature](https://docs.aws.amazon.com/cli/latest/reference/kms/sign.html).

```bash
set -e -o pipefail
aws kms get-public-key --key-id "$KEY" --query PublicKey --output text |
  base64 --decode | tail -c 32 | od -An -v -tx1 | tr -d ' \n' > "$D/release.hex"
aws kms sign --key-id "$KEY" --message "fileb://$D/message.bin" \
  --message-type RAW --signing-algorithm ED25519_SHA_512 \
  --query Signature --output text | base64 --decode > "$D/release.sig"
cargo run --locked -p argone-policy --bin argone-sign -- \
  attach "$W" "$D/release.hex" "$D/release.sig" "$D/release.wasm"
```

Generate and use the spare on an offline computer. Keep two copies on
encrypted USB drives in different places. Carry `message.bin` to the
offline computer, sign it there and bring back `signature.bin`. Run
`attach` with the spare's public key.

## Replace or revoke a key

Ship a new Argone release with the updated list. Sign the bundled modules
again with a key on that list. Modules and settings cannot add keys.

The host must call `TrustedKeys::built_in().signer(file)`. Only `Signer::Argone`
skips the permission prompt. A valid signature from a removed or unknown
key identifies a publisher. A component without a signature is unsigned.
Refuse reserved module IDs in both cases. Reject invalid signatures.
