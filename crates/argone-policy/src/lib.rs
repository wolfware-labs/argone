//! Rules for what Argone loads, how modules spell project paths, which
//! settings apply, how windows share stores and which modules are behind
//! a request, with no UI and no WebAssembly runtime.

#![forbid(unsafe_code)]

pub mod chain;
mod component;
pub mod folder;
pub mod manifest;
pub mod module;
pub mod module_file;
pub mod path;
pub mod registry;
pub mod settings;
pub mod signature;
pub mod signer;
pub mod store;
