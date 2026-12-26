//! Hold the caller's permit and the receiver's place through the last task and the answer.

use super::end::{End, Guarded, Recorded};
use super::engine::Work;
use super::{Answer, Ended, Permit, RequestError};
use argone_policy::module::ModuleId;
use argone_policy::registry::LoadId;
use futures_channel::oneshot;
use futures_util::future::BoxFuture;
use std::collections::BTreeMap;
use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use wasmtime::Result;
use wasmtime::component::{TaskGroupHook, TaskGroupId};

#[derive(Clone)]
pub(super) struct Requests {
    available: Arc<AtomicUsize>,
    groups: Arc<Mutex<Groups>>,
}

#[derive(Default)]
struct Groups {
    closed: bool,
    next: u64,
    waiting: BTreeMap<u64, Waiting>,
    polling: Option<Arc<Request>>,
    active: BTreeMap<TaskGroupId, Arc<Request>>,
}

#[derive(Clone)]
pub(super) enum Caller {
    Core,
    Module(ModuleId, LoadId),
    Event(Arc<AtomicBool>),
}

struct Waiting {
    since: u64,
    caller: Caller,
    request: Arc<Request>,
    work: Work,
    started: bool,
    slot: Arc<dyn OnClose>,
}

/// An answer keeps its request until the caller reads or drops it. An error has none.
type Outcome<T> = Result<(T, Arc<Request>), RequestError>;
type Slot<T> = Mutex<Option<oneshot::Sender<Outcome<T>>>>;

trait OnClose: Send + Sync {
    fn fail(&self, error: RequestError);
    fn is_waited_for(&self) -> bool;
}

impl<T: Send> OnClose for Slot<T> {
    fn is_waited_for(&self) -> bool {
        self.lock()
            .unwrap()
            .as_ref()
            .is_some_and(|send| !send.is_canceled())
    }

    fn fail(&self, error: RequestError) {
        let send = self.lock().unwrap().take().unwrap();
        let _ = send.send(Err(error));
    }
}

/// A task's claim on a waiting caller. Dropping it without an answer ends the module.
pub(super) struct Ticket<T> {
    id: u64,
    slot: Arc<Slot<T>>,
    end: Arc<End>,
}

impl<T> Ticket<T> {
    fn send(self, outcome: Outcome<T>) {
        let send = self.slot.lock().unwrap().take().unwrap();
        // A waker that panics ends the module. Closing the list tells the other callers.
        let _ = send.send(outcome);
    }
}

impl<T> Drop for Ticket<T> {
    fn drop(&mut self) {
        if self.slot.lock().unwrap().is_some() {
            self.end
                .record(Ended::Failed("A request ended without an answer.".into()));
        }
    }
}

pub(super) struct Request {
    available: Arc<AtomicUsize>,
    permit: Mutex<Permit>,
}

