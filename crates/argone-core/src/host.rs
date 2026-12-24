//! Run WebAssembly components with a separate store for each module.

mod engine;
mod limits;
mod module;
mod permit;

pub use engine::engine;
pub use limits::{Limits, State};
pub use module::{Answer, Call, Ended, Module, start};
pub use permit::{Permit, Refused};
