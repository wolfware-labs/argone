//! Run the host with small WebAssembly components.

#[path = "support/answers_first.rs"]
mod answers_first;
mod calls;
mod limits;
#[path = "support/loop_wait.rs"]
pub(super) mod loop_wait;
mod module;
mod support;
mod table;
