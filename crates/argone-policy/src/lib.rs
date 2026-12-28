//! Rules for what Argone loads, how modules spell project paths, which
//! settings apply, how windows share stores, which modules are behind
//! a request, what their grants allow and which characters the core can
//! draw, with no UI and no WebAssembly runtime.

#![forbid(unsafe_code)]

pub mod access;
pub mod capability;
pub mod chain;
mod component;
pub mod contract;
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
pub mod text;
pub mod version;
