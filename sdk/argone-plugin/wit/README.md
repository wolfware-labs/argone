# WebAssembly interfaces

This directory holds the WIT definitions shared by the host and WebAssembly
modules. They live in the Rust SDK so that its package includes them.
The [Rust SDK](../../../docs/sdk.md) exposes the
[core package](core/core.wit), `argone:core@0.1.0`.

- Import `callers` to begin a caller chain or copy a handle to one.
- Export `commands` to run the commands your manifest declares.
- Use the types in `contracts` for a refusal or a byte stream with a
  final result. This interface defines no functions. See the
  [contract guide](../../../docs/sdk.md#contracts-between-modules) for an
  example you can run against a test host.

Each contract between modules will have its own package, owned by the
module that provides it.
The first contract package will be the editor's contract.

A [manifest](../../../docs/manifest.md#contract-names) names a contract by its
compatible version, so `argone:text/changes@0.1.3` becomes `argone:text/changes@0.1`.
