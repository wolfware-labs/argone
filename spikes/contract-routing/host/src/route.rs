//! Link contract imports by interface and function name.

use super::stream::Shapes;
use super::{CORE, Caller, Document, Module, Request, State, stream};
use abi::Value;
use futures_channel::{mpsc, oneshot};
use futures_executor::block_on;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use wasmtime::component::types::{ComponentFunc, ComponentItem, Type};
use wasmtime::component::{
    Accessor, Component, Func, Instance, Linker, Resource, ResourceType, Val,
};
use wasmtime::{AsContextMut, Engine, Error, Result, Store, StoreContextMut};

pub(super) type Exports = HashMap<(String, String), (Func, ComponentFunc)>;

fn refusal(shapes: &Shapes, ty: &ComponentFunc, reason: &str) -> Option<Val> {
    let mut results = ty.results();
    let Type::Result(result) = results.next()? else {
        return None;
    };
    if results.next().is_some() {
        return None;
    }
    let matches_refusal = |ty: &Type| ty == &shapes.refusal;
    let value = Val::Enum(reason.into());
    let error = match result.err()? {
        ty if matches_refusal(&ty) => value,
        Type::Variant(variant) => {
            let case = variant
                .cases()
                .find(|case| case.ty.as_ref().is_some_and(matches_refusal))?;
            Val::Variant(case.name.into(), Some(Box::new(value)))
        }
        _ => return None,
    };
    Some(Val::Result(Err(Some(Box::new(error)))))
}

