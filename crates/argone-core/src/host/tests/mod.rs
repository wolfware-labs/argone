//! Run the host with small WebAssembly components.

mod activity;
#[path = "support/answers_first.rs"]
mod answers_first;
mod budget;
mod calls;
mod commands;
mod contract;
mod contracts;
mod events;
mod lifecycle;
mod limits;
#[path = "support/loop_wait.rs"]
pub(super) mod loop_wait;
mod module;
mod native;
mod publishing;
mod routing;
pub(super) mod support;
mod table;
mod tabs;
mod wasi;
