//! Interface between the core and native modules.

use std::any::Any;
use std::borrow::Cow;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

pub use argone_message_size::{LABEL_BYTES, MESSAGE_BYTES, VALUE_BYTES};

/// A caller chain that only its issuing workbench can read.
#[derive(Clone)]
pub struct Caller {
    issuer: Arc<()>,
    chain: Arc<dyn Any + Send + Sync>,
}

/// The core keeps one issuer per workbench and gives modules only the handles.
#[derive(Default)]
pub struct Callers(Arc<()>);

impl Callers {
    /// Keep the chain behind an owned handle.
    pub fn issue(&self, chain: impl Any + Send + Sync) -> Caller {
        Caller {
            issuer: self.0.clone(),
            chain: Arc::new(chain),
        }
    }

    /// Read a chain only if this workbench issued the handle and the type matches.
    pub fn get<'a, T: Any>(&self, caller: &'a Caller) -> Option<&'a T> {
        if Arc::ptr_eq(&self.0, &caller.issuer) {
            caller.chain.downcast_ref()
        } else {
            None
        }
    }
}

/// A contract argument or result.
pub enum Value {
    /// A Boolean value.
    Bool(bool),
    /// An unsigned 32-bit integer.
    U32(u32),
    /// An unsigned 64-bit integer.
    U64(u64),
    /// A signed 32-bit integer.
    S32(i32),
    /// A signed 64-bit integer.
    S64(i64),
    /// A double-precision floating-point number.
    F64(f64),
    /// A UTF-8 string.
    Text(String),
    /// A sequence of values of the declared element type.
    List(Vec<Value>),
    /// All fields with their declared names in declaration order.
    Record(Vec<(Cow<'static, str>, Value)>),
    /// An enum name or a variant case with its optional payload.
    Case(Cow<'static, str>, Option<Box<Value>>),
    /// An optional value of the declared type.
    Option(Option<Box<Value>>),
    /// Success or failure. `None` means the case declares no payload.
    /// A present payload can itself be `Value::Option(None)`.
    Result(Result<Option<Box<Value>>, Option<Box<Value>>>),
    /// Only a whole argument or the entire success value can be a stream.
    Bytes(Box<dyn Bytes>),
}

/// The stream ended before the transfer succeeded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stopped;

/// An asynchronous stream. Dropping it tells the other end to stop.
pub trait Bytes: Send {
    /// Return a piece, `Ok(None)` on success, or `Err(Stopped)` on failure.
    /// Both endings are final. A host upload repeats its ending on later polls.
    /// The host never polls a provider's stream again after either ending.
    /// On `Pending`, arrange to wake the task when it can make progress.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>>;
}

/// What a provider reports after receiving a request.
pub enum Answer {
    /// The contract's success or its own error, with a payload when declared.
    Done(Result<Option<Value>, Option<Value>>),
    /// There is no such function. Nothing ran.
    NoFunction,
    /// The arguments have another type. Nothing ran.
    WrongType,
    /// The work stopped and may have taken effect in part.
    Stopped,
}

/// Keeps the caller's charge and one of the provider's shared places.
/// Move this into work that outlives the future and drop it when that work ends.
/// Stopping or restarting a module cannot release a hold. Only dropping the hold
/// or closing the workbench gives its place back.
pub struct Hold {
    _held: Box<dyn Send + Sync>,
}

impl Hold {
    /// Keep a host request alive without exposing its contents.
    pub fn new(held: impl Send + Sync + 'static) -> Self {
        Self {
            _held: Box::new(held),
        }
    }
}

/// A linked module that decodes the arguments of its own contracts.
/// All callers share this provider's places for unfinished requests.
pub trait Provider: Send + Sync {
    /// The call and its future run on the calling module's thread.
    /// Hand slow work to another thread and return at once.
    /// Move the [`Hold`] into any work that outlives the future. Dropping it
    /// immediately counts the provider's work only for the life of the future.
    /// Cancellation drops the future. The hold never signals cancellation.
    ///
    /// `interface` carries the caller's full version, including the patch number.
    /// Accept every version covered by the declared short name. Return
    /// [`Answer::NoFunction`] for an unknown function.
    fn call(
        &self,
        caller: Caller,
        hold: Hold,
        interface: &str,
        function: &str,
        arguments: Vec<Value>,
    ) -> Pin<Box<dyn Future<Output = Answer> + Send>>;
}

#[cfg(test)]
mod tests {
    use super::Callers;

    #[test]
    fn only_the_issuer_can_read_an_opaque_handle() {
        let issuer = Callers::default();
        let other = Callers::default();
        let handle = issuer.issue(String::from("origin"));
        let saved = handle.clone();
        drop(handle);
        assert_eq!(issuer.get::<String>(&saved).unwrap(), "origin");
        assert!(issuer.get::<u32>(&saved).is_none());
        assert!(other.get::<String>(&saved).is_none());
    }
}
