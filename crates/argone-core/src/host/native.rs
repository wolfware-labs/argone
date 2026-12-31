//! Adapt a linked module to a contract declared by the calling component.

use super::end::{End, Guarded, catch};
use super::pipe::{Check, Download};
use super::refusal::Refusal;
use super::request::{Request, Requests};
use super::route::Reply;
use super::shape::{STREAM_BYTES, is_stream, refusal, replace_refusal, size};
use super::{Answer, RequestError};
use argone_abi::{Answer as Response, Caller, Hold, Provider, VALUE_BYTES, Value};
use argone_policy::contract::ContractName;
use argone_policy::manifest::Contract;
use argone_policy::module::{Identity, ModuleId, Owner};
use argone_policy::registry::LoadId;
use std::collections::{BTreeMap, BTreeSet};
use std::future::poll_fn;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use wasmtime::component::{Type, Val};

/// A linked module and the services it declares to the workbench.
pub struct Native {
    services: BTreeMap<ContractName, Contract>,
    provider: Option<Box<dyn Provider>>,
}

impl Native {
    /// Declare each service once, with all its required and revealed capabilities.
    ///
    /// # Panics
    /// Panics if two declarations name the same service.
    pub fn new(
        services: impl IntoIterator<Item = Contract>,
        provider: impl Provider + 'static,
    ) -> Self {
        let mut module = Self {
            services: BTreeMap::new(),
            provider: Some(Box::new(provider)),
        };
        for service in services {
            let name = service.name.clone();
            assert!(
                module.services.insert(name, service).is_none(),
                "duplicate native service"
            );
        }
        module
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        let _ = catch(|| drop(self.provider.take()));
    }
}

pub(super) struct Linked {
    pub identity: Identity,
    pub requests: Requests,
    waiting: Waiters,
    module: Native,
}

type Waiters = Arc<Mutex<Vec<(ModuleId, LoadId)>>>;

struct NativeWait {
    waiting: Waiters,
    sender: (ModuleId, LoadId),
}

impl Drop for NativeWait {
    fn drop(&mut self) {
        let mut waiting = self.waiting.lock().unwrap();
        let index = waiting
            .iter()
            .position(|entry| entry == &self.sender)
            .unwrap();
        waiting.swap_remove(index);
    }
}

impl Linked {
    pub fn new(id: ModuleId, module: Native, unfinished: usize) -> Self {
        Self {
            identity: Identity::new(id, Owner::Argone).unwrap(),
            requests: Requests::new(unfinished),
            waiting: Arc::default(),
            module,
        }
    }

    pub fn services(&self) -> BTreeSet<String> {
        self.module
            .services
            .keys()
            .map(ToString::to_string)
            .collect()
    }

    pub fn contract(&self, name: &ContractName) -> Option<&Contract> {
        self.module.services.get(name)
    }

    pub fn pending_senders(&self) -> Vec<(ModuleId, LoadId)> {
        self.waiting.lock().unwrap().clone()
    }

    pub fn call(
        &self,
        (sender, load): (&ModuleId, LoadId),
        caller: Caller,
        interface: &str,
        function: &str,
        arguments: Vec<Value>,
        expected: Expected,
    ) -> Answer<Reply> {
        let provider = self.module.provider.as_ref().unwrap();
        let wait = NativeWait {
            waiting: self.waiting.clone(),
            sender: (sender.clone(), load),
        };
        self.waiting.lock().unwrap().push(wait.sender.clone());
        let hold = Hold::new(expected.request.clone());
        let call = catch(|| provider.call(caller, hold, interface, function, arguments));
        let end = Arc::new(End::default());
        let mut task = Guarded::new(end.clone(), call.ok());
        Box::pin(async move {
            let _wait = wait;
            let future = task.value().as_mut().ok_or(RequestError::Interrupted)?;
            let result = poll_fn(|cx| match catch(|| future.as_mut().poll(cx)) {
                Ok(poll) => poll.map(Ok),
                Err(_) => Poll::Ready(Err(RequestError::Interrupted)),
            })
            .await?;
            drop(task);
            if end.is_set() {
                end.discard(result);
                return Err(RequestError::Interrupted);
            }
            catch(|| expected.convert(result)).map_err(|_| RequestError::Interrupted)?
        })
    }
}

pub(super) struct Expected {
    pub success: Option<Type>,
    pub error: Type,
    pub request: Arc<Request>,
    pub check: Arc<Check>,
}

