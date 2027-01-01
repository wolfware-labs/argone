# WebAssembly interfaces

This directory holds the WIT definitions shared by the host and WebAssembly
modules. They live in the Rust SDK so that its package includes them.
The [Rust SDK](https://github.com/wolfware-labs/argone/blob/main/docs/sdk.md) exposes the
[core package](core/core.wit), `argone:core@0.1.0`.

- Import `callers` to begin a caller chain or copy a handle to one.
- Export `commands` to run the commands your manifest declares.
- Import `tabs` to open, rename, mark and close plain tabs.
- Export `lifecycle` to [report unsaved work](https://github.com/wolfware-labs/argone/blob/main/docs/sdk.md#tabs-and-unsaved-work)
  and learn whether the user canceled a change.
- Use the types in `contracts` for a refusal or a byte stream with a
  final result. This interface defines no functions. See the
  [contract guide](https://github.com/wolfware-labs/argone/blob/main/docs/sdk.md#contracts-between-modules) for an
  example you can run against a test host.

Each contract between modules will have its own package, owned by the
module that provides it.
The first contract package will be the editor's contract.

A [manifest](https://github.com/wolfware-labs/argone/blob/main/docs/manifest.md#contract-names) names a contract by its
compatible version, so `argone:text/changes@0.1.3` becomes `argone:text/changes@0.1`.
