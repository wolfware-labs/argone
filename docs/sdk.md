# Write a Rust plugin with commands and contracts

Build the [sample plugin](../sdk/sample/) and turn it into one WebAssembly
file. Its `greet` command writes a line to the module log. You can run the
command in the host tests. A plugin can open tabs, report unsaved work
and call another module using plain values and byte streams. The window
cannot run commands or draw tabs yet. Modules have no access to settings yet.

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

A command owns a `Caller` for this request. To do more work for the same
caller later, save the handle in a static
[`State`](../sdk/argone-plugin/src/state.rs). Use `caller.copy()` if you
still need the original handle.

```rust
use argone_plugin::{Caller, State};

static KEPT: State<Option<Caller>> = State::new(|| None);

pub fn remember(caller: Caller) {
    KEPT.with(|slot| *slot = Some(caller));
}

pub fn take_caller() -> Option<Caller> {
    KEPT.with(Option::take)
}
```

`State` creates its value on first use. Take the handle out with `with`
before you `.await` a call. The closure releases the lock when it returns.
Entering the same state from inside the closure or initializer panics.

- On `wasm32-wasip3`, [`thread_local!`](spikes/C1.7.md) lasts for one
  exported call. A static `State` lasts for the module instance.
- Return `Err` with one line of text for a problem the user can fix.
  A panic ends the module. The next user command starts a new instance
  with fresh state.

## Tabs and unsaved work

Use `tabs::open` for a tab that needs no file or editor. Keep the number
it returns. You can rename the tab with `tabs::set_title` and show or
hide the unsaved changes mark with `tabs::set_changed`.

Try this in place of the sample's `src/lib.rs`. The same `greet` command
opens a draft greeting. If the host asks what a close would lose, the
plugin names the draft. If the user cancels, the plugin keeps its number.

```rust
use argone_plugin::{Caller, Change, Commands, Lifecycle, State, tabs};

struct Sample;

static DRAFT: State<Option<u64>> = State::new(|| None);

impl Commands for Sample {
    async fn run(_: Caller, _: String) -> Result<(), String> {
        DRAFT.with(|draft| {
            if draft.is_none() {
                let id = tabs::open("Greeting").ok_or("Too many tabs")?;
                tabs::set_changed(id, true);
                *draft = Some(id);
            }
            Ok(())
        })
    }
}

impl Lifecycle for Sample {
    async fn prepare(_: Caller, change: Change) -> Vec<String> {
        let Some(id) = DRAFT.with(|draft| *draft) else {
            return vec![];
        };
        let at_risk = match change {
            Change::Tab(tab) => tab == id,
            Change::Modules(ids) => ids.iter().any(|id| id == "example.hello"),
        };
        if at_risk { vec!["Greeting".into()] } else { vec![] }
    }

    async fn finish(_: Caller, change: Change, canceled: bool) {
        if !canceled && let Change::Tab(tab) = change {
            DRAFT.with(|draft| {
                if *draft == Some(tab) {
                    *draft = None;
                }
            });
        }
    }
}

argone_plugin::commands!(Sample);
argone_plugin::lifecycle!(Sample);
```

The hook is optional. The host treats a plugin without `lifecycle!` as
ready, even if a tab has a changed mark. No window action calls the hook yet.

1. In `prepare`, save what you can. Return the names of items still at
   risk, or an empty list if you are ready. The tab may already be gone.
2. In `finish`, resume work if the user canceled. Otherwise forget the
   tab that closed. All tabs disappear when the module stops.

> Calling `tabs::close` yourself skips the hook. Forget the number when
> you close the tab. A late rename or mark change does nothing.

