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
capabilities = ['read-files', 'storage']
subscriptions = ['argone:text/saved@0.1']
menu = ['dev.example.hello.greet', 'git.commit']
toolbar = ['dev.example.hello.greet']

[[services]]
name = 'argone:text/changes@0.1'
requires = ['read-files']
reveals = ['read-files']

[[events]]
name = 'argone:text/changed@0.1'
requires = []
reveals = ['read-files']

[[commands]]
id = 'greet'
label = 'Say hello'
requires = []
reveals = []

[[settings]]
name = 'tone'
label = 'Greeting style'
default = 'warm'
choices = ['warm', 'formal']
effect = 'ordinary'
workbench = true

[[views]]
id = 'preview'
label = 'Greeting preview'
file-types = ['.hello', 'greeting']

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
and values of the wrong type. A bad entry rejects the whole file.
For TOML errors, the reader keeps up to 400 characters of the escaped
parser message and appends `...` if it cuts the message short.

| Key | Value |
|---|---|
| `id` | Required string. The [module ID](#module-ids). |
| `name` | Required string. The module's display name. |
| `version` | Required string. The module's version. |
| `interface` | Required string. The version of the Argone interface the module expects. |
| `description` | Optional string. One line of plain text up to 200 characters. Defaults to an empty string. |
| `capabilities` | List of [capability names](#capabilities) the module requests. |
| `services` | One table per service the module provides, with `name`, `requires` and `reveals`. |
| `events` | One table per event the module publishes, with `name`, `requires` and `reveals`. |
| `subscriptions` | List of [contract names](#contract-names) for events the module listens for. |
| `commands` | One table per command, with `id`, `label`, `requires` and `reveals`. |
| `settings` | One table per [setting](#settings). |
| `views` | One table per [view](#views), with `id`, `label` and `file-types`. |
| `tool-windows` | List of tables, each with a tool window's `id` and `label`. |
| `menu` | List of command references in menu order. |
| `toolbar` | List of command references in toolbar order. |

Write `version` and `interface` as `major.minor.patch`. Each number is an unsigned
64-bit decimal integer with no sign or leading zeros. No suffix is allowed.

The module name and each label need at least one letter or digit and fit
on one line of at most 60 characters. The reader counts Unicode scalar values and
uses Rust's `char::is_alphanumeric` for the letter or digit test, excluding
the blank Hangul fillers U+115F, U+1160, U+3164 and U+FFA0. The name, labels
and descriptions exclude control characters, line and paragraph separators
(U+2028 and U+2029) and direction controls (U+061C, U+200E, U+200F,
U+202A through U+202E and U+2066 through U+2069).

All ten top-level lists default to empty. Together they can hold at most
**256 entries**. Nested lists count toward the 64 KiB size limit only.
Each list must have distinct entries. Within a list of tables, the reader
checks for duplicate names or IDs. You can use inline tables or the
`[[commands]]` style shown above. A list of strings for `services` or a
command without `requires` or `reveals` no longer loads. The reader
rejects `themes` until #57 defines it.

## Contract names

Services, published events and subscriptions use short contract names.
For example, the WIT interface
`argone:text/changes@0.1.3` becomes `argone:text/changes@0.1`.

- Write `argone:<package>/<interface>@<version>` in at most 128 bytes.
  Both the package and interface start with a lowercase ASCII letter.
  Use lowercase ASCII letters and digits, with single hyphens between
  groups. A trailing hyphen is invalid. The package `argone:core` is
  reserved for the core.
- Below 1.0, keep the major and minor numbers (`0.1.3` becomes `0.1`).
  From 1.0 on, keep only the major number (`1.2.3` becomes `1`).
  In `0.N` or `N`, write a positive 64-bit unsigned decimal integer
  for `N`, without leading zeros. Versions below 0.1.0 and versions
  with suffixes have no short form.

The manifest reader checks the spelling. At each start, the host compares
the component's `argone:` exports with the manifest. Plain names and
other namespaces are outside this check.

Each export whose name starts with `argone:` must be an interface that
contains only functions, types and resources. The host refuses a bare
function or a nested interface. An interface with only types and resources
needs no service declaration and cannot provide a service.

A module can export two interfaces with functions from `argone:core`.

- For [`commands`](#commands-and-tool-windows), list the command IDs in
  `commands` instead of declaring a service.
- The optional [`lifecycle` hook](sdk.md#tabs-and-unsaved-work) needs no
  manifest entry. Export it once at a compatible version, such as
  `argone:core/lifecycle@0.1.0`. At startup the host checks both async
  functions, `prepare` and `finish`, against the
  [WIT types](../sdk/argone-plugin/wit/core/core.wit).

For other `argone:` interfaces with functions, export the full WIT name
and declare its short name in exactly one list, `services` or
`subscriptions`.
Publishing an event in `events` does not declare an export. Every service
needs a matching export. For a subscription, the export is optional.
Two exported contracts cannot share a short name. For example, the
module above can export `argone:text/changes@0.1.0` or
`argone:text/changes@0.1.3`, but it cannot export both.

Use the full WIT name for imports too. An imported contract needs a
valid short form but no manifest entry. You can import two patch
versions with the same short name. Across all imported interfaces,
including system interfaces, a module can import at most 64 distinct
resources.

When an import's short name appears in `events`, calling it
[publishes an event](sdk.md#publish-and-receive-events), even if a
service has the same name. Other contract imports call services.

The host checks functions on both sides of each contract outside
`argone:core`, including subscription exports. Each function must be
async, take an owned `caller` from `argone:core/callers` first and return
a `result`. Its error must be `refusal` or a variant with a case that
holds a `refusal`. Use only the
[supported types](sdk.md#choose-types-for-the-contract). A `byte-stream`
must be a whole argument or the whole success value.

Event functions take no byte stream and return no success value.
These rules apply to the publisher's import and the subscriber's
export. The manifest reader rejects a name that appears in both
`services` and `subscriptions`. If your module provides a service and
receives events, use separate interfaces for them.

## Capabilities

A declaration requests permission. The host [checks grants](access.md)
for contract calls and events. Commands do not use this check yet.
The reader accepts only these names.

- `read-files`, `write-files`, `watch-files`, `search` and `read-sources`
- `write-git` for writes to `.git` and `write-argone` for writes to `.argone`
- `run-programs`, `terminal` and `storage`
- `network:<host>` for one host, such as `network:example.org`

Write a host as a lowercase ASCII DNS name of at most 253 bytes. Each
dot-separated label has 1 to 63 letters, digits or hyphens. A hyphen
cannot start or end a label. The last label starts with a letter.
Use the `xn--` spelling for international names. Omit ports, paths and
trailing dots. IP addresses and wildcards are invalid. `localhost` passes
the spelling check. Whether a grant may reach a local or private address
is a separate decision in #30.

Every service, command and published event needs **both** lists, even
when empty (`[]`). Use only names from the module's `capabilities`.

- `requires` lists the capabilities needed to do the work.
- `reveals` lists the capabilities a receiver needs to get the result
  or event. For example, a service that returns text from project files
  lists `read-files` here.

Only the module can use its own storage. Request `storage` in
`capabilities` alone. The reader rejects it in either list above.

## Commands and tool windows

Each command, tool window or view has an `id` of one [ID part](#module-ids)
up to 64 bytes and a display `label`. Commands belong to the module and
need no contract name.

If you declare any commands, export `argone:core/commands@0.1.0` once.
Another patch version in the 0.1 series also works. The host refuses
to start the module if the interface is missing, if its `run` function
is missing or synchronous, or if the module exports the interface
without declaring any commands. The [Rust SDK](sdk.md) supplies the
export through `commands!`.

A menu or toolbar reference joins the module ID and command ID with a dot.
Split at the last dot. A reference to this module's own command must match
an entry in `commands`. A reference to another module's command can stand
without that module present. Format 1 cannot place the core's own commands
in a menu or toolbar.

## Settings

Each table needs a `name` (one ID part up to 64 bytes), a `label`, a
`default` and an `effect` of `inert`, `ordinary` or `access`. The example
declares `dev.example.hello.tone`. The module ID comes from the manifest.

| Kind | Default | Other required fields |
|---|---|---|
| Number | Nonnegative TOML integer within the bounds | `min` and `max`, inclusive nonnegative TOML integers |
| Text | String subject to the same 200-character, single-line rules as `description` | None |
| Switch | `true` or `false` | None |
| Choice | String from the list | `choices`, a list of distinct ID parts up to 64 bytes each |

Use bounds only for numbers and `choices` only for a choice. TOML integers
go up to 9,223,372,036,854,775,807. Free text cannot be inert.

The optional booleans `workbench`, `project` and `readable` default to
`false`. The first two let those layers supply a value. The third lets
other modules read it. [Trust and approval](settings.md#trust-and-approval)
still apply. For signed and unsigned plugins, free text counts as
`access` and the other kinds count as at least `ordinary`.

## Views

Each view needs a nonempty `file-types` list. A leading dot denotes an
ending, so `.hello` covers `welcome.HELLO`. Other entries name a whole
file, so `greeting` covers `Greeting` but excludes `greeting.txt`.
Both comparisons ignore ASCII case.

Use distinct entries of 1 to 64 bytes. Each needs at least one lowercase
ASCII letter or digit. The only other characters allowed are `.`, `-`,
`_` and `+`. A trailing dot is invalid. Several views can list the same
type. The reader checks declarations only. Choosing a view comes later.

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

Create the [WASM host](wasm-host.md) off the UI thread when opening
a workbench. If a file has the same expected ID as a
[native provider](wasm-host.md#native-providers), the host reports
`FileError::BuiltInId` for that file without reading it. The built-in
keeps its ID and the host checks the other files as usual.

For each remaining file the host calls
[`ModuleFile::read`](../crates/argone-policy/src/module_file.rs)
with the expected ID from the core's list of modules. The file name
does not establish the ID. The default file limit is 64 MiB.

1. `TrustedKeys::built_in().signer(file)` checks the signature. An
   invalid signature stops the check. A file may be unsigned.
2. `manifest::identify(file, signer)` uses the same bytes. It requires
   exactly one readable manifest, checks reserved IDs and pairs the
   module ID with its owner. Argone owns linked modules and modules
   signed by Argone. A signed plugin's owner is its publisher's public
   key. An unsigned plugin's owner is the SHA-256 digest of the file.
3. The declared module ID must match the expected ID.
4. The interface major and minor versions must match `INTERFACE`.
   The host currently accepts 0.1 with any patch version. For example,
   0.1.9 passes and 0.2.0 fails.

The host keeps the checked manifest, identity, path and SHA-256 digest.
On each start, `ModuleFile::read_again` reads the file under the same size
limit and compares its digest. A change fails that load. If the host
has a usable [saved entry](wasm-host.md#compiled-code) for those exact
bytes, it loads the entry. Otherwise, Wasmtime validates and compiles
the bytes from the second read. In both cases the host checks the
[imported and exported contracts](#contract-names) before linking
imports. A mismatch fails the load.

For inspection alone, `manifest::read(file)` reads the declarations without
checking the signer or the right to use the ID.
