# Write a Rust plugin with one command

Build the [sample plugin](../sdk/sample/) and turn it into one WebAssembly
file. Its `greet` command writes a line to the module log. You can run the
command in the host tests. Argone's window cannot run commands yet, and
modules have no access to settings yet.

## Try the command

From the workspace root, run the test that builds the plugin, embeds its
manifest and calls `greet`.

```sh
cargo test --locked -p argone-core --lib the_sample_plugin_runs_its_command
```

The [test](../crates/argone-core/src/host/tests/commands.rs) checks that
the command succeeds and the log reads `Hello from the sample plugin`.
The test reads the log through `Host::output`, so look for a passing test
in your terminal.

## Match the command to the manifest

The sample's [Cargo.toml](../sdk/sample/Cargo.toml) builds a `cdylib` and
depends on `argone-plugin`. In [src/lib.rs](../sdk/sample/src/lib.rs),
implement `Commands` and pass the type to `commands!`. The macro exports
one async function for all the commands the plugin provides.

```rust
use argone_plugin::{Caller, Commands};

struct Sample;

impl Commands for Sample {
    async fn run(_caller: Caller, command: String) -> Result<(), String> {
        match command.as_str() {
            "greet" => {
                println!("Hello from the sample plugin");
                Ok(())
            }
            _ => Err(format!("unknown command {command}")),
        }
    }
}

argone_plugin::commands!(Sample);
```

List each ID in [manifest.toml](../sdk/sample/manifest.toml). The host
passes the local ID `greet` to `run`. The display label is `Say hello`.

```toml
id = "example.hello"
name = "Hello"
version = "0.1.0"
interface = "0.1.0"

[[commands]]
id = "greet"
label = "Say hello"
requires = []
reveals = []
```

> If you add a match arm and forget the manifest entry, the host returns
> `Unavailable` before calling the plugin. If you declare commands and
> forget `commands!`, the module fails to start.

## Make one file

Run these commands in the same Bash shell from the workspace root. Use new
output paths each time. The signing tool refuses to overwrite a file.

```sh
cargo build --locked -p argone-sample --target wasm32-wasip3
cargo build --locked -p argone-policy --bin argone-sign
out="${CARGO_TARGET_DIR:-target}"
"$out/debug/argone-sign" embed \
  "$out/wasm32-wasip3/debug/argone_sample.wasm" \
  sdk/sample/manifest.toml "$out/hello.wasm"
```

`hello.wasm` now contains both the component and its manifest. You can
use that file as an unsigned plugin. To add a publisher signature,
prepare the message from the packed file.

```sh
"$out/debug/argone-sign" message "$out/hello.wasm" "$out/message.bin"
```

Have your Ed25519 signer sign `message.bin`. In the same output directory,
save the 64 raw signature bytes as `signature.bin` and the public key as
64 lowercase hexadecimal digits in `key.hex`. Keep the private key with
the signer. Then verify the signature and attach it in one step.

```sh
"$out/debug/argone-sign" attach "$out/hello.wasm" \
  "$out/key.hex" "$out/signature.bin" "$out/hello-signed.wasm"
```

Use `hello-signed.wasm` as the signed plugin. See
[Signing WebAssembly modules](signing.md) for the file formats.

## Keep work between commands

- `run` owns a `Caller` for this request. Use `caller.copy()` when you
  need a second handle to the same chain. You can drop the original
  and keep the copy. Use `argone_plugin::begin()` for work the plugin
  starts on its own.
- Store state in a `static` for the life of this module instance.
  In the [routing tests](spikes/C1.7.md) on `wasm32-wasip3`,
  `thread_local!` storage lasted only one exported call.
- Take a value out of a locked slot and release the lock before
  `.await`. Another command may need the lock while you wait.
- Return `Err` with one line of text for a problem the user can fix.
  A panic ends the module. The next user command starts a new instance
  with fresh state.

See the [test plugin](../crates/argone-core/guests/src/lib.rs) for a
handle kept across calls and the [host guide](wasm-host.md#calls-between-modules)
for the limits on a request.
