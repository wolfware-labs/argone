//! Rules for what Argone loads, which settings apply, how windows share
//! stores and which modules are behind a request, with no UI and no
//! WebAssembly runtime.

#![forbid(unsafe_code)]

pub mod chain;
pub mod folder;
pub mod registry;
pub mod settings;
pub mod signature;
pub mod signer;
pub mod store;
