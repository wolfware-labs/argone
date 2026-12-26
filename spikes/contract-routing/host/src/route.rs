//! Link contract imports by interface and function name. Only plain data crosses stores.

use super::{CORE, Caller, Request, State};
use futures_channel::oneshot;
use futures_executor::block_on;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use wasmtime::component::types::{ComponentItem, Type};
use wasmtime::component::{Component, Instance, Linker, Val};
use wasmtime::{Engine, Error, Result, Store};

pub(super) struct Call {
    interface: String,
    function: String,
    caller: Caller,
    arguments: Vec<Val>,
    reply: oneshot::Sender<Result<Vec<Val>>>,
}

fn plain(ty: Type) -> bool {
    match ty {
        Type::String | Type::U32 => true,
        Type::List(list) => plain(list.ty()),
        Type::Record(record) => record.fields().all(|field| plain(field.ty)),
        _ => false,
    }
}

pub(super) fn link(
    linker: &mut Linker<State>,
    engine: &Engine,
    component: &Component,
    provider: Option<mpsc::Sender<Request>>,
) -> Result<()> {
    for (interface, item) in component.component_type().imports(engine) {
        if interface == CORE || interface.starts_with("wasi:") {
            continue;
        }
        let ComponentItem::ComponentInstance(contract) = item.ty else {
            return Err(Error::msg("expected a contract interface"));
        };
        let mut imports = linker.instance(interface)?;
        for (name, export) in contract.exports(engine) {
            if !matches!(export.ty, ComponentItem::ComponentFunc(_)) {
                continue;
            }
            let target = provider.clone();
            let interface = interface.to_owned();
            let function = name.to_owned();
            imports.func_new_concurrent(name, move |cx, ty, args, results| {
                let target = target.clone();
                let (interface, function) = (interface.clone(), function.clone());
                Box::pin(async move {
                    let Some((Val::Resource(handle), rest)) = args.split_first() else {
                        return Err(Error::msg("expected caller"));
                    };
                    if !handle.owned() {
                        return Err(Error::msg("expected owned caller"));
                    }
                    let mut caller = cx.with(|mut store| -> Result<Caller> {
                        let key = handle.try_into_resource::<Caller>(&mut store)?;
                        Ok(store.data_mut().handles.delete(key)?)
                    })?;
                    if !ty.params().skip(1).all(|(_, ty)| plain(ty)) || !ty.results().all(plain) {
                        return Err(Error::msg("unsupported contract type"));
                    }
                    let target = target.ok_or_else(|| Error::msg("no provider"))?;
                    caller.0.push("provider");
                    let (reply, receive) = oneshot::channel();
                    let call = Call {
                        interface,
                        function,
                        caller,
                        arguments: rest.to_vec(),
                        reply,
                    };
                    target
                        .send(Request::Call(call))
                        .map_err(|_| Error::msg("provider stopped"))?;
                    let answer = receive.await??;
                    results.clone_from_slice(&answer);
                    Ok(())
                })
            })?;
        }
    }
    Ok(())
}

impl Call {
    pub(super) fn deliver(self, store: &mut Store<State>, instance: Instance, count: &AtomicUsize) {
        let Self {
            interface,
            function,
            caller,
            arguments,
            reply,
        } = self;
        let result = block_on(store.run_concurrent(async |cx| {
            let (func, args, mut results) = cx.with(|mut store| -> Result<_> {
                let root = instance
                    .get_export_index(&mut store, None, &interface)
                    .ok_or_else(|| Error::msg("missing interface"))?;
                let index = instance
                    .get_export_index(&mut store, Some(&root), &function)
                    .ok_or_else(|| Error::msg("missing export"))?;
                let func = instance
                    .get_func(&mut store, index)
                    .ok_or_else(|| Error::msg("expected a function"))?;
                let len = func.ty(&store).results().len();
                let key = store.data_mut().handles.push(caller)?;
                let mut args = vec![Val::Resource(key.try_into_resource_any(&mut store)?)];
                args.extend(arguments);
                Ok((func, args, vec![Val::Bool(false); len]))
            })?;
            count.fetch_add(1, Ordering::Relaxed);
            func.call_concurrent(cx, &args, &mut results).await?;
            Ok(results)
        }))
        .and_then(|r| r);
        let _ = reply.send(result);
    }
}
