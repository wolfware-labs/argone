//! Check the interfaces a module imports and exports before it runs.

use super::shape::{check_type, is_refusal, is_stream};
use argone_policy::contract::ContractName;
use argone_policy::manifest::{Manifest, is_callers, is_commands};
use wasmtime::component::types::{ComponentFunc, ComponentItem};
use wasmtime::component::{Component, ResourceType, Type};

/// Before enabling `implements`, check `ComponentExtern::implements` here too.
/// Before enabling canonical names, join each name with its version suffix.
pub(super) fn check(component: &Component, manifest: &Manifest) -> wasmtime::Result<()> {
    let engine = component.engine();
    let ty = component.component_type();
    let mut callers = Vec::new();
    for (name, import) in ty.imports(engine) {
        if is_callers(name)
            && let ComponentItem::ComponentInstance(interface) = import.ty
            && let Some(ComponentItem::Resource(caller)) =
                interface.get_export(engine, "caller").map(|item| item.ty)
        {
            callers.push(caller);
        }
    }
    let mut contracts = Vec::new();
    let exports = ty.exports(engine).map(|item| (true, item));
    let imports = ty.imports(engine).map(|item| (false, item));
    for (export, (name, interface)) in exports.chain(imports) {
        let Some(path) = name.strip_prefix("argone:") else {
            continue;
        };
        let core = path.starts_with("core/");
        if !export && core {
            continue;
        }
        let direction = if export { "exports" } else { "imports" };
        let ComponentItem::ComponentInstance(interface) = interface.ty else {
            wasmtime::bail!("the module {direction} {name}, which is not an interface");
        };
        if !export && ContractName::from_interface(name).is_err() {
            wasmtime::bail!("the module imports {name}, which is not a contract name");
        }
        let mut has_function = false;
        for (item, member) in interface.exports(engine) {
            match member.ty {
                ComponentItem::ComponentFunc(function) => {
                    has_function = true;
                    if !core && let Err(reason) = check_function(&function, &callers) {
                        wasmtime::bail!("{name} {item} {reason}");
                    }
                }
                ComponentItem::Type(_) | ComponentItem::Resource(_) => {}
                _ => wasmtime::bail!(
                    "the module {direction} {name}, where {item} is not a function or a type"
                ),
            }
        }
        if is_commands(name) {
            match interface.get_export(engine, "run").map(|run| run.ty) {
                Some(ComponentItem::ComponentFunc(run)) if run.async_() => {}
                Some(ComponentItem::ComponentFunc(_)) => {
                    wasmtime::bail!("the module exports {name}, where run is not async")
                }
                _ => wasmtime::bail!("the module exports {name} without the function run"),
            }
        }
        if export && has_function {
            contracts.push(name);
        }
    }
    manifest.check_exports(contracts)?;
    Ok(())
}

fn check_function(function: &ComponentFunc, callers: &[ResourceType]) -> Result<(), String> {
    let mut params = function.params();
    if !matches!(params.next(), Some((_, Type::Own(resource))) if callers.contains(&resource)) {
        return Err("does not take an owned caller first".into());
    }
    if !function.async_() {
        return Err("is not async".into());
    }
    let mut results = function.results();
    let (Some(Type::Result(result)), None) = (results.next(), results.next()) else {
        return Err("cannot return a refusal".into());
    };
    let Some(error) = result.err().filter(can_refuse) else {
        return Err("cannot return a refusal".into());
    };
    for ty in params.map(|(_, ty)| ty).chain(result.ok()) {
        if !is_stream(&ty) {
            check_type(ty)?;
        }
    }
    check_type(error)
}

fn can_refuse(error: &Type) -> bool {
    is_refusal(error)
        || matches!(error, Type::Variant(variant)
            if variant.cases().any(|case| case.ty.as_ref().is_some_and(is_refusal)))
}
