//! Check the interfaces a module imports and exports before it runs.

use super::shape::{check_type, is_refusal, is_refusal_case, is_stream};
use argone_policy::contract::ContractName;
use argone_policy::manifest::{Manifest, is_callers, is_commands, is_lifecycle};
use wasmtime::Engine;
use wasmtime::component::types::{ComponentFunc, ComponentInstance, ComponentItem};
use wasmtime::component::{Component, ResourceType, Type};

const MAX_RESOURCES: usize = 64;

pub(super) fn has_lifecycle(component: &Component) -> bool {
    component
        .component_type()
        .exports(component.engine())
        .any(|(name, _)| is_lifecycle(name))
}

/// Before enabling `implements`, check `ComponentExtern::implements` here too.
/// Before enabling canonical names, join each name with its version suffix.
pub(super) fn check(component: &Component, manifest: &Manifest) -> wasmtime::Result<()> {
    let engine = component.engine();
    let ty = component.component_type();
    let mut callers = Vec::new();
    let mut resources = Vec::new();
    for (name, import) in ty.imports(engine) {
        let ComponentItem::ComponentInstance(interface) = import.ty else {
            continue;
        };
        for (item, member) in interface.exports(engine) {
            if let ComponentItem::Resource(resource) = member.ty
                && !resources.contains(&resource)
            {
                if resources.len() == MAX_RESOURCES {
                    wasmtime::bail!("the module imports more than {MAX_RESOURCES} resources");
                }
                resources.push(resource);
                if item == "caller" && is_callers(name) {
                    callers.push(resource);
                }
            }
        }
    }
    let mut contracts = Vec::new();
    for (name, export) in ty.exports(engine) {
        if !name.starts_with("argone:") {
            continue;
        }
        let interface = require_interface(export.ty, "exports", name)?;
        if check_members(engine, &interface, "exports", name, &callers)? {
            if let Ok(short) = ContractName::from_interface(name)
                && manifest.subscriptions.contains(&short)
            {
                check_event(engine, &interface, name)?;
            }
            contracts.push(name);
        }
        if is_commands(name) {
            match interface.get_export(engine, "run").map(|run| run.ty) {
                Some(ComponentItem::ComponentFunc(run)) if run.async_() => {}
                Some(ComponentItem::ComponentFunc(_)) => {
                    wasmtime::bail!("the module exports {name}, where run is not async")
                }
                _ => wasmtime::bail!("the module exports {name} without the function run"),
            }
        } else if is_lifecycle(name) {
            type Check = fn(&ComponentFunc, &[ResourceType]) -> bool;
            let checks: [(&str, Check); 2] = [("prepare", is_prepare), ("finish", is_finish)];
            for (item, check) in checks {
                let ty = interface.get_export(engine, item).map(|export| export.ty);
                if !matches!(ty, Some(ComponentItem::ComponentFunc(f)) if check(&f, &callers)) {
                    wasmtime::bail!(
                        "the module exports {name}, where {item} is missing or has another type"
                    );
                }
            }
        }
    }
    for (name, import) in ty.imports(engine) {
        if !name.starts_with("argone:") || is_core(name) {
            continue;
        }
        let interface = require_interface(import.ty, "imports", name)?;
        let Ok(short) = ContractName::from_interface(name) else {
            wasmtime::bail!("the module imports {name}, which is not a contract name");
        };
        check_members(engine, &interface, "imports", name, &callers)?;
        if manifest.events.iter().any(|event| event.name == short) {
            check_event(engine, &interface, name)?;
        }
    }
    manifest.check_exports(contracts)?;
    Ok(())
}

fn is_names(ty: &Type) -> bool {
    matches!(ty, Type::List(list) if matches!(list.ty(), Type::String))
}

fn is_change(ty: &Type) -> bool {
    let Type::Variant(variant) = ty else {
        return false;
    };
    let mut cases = variant.cases();
    let (Some(tab), Some(modules)) = (cases.next(), cases.next()) else {
        return false;
    };
    tab.name == "tab"
        && matches!(tab.ty, Some(Type::U64))
        && modules.name == "modules"
        && modules.ty.as_ref().is_some_and(is_names)
        && cases.next().is_none()
}

fn takes_change(function: &ComponentFunc, callers: &[ResourceType]) -> bool {
    let mut params = function.params();
    function.async_()
        && matches!(params.next(), Some((_, Type::Own(caller))) if callers.contains(&caller))
        && matches!(params.next(), Some((_, ty)) if is_change(&ty))
}

fn is_prepare(function: &ComponentFunc, callers: &[ResourceType]) -> bool {
    takes_change(function, callers)
        && function.params().len() == 2
        && function.results().len() == 1
        && function.results().next().as_ref().is_some_and(is_names)
}

fn is_finish(function: &ComponentFunc, callers: &[ResourceType]) -> bool {
    takes_change(function, callers)
        && function.params().len() == 3
        && matches!(function.params().nth(2), Some((_, Type::Bool)))
        && function.results().next().is_none()
}

fn is_core(name: &str) -> bool {
    matches!(name.split_once('/'), Some(("argone:core", _)))
}

fn require_interface(
    item: ComponentItem,
    direction: &str,
    name: &str,
) -> wasmtime::Result<ComponentInstance> {
    let ComponentItem::ComponentInstance(interface) = item else {
        wasmtime::bail!("the module {direction} {name}, which is not an interface");
    };
    Ok(interface)
}

fn check_members(
    engine: &Engine,
    interface: &ComponentInstance,
    direction: &str,
    name: &str,
    callers: &[ResourceType],
) -> wasmtime::Result<bool> {
    let core = is_core(name);
    let mut has_function = false;
    for (item, member) in interface.exports(engine) {
        match member.ty {
            ComponentItem::ComponentFunc(function) => {
                has_function = true;
                if !core && let Err(reason) = check_function(&function, callers) {
                    wasmtime::bail!("{name} {item} {reason}");
                }
            }
            ComponentItem::Type(_) | ComponentItem::Resource(_) => {}
            _ => wasmtime::bail!(
                "the module {direction} {name}, where {item} is not a function or a type"
            ),
        }
    }
    Ok(has_function)
}

fn check_event(engine: &Engine, interface: &ComponentInstance, name: &str) -> wasmtime::Result<()> {
    for (item, member) in interface.exports(engine) {
        let ComponentItem::ComponentFunc(function) = member.ty else {
            continue;
        };
        if let Some(Type::Result(result)) = function.results().next()
            && result.ok().is_some()
        {
            wasmtime::bail!("{name} {item} is an event but returns a value");
        }
        if function.params().any(|(_, ty)| is_stream(&ty)) {
            wasmtime::bail!("{name} {item} is an event but takes a byte stream");
        }
    }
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
            if variant.cases().any(|case| is_refusal_case(&case)))
}
