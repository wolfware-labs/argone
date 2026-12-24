//! Rules for what Argone loads, with no UI and no WebAssembly runtime.

#![forbid(unsafe_code)]

pub mod registry;
pub mod settings;
pub mod signature;
pub mod signer;
pub mod store;
