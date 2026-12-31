# Signing WebAssembly modules

Use `argone-sign` to prepare a message and check the result from an external
signer. Only the signer needs the private key.

1. `argone-sign embed module.wasm manifest.toml packed.wasm` checks and
   embeds the [manifest](manifest.md) in the finished component.
2. `argone-sign message packed.wasm message.bin` writes the 56 bytes to sign.
3. Sign that file with Ed25519. Save the 64 raw signature bytes in
   `signature.bin`. Put the 32-byte public key in `key.hex` as 64 lowercase
   hexadecimal digits with an optional final newline.
4. `argone-sign attach packed.wasm key.hex signature.bin signed.wasm` checks
   the signature against the module and public key before writing the result.
5. For Argone's own modules, `argone-sign check signed.wasm` exits with 0
   and prints nothing if this build recognizes the signer as Argone and
   can read the manifest. It rejects unsigned modules, damaged signatures,
   keys outside its trust list and missing or invalid manifests.

`embed`, `message` and `attach` refuse signed inputs and existing outputs.
A command exits with 2 for incorrect arguments or 1 for a file, manifest
or signature error. If a write fails, the tool tries to remove the partial
file and reports any cleanup failure. Discard that file before trying again.

## What the signature covers

The message starts with the ASCII bytes of `argone-wasm-signature-1` and a
zero byte. The remaining 32 bytes are the SHA-256 digest of the entire
unsigned component. The signature covers the embedded manifest, including
the module ID, version and interface version.

The last top-level section is a custom section named `argone:signature`.
Its 97 bytes after the name are the format byte `01`, the public key and
the signature, in that order. The complete section takes 116 bytes.
The [verifier](../crates/argone-policy/src/signature.rs) checks section
boundaries and the signature.

Before accepting a module file, the host calls
[`ModuleFile::read`](../crates/argone-policy/src/module_file.rs) to check
the signature, manifest, expected ID and interface version. The host keeps
the file's digest. On each start it reads the file again and refuses to
start the module if the digest changed. See
[Loading order](manifest.md#loading-order).

## Package Argone's modules

Each workspace member under `features/` becomes one signed file named after
its Cargo package, such as `argone-minimal.wasm`. File names are unsigned.
Each module needs a `manifest.toml` with a unique module ID and the same
version it sets in its own `Cargo.toml`. The host takes each file with
its expected ID and refuses a file that declares a different ID.

Run the [packaging tool](../tools/package_modules.py) from the workspace
root in Bash on Linux with Python 3.11 or newer. Both commands require a
new output directory. They publish it only when every module succeeds.

Start with this block, then choose one signer below. `prepare` builds
each module separately in release mode for `wasm32-wasip3`. It embeds
the manifest before preparing the signing message. It writes
`<package>.wasm` and `<package>.message` for each one.

```bash
set -e -o pipefail
unset ARGONE_TEST_PUBLIC_KEY
D="$(mktemp -d)"
python3 -I -B tools/package_modules.py prepare "$D/unsigned"
```

Before signing, compare each message with the module you prepared.
Its last 32 bytes must match the SHA-256 digest of that original
`<package>.wasm`. Keep the original or its digest separate from any files
you transfer to a signer.

Save each signature beside its message as `<package>.sig`. Run `finish`
in the same workspace. It refuses missing or extra `.wasm` files, attaches
each signature and runs `argone-sign check` on the result. Only the signed
`.wasm` files go into the output directory. The tool builds `argone-sign`
in the dev profile so it can use a test key.

Run the packaging tests from the workspace root on Linux with OpenSSL
installed.

```sh
python3 -I -B tools/test_package_modules.py
```

### Try a test key

Use OpenSSL and `wasm-tools`. For an Ed25519 public key, the last 32 bytes of
the DER encoding are the raw key. Keep the throwaway private key inside
the temporary directory.

```bash
(
  umask 077
  openssl genpkey -algorithm ed25519 -out "$D/test.pem"
)
openssl pkey -in "$D/test.pem" -pubout -outform DER |
  tail -c 32 | od -An -v -tx1 | tr -d ' \n' > "$D/test.hex"
for message in "$D"/unsigned/*.message
do
  openssl pkeyutl -sign -rawin -inkey "$D/test.pem" \
    -in "$message" -out "${message%.message}.sig"
done
ARGONE_TEST_PUBLIC_KEY="$(cat "$D/test.hex")" \
  python3 -I -B tools/package_modules.py finish "$D/unsigned" "$D/test.hex" "$D/signed"
for module in "$D"/signed/*.wasm
do
  wasm-tools validate --features all "$module"
done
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

Pass `Signer::Argone` directly to tests of host policy. The Linux CI step
"Test the signer and a signed module with a debug key" runs
[`a_module_signed_by_argone_needs_no_grant`](../crates/argone-core/src/host/tests/routing.rs)
with a build that trusts the test key. Keep the test key out of the release list.

### Sign with AWS KMS

**The KMS commands have not run yet.** Set `KEY` to the release key alias.
Leave `ARGONE_TEST_PUBLIC_KEY` unset so `check` uses the release keys.
Until the list contains the release public key, `finish` will refuse the
result. The AWS CLI returns a Base64-encoded
[DER public key](https://docs.aws.amazon.com/cli/latest/reference/kms/get-public-key.html)
and a Base64-encoded [signature](https://docs.aws.amazon.com/cli/latest/reference/kms/sign.html).

```bash
unset ARGONE_TEST_PUBLIC_KEY
aws kms get-public-key --key-id "$KEY" --query PublicKey --output text |
  base64 --decode | tail -c 32 | od -An -v -tx1 | tr -d ' \n' > "$D/release.hex"
for message in "$D"/unsigned/*.message
do
  aws kms sign --key-id "$KEY" --message "fileb://$message" \
    --message-type RAW --signing-algorithm ED25519_SHA_512 \
    --query Signature --output text | base64 --decode > "${message%.message}.sig"
done
python3 -I -B tools/package_modules.py finish "$D/unsigned" "$D/release.hex" "$D/signed"
```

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

Generate and use the spare on an offline computer. Keep two copies on
encrypted USB drives in different places. Carry each `<package>.message`
to the offline computer, check it against the original module's digest
and sign it there. Bring back each `<package>.sig` and run `finish` with
the spare's public key and `ARGONE_TEST_PUBLIC_KEY` unset.

## Replace or revoke a key

Ship a new Argone release with the updated list. Sign the bundled modules
again with a key on that list. Modules and settings cannot add keys.

`Host::new` uses `TrustedKeys::built_in()`. A module signed by Argone
must declare its capabilities but needs no stored grant. See
[who needs a grant](access.md#who-needs-a-grant).

A valid signature from a removed or unknown key identifies a publisher.
A component without a signature is unsigned. `manifest::identify` refuses
reserved module IDs in both cases. The host refuses a file with an
invalid signature.
