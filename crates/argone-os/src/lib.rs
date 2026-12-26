//! System calls with no safe interface in the standard library.
//! This crate knows no Argone file, setting or message.

#![deny(unsafe_code)]

mod folder;

pub use folder::{Exposure, create_private, exposure};
