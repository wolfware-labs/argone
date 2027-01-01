//! Run WebAssembly components with a separate store for each module.

#[cfg(not(panic = "unwind"))]
compile_error!("The WASM host needs panic = \"unwind\" to contain failures in host code.");

mod activity;
mod caller;
mod code_cache;
mod command;
mod contract;
mod end;
mod engine;
mod lifecycle;
mod limits;
mod log;
mod module;
mod native;
mod permit;
mod pipe;
mod refusal;
mod request;
mod route;
mod shape;
mod state;
mod table;
#[cfg(test)]
mod tests;
mod timers;
mod wasi;

pub use activity::Activity;
pub use code_cache::CodeCache;
pub use end::Ended;
pub use engine::{TimedEngine, engine, engine_with_manual_ticks};
pub use lifecycle::{Asked, Change, Unsaved};
pub use limits::{Allowance, Limits};
pub use log::Output;
pub use module::{Answer, Call};
pub(crate) use module::{Module, start};
pub use native::Native;
pub use permit::RequestError;
pub(crate) use permit::{Permit, Permits};
pub use state::State;
pub use table::{Host, Modules, Source, Tab};
