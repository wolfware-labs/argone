//! System calls with no safe interface in the standard library.
//! This crate knows no Argone file, setting or message.

mod clock;
mod folder;

pub use clock::{monotonic_resolution, system_resolution};
pub use folder::{Exposure, create_private, exposure};
