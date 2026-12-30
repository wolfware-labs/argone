//! Deliver contract imports to the provider chosen for this workbench.

use super::refusal::Refusal;
use super::shape::{is_stream, refusal, replace_refusal, size};
use super::{Call, RequestError, Source, State};
use argone_policy::chain::Chain;
use argone_policy::contract::ContractName;
use std::sync::Arc;
use wasmtime::component::types::{ComponentFunc, ComponentItem};
use wasmtime::component::{
    Accessor, Component, Func, Instance, Linker, Resource, ResourceType, Type, Val,
};

enum UnusedResource {}

struct Import {
    service: ContractName,
    interface: String,
    name: String,
    error: Type,
    streams: bool,
}

pub(super) fn link(linker: &mut Linker<State>, component: &Component) -> wasmtime::Result<()> {
    let engine = component.engine();
    let mut resources = Vec::new();
    for (interface, import) in component.component_type().imports(engine) {
        let ComponentItem::ComponentInstance(instance) = import.ty else {
            continue;
        };
        let mut contract = match ContractName::from_interface(interface) {
            Ok(service) => Some((service, linker.instance(interface)?)),
            Err(_) => None,
        };
        for (name, item) in instance.exports(engine) {
            if let ComponentItem::Resource(resource) = item.ty
                && !resources.contains(&resource)
            {
                resources.push(resource);
                // Wasmtime needs a definition even if no contract function can use the resource.
                if let Some((_, target)) = &mut contract {
                    target.resource(name, ResourceType::host::<UnusedResource>(), |_, _| Ok(()))?;
                }
            }
            let (Some((service, target)), ComponentItem::ComponentFunc(function)) =
                (&mut contract, item.ty)
            else {
                continue;
            };
            let Some(Type::Result(result)) = function.results().next() else {
                wasmtime::bail!("missing contract result");
            };
            let import = Arc::new(Import {
                service: service.clone(),
                interface: interface.to_owned(),
                name: name.to_owned(),
                error: result
                    .err()
                    .expect("the contract check found an error type"),
                streams: function.params().any(|(_, ty)| is_stream(&ty))
                    || result.ok().as_ref().is_some_and(is_stream),
            });
            target.func_new_concurrent(name, move |cx, signature, args, results| {
                let import = import.clone();
                Box::pin(async move {
                    let (caller, args) = take_caller(cx, args)?;
                    results[0] = import
                        .send(cx, signature, caller, args)
                        .await
                        .unwrap_or_else(|reason| refusal(&import.error, reason));
                    Ok(())
                })
            })?;
        }
    }
    Ok(())
}

fn take_caller<'a>(cx: &Accessor<State>, args: &'a [Val]) -> wasmtime::Result<(Chain, &'a [Val])> {
    let [Val::Resource(who), args @ ..] = args else {
        wasmtime::bail!("missing contract caller");
    };
    cx.with(|mut store| {
        let who = who.try_into_resource(&mut store)?;
        let chain = store.data_mut().take_caller(who)?;
        for value in args {
            if let Val::Tuple(pair) = value
                && let [Val::Stream(bytes), Val::Future(done)] = pair.as_slice()
            {
                bytes.clone().close(&mut store)?;
                done.clone().close(&mut store)?;
            }
        }
        Ok((chain, args))
    })
}

impl Import {
    async fn send(
        self: &Arc<Self>,
        cx: &Accessor<State>,
        signature: ComponentFunc,
        caller: Chain,
        args: &[Val],
    ) -> Result<Val, Refusal> {
        if self.streams {
            return Err(Refusal::UnsupportedType);
        }
        let (answer, chain, reveals) = {
            let (host, sender, load) = cx.with(|mut store| {
                let state = store.data_mut();
                (state.host(), state.identity().id().clone(), state.load())
            });
            let host = host.ok_or(Refusal::Unavailable)?;
            let (provider, contract) = host.provider(&self.service).ok_or(Refusal::Unavailable)?;
            let chain = caller.pass_to(&provider);
            let mut needed = contract.requires;
            needed.extend(contract.reveals.iter().cloned());
            host.access()
                .check(&chain, &needed)
                .map_err(|_| Refusal::NotAllowed)?;
            let bytes = args.iter().map(size).fold(0, usize::saturating_add);
            let source = Source::Module {
                caller: &sender,
                load,
                chain: &caller,
            };
            let call = self.clone().call(signature, args);
            let answer = host.request(provider.id(), source, bytes, call);
            (answer, chain, contract.reveals)
        };
        let answer = answer.await.map_err(Refusal::from)?;
        let host = cx
            .with(|mut store| store.data_mut().host())
            .ok_or(Refusal::Unavailable)?;
        host.access()
            .check(&chain, &reveals)
            .map_err(|_| Refusal::Withheld)?;
        Ok(answer)
    }

    fn call(self: Arc<Self>, signature: ComponentFunc, args: &[Val]) -> Call<Val> {
        let mut params = Vec::with_capacity(args.len() + 1);
        params.push(Val::Bool(false));
        params.extend_from_slice(args);
        Box::new(move |cx, instance, who: Resource<Chain>| {
            Box::pin(async move {
                let function = match self.lookup(cx, instance, &signature) {
                    Ok(function) => function,
                    Err(reason) => {
                        cx.with(|mut store| store.data_mut().take_caller(who))?;
                        return Ok((refusal(&self.error, reason), 0));
                    }
                };
                params[0] = Val::Resource(cx.with(|store| who.try_into_resource_any(store))?);
                let mut results = [Val::Bool(false)];
                function.call_concurrent(cx, &params, &mut results).await?;
                drop(params);
                let [mut answer] = results;
                replace_refusal(&self.error, &mut answer);
                let bytes = size(&answer);
                Ok((answer, bytes))
            })
        })
    }

    fn lookup(
        &self,
        cx: &Accessor<State>,
        instance: Instance,
        signature: &ComponentFunc,
    ) -> Result<Func, Refusal> {
        let (func, actual) = cx
            .with(|mut store| {
                let interface = instance.get_export_index(&mut store, None, &self.interface)?;
                let index = instance.get_export_index(&mut store, Some(&interface), &self.name)?;
                let func = instance.get_func(&mut store, index)?;
                Some((func, func.ty(store)))
            })
            .ok_or(Refusal::Unavailable)?;
        let mut expected = signature.params();
        let mut found = actual.params();
        if expected.next().map(|(name, _)| name) != found.next().map(|(name, _)| name)
            || !expected.eq(found)
            || !signature.results().eq(actual.results())
        {
            return Err(Refusal::DifferentType);
        }
        Ok(func)
    }
}

impl From<RequestError> for Refusal {
    fn from(error: RequestError) -> Self {
        match error {
            RequestError::Busy => Self::Busy,
            RequestError::TooLarge => Self::TooLarge,
            RequestError::Unavailable => Self::Unavailable,
            RequestError::Interrupted => Self::Interrupted,
            RequestError::AnswerDropped => Self::AnswerLost,
        }
    }
}
