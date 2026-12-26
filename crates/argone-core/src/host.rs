//! Run WebAssembly components with a separate store for each module.

#[cfg(not(panic = "unwind"))]
compile_error!("The WASM host needs panic = \"unwind\" to contain failures in host code.");

mod end;
mod engine;
mod limits;
mod module;
mod permit;
mod request;
#[cfg(test)]
mod tests;

pub use end::Ended;
pub use engine::{TimedEngine, engine, engine_with_manual_ticks};
pub use limits::{Limits, State};
pub use module::{Answer, Call, Module, start};
pub use permit::{Permit, Permits, RequestError};