impl Expected {
    fn convert(self, answer: Response) -> Result<Reply, RequestError> {
        let refused = |reason| Ok(Reply::Value(refusal(&self.error, reason)));
        let value = match answer {
            Response::NoFunction => return refused(Refusal::Unavailable),
            Response::WrongType => return refused(Refusal::DifferentType),
            Response::Stopped => return refused(Refusal::Interrupted),
            Response::Done(result) => result,
        };
        if let Ok(Some(Value::Bytes(bytes))) = value {
            let download = Download::new(bytes, self.request.clone(), self.check);
            if !self.success.as_ref().is_some_and(is_stream) {
                return Err(RequestError::AnswerDropped);
            }
            self.request.grow(VALUE_BYTES + STREAM_BYTES)?;
            return Ok(Reply::Native(download));
        }
        let mut answer = Val::Result(match value {
            Ok(value) => Ok(payload(value, self.success)?),
            Err(value) => Err(payload(value, Some(self.error.clone()))?),
        });
        replace_refusal(&self.error, &mut answer);
        self.request.grow(size(&answer))?;
        Ok(Reply::Value(answer))
    }
}

pub(super) fn argument(value: Val) -> Value {
    let boxed = |value: Box<Val>| Box::new(argument(*value));
    match value {
        Val::Bool(v) => Value::Bool(v),
        Val::U32(v) => Value::U32(v),
        Val::U64(v) => Value::U64(v),
        Val::S32(v) => Value::S32(v),
        Val::S64(v) => Value::S64(v),
        Val::Float64(v) => Value::F64(v),
        Val::String(v) => Value::Text(v),
        Val::List(items) => Value::List(items.into_iter().map(argument).collect()),
        Val::Record(fields) => Value::Record(
            fields
                .into_iter()
                .map(|(name, value)| (name.into(), argument(value)))
                .collect(),
        ),
        Val::Enum(name) => Value::Case(name.into(), None),
        Val::Variant(name, value) => Value::Case(name.into(), value.map(boxed)),
        Val::Option(value) => Value::Option(value.map(boxed)),
        Val::Result(Ok(value)) => Value::Result(Ok(value.map(boxed))),
        Val::Result(Err(value)) => Value::Result(Err(value.map(boxed))),
        _ => unreachable!("only checked plain arguments reach a native provider"),
    }
}

fn payload(value: Option<Value>, ty: Option<Type>) -> Result<Option<Box<Val>>, RequestError> {
    match (value, ty) {
        (None, None) => Ok(None),
        (Some(value), Some(ty)) => Ok(Some(Box::new(convert(value, &ty)?))),
        _ => Err(RequestError::AnswerDropped),
    }
}

fn convert(value: Value, ty: &Type) -> Result<Val, RequestError> {
    use RequestError::AnswerDropped;
    Ok(match (value, ty) {
        (Value::Bool(v), Type::Bool) => Val::Bool(v),
        (Value::U32(v), Type::U32) => Val::U32(v),
        (Value::U64(v), Type::U64) => Val::U64(v),
        (Value::S32(v), Type::S32) => Val::S32(v),
        (Value::S64(v), Type::S64) => Val::S64(v),
        (Value::F64(v), Type::Float64) => Val::Float64(v),
        (Value::Text(v), Type::String) => Val::String(v),
        (Value::List(items), Type::List(list)) => {
            let item = list.ty();
            Val::List(
                items
                    .into_iter()
                    .map(|v| convert(v, &item))
                    .collect::<Result<_, _>>()?,
            )
        }
        (Value::Record(fields), Type::Record(record)) => {
            if fields.len() != record.fields().len() {
                return Err(AnswerDropped);
            }
            let mut values = Vec::with_capacity(fields.len());
            for ((name, value), field) in fields.into_iter().zip(record.fields()) {
                if name != field.name {
                    return Err(AnswerDropped);
                }
                values.push((name.into_owned(), convert(value, &field.ty)?));
            }
            Val::Record(values)
        }
        (Value::Case(name, None), Type::Enum(cases)) if cases.names().any(|case| case == name) => {
            Val::Enum(name.into_owned())
        }
        (Value::Case(name, value), Type::Variant(variant)) => {
            let case = variant
                .cases()
                .find(|case| case.name == name)
                .ok_or(AnswerDropped)?;
            Val::Variant(name.into_owned(), payload(value.map(|v| *v), case.ty)?)
        }
        (Value::Option(value), Type::Option(option)) => Val::Option(
            value
                .map(|v| convert(*v, &option.ty()).map(Box::new))
                .transpose()?,
        ),
        (Value::Result(Ok(value)), Type::Result(result)) => {
            Val::Result(Ok(payload(value.map(|v| *v), result.ok())?))
        }
        (Value::Result(Err(value)), Type::Result(result)) => {
            Val::Result(Err(payload(value.map(|v| *v), result.err())?))
        }
        _ => return Err(AnswerDropped),
    })
}
