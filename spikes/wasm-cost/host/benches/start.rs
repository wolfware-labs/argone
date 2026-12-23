//! Time compilation, the first answer from each file, loading and instantiation.
//! Before `wasm.start.first`, this process has already compiled the component
//! and run a formatter from memory. That row excludes one-time runtime setup.
//! The compiled files are in the page cache.

use std::fs::{self, File};
use std::hint::black_box;
use std::io::Write;

use wasm_cost_host::engine;
use wasm_cost_host::start::{self, Formatter};
use wasmtime::Result;
use wasmtime::component::Component;

#[path = "../../../../tools/bench/mod.rs"]
mod bench;
mod compiled;

fn main() -> Result<()> {
    let engine = engine()?;
    let bytes = include_bytes!(env!("WASM_COST_MODULE"));
    let component = Component::new(&engine, bytes)?;
    let linker = start::linker(&engine, &component)?;
    let expected = {
        let mut formatter = Formatter::start(&linker.instantiate_pre(&component)?)?;
        let output = formatter.format(compiled::SOURCE.to_owned())?;
        assert!(output.contains("async fn ping"));
        output
    };

    let paths = compiled::paths()?;
    let serialized = component.serialize()?;
    for path in &paths {
        let temp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut file = File::create_new(&temp)?;
        file.write_all(&serialized)?;
        drop(file);
        fs::rename(temp, path)?;
    }

    bench::measure("wasm.start.compile", 4, || {
        Component::new(&engine, black_box(bytes)).expect("compile formatter")
    })?;

    let load = |index: usize| {
        // SAFETY: This trusted build tree holds our serialize() output. Anyone
        // able to write it can already replace the benchmark binary. Renaming
        // fresh files into place leaves each mapped file unchanged.
        unsafe { start::load(&engine, &linker, &paths[index]) }
    };
    let mut inputs = vec![compiled::SOURCE.to_owned(); paths.len()]
        .into_iter()
        .enumerate();
    let mut started = Vec::with_capacity(paths.len());
    bench::measure("wasm.start.first", inputs.len() as u64, || {
        let (index, source) = inputs.next().expect("one fresh file for each start");
        let pre = load(black_box(index)).expect("load formatter");
        let mut formatter = Formatter::start(&pre).expect("start formatter");
        let output = formatter.format(black_box(source)).expect("format source");
        assert_eq!(output, expected);
        started.push((pre, formatter, output));
    })?;
    drop(started);

    bench::measure("wasm.start.load", 64, || {
        load(black_box(0)).expect("load formatter")
    })?;

    let pre = load(0)?;
    assert_eq!(
        Formatter::start(&pre)?.format(compiled::SOURCE.to_owned())?,
        expected
    );
    bench::measure("wasm.start.instantiate", 64, || {
        Formatter::start(black_box(&pre)).expect("start formatter")
    })?;
    Ok(())
}