See the [host's text and list limits](wasm-host.md#tabs-and-unsaved-work).

## Contracts between modules

The [caller](../crates/argone-core/guests/examples/contracts.rs) and
[provider](../crates/argone-core/guests/examples/provider.rs) share a
WIT contract. They run in separate stores. Run the first test suite
to see plain values and streams cross between them. The second suite
tries streams against a
[test host](../crates/argone-core/src/host/tests/support/notes.rs).

```sh
cargo test --locked -p argone-core --lib host::tests::routing
cargo test --locked -p argone-core --lib host::tests::contracts
```

### Share types and pass on the caller

1. Define the provider's interface in its own WIT package. See
   [notes.wit](../crates/argone-core/guests/wit/notes.wit) for an
   interface the guest both imports and exports.
2. Make every function async. Take an owned `caller` first and return
   a `result`, even for an empty answer. Use `refusal` as the error
   type. If you need to report other errors too, use a variant with
   a case that holds a `refusal`.
3. Use the same `wit-bindgen` version as the SDK. In `wit_bindgen::generate!`,
   point `path` at the [core package](../sdk/argone-plugin/wit/core/core.wit)
   and your WIT.
   Map the two interfaces to the SDK with these supported paths.

```rust
with: {
    "argone:core/callers@0.1.0": argone_plugin::bindings::argone::core::callers,
    "argone:core/contracts@0.1.0": argone_plugin::bindings::argone::core::contracts,
},
```

Pass the `Caller` you received to the next function. You can also move
it into a stream writer or keep it in `State`. Use `argone_plugin::begin()`
only for work the module starts on its own. It starts a new caller chain.

### Publish and receive events

Use one contract to tell several modules about a change. Run the
publishing tests to see two subscribers receive the same edits.

```sh
cargo test --locked -p argone-core --lib -- host::tests::publishing
```

1. Define the interface as in [changes.wit](../crates/argone-core/guests/wit/changes.wit).
   Each function takes a caller first and returns a result with no
   success value, such as `result<_, refusal>`. Leave out byte streams.
2. In the [publisher](../crates/argone-core/guests/examples/publisher.rs),
   import the interface. List its [short name](manifest.md#contract-names)
   in `events` with `requires` and `reveals`. Call the imported function,
   for example `changed::edited(who, edit).await`.
3. In each [subscriber](../crates/argone-core/guests/examples/subscriber.rs),
   export the interface and list the same short name in `subscriptions`.
   The subscriber cannot also list that name in `services`.

The publisher gets `ok` as soon as the host accepts the event, even
if nobody receives it. The host discards each subscriber's answer.

- `not-allowed` means the grant check failed for the publisher or
  a module in its caller chain.
- `too-large` means the arguments together, excluding the caller,
  exceeded the event limit.
- For `unavailable`, check the import's short name in `events` first.
  If you omitted the name or listed another 0.x minor version, the host
  treats the import as a service. It calls the provider if it finds one
  and returns `unavailable` if it finds none. A publication can also
  fail this way if the publisher's run ends or the workbench closes.

> The default event limit is **4 MiB**. [`check_size`](#check-the-size-before-sending)
> checks against 32 MiB, so an event can pass that check and still get
> `too-large`.

A subscriber starts events from one publisher in order. A later event
can finish before an earlier one. Events from different publishers
have no guaranteed order.

Read the current state when you receive an event. The host can
[skip a delivery](wasm-host.md#events) without telling you.

### Choose types for the contract

| Use | Leave out |
|---|---|
| `bool`, `u32`, `u64`, `s32`, `s64`, `f64`, `string` | 8-bit and 16-bit numbers, `f32`, `char` |
| Lists, records, enums, variants, options and results | Maps, fixed-length lists, flags, error contexts and general tuples |
| The core's `byte-stream` and `refusal`, plus the leading owned `caller` | Other streams, futures and resources, including borrowed handles |

Use `byte-stream` only as a whole argument or as the whole success value.
A module that puts one inside a list, record, variant, option, inner
result or error does not load.

Keep each record field name and case name within 40 UTF-8 bytes.
A field holding an enum or variant can carry two names at once. For
binary data use `byte-stream`, which pairs a stream of bytes with its
final result. The [host checks grants](wasm-host.md#send-a-byte-stream)
before handing over each piece, even when those bytes are already
waiting in the buffer.

### Check the size before sending

The request and answer each have a 32 MiB limit. Call `check_size`
on all arguments together except the caller. For an answer that could
be large, check the entire result as one value. The SDK returns
`Err(Refusal::TooLarge)` if the sum exceeds the limit.

As a provider, check your answer before making any lasting change.
If that check fails and you return `too-large`, the caller sees
`interrupted`. The host treats any refusal from a provider this way
because it cannot tell what took effect. Use a separate case of your
error variant to report an ordinary application error.

```rust
use argone_plugin::{Refusal, check_size, size};

pub struct Note {
    pub id: u32,
    pub title: String,
}

size!(record Note { id, title });

pub fn check_note(note: &Note, revision: u64) -> Result<(), Refusal> {
    check_size(&[note, &revision])
}
```

For a generated type, list every field or case in `size!`. A missing
field or case causes a compile error. For a variant with an empty case
and one carrying text, write
`size!(variant Event { Closed, Renamed(name) });`.
Use the same form for enums, with no payloads.

- Count 64 bytes for each value, including a container itself and
  each value inside. An absent payload adds nothing.
- Add a string's UTF-8 byte length. An empty string costs 64 bytes.
- Count a byte stream as three values, or 192 bytes. Its contents
  travel separately. The host also reserves 64 KiB of the caller's
  total for each stream, including a possible stream answer. This
  [buffer](wasm-host.md#what-a-request-costs) falls outside `check_size`,
  so even a call that passes the check can return `busy`.

A list of 524,287 `u32` values uses exactly 32 MiB. For more numbers,
send several calls with a smaller list in each. Leave room for other
arguments, such as the part number. For bytes, use a stream.

### Check the end of a stream

Call `send` only inside an exported async call. Outside one it panics.
Pass the stream through a contract call. Even a call to your own
service gives the reader a new stream. Reading the original stream
directly to the end in the same module stops that module.

The closure can keep writing after the function answers. Each `write`
waits for room in the host's buffer. Use `?` to stop if the reader
leaves. The SDK reports success only after the writer finishes.
A writer that reports success early and then stops can make a short
stream look complete. The host cannot detect that mistake.

```rust
use argone_plugin::{ByteStream, Reader, Refusal, send};

pub fn provide(bytes: Vec<u8>) -> ByteStream {
    send(async move |mut writer| {
        writer.write(bytes).await?;
        Ok(())
    })
}

pub async fn receive(stream: ByteStream) -> Result<Vec<u8>, Refusal> {
    Reader::from(stream).read_to_end(1 << 20).await
}
```

`read_to_end` returns the bytes only after a successful final result.
Here it returns `TooLarge` above 1 MiB. A writer that returns
`Err(Stopped)` leaves the reader with `Interrupted`.

> Receiving the last bytes does not prove the transfer succeeded.
> With `Reader::next`, append each piece of up to 64 KiB to one buffer.
> Limit its total size as `read_to_end` does. Wait for `Ok(None)` before
> acting on the data. An error invalidates the transfer.

Later calls to `next` repeat the same final result, including an error.
Finish each read. Dropping the pending read can lose bytes.
Dropping a pending write can also lose bytes. If you drop one, the
closure passed to `send` must return `Err(Stopped)`.

### Decide whether to retry

The [core package](../sdk/argone-plugin/wit/core/core.wit) defines
nine refusal cases.
Use this table for a refusal you receive from a call or stream. If
your own `read_to_end` hits its limit, the provider has already sent
data. Check what took effect before repeating the call.

| Refusal | What happened | When to retry |
|---|---|---|
| `busy` | No room for the request. The provider did not run. | When there is room |
| `too-large` | The request exceeded the limit. The provider did not run. | With less data |
| `unavailable` | No provider or no such function. Nothing ran. | When the provider offers the function |
| `not-allowed` | A module in the chain lacks a grant. Nothing ran. | After the grants change |
| `different-type` | Parameter names, types or results differed. Nothing ran. | Do not retry |
| `unsupported-type` | Reserved. The host never sends this refusal because a module with an unsupported contract type does not load. | Do not retry |
| `interrupted` | The provider or stream writer stopped, or the provider returned a refusal, including one for an oversized answer. | Check what took effect first |
| `answer-lost` | The provider ran but the answer could not reach you. | Do not retry |
| `withheld` | A check failed after the provider started. | Do not retry |

See the [host guide](wasm-host.md#calls-between-modules) for how the
host tracks the caller chain and charges for requests.
