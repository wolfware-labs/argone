//! Run `start` first. This separate process compiles nothing, so the snapshots
//! exclude memory the compiler retains. Each formatter maps a separate file.
//! With eight mappings of one file, PSS would count shared pages only once.

use std::io;

use wasm_cost_host::engine;
use wasm_cost_host::start::{self, Formatter};
use wasmtime::component::Component;
use wasmtime::{Result, ensure};

mod compiled;
#[path = "../../../../tools/bench/memory.rs"]
mod memory;

fn main() -> Result<()> {
    let paths = compiled::paths()?;
    for path in &paths {
        ensure!(
            path.try_exists()?,
            "missing {path:?}, run the start benchmark first"
        );
    }
    let engine = engine()?;
    let linker = {
        // SAFETY: The start benchmark publishes only serialize() output by
        // atomic rename. We trust the build tree because anyone able to write
        // it can already replace the benchmark binary. Mapped files stay intact.
        let component = unsafe { Component::deserialize_file(&engine, &paths[0])? };
        start::linker(&engine, &component)?
    };
    memory::snapshot()?.write_record(io::stdout(), "wasm.start.empty")?;

    let mut started = Vec::with_capacity(paths.len());
    for path in &paths {
        // SAFETY: These files all come from the same trusted build tree.
        // The writer replaces each file atomically, preserving live mappings.
        let pre = unsafe { start::load(&engine, &linker, path)? };
        let mut formatter = Formatter::start(&pre)?;
        drop(pre);
        let output = formatter.format(compiled::SOURCE.to_owned())?;
        assert!(output.contains("async fn ping"));
        assert_eq!(formatter.format(compiled::SOURCE.to_owned())?, output);
        drop(output);
        started.push(formatter);
        if started.len() == 1 {
            memory::snapshot()?.write_record(io::stdout(), "wasm.start.one")?;
        }
    }
    memory::snapshot()?.write_record(io::stdout(), "wasm.start.eight")?;
    Ok(())
}
