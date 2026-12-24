//! Run WebAssembly components with a separate store for each module.

mod engine;
mod limits;

pub use engine::engine;
pub use limits::{Limits, State};
