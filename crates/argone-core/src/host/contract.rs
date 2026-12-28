//! Check the interfaces a module exports before it runs.

use argone_policy::manifest::Manifest;
use wasmtime::component::Component;
use wasmtime::component::types::ComponentItem;

/// Before enabling `implements`, check `ComponentExtern::implements` here too.
/// Before enabling canonical names, join each name with its version suffix.
pub(super) fn check(component: &Component, manifest: &Manifest) -> wasmtime::Result<()> {
    let engine = component.engine();
    let ty = component.component_type();
    let mut contracts = Vec::new();
    for (name, export) in ty.exports(engine) {
        if !name.starts_with("argone:") {
            continue;
        }
        let ComponentItem::ComponentInstance(interface) = export.ty else {
            wasmtime::bail!("the module exports {name}, which is not an interface");
        };
        let mut has_function = false;
        for (item, member) in interface.exports(engine) {
            match member.ty {
                ComponentItem::ComponentFunc(_) => has_function = true,
                ComponentItem::Type(_) | ComponentItem::Resource(_) => {}
                _ => wasmtime::bail!(
                    "the module exports {name}, where {item} is not a function or a type"
                ),
            }
        }
        if has_function {
            contracts.push(name);
        }
    }
    manifest.check_exports(contracts)?;
    Ok(())
}
