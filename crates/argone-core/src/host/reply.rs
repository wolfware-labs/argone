//! Contain host code and settle each request before waking its caller.

use super::end::{End, Recorded};
use super::request::{Request, Requests};
use super::{Answer, Ended, RequestError};
use futures_channel::oneshot;
use futures_util::future::BoxFuture;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use wasmtime::Result;

/// Keep one request's host code and cleanup from interrupting the others.
pub(super) struct Contained<T> {
    end: Arc<End>,
    value: Option<T>,
}

impl<T> Contained<T> {
    pub fn new(end: Arc<End>, value: T) -> Self {
        Self {
            end,
            value: Some(value),
        }
    }

    pub fn map<R>(self, f: impl FnOnce(T) -> R) -> Result<Contained<R>, Recorded> {
        let end = self.end.clone();
        let value = end.attempt(|| Ok(f(self.release())))?;
        Ok(Contained::new(end, value))
    }

    fn get(&self) -> &T {
        self.value.as_ref().unwrap()
    }

    fn release(mut self) -> T {
        self.value.take().unwrap()
    }
}

impl<T> Future for Contained<BoxFuture<'_, Result<T>>> {
    type Output = Result<Contained<T>, Recorded>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let future = this.value.as_mut().unwrap();
        let poll = this.end.attempt(|| Ok(future.as_mut().poll(cx)?))?;
        poll.map(|value| Ok(Contained::new(this.end.clone(), value)))
    }
}

impl<T> Drop for Contained<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            self.end.discard(value);
        }
    }
}

/// An answer keeps its request until the caller reads or drops it. An error has none.
type Outcome<T> = Result<(T, Arc<Request>), RequestError>;

/// Dropping an unanswered reply deliberately stops the module.
pub(super) struct Reply<T> {
    open: Option<(Arc<Request>, oneshot::Sender<Outcome<T>>)>,
    unanswered: RequestError,
    end: Arc<End>,
}

impl<T> Reply<T> {
    pub fn new(request: Arc<Request>, end: Arc<End>) -> (Self, Answer<T>)
    where
        T: Send + 'static,
    {
        let (send, receive) = oneshot::channel();
        let reply = Self {
            open: Some((request, send)),
            unanswered: RequestError::Unavailable,
            end,
        };
        let answer = Box::pin(async move {
            let (answer, _) = receive.await.map_err(|_| RequestError::Interrupted)??;
            Ok(answer)
        });
        (reply, answer)
    }

    /// Run the request's work. From here on, the receiver may have done part of it.
    pub async fn run<R>(&mut self, requests: &Requests, work: impl Future<Output = R>) -> R {
        self.unanswered = RequestError::Interrupted;
        let (request, _) = self.open.as_ref().unwrap();
        requests.track(request, work).await
    }

    pub fn answer(mut self, answer: Contained<(T, usize)>) {
        self.settle(|request| {
            request.grow(answer.get().1)?;
            Ok((answer.release().0, request))
        });
    }

    /// `outcome` consumes the request, so an error can only be sent once it is released.
    fn settle(&mut self, outcome: impl FnOnce(Arc<Request>) -> Outcome<T>) {
        let (request, send) = self.open.take().unwrap();
        let outcome = outcome(request);
        // The caller's waker and an answer nobody reads are host code too.
        let _ = self.end.attempt(|| {
            drop(send.send(outcome));
            Ok(())
        });
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        if self.open.is_some() {
            // The caller must never hear that the module ended before a cause is recorded.
            self.end
                .record(Ended::Failed("A request ended without an answer.".into()));
            let error = self.unanswered;
            self.settle(|_| Err(error));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Contained, Reply};
    use crate::host::end::End;
    use crate::host::request::Requests;
    use crate::host::{Ended, Limits, Permits, RequestError};
    use futures_util::FutureExt;
    use futures_util::future::BoxFuture;
    use std::sync::{Arc, OnceLock};
    use std::task::{Context, Wake, Waker};

    #[test]
    fn a_dropped_reply_records_an_end_before_its_caller_hears() {
        struct CheckEnd {
            end: Arc<End>,
            recorded: OnceLock<bool>,
        }

        impl Wake for CheckEnd {
            fn wake(self: Arc<Self>) {
                let _ = self.recorded.set(self.end.is_set());
            }
        }

        for (started, expected) in [
            (false, RequestError::Unavailable),
            (true, RequestError::Interrupted),
        ] {
            let end = Arc::new(End::default());
            let requests = Requests::new(1);
            let permit = Permits::new(Limits::default()).take(0, 0).unwrap();
            let request = requests.reserve(permit).unwrap();
            let (mut reply, mut answer) = Reply::<()>::new(request, end.clone());
            let check = Arc::new(CheckEnd {
                end: end.clone(),
                recorded: OnceLock::new(),
            });
            let waker = Waker::from(check.clone());
            let mut cx = Context::from_waker(&waker);
            assert!(answer.as_mut().poll(&mut cx).is_pending());
            if started {
                assert_eq!(reply.run(&requests, async {}).now_or_never(), Some(()));
            }
            assert!(!end.is_set());
            drop(reply);
            assert_eq!(check.recorded.get(), Some(&true), "started = {started}");
            assert_eq!(
                end.report(),
                Ended::Failed("A request ended without an answer.".into())
            );
            assert_eq!(answer.now_or_never(), Some(Err(expected)));
        }
    }

    #[test]
    fn contained_code_records_its_own_panic() {
        let failed = Ended::Failed("A host function panicked.".into());
        let end = Arc::new(End::default());
        let call = Contained::new(end.clone(), || panic!("call failed"));
        assert!(call.map(|call| call()).is_err());
        assert_eq!(end.report(), failed);

        let end = Arc::new(End::default());
        let future: BoxFuture<'_, wasmtime::Result<()>> = Box::pin(async { panic!("poll failed") });
        let future = Contained::new(end.clone(), future);
        assert!(matches!(future.now_or_never(), Some(Err(_))));
        assert_eq!(end.report(), failed);
    }
}
