//! Run WebAssembly components with a separate store for each module.

mod end;
mod engine;
mod limits;
mod module;
mod permit;
mod request;

pub use end::Ended;
pub use engine::{TimedEngine, engine, engine_with_manual_ticks};
pub use limits::{Limits, State};
pub use module::{Answer, Call, Module, start};
pub use permit::{Permit, Permits, RequestError};
