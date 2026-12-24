//! Load a compiled component and start independent formatter instances.

use std::path::Path;

use futures_executor::block_on;
use wasmtime::component::{Component, InstancePre, Linker, TypedFunc};
use wasmtime::{Engine, Result, Store, StoreLimits};

/// Trap on any call to an unresolved import.
pub fn linker(engine: &Engine, component: &Component) -> Result<Linker<StoreLimits>> {
    let mut linker = Linker::new(engine);
    linker.define_unknown_imports_as_traps(component)?;
    Ok(linker)
}

/// Load a compiled component from a file and prepare it for instantiation.
///
/// # Safety
///
/// The file must contain unmodified output from `Component::serialize`.
/// Keep it unchanged while the component or any instance remains alive.
pub unsafe fn load(
    engine: &Engine,
    linker: &Linker<StoreLimits>,
    path: &Path,
) -> Result<InstancePre<StoreLimits>> {
    // SAFETY: The caller guarantees the origin and lifetime of the mapped bytes.
    let component = unsafe { Component::deserialize_file(engine, path)? };
    linker.instantiate_pre(&component)
}

pub struct Formatter {
    store: Store<StoreLimits>,
    format: TypedFunc<(String,), (String,)>,
}

impl Formatter {
    pub fn start(pre: &InstancePre<StoreLimits>) -> Result<Self> {
        let mut store = crate::store(pre.engine());
        let instance = block_on(pre.instantiate_async(&mut store))?;
        let format = instance.get_typed_func(&mut store, "format")?;
        Ok(Self { store, format })
    }

    pub fn format(&mut self, source: String) -> Result<String> {
        let (output,) = block_on(self.store.run_concurrent(async |accessor| {
            self.format.call_concurrent(accessor, (source,)).await
        }))??;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine;

    const MODULE: &[u8] = include_bytes!(env!("WASM_COST_MODULE"));
    const SOURCE: &str = include_str!("../../guest/src/lib.rs");

    #[cfg(unix)]
    #[test]
    fn formats_after_load() -> Result<()> {
        use std::fs::{self, OpenOptions};
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;

        let engine = engine()?;
        let component = Component::new(&engine, MODULE)?;
        let linker = linker(&engine, &component)?;
        let bytes = component.serialize()?;
        let path = std::env::temp_dir().join(format!(
            "wasm-cost-{}-formats_after_load.cwasm",
            std::process::id()
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o400)
            .open(&path)?;
        let result = (|| -> Result<_> {
            file.write_all(&bytes)?;
            drop(file);
            // SAFETY: This test created the file exclusively from serialize().
            // The read-only file stays unchanged until the store drops.
            let pre = unsafe { load(&engine, &linker, &path)? };
            let mut formatter = Formatter::start(&pre)?;
            let output = formatter.format(SOURCE.to_owned())?;
            let again = formatter.format(output.clone())?;
            Ok((output, again))
        })();
        fs::remove_file(path)?;
        let (output, again) = result?;
        assert!(output.contains("async fn ping"));
        assert_eq!(again, output);
        Ok(())
    }

    #[test]
    fn starts_are_independent() -> Result<()> {
        let engine = engine()?;
        let component = Component::new(&engine, MODULE)?;
        let pre = linker(&engine, &component)?.instantiate_pre(&component)?;
        let mut first = Formatter::start(&pre)?;
        let mut second = Formatter::start(&pre)?;
        assert!(first.format("fn {".to_owned()).is_err());
        let output = second.format(SOURCE.to_owned())?;
        assert!(output.contains("async fn ping"));
        Ok(())
    }
}
