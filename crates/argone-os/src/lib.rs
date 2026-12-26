//! System calls with no safe interface in the standard library.
//! This crate knows no Argone file, setting or message.

mod folder;

pub use folder::{Exposure, create_private, exposure};