impl Requests {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            available: Arc::new(AtomicUsize::new(limit)),
            groups: Arc::default(),
        }
    }

    pub(super) fn unanswered(&self) -> impl Iterator<Item = (u64, Caller)> {
        let waiting: Vec<_> = self
            .groups
            .lock()
            .unwrap()
            .waiting
            .values()
            .filter(|wait| !matches!(wait.caller, Caller::Event(_)))
            .map(|wait| (wait.since, wait.caller.clone(), wait.slot.clone()))
            .collect();
        waiting
            .into_iter()
            .filter_map(|(since, caller, slot)| slot.is_waited_for().then_some((since, caller)))
    }

    pub(super) fn available(&self) -> usize {
        self.available.load(Ordering::Relaxed)
    }

    pub(super) fn reserve(&self, permit: Permit) -> Result<Arc<Request>, RequestError> {
        self.available
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .map_err(|_| RequestError::Busy)?;
        Ok(Arc::new(Request {
            available: self.available.clone(),
            permit: Mutex::new(permit),
        }))
    }

    /// List a caller. A closed list returns no ticket and answers `Unavailable` at once.
    pub fn wait<T: Send + 'static>(
        &self,
        request: Arc<Request>,
        work: Work,
        end: Arc<End>,
        since: u64,
        caller: Caller,
    ) -> (Option<Ticket<T>>, Answer<T>) {
        let mut groups = self.groups.lock().unwrap();
        if groups.closed {
            drop(groups);
            end.discard(request);
            return (None, Box::pin(async { Err(RequestError::Unavailable) }));
        }
        let id = groups.next;
        groups.next += 1;
        let (send, receive) = oneshot::channel();
        let slot = Arc::new(Mutex::new(Some(send)));
        groups.waiting.insert(
            id,
            Waiting {
                since,
                caller,
                request,
                work,
                started: false,
                slot: slot.clone(),
            },
        );
        let answer = Box::pin(async move {
            let (answer, _) = receive.await.map_err(|_| RequestError::Interrupted)??;
            Ok(answer)
        });
        (Some(Ticket { id, slot, end }), answer)
    }

    /// Make and poll the call. From the first poll on, the receiver may have done part of the work.
    pub async fn run<'a, T, R>(
        &self,
        ticket: &Ticket<T>,
        start: impl FnOnce() -> BoxFuture<'a, Result<R>>,
    ) -> Result<R, Recorded> {
        let mut start = Some(start);
        let mut call = Guarded::new(ticket.end.clone(), None);
        poll_fn(|cx| {
            let previous = {
                let mut groups = self.groups.lock().unwrap();
                let waiting = groups.waiting.get_mut(&ticket.id).unwrap();
                waiting.started = true;
                let request = waiting.request.clone();
                groups.polling.replace(request)
            };
            let _polling = Polling {
                requests: self,
                previous,
            };
            let poll = ticket.end.attempt(|| {
                let future = call.value().get_or_insert_with(|| start.take().unwrap()());
                Ok(future.as_mut().poll(cx)?)
            })?;
            poll.map(Ok)
        })
        .await
    }

    fn remove(&self, id: u64) -> Waiting {
        self.groups.lock().unwrap().waiting.remove(&id).unwrap()
    }

    pub fn refuse<T>(&self, ticket: Ticket<T>, error: RequestError) {
        let waiting = self.remove(ticket.id);
        ticket.end.discard(waiting.request);
        ticket.send(Err(error));
    }

    pub fn answer<T>(&self, ticket: Ticket<T>, answer: (T, usize)) {
        let waiting = self.remove(ticket.id);
        let (value, bytes) = answer;
        // Borrow the request so a panic in grow cannot free it while unwinding.
        let grown = ticket.end.attempt(|| Ok(waiting.request.grow(bytes)));
        let outcome = match grown.unwrap_or(Err(RequestError::Interrupted)) {
            Ok(()) => Ok((value, waiting.request)),
            Err(error) => {
                ticket.end.discard(waiting.request);
                ticket.end.discard(value);
                Err(error)
            }
        };
        ticket.send(outcome);
    }

    /// Tell everyone who still waits. Nobody can be listed after this.
    pub fn close(&self, end: &End) {
        let (waiting, active, polling) = {
            let mut groups = self.groups.lock().unwrap();
            groups.closed = true;
            (
                std::mem::take(&mut groups.waiting),
                std::mem::take(&mut groups.active),
                groups.polling.take(),
            )
        };
        for request in active.into_values().chain(polling) {
            end.discard(request);
        }
        for entry in waiting.into_values() {
            end.discard(entry.request);
            drop(entry.work);
            let error = if entry.started {
                RequestError::Interrupted
            } else {
                RequestError::Unavailable
            };
            let _ = end.attempt(|| {
                entry.slot.fail(error);
                Ok(())
            });
        }
    }
}

struct Polling<'a> {
    requests: &'a Requests,
    previous: Option<Arc<Request>>,
}

impl Drop for Polling<'_> {
    fn drop(&mut self) {
        let current = std::mem::replace(
            &mut self.requests.groups.lock().unwrap().polling,
            self.previous.take(),
        );
        drop(current);
    }
}

impl TaskGroupHook for Requests {
    fn handle_start(&mut self, id: TaskGroupId) -> Result<()> {
        let previous = {
            let mut groups = self.groups.lock().unwrap();
            let Some(request) = groups.polling.clone() else {
                return Ok(());
            };
            groups.active.insert(id, request)
        };
        drop(previous);
        Ok(())
    }

    fn handle_enter(&mut self, _: TaskGroupId) -> Result<()> {
        Ok(())
    }

    fn handle_exit(&mut self, _: TaskGroupId) -> Result<()> {
        Ok(())
    }

    fn handle_finish(&mut self, id: TaskGroupId) -> Result<()> {
        let finished = self.groups.lock().unwrap().active.remove(&id);
        drop(finished);
        Ok(())
    }
}

impl Request {
    pub(super) fn grow(&self, bytes: usize) -> Result<(), RequestError> {
        self.permit.lock().unwrap().grow(bytes)
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        self.available.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::{Caller, Requests};
    use crate::host::end::End;
    use crate::host::tests::support::test_permits;
    use crate::host::{Ended, Limits, RequestError, engine_with_manual_ticks};
    use futures_util::FutureExt;
    use std::sync::Arc;

    #[test]
    fn a_lost_ticket_ends_the_module() {
        let (engine, _) = engine_with_manual_ticks().unwrap();
        for (started, expected) in [
            (false, RequestError::Unavailable),
            (true, RequestError::Interrupted),
        ] {
            let end = Arc::new(End::default());
            let requests = Requests::new(1);
            let permit = test_permits(Limits::default()).take(0, 0).unwrap();
            let request = requests.reserve(permit).unwrap();
            let (ticket, mut answer) = requests.wait::<()>(
                request,
                engine.working(),
                end.clone(),
                engine.now(),
                Caller::Core,
            );
            let ticket = ticket.unwrap();
            if started {
                let run = requests.run(&ticket, || Box::pin(async { Ok(()) }));
                assert!(matches!(run.now_or_never(), Some(Ok(()))));
            }
            assert!(!end.is_set());
            drop(ticket);
            assert_eq!(
                end.report(),
                Ended::Failed("A request ended without an answer.".into())
            );
            assert_eq!(answer.as_mut().now_or_never(), None);
            requests.close(&end);
            assert_eq!(answer.now_or_never(), Some(Err(expected)));
        }
    }
}
