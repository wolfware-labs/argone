# Module manifests

Each WebAssembly component carries one manifest. You can read it without
running the module. To package a plugin, save a UTF-8 TOML file
as `manifest.toml` and embed it in the finished component.

```toml
id = 'dev.example.hello'
name = 'Hello'
version = '1.2.3'
interface = '0.1.0'
description = 'Says hello.'
services = ['argone:text/changes@0.1.0']
subscriptions = ['argone:text/saved@0.1.0']
menu = ['dev.example.hello.greet', 'git.commit']
toolbar = ['dev.example.hello.greet']

[[commands]]
id = 'greet'
label = 'Say hello'

[[tool-windows]]
id = 'log'
label = 'Greeting log'
```

```sh
argone-sign embed module.wasm manifest.toml packed.wasm
```

Use a new output path. The tool checks the text and refuses input that
already has a manifest or signature. Rust's `link_section` puts the
section in a nested module, where the reader cannot find it. Distribute
`packed.wasm` as an unsigned plugin or [sign it](signing.md) starting
at step 2.

## Module IDs

An ID has one or more parts separated by dots. Each part starts with a
lowercase ASCII letter and continues with lowercase ASCII letters, digits
or hyphens. The whole ID, including dots, fits in 64 bytes. Argone uses
IDs without a dot for its own modules and reserves them all. Use a dotted
ID for a plugin.

The first part cannot be `core`, which names the core's own settings.
It also cannot be `con`, `prn`, `aux`, `nul`, `com0` through `com9` or
`lpt0` through `lpt9`. Argone excludes these Windows device names on
every platform so a storage folder named after a module ID can move
between systems.

## Format 1 keys

The [reader](../crates/argone-policy/src/manifest.rs) accepts at most
64 KiB (65,536 bytes) of TOML, including comments and whitespace.
Keys are case sensitive. The reader rejects unknown or repeated keys
and values of the wrong type.

| Key | Value |
|---|---|
| `id` | Required string. The [module ID](#module-ids). |
| `name` | Required string. The module's display name. |
| `version` | Required string. The module's version. |
| `interface` | Required string. The version of the Argone interface the module expects. |
| `description` | Optional string. One line of plain text up to 200 characters. Defaults to an empty string. |
| `services` | List of service names the module provides. |
| `subscriptions` | List of event names the module subscribes to. |
| `commands` | List of tables, each with a command's `id` and `label`. |
| `tool-windows` | List of tables, each with a tool window's `id` and `label`. |
| `menu` | List of command references in menu order. |
| `toolbar` | List of command references in toolbar order. |

Write both versions as `major.minor.patch`. Each number is an unsigned
64-bit decimal integer with no sign or leading zeros. No suffix is allowed.

The module name and each label need at least one letter or digit and fit
on one line of at most 60 characters. The reader counts Unicode scalar values and
uses Rust's `char::is_alphanumeric` for the letter or digit test, excluding
the blank Hangul fillers U+115F, U+1160, U+3164 and U+FFA0. The name, labels
and descriptions exclude control characters, line and paragraph separators
(U+2028 and U+2029) and direction controls (U+061C, U+200E, U+200F,
U+202A through U+202E and U+2066 through U+2069).

All six lists default to empty and can hold at most 256 items **in total**.
Each list must have distinct entries. For commands and tool windows the
reader checks IDs for duplicates within each list.

- Service and event names are strings of 1 to 128 ASCII bytes. Use lowercase
  letters, digits, `-`, `.`, `:`, `/` or `@`. Until #29 sets their grammar,
  the names are opaque. Compare each string in full, including any version.
- Each command or tool window needs exactly two strings. Its `id` is one
  ID part of at most 64 bytes. Its `label` is the text to display.
- A command reference is a string with the module ID, a dot and the command
  ID. Split at the last dot. A reference to this module's own command must
  match an entry in `commands`. A reference to another module's command can
  stand without that module present. Format 1 cannot place the core's own
  commands in a menu or toolbar.

## Section bytes

The manifest is a top-level WebAssembly custom section. For a TOML file
of *n* bytes, `embed` appends these fields in order.

| Field | Bytes |
|---|---|
| Section ID | `00` |
| Payload length | *n* + 17, encoded as an unsigned LEB128 32-bit integer |
| Name length | `0f` (15 bytes) |
| Name | ASCII `argone:manifest` |
| Format | `01` |
| Text | All *n* original TOML bytes |

Both lengths use unsigned 32-bit LEB128. The writer uses the shortest
encoding. The reader also accepts lengths padded to at most five bytes.
The payload length counts everything from the start of the name length
through the end of the text.

A missing or zero format byte is invalid. Format 1 may change until #29
closes. From then on any change to the keys or their rules raises the
format byte. A higher byte means the module needs a newer Argone. The
loader must handle it like an unsupported interface version.

## Loading order

Argone does not load module files yet. The WASM host work (#28) will
add the loader, including the ID comparison in step 3. The loader must
follow these steps in order.

1. Call `TrustedKeys::built_in().signer(file)` to check the signature.
   Stop on an invalid signature.
2. Pass the same bytes and the result to `manifest::identify(file, signer)`.
   It requires exactly one readable manifest, checks reserved IDs and pairs
   the ID with its owner. Argone owns linked modules and modules signed by
   Argone. A signed plugin's owner is its publisher's public key. An unsigned
   plugin's owner is the SHA-256 digest of the whole file.
3. Compare the ID with the one in the list of modules to load, from the
   workbench or the installed plugin's record. For shipped files, identify
   each file and look its ID up in that list. Never infer the expected ID
   from the file name.
4. Check that the host supports the interface version. Validate and compile
   the same WebAssembly bytes that passed the checks.

For inspection alone, `manifest::read(file)` reads the declarations without
checking the signer or the right to use the ID.
