//! Route contract imports to a service provider or to event subscribers.

use super::native::{self, Expected, Linked};
use super::pipe::{CAPACITY, Check, Download, Pipe};
use super::refusal::Refusal;
use super::request::Request;
use super::shape::{is_stream, refusal, replace_refusal, size, stream_pair, total_size};
use super::{Answer, Call, Host, RequestError, Source, State};
use argone_abi::Value;
use argone_policy::access::Access;
use argone_policy::chain::Chain;
use argone_policy::contract::ContractName;
use argone_policy::module::ModuleId;
use argone_policy::registry::LoadId;
use std::collections::BTreeSet;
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
    success: Option<Type>,
    error: Type,
    buffers: usize,
}

pub(super) enum Reply {
    Value(Val),
    Stream(Pipe),
    Native(Download),
}

struct Arguments {
    params: Vec<Val>,
    streams: Vec<(usize, Pipe)>,
}

impl Arguments {
    fn plain(args: &[Val]) -> Self {
        let mut params = Vec::with_capacity(args.len() + 1);
        params.push(Val::Bool(false));
        params.extend_from_slice(args);
        Self {
            params,
            streams: Vec::new(),
        }
    }

    fn take(
        cx: &Accessor<State>,
        args: &[Val],
        request: &Arc<Request>,
        check: impl FnOnce() -> Check,
    ) -> wasmtime::Result<Self> {
        if !args.iter().any(|value| stream_pair(value).is_some()) {
            return Ok(Self::plain(args));
        }
        let mut params = Vec::with_capacity(args.len() + 1);
        let mut streams = Vec::new();
        params.push(Val::Bool(false));
        let check = Arc::new(check());
        for value in args {
            if let Some((bytes, done)) = stream_pair(value) {
                let pipe = Pipe::take(cx, bytes, done, request, check.clone())?;
                streams.push((params.len(), pipe));
                params.push(Val::Bool(false));
            } else {
                params.push(value.clone());
            }
        }
        Ok(Self { params, streams })
    }

    fn native(self, access: &Arc<Access>) -> Vec<Value> {
        let mut args: Vec<_> = self
            .params
            .into_iter()
            .skip(1)
            .map(native::argument)
            .collect();
        for (index, pipe) in self.streams {
            args[index - 1] = Value::Bytes(pipe.into_bytes(access.clone()));
        }
        args
    }

    fn open(mut self, cx: &Accessor<State>, who: Resource<Chain>) -> wasmtime::Result<Vec<Val>> {
        self.params[0] = Val::Resource(cx.with(|store| who.try_into_resource_any(store))?);
        for (index, pipe) in self.streams {
            self.params[index] = pipe.open(cx)?;
        }
        Ok(self.params)
    }
}

