# WebAssembly interfaces

This directory holds the WIT definitions shared by the host and WebAssembly
modules. The [Rust SDK](../sdk/argone-plugin/) will expose those interfaces to
module authors. The [minimal module](../features/minimal/) builds without
bindings while the interfaces are being designed.

The name `argone:core` is reserved for the core package. It will provide
window slots, commands, settings and host services. Each contract between
modules will have its own package, owned by the module that provides it.
The first contract package will be the editor's contract.

A [manifest](../docs/manifest.md#contract-names) names a contract by its
compatible version, so `argone:text/changes@0.1.3` becomes `argone:text/changes@0.1`.
