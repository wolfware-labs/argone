# Workspace layout

Run both builds from the repository root. [rust-toolchain.toml](../rust-toolchain.toml)
pins Rust and the WebAssembly target. [Cargo.toml](../Cargo.toml) pins the artic
revision used by the core.

```sh
cargo build --locked --workspace
cargo build --locked -p argone-minimal -p argone-sample --target wasm32-wasip3
```

The first command builds all eleven crates for the host, including the desktop
launcher and the editor library. The launcher exits without opening a window.
The second command builds the minimal module and the [sample plugin](sdk.md)
as WASI 0.3 components. Look for `argone_minimal.wasm` and `argone_sample.wasm`
in `wasm32-wasip3/debug/` under Cargo's target directory.

The [WASM host tests](../crates/argone-core/src/host/tests/wasi.rs) build
the Rust guests for `wasm32-wasip3` in release mode. Run them with
`cargo test --locked -p argone-core --lib tests::wasi`.

| Path | Package | Role |
|---|---|---|
| `crates/argone` | `argone` | Desktop launcher |
| `crates/argone-core` | `argone-core` | Shell and [WASM host](wasm-host.md) |
| `crates/argone-core/guests` | `argone-guests` | Rust programs for the host tests and benchmarks |
| `crates/argone-policy` | `argone-policy` | Module registry, identities, [manifests](manifest.md), [grants](access.md), the characters the core can draw, [module file checks](manifest.md#loading-order), [project paths](paths.md), [settings and shared stores](settings.md), signature checks, the [`argone-sign` tool](signing.md) and [caller chains](spikes/C1.20.md), with no UI, WebAssembly runtime or unsafe code |
| `crates/argone-os` | `argone-os` | System calls with no safe interface in Rust's standard library. This crate knows nothing about Argone files, settings or messages. |
| `crates/argone-abi` | `argone-abi` | Native interface shared by the core and editor |
| `crates/argone-message-size` | `argone-message-size` | Message size constants for the core and the SDK |
| `native/editor` | `argone-editor` | Editor library |
| `features/minimal` | `argone-minimal` | WebAssembly build check |
| `sdk/argone-plugin` | `argone-plugin` | Rust SDK for WebAssembly modules |
| `sdk/sample` | `argone-sample` | [Plugin with one command](sdk.md) |
| `tools/bench` | No package | Benchmarks, tests and the `results` example include [shared benchmark source](benchmarks.md) by path. Shipped code never includes it. |

Modules depend on interfaces. The native editor uses `argone-abi`. WebAssembly
modules use the SDK for the [WIT interfaces](../sdk/argone-plugin/wit/).
The WIT files live in the SDK so Cargo includes them in its package.
The Linux CI step [Build the packaged SDK](../.github/workflows/ci.yml)
checks this by building the unpacked SDK outside the repository.

No module depends on another module.
The [host router](../crates/argone-core/src/host/route.rs)
passes plain values and byte streams from WebAssembly modules to
other WebAssembly modules or [native providers](wasm-host.md#native-providers).
The policy crate selects the provider and checks grants.
Run the [tests with both guests](../crates/argone-core/src/host/tests/routing.rs)
with `cargo test --locked -p argone-core --lib host::tests::routing`.

The editor is a crate of its own that becomes part of the `argone` program.
The editing view work (#42) links it in. Until then the launcher does not use
it, and the workspace build only checks that it compiles.

The planned [files module](design/2026-12-22-argone-ide-design.md#files-and-views)
in `features/files` will use the core's file service under the
[access rules](design/2026-12-22-argone-ide-design.md#access-rules).
The shell will provide tabs and the dialog for the
[lifecycle hook](design/2026-12-22-argone-ide-design.md#lifecycle-hook).

`features/minimal` checks the component build and stands in for Argone's
own WebAssembly modules when M1 tests packaging, signing, updates and the
build without a module. Remove it and switch those checks to the first real
WebAssembly module in the same change that adds that module.
See [how to package Argone's modules](signing.md#package-argones-modules)
to build and sign each WebAssembly module.

## Check module dependencies

Run the same checks as Linux CI from the repository root with Python 3.11 or newer.

```sh
python3 -I -B tools/test_check_modules.py
python3 -I -B tools/check_modules.py
```

The [checker](../tools/check_modules.py) reads Cargo's declared dependencies,
including optional, target-specific, build and development dependencies.
The checker allows third-party registry dependencies. A Git dependency or
a Git `[patch]` cannot name a workspace crate, even under an alias. Other Git
dependencies and patches are allowed. The checker rejects every Git
`[replace]`. Use `[patch]` to override an outside crate.

A crate can depend on its own path, for example in a development dependency.
The table lists the other paths each crate can use.

| Package directory | Allowed path dependencies |
|---|---|
| Modules under `native/` | `crates/argone-abi` |
| Modules under `features/` | `sdk/argone-plugin` |
| `crates/argone-core` | `crates/argone-abi`, `crates/argone-policy` |
| `crates/argone-core/guests` | `sdk/argone-plugin` |
| `crates/argone-policy` | `crates/argone-os` |
| `crates/argone-os` | None |
| `crates/argone-abi` | `crates/argone-message-size` |
| `crates/argone-message-size` | None |
| `sdk/argone-plugin` | `crates/argone-message-size` |
| `sdk/sample` | `sdk/argone-plugin` |

The launcher, `crates/argone`, is the only crate without a row. It links
the core and will also link the editor in #42. The check fails if any
other workspace crate has no row.

Register each module as a workspace member. Put shared helpers outside
`native/` and `features/`. Add each helper to its callers' allowed lists
and give it its own row in `ALLOWED` so its dependencies get checked too.

Root `Cargo.toml` patches and replacements cannot point into the workspace.
The check does not cover patches in Cargo configuration files.

## Test without a module

Linux CI builds and tests the workspace with one WebAssembly module
left out at a time. Each new workspace member under `features/` gets
its own run automatically.

From the repository root, list the package names and pick one to leave out.

```sh
python3 -I -B tools/absent_modules.py list
python3 -I -B tools/absent_modules.py test argone-minimal
```

The [tool](../tools/absent_modules.py) copies the workspace without the
module's directory or its entry in `Cargo.toml`. Cargo updates the copy's
lockfile and builds in a fresh target directory. Your checkout stays unchanged.

## Spikes

Put each experiment under `spikes/`, with its own Cargo workspace and lockfile.
The product workspace excludes that directory. Keep experiments out of product
CI. Shipped crates must not depend on them. Keep the records and generated
tables beside `docs/spikes/<capability id>.md`, as in [C0.6](spikes/C0.6.md).
See [Publishing results](benchmarks.md#publishing-results).

Older spikes use `wasm32-wasip2`. The pinned toolchain no longer installs
that target. Run `rustup target add wasm32-wasip2` before building them.