pub(super) fn check(engine: &Engine, component: &Component, shapes: &Shapes) -> Result<()> {
    let ty = component.component_type();
    let caller = ty.get_import(engine, CORE).and_then(|core| {
        let ComponentItem::ComponentInstance(core) = core.ty else {
            return None;
        };
        let ComponentItem::Resource(caller) = core.get_export(engine, "caller")?.ty else {
            return None;
        };
        Some(Type::Own(caller))
    });
    for (interface, item) in ty.imports(engine).chain(ty.exports(engine)) {
        if interface == CORE || interface.starts_with("wasi:") {
            continue;
        }
        let ComponentItem::ComponentInstance(contract) = item.ty else {
            continue;
        };
        for (name, item) in contract.exports(engine) {
            let ComponentItem::ComponentFunc(func) = item.ty else {
                continue;
            };
            if caller.is_none() || func.params().next().map(|(_, ty)| ty) != caller {
                return Err(Error::msg(format!(
                    "{interface}.{name} must take caller first"
                )));
            }
            if !func.async_() {
                return Err(Error::msg(format!("{interface}.{name} must be async")));
            }
            if refusal(shapes, &func, "unavailable").is_none() {
                return Err(Error::msg(format!(
                    "{interface}.{name} cannot carry a refusal"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn exports(
    store: &mut Store<State>,
    instance: Instance,
    component: &Component,
    engine: &Engine,
) -> Result<Exports> {
    let mut functions = HashMap::new();
    for (interface, item) in component.component_type().exports(engine) {
        let ComponentItem::ComponentInstance(contract) = item.ty else {
            continue;
        };
        let root = instance
            .get_export_index(&mut *store, None, interface)
            .ok_or_else(|| Error::msg("missing interface"))?;
        for (name, item) in contract.exports(engine) {
            if !matches!(item.ty, ComponentItem::ComponentFunc(_)) {
                continue;
            }
            let index = instance
                .get_export_index(&mut *store, Some(&root), name)
                .ok_or_else(|| Error::msg("missing export"))?;
            let func = instance
                .get_func(&mut *store, index)
                .ok_or_else(|| Error::msg("expected a function"))?;
            functions.insert(
                (interface.to_owned(), name.to_owned()),
                (func, func.ty(&*store)),
            );
        }
    }
    Ok(functions)
}

fn compatible(import: &ComponentFunc, export: &ComponentFunc) -> bool {
    import.async_() == export.async_()
        && import
            .params()
            .map(|(_, ty)| ty)
            .eq(export.params().map(|(_, ty)| ty))
        && import.results().eq(export.results())
}

pub(super) struct Call {
    func: Func,
    caller: Caller,
    arguments: Vec<Argument>,
}

enum Argument {
    Document(Document),
    List(Vec<Argument>),
    Tuple(Vec<Argument>),
    Value(Transfer),
}

impl Argument {
    fn take(mut store: StoreContextMut<'_, State>, value: Val) -> Result<Self> {
        let mut children = |items: Vec<Val>| {
            items
                .into_iter()
                .map(|item| Self::take(store.as_context_mut(), item))
                .collect::<Result<_>>()
        };
        match value {
            Val::Resource(handle) if !handle.owned() => {
                let key = handle.try_into_resource::<Document>(&mut store)?;
                Ok(Self::Document(*store.data().handles.get(&key)?))
            }
            Val::List(items) => Ok(Self::List(children(items)?)),
            Val::Tuple(items) if !matches!(items.as_slice(), [Val::Stream(_), Val::Future(_)]) => {
                Ok(Self::Tuple(children(items)?))
            }
            other => Ok(Self::Value(Transfer::take(store, other)?)),
        }
    }

    fn open(
        self,
        mut store: StoreContextMut<'_, State>,
        loans: &mut Vec<Resource<Document>>,
    ) -> Result<Val> {
        let mut children = |items: Vec<Self>| {
            items
                .into_iter()
                .map(|item| item.open(store.as_context_mut(), loans))
                .collect::<Result<_>>()
        };
        match self {
            Self::Document(document) => {
                let key = store.data_mut().handles.push(document)?;
                store
                    .data()
                    .stats
                    .documents
                    .lock()
                    .unwrap()
                    .push(document.0);
                let borrow = Resource::<Document>::new_borrow(key.rep());
                loans.push(key);
                Ok(Val::Resource(borrow.try_into_resource_any(store)?))
            }
            Self::List(items) => Ok(Val::List(children(items)?)),
            Self::Tuple(items) => Ok(Val::Tuple(children(items)?)),
            Self::Value(value) => value.open(store),
        }
    }
}

async fn release(cx: &Accessor<State>, args: &[Val]) -> Result<()> {
    let mut stack: Vec<_> = args.iter().collect();
    while let Some(value) = stack.pop() {
        match value {
            Val::List(items) | Val::Tuple(items) | Val::FixedLengthList(items) => {
                stack.extend(items)
            }
            Val::Record(fields) => stack.extend(fields.iter().map(|(_, value)| value)),
            Val::Map(items) => stack.extend(items.iter().flat_map(|(key, value)| [key, value])),
            Val::Variant(_, Some(value))
            | Val::Option(Some(value))
            | Val::Result(Ok(Some(value)) | Err(Some(value))) => stack.push(value),
            Val::Resource(handle) if !handle.owned() => {
                cx.with(|store| handle.drop_borrow(store))?
            }
            Val::Resource(handle) => handle.resource_drop_concurrent(cx).await?,
            Val::Stream(reader) => cx.with(|store| reader.clone().close(store))?,
            Val::Future(reader) => cx.with(|store| reader.clone().close(store))?,
            _ => {}
        }
    }
    Ok(())
}

pub(super) enum Transfer {
    Plain(Val),
    Stream(stream::Pipe),
    Success(stream::Pipe),
}

impl Transfer {
    fn take(store: StoreContextMut<'_, State>, value: Val) -> Result<Self> {
        match value {
            Val::Tuple(pair) => Ok(Self::Stream(stream::Pipe::take(store, pair)?)),
            Val::Result(Ok(Some(value))) => match *value {
                Val::Tuple(pair) => Ok(Self::Success(stream::Pipe::take(store, pair)?)),
                other => Ok(Self::Plain(Val::Result(Ok(Some(Box::new(other)))))),
            },
            other => Ok(Self::Plain(other)),
        }
    }

    fn open(self, store: StoreContextMut<'_, State>) -> Result<Val> {
        match self {
            Self::Plain(value) => Ok(value),
            Self::Stream(pipe) => pipe.open(store),
            Self::Success(pipe) => Ok(Val::Result(Ok(Some(Box::new(pipe.open(store)?))))),
        }
    }
}

fn plain(ty: Type) -> bool {
    match ty {
        Type::String | Type::U32 | Type::U64 | Type::Enum(_) => true,
        Type::List(list) => plain(list.ty()),
        Type::Record(record) => record.fields().all(|field| plain(field.ty)),
        Type::Result(result) => result.ok().is_none_or(plain) && result.err().is_none_or(plain),
        Type::Variant(variant) => variant.cases().all(|case| case.ty.is_none_or(plain)),
        _ => false,
    }
}

fn argument_supported(shapes: &Shapes, ty: Type) -> bool {
    match ty {
        Type::Borrow(resource) => resource == ResourceType::host::<Document>(),
        Type::List(list) => argument_supported(shapes, list.ty()),
        Type::Tuple(ref tuple) => {
            shapes.stream(&ty) || tuple.types().all(|ty| argument_supported(shapes, ty))
        }
        other => plain(other),
    }
}

fn answer_supported(shapes: &Shapes, ty: Type) -> bool {
    let supported = |ty| shapes.stream(&ty) || plain(ty);
    matches!(ty, Type::Result(result) if result.ok().is_none_or(supported) && result.err().is_none_or(plain))
}

pub(super) enum Provider<'a> {
    None,
    Wasm(&'a Module),
    Native(&'static dyn abi::Provider),
}

#[derive(Clone)]
enum Target {
    Wasm(mpsc::UnboundedSender<Request>, Func, ComponentFunc),
    Native(&'static dyn abi::Provider, String),
}

impl Provider<'_> {
    fn resolve(&self, interface: &str, name: &str) -> Option<Target> {
        match self {
            Self::Wasm(module) => {
                let (func, ty) = module.exports.get(&(interface.into(), name.into()))?;
                Some(Target::Wasm(module.send.clone(), *func, ty.clone()))
            }
            Self::Native(provider) if provider.exports(interface, name) => {
                Some(Target::Native(*provider, name.into()))
            }
            _ => None,
        }
    }
}

fn neutral(value: &Val) -> Option<Value> {
    match value {
        Val::String(text) => Some(Value::Text(text.clone())),
        Val::U32(n) => Some(Value::U32(*n)),
        Val::U64(n) => Some(Value::U64(*n)),
        Val::List(items) => Some(Value::List(
            items.iter().map(neutral).collect::<Option<_>>()?,
        )),
        _ => None,
    }
}

fn checked(value: Value, ty: Type) -> Option<Val> {
    match (value, ty) {
        (Value::Text(text), Type::String) => Some(Val::String(text)),
        (Value::U32(n), Type::U32) => Some(Val::U32(n)),
        (Value::U64(n), Type::U64) => Some(Val::U64(n)),
        (Value::List(items), Type::List(list)) => Some(Val::List(
            items
                .into_iter()
                .map(|item| checked(item, list.ty()))
                .collect::<Option<_>>()?,
        )),
        (Value::Record(fields), Type::Record(record)) if fields.len() == record.fields().len() => {
            let mut values = Vec::with_capacity(fields.len());
            for ((name, value), field) in fields.into_iter().zip(record.fields()) {
                if name != field.name {
                    return None;
                }
                values.push((name.into(), checked(value, field.ty)?));
            }
            Some(Val::Record(values))
        }
        _ => None,
    }
}

fn native_answer(
    cx: &Accessor<State>,
    shapes: &Shapes,
    ty: &ComponentFunc,
    answer: Value,
) -> Result<Option<Val>> {
    let Some(Type::Result(result)) = ty.results().next() else {
        return Ok(None);
    };
    let Some(expected) = result.ok() else {
        return Ok(None);
    };
    let value = match (answer, expected) {
        (Value::Stream(bytes), expected) if expected == shapes.bytes => {
            cx.with(|mut store| stream::native(store.as_context_mut(), bytes))?
        }
        (answer, expected) => {
            let Some(value) = checked(answer, expected) else {
                return Ok(None);
            };
            value
        }
    };
    Ok(Some(Val::Result(Ok(Some(Box::new(value))))))
}

fn check_call(
    cx: &Accessor<State>,
    shapes: &Shapes,
    caller: &Caller,
    ty: &ComponentFunc,
    target: Option<Target>,
) -> Result<Target, &'static str> {
    let granted = cx.with(|mut store| {
        let grants = store.data_mut().grants.lock().unwrap();
        caller.0.iter().all(|module| grants.contains(module))
    });
    if !granted {
        return Err("unavailable");
    }
    let target = target.ok_or("unavailable")?;
    if let Target::Wasm(_, _, export) = &target
        && !compatible(ty, export)
    {
        return Err("different-type");
    }
    if !ty
        .params()
        .skip(1)
        .all(|(_, ty)| argument_supported(shapes, ty))
        || !ty.results().all(|ty| answer_supported(shapes, ty))
    {
        return Err("unsupported-type");
    }
    Ok(target)
}

fn dispatched(cx: &Accessor<State>) {
    cx.with(|mut store| store.data_mut().stats.calls.fetch_add(1, Ordering::Relaxed));
}

pub(super) fn link(
    linker: &mut Linker<State>,
    engine: &Engine,
    component: &Component,
    provider: Provider<'_>,
    shapes: Arc<Shapes>,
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
            let target = provider.resolve(interface, name);
            let shapes = Arc::clone(&shapes);
            imports.func_new_concurrent(name, move |cx, ty, args, results| {
                let target = target.clone();
                let shapes = Arc::clone(&shapes);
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
                    let mut refuse = |reason| {
                        results[0] = refusal(&shapes, &ty, reason)
                            .ok_or_else(|| Error::msg("invalid refusal type"))?;
                        Ok(())
                    };
                    caller.0.push("provider");
                    let target = match check_call(cx, &shapes, &caller, &ty, target) {
                        Ok(target) => target,
                        Err(reason) => {
                            release(cx, rest).await?;
                            return refuse(reason);
                        }
                    };
                    let (target, func) = match target {
                        Target::Wasm(target, func, _) => (target, func),
                        Target::Native(provider, name) => {
                            let Some(values) = rest.iter().map(neutral).collect::<Option<Vec<_>>>()
                            else {
                                release(cx, rest).await?;
                                return refuse("unsupported-type");
                            };
                            cx.with(|mut store| {
                                store
                                    .data_mut()
                                    .stats
                                    .request_bytes
                                    .store(abi::request_bytes(&values), Ordering::Relaxed)
                            });
                            dispatched(cx);
                            let Some(answer) = provider.call(&caller, &name, &values) else {
                                return refuse("different-type");
                            };
                            let Some(answer) = native_answer(cx, &shapes, &ty, answer)? else {
                                return refuse("different-type");
                            };
                            results[0] = answer;
                            return Ok(());
                        }
                    };
                    let (reply, receive) = oneshot::channel();
                    let call = Call {
                        func,
                        caller,
                        arguments: cx.with(|mut store| {
                            rest.iter()
                                .cloned()
                                .map(|arg| Argument::take(store.as_context_mut(), arg))
                                .collect::<Result<_>>()
                        })?,
                    };
                    if target.unbounded_send(Request::Call(call, reply)).is_err() {
                        return refuse("unavailable");
                    }
                    let Ok(answer) = receive.await else {
                        return refuse("interrupted");
                    };
                    results[0] = cx.with(|mut store| answer.open(store.as_context_mut()))?;
                    Ok(())
                })
            })?;
        }
    }
    Ok(())
}

impl Call {
    pub(super) fn deliver(self, store: &mut Store<State>) -> Result<Transfer> {
        let Self {
            func,
            caller,
            arguments,
        } = self;
        block_on(store.run_concurrent(async |cx| {
            let mut loans = Vec::new();
            let args = cx.with(|mut store| -> Result<_> {
                let key = store.data_mut().handles.push(caller)?;
                let mut args = vec![Val::Resource(key.try_into_resource_any(&mut store)?)];
                for argument in arguments {
                    args.push(argument.open(store.as_context_mut(), &mut loans)?);
                }
                Ok(args)
            })?;
            dispatched(cx);
            let mut answer = Val::Bool(false);
            func.call_concurrent(cx, &args, std::slice::from_mut(&mut answer))
                .await?;
            cx.with(|mut store| {
                for loan in loans {
                    store.data_mut().handles.delete(loan)?;
                }
                Transfer::take(store.as_context_mut(), answer)
            })
        }))?
    }
}
