//! Hold the caller's permit and the receiver's place through the last task and the answer.

use super::{Permit, RequestError};
use std::collections::BTreeMap;
use std::future::poll_fn;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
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
    polling: Option<Arc<Request>>,
    active: BTreeMap<TaskGroupId, Arc<Request>>,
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

    pub(super) fn reserve(&self, permit: Permit) -> Result<Arc<Request>, RequestError> {
        self.available
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
            .map_err(|_| RequestError::Busy)?;
        Ok(Arc::new(Request {
            available: self.available.clone(),
            permit: Mutex::new(permit),
        }))
    }

    pub(super) async fn track<T>(
        &self,
        request: &Arc<Request>,
        call: impl Future<Output = T>,
    ) -> T {
        let mut call = pin!(call);
        poll_fn(|cx| {
            let previous = self.groups.lock().unwrap().polling.replace(request.clone());
            let _polling = Polling {
                requests: self,
                previous,
            };
            call.as_mut().poll(cx)
        })
        .await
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
