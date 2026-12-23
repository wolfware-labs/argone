//! Time scalar calls, stream reads and text transfers on a running component.

use std::hint::black_box;
use std::sync::Arc;

use wasm_cost_host::Probe;
use wasmtime::Result;

#[path = "../../../../tools/bench/mod.rs"]
mod bench;

fn main() -> Result<()> {
    let mut probe = Probe::new(include_bytes!(env!("WASM_COST_GUEST")))?;

    let value = 42;
    assert_eq!(probe.ping(value)?, value);
    bench::measure("wasm.ping", 100_000, || {
        let result = probe.ping(black_box(value)).expect("ping failed");
        assert_eq!(result, value);
        result
    })?;

    let mut bytes = vec![42; 65_536];
    bytes[0] = 3;
    bytes[65_535] = 255;
    let expected = (65_536, 3, 255);
    let mut streams = vec![bytes.clone(); 256].into_iter();
    assert_eq!(probe.drain(bytes)?, expected);
    bench::measure("wasm.stream.65536", streams.len() as u64, || {
        let bytes = streams.next().expect("missing stream input");
        let result = probe.drain(black_box(bytes)).expect("stream failed");
        assert_eq!(result, expected);
        result
    })?;

    for (size, iterations) in [(1024, 10_000), (1_048_576, 128), (10_000_000, 16)] {
        let name = format!("wasm.text.{size}");
        let text: Arc<str> = format!("é{}!", "x".repeat(size - 3)).into();
        let expected = (size as u32, 0xc3, b'!');
        assert_eq!(probe.inspect(Arc::clone(&text))?, expected);
        bench::measure(&name, iterations, || {
            let input = black_box(Arc::clone(&text));
            let result = probe.inspect(input).expect("text call failed");
            assert_eq!(result, expected);
            result
        })?;
    }
    Ok(())
}