pub(super) fn link(
    linker: &mut Linker<State>,
    component: &Component,
    events: &BTreeSet<ContractName>,
) -> wasmtime::Result<()> {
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
        let publishes = contract
            .as_ref()
            .is_some_and(|(service, _)| events.contains(service));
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
                success: result.ok(),
                error: result
                    .err()
                    .expect("the contract check found an error type"),
                buffers: (function.params().filter(|(_, ty)| is_stream(ty)).count()
                    + usize::from(result.ok().as_ref().is_some_and(is_stream)))
                    * CAPACITY,
            });
            target.func_new_concurrent(name, move |cx, signature, args, results| {
                let import = import.clone();
                Box::pin(async move {
                    let (caller, args) = take_caller(cx, args)?;
                    results[0] = if publishes {
                        import.publish(cx, signature, &caller, args)
                    } else {
                        import.send(cx, signature, caller, args).await?
                    };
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
        Ok((store.data_mut().take_caller(who)?, args))
    })
}

fn close(cx: &Accessor<State>, args: &[Val]) -> wasmtime::Result<()> {
    cx.with(|mut store| {
        for value in args {
            if let Some((bytes, done)) = stream_pair(value) {
                bytes.clone().close(&mut store)?;
                done.clone().close(&mut store)?;
            }
        }
        Ok(())
    })
}

fn sender(cx: &Accessor<State>) -> Option<(Host, ModuleId, LoadId)> {
    cx.with(|mut store| {
        let state = store.data_mut();
        Some((state.host()?, state.identity().id().clone(), state.load()))
    })
}

impl Import {
    fn publish(
        self: &Arc<Self>,
        cx: &Accessor<State>,
        signature: ComponentFunc,
        caller: &Chain,
        args: &[Val],
    ) -> Val {
        let Some((host, sender, load)) = sender(cx) else {
            return refusal(&self.error, Refusal::Unavailable);
        };
        let deliver = || {
            let import = self.clone();
            let args: Arc<[Val]> = args.into();
            // The guest interface does not carry the missed flag yet.
            move |_| import.clone().deliver(signature.clone(), args.clone())
        };
        match host.publish_with(
            &self.service,
            &sender,
            load,
            caller,
            total_size(args),
            deliver,
        ) {
            Ok(()) => Val::Result(Ok(None)),
            Err(error) => refusal(&self.error, error.into()),
        }
    }

    fn deliver(self: Arc<Self>, signature: ComponentFunc, args: Arc<[Val]>) -> Call<()> {
        Box::new(move |cx, instance, who| {
            let arguments = Arguments::plain(&args);
            Box::pin(async move {
                drop(self.run(cx, instance, who, &signature, arguments).await?);
                Ok(((), 0))
            })
        })
    }

    async fn send(
        self: &Arc<Self>,
        cx: &Accessor<State>,
        signature: ComponentFunc,
        caller: Chain,
        mut args: &[Val],
    ) -> wasmtime::Result<Val> {
        let reject = |reason| {
            close(cx, args)?;
            wasmtime::error::Ok(refusal(&self.error, reason))
        };
        let (answer, reveals) = {
            let Some((host, sender, load)) = sender(cx) else {
                return reject(Refusal::Unavailable);
            };
            let Some(service) = host.provider(&self.service) else {
                return reject(Refusal::Unavailable);
            };
            let contract = service.contract;
            let chain = caller.pass_to(&service.identity);
            let mut needed = contract.requires;
            needed.extend(contract.reveals.iter().cloned());
            if host.access().check(&chain, &needed).is_err() {
                return reject(Refusal::NotAllowed);
            }
            let bytes = total_size(args);
            let reveals = Arc::new(Check {
                chain,
                needed: contract.reveals,
            });
            let take = |request: &Arc<Request>| {
                Arguments::take(cx, std::mem::take(&mut args), request, || Check {
                    chain: reveals.chain.clone(),
                    needed,
                })
            };
            let answer = if let Some(provider) = service.native {
                self.native_call(
                    &host,
                    &provider,
                    (&sender, load),
                    bytes,
                    reveals.clone(),
                    take,
                )?
            } else {
                host.request_with_buffers(
                    service.identity.id(),
                    Source::Module {
                        caller: &sender,
                        load,
                        chain: &caller,
                    },
                    bytes,
                    self.buffers,
                    |request| {
                        let arguments = take(request)?;
                        wasmtime::error::Ok(self.clone().call(
                            signature,
                            arguments,
                            request.clone(),
                            reveals.clone(),
                        ))
                    },
                )?
            };
            if !args.is_empty() {
                close(cx, args)?;
            }
            (answer, reveals)
        };
        let answer = match answer.await {
            Ok(answer) => answer,
            Err(error) => return Ok(refusal(&self.error, error.into())),
        };
        let Some(host) = cx.with(|mut store| store.data_mut().host()) else {
            return Ok(refusal(&self.error, Refusal::Unavailable));
        };
        if !reveals.allows(host.access()) {
            return Ok(refusal(&self.error, Refusal::Withheld));
        }
        let pipe = match answer {
            Reply::Value(answer) => return Ok(answer),
            Reply::Stream(pipe) => pipe,
            Reply::Native(download) => download.start(cx)?,
        };
        Ok(Val::Result(Ok(Some(Box::new(pipe.open(cx)?)))))
    }

    fn native_call(
        &self,
        host: &Host,
        provider: &Linked,
        (sender, load): (&ModuleId, LoadId),
        bytes: usize,
        reveals: Arc<Check>,
        take: impl FnOnce(&Arc<Request>) -> wasmtime::Result<Arguments>,
    ) -> wasmtime::Result<Answer<Reply>> {
        let request = match host.native_request(provider, sender, load, bytes, self.buffers) {
            Ok(request) => request,
            Err(error) => return Ok(Box::pin(async move { Err(error) })),
        };
        let arguments = take(&request)?;
        Ok(provider.call(
            (sender, load),
            host.native_callers().issue(reveals.chain.clone()),
            &self.interface,
            &self.name,
            arguments.native(host.access()),
            Expected {
                success: self.success.clone(),
                error: self.error.clone(),
                request,
                check: reveals,
            },
        ))
    }

    async fn run(
        &self,
        cx: &Accessor<State>,
        instance: Instance,
        who: Resource<Chain>,
        signature: &ComponentFunc,
        arguments: Arguments,
    ) -> wasmtime::Result<Result<Val, Refusal>> {
        let function = match self.lookup(cx, instance, signature) {
            Ok(function) => function,
            Err(reason) => {
                cx.with(|mut store| store.data_mut().take_caller(who))?;
                return Ok(Err(reason));
            }
        };
        let params = arguments.open(cx, who)?;
        let mut results = [Val::Bool(false)];
        function.call_concurrent(cx, &params, &mut results).await?;
        let [answer] = results;
        Ok(Ok(answer))
    }

    fn call(
        self: Arc<Self>,
        signature: ComponentFunc,
        arguments: Arguments,
        request: Arc<Request>,
        reveals: Arc<Check>,
    ) -> Call<Reply> {
        Box::new(move |cx, instance, who: Resource<Chain>| {
            Box::pin(async move {
                let mut answer = match self.run(cx, instance, who, &signature, arguments).await? {
                    Ok(answer) => answer,
                    Err(reason) => return Ok((Reply::Value(refusal(&self.error, reason)), 0)),
                };
                replace_refusal(&self.error, &mut answer);
                let bytes = size(&answer);
                let reply = if let Val::Result(Ok(Some(value))) = &answer
                    && let Some((stream, done)) = stream_pair(value)
                {
                    Reply::Stream(Pipe::take(cx, stream, done, &request, reveals)?)
                } else {
                    Reply::Value(answer)
                };
                Ok((reply, bytes))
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
            RequestError::NotAllowed => Self::NotAllowed,
            RequestError::Unavailable => Self::Unavailable,
            RequestError::Interrupted => Self::Interrupted,
            RequestError::AnswerDropped => Self::AnswerLost,
        }
    }
}
