//! Configure Wasmtime and call the guest that handles scalars, streams and text.

use std::sync::Arc;

use futures_executor::block_on;
use wasmtime::component::{Component, StreamReader, TypedFunc, bindgen};
use wasmtime::{Config, Engine, Result, Store, StoreLimits, StoreLimitsBuilder};

pub mod start;

bindgen!({
    path: "../wit",
    world: "cost",
});

/// Byte count, first byte and last byte. Empty inputs have two zero bytes.
pub type Receipt = (u32, u8, u8);

pub struct Probe {
    store: Store<StoreLimits>,
    bindings: Cost,
    inspect: TypedFunc<(Arc<str>,), (Receipt,)>,
}

pub fn engine() -> Result<Engine> {
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .wasm_component_model_async(true)
        .concurrency_support(true)
        .epoch_interruption(true);
    Engine::new(&config)
}

/// Limit each linear memory to 64 MiB. The benchmarks include deadline
/// checks but never advance the epoch, so the deadline never expires.
pub(crate) fn store(engine: &Engine) -> Store<StoreLimits> {
    let limits = StoreLimitsBuilder::new().memory_size(64 << 20).build();
    let mut store = Store::new(engine, limits);
    store.limiter(|limits| limits);
    store.set_epoch_deadline(1_000_000);
    store
}

impl Probe {
    pub fn new(bytes: &[u8]) -> Result<Self> {
        let engine = engine()?;
        let component = Component::new(&engine, bytes)?;
        let mut store = store(&engine);
        let linker = start::linker(&engine, &component)?;
        let instance = block_on(linker.instantiate_async(&mut store, &component))?;
        let bindings = Cost::new(&mut store, &instance)?;
        let inspect = instance.get_typed_func(&mut store, "inspect")?;
        Ok(Self {
            store,
            bindings,
            inspect,
        })
    }

    pub fn ping(&mut self, value: u32) -> Result<u32> {
        block_on(
            self.store
                .run_concurrent(async |accessor| self.bindings.call_ping(accessor, value).await),
        )?
    }

    pub fn drain(&mut self, bytes: Vec<u8>) -> Result<Receipt> {
        block_on(self.store.run_concurrent(async |accessor| {
            let stream = accessor.with(|store| StreamReader::new(store, bytes))?;
            self.bindings.call_drain(accessor, stream).await
        }))?
    }

    pub fn inspect(&mut self, text: Arc<str>) -> Result<Receipt> {
        let (receipt,) = block_on(self.store.run_concurrent(async |accessor| {
            self.inspect.call_concurrent(accessor, (text,)).await
        }))??;
        Ok(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmtime::{Memory, MemoryType, Trap};

    const GUEST: &[u8] = include_bytes!(env!("WASM_COST_GUEST"));

    #[test]
    fn returns_scalar() -> Result<()> {
        let mut probe = Probe::new(GUEST)?;
        for value in [0, u32::MAX] {
            assert_eq!(probe.ping(value)?, value);
        }
        Ok(())
    }

    #[test]
    fn drains_to_end() -> Result<()> {
        let mut probe = Probe::new(GUEST)?;
        assert_eq!(probe.drain(vec![])?, (0, 0, 0));
        assert_eq!(probe.drain(vec![91])?, (1, 91, 91));
        for len in [4096, 8193] {
            let mut bytes = vec![42; len];
            bytes[0] = 3;
            bytes[len - 1] = 255;
            assert_eq!(probe.drain(bytes)?, (len as u32, 3, 255));
        }
        Ok(())
    }

    #[test]
    fn limits_stream_bytes() -> Result<()> {
        assert_eq!(
            Probe::new(GUEST)?.drain(vec![42; 65_536])?,
            (65_536, 42, 42)
        );
        assert!(Probe::new(GUEST)?.drain(vec![42; 65_537]).is_err());
        Ok(())
    }

    #[test]
    fn counts_utf8_bytes() -> Result<()> {
        let mut probe = Probe::new(GUEST)?;
        assert_eq!(probe.inspect(Arc::from(""))?, (0, 0, 0));
        assert_eq!(probe.inspect(Arc::from("a\0é"))?, (4, b'a', 0xa9));
        let original = format!("é{}!", "x".repeat(9_999_997));
        let text: Arc<str> = Arc::from(original.as_str());
        for _ in 0..2 {
            assert_eq!(probe.inspect(Arc::clone(&text))?, (10_000_000, 0xc3, b'!'));
            assert_eq!(&*text, original);
        }
        Ok(())
    }

    #[test]
    fn limits_text_bytes() -> Result<()> {
        let text = format!("{}!", "é".repeat(5_000_000));
        assert!(Probe::new(GUEST)?.inspect(text.into()).is_err());
        Ok(())
    }

    #[test]
    fn limits_linear_memory() -> Result<()> {
        let engine = engine()?;
        Memory::new(&mut store(&engine), MemoryType::new(1024, None)?)?;
        assert!(Memory::new(&mut store(&engine), MemoryType::new(1025, None)?).is_err());
        Ok(())
    }

    #[test]
    fn refuses_invalid_component() {
        assert!(Probe::new(b"invalid component").is_err());
    }

    #[test]
    fn traps_at_deadline() -> Result<()> {
        let mut probe = Probe::new(GUEST)?;
        assert_eq!(probe.ping(7)?, 7);
        probe.store.set_epoch_deadline(0);
        let error = probe.ping(8).unwrap_err();
        assert_eq!(error.downcast_ref::<Trap>(), Some(&Trap::Interrupt));
        Ok(())
    }
}
