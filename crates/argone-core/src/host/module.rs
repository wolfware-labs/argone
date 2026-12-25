//! Load a component, deliver requests and report how the module ended.

use super::end::End;
use super::engine::Watch;
use super::request::{Request, Requests};
use super::{Ended, Limits, Permit, RequestError, State, TimedEngine};
use futures_channel::{mpsc, oneshot};
use futures_executor::{block_on, block_on_stream};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::thread;
use wasmtime::Result;
use wasmtime::component::{Accessor, Component, Instance, Linker};

/// A pending reply. Dropping it ends the wait but does not cancel the work.
pub type Answer<T> = BoxFuture<'static, Result<T, RequestError>>;

/// Work on the receiver that returns an answer and its size in bytes.
/// Work started through a separate `accessor.spawn` does not count toward this request.
/// An `Err`, including a missing export, stops the receiver for every caller.
/// If the call itself drops the module's last handle before it fails,
/// the module reports [`Ended::Stopped`].
/// Return expected errors inside the answer.
pub type Call<T> = Box<
    dyn for<'a> FnOnce(&'a Accessor<State>, Instance) -> BoxFuture<'a, Result<(T, usize)>> + Send,
>;

type Delivery = Box<dyn FnOnce(&Accessor<State>, Instance) -> Result<()> + Send>;

// Fields drop in declaration order. Release the request before the sender wakes the caller.
struct Reply<T> {
    request: Arc<Request>,
    send: oneshot::Sender<Result<(T, Arc<Request>), RequestError>>,
    end: Arc<End>,
}

impl<T> Reply<T> {
    fn finish(self, result: Option<(T, usize)>) -> Result<()> {
        let Some((answer, bytes)) = result else {
            // End the run in this poll, before another ready call can answer.
            wasmtime::bail!("call failed");
        };
        let result = match self.request.grow(bytes) {
            Ok(()) => Ok((answer, self.request)),
            Err(error) => {
                self.end.discard(answer);
                drop(self.request);
                Err(error)
            }
        };
        if let Err(unsent) = self.send.send(result) {
            self.end.discard(unsent);
        }
        Ok(())
    }
}

struct Queued<T>(Option<Reply<T>>);

impl<T> Queued<T> {
    fn start(mut self) -> Reply<T> {
        self.0.take().unwrap()
    }
}

impl<T> Drop for Queued<T> {
    fn drop(&mut self) {
        if let Some(reply) = self.0.take() {
            drop(reply.request);
            let _ = reply.send.send(Err(RequestError::Unavailable));
        }
    }
}

/// Handle to a module on its own thread. Dropping the handle stops it.
pub struct Module {
    queue: mpsc::UnboundedSender<Delivery>,
    requests: Requests,
    watch: Arc<Watch>,
}

impl Module {
    /// Queue work even while the module loads. The permit covers the request.
    /// The call returns its answer and the number of bytes in that answer.
    /// An `Err` from the call, including a missing export, stops the receiver
    /// for every caller. Return expected errors inside the answer.
    /// A full receiver returns [`RequestError::Busy`] without queuing work.
    pub fn request<T: Send + 'static>(&self, permit: Permit, call: Call<T>) -> Answer<T> {
        let requests = self.requests.clone();
        let request = match requests.reserve(permit) {
            Ok(request) => request,
            Err(error) => return Box::pin(async move { Err(error) }),
        };
        let (send, receive) = oneshot::channel();
        let watch = self.watch.clone();
        let queued = Queued(Some(Reply {
            send,
            request,
            end: watch.end.clone(),
        }));
        let work = watch.engine.working();
        let delivery: Delivery = Box::new(move |accessor, instance| {
            let call = watch.end.contain(call);
            accessor.spawn(async move |cx| {
                let _work = work;
                if watch.end.is_set() {
                    return Ok(());
                }
                let reply = queued.start();
                watch.reset();
                let result = requests
                    .track(&reply.request, async {
                        let future = watch.end.attempt(|| Ok(call.take()(cx, instance)))?;
                        let mut future = watch.end.contain(future);
                        poll_fn(|context| {
                            let poll = watch
                                .end
                                .attempt(|| Ok(future.get_mut().as_mut().poll(context)?));
                            match poll {
                                Some(poll) => poll.map(Some),
                                None => Poll::Ready(None),
                            }
                        })
                        .await
                    })
                    .await;
                watch.reset();
                reply.finish(result)
            })?;
            Ok(())
        });
        if let Err(error) = self.queue.unbounded_send(delivery) {
            self.watch.end.discard(error);
        }
        Box::pin(async move {
            let (answer, _) = receive.await.map_err(|_| RequestError::Interrupted)??;
            Ok(answer)
        })
    }

    /// Stop this module even during a computation. Dropping it does the same.
    pub fn stop(self) {}
}

impl Drop for Module {
    fn drop(&mut self) {
        self.watch.end.record(Ended::Stopped);
        self.watch.engine.wasmtime().increment_epoch();
    }
}

/// Start a module without checking its signature or ID. This entry point is
/// public only until the host takes over loading and checking module files.
///
/// The module thread calls `ended` once after dropping the store. Forward
/// the report to the window with artic's `Dispatcher::post`. If the thread
/// cannot start, this returns the I/O error without calling `ended`.
pub fn start(
    engine: &TimedEngine,
    limits: Limits,
    load: impl FnOnce(&wasmtime::Engine) -> Result<Component> + Send + 'static,
    link: impl FnOnce(&mut Linker<State>) -> Result<()> + Send + 'static,
    ended: impl FnOnce(Ended) + Send + 'static,
) -> std::io::Result<Module> {
    let watch = Arc::new(Watch::new(engine, limits.ticks));
    let (queue, mut calls) = mpsc::unbounded();
    let requests = Requests::new(limits.unfinished);
    let module = Module {
        queue,
        requests: requests.clone(),
        watch: watch.clone(),
    };
    thread::Builder::new().spawn(move || {
        let end = &watch.end;
        let mut link = Some(link);
        let mut linker = None;
        let mut store = None;
        end.attempt(|| {
            let engine = watch.engine.wasmtime();
            let component = load(engine)?;
            let linker = linker.insert(Linker::new(engine));
            link.take().unwrap()(linker)?;
            let store = store.insert(limits.store(engine));
            store.task_group_hook(requests);
            let deadline = watch.clone();
            store.epoch_deadline_callback(move |_| Ok(deadline.deadline()));
            let run = async {
                let instance = linker.instantiate_async(&mut *store, &component).await?;
                store
                    .run_concurrent(async |cx| serve(cx, instance, &mut calls).await)
                    .await?
            };
            let mut run = pin!(run);
            block_on(poll_fn(|cx| {
                end.register(cx.waker());
                if end.is_set() {
                    return Poll::Ready(Ok(()));
                }
                let _work = watch.engine.working();
                watch.reset();
                run.as_mut().poll(cx)
            }))
        });
        end.discard(link);
        end.discard(linker);
        end.discard(store);
        calls.close();
        for delivery in block_on_stream(calls) {
            end.discard(delivery);
        }
        ended(end.report());
    })?;
    Ok(module)
}

async fn serve(
    cx: &Accessor<State>,
    instance: Instance,
    calls: &mut mpsc::UnboundedReceiver<Delivery>,
) -> Result<()> {
    while let Some(delivery) = calls.next().await {
        delivery(cx, instance)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/support/loop_wait.rs"]
mod loop_wait;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Permits, engine_with_manual_ticks};
    use futures_util::FutureExt;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn a_stop_prevents_delivery_even_with_the_queue_open() {
        let (engine, _) = engine_with_manual_ticks().unwrap();
        let limits = Limits::default();
        let permits = Permits::new(limits);
        let wait = Duration::from_secs(60);
        let (resume, loading) = channel();
        let (send, reports) = channel();
        let module = start(
            &engine,
            limits,
            move |engine| {
                loading.recv_timeout(wait).unwrap();
                Component::from_binary(engine, &wat::parse_str("(component)").unwrap())
            },
            |_| Ok(()),
            move |end| {
                let _ = send.send(end);
            },
        )
        .unwrap();
        let _keep_open = module.queue.clone();
        let module = Arc::new(module);
        let last = module.clone();
        let first = module.request(
            permits.take(0, 0).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    drop(last);
                    Ok(((), 0))
                })
            }),
        );
        let second = module.request(
            permits.take(0, 0).unwrap(),
            Box::new(|_, _| Box::pin(async { Ok(((), 0)) })),
        );
        drop(module);
        resume.send(()).unwrap();
        assert_eq!(reports.recv_timeout(wait).unwrap(), Ended::Stopped);
        assert_eq!(first.now_or_never(), Some(Ok(())));
        assert_eq!(second.now_or_never(), Some(Err(RequestError::Unavailable)));
    }

    #[test]
    fn an_unread_answer_needs_no_ticks() {
        use super::loop_wait::LOOP_WAIT;
        use crate::host::engine::with_starts;
        use std::sync::mpsc::RecvTimeoutError;

        let (engine, starts) = with_starts().unwrap();
        let (resume, loading) = channel();
        let limits = Limits::default();
        let module = start(
            &engine,
            limits,
            move |engine| {
                loading.recv_timeout(Duration::from_secs(60)).unwrap();
                Component::from_binary(engine, &wat::parse_str("(component)").unwrap())
            },
            |_| Ok(()),
            |_| {},
        )
        .unwrap();
        let answer = module.request(
            Permits::new(limits).take(0, 0).unwrap(),
            Box::new(|_, _| Box::pin(async { Ok((42, 4)) })),
        );
        let work = starts.recv_timeout(LOOP_WAIT).unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            work.recv_timeout(LOOP_WAIT),
            Err(RecvTimeoutError::Disconnected)
        );
        assert_eq!(answer.now_or_never(), Some(Ok(42)));
    }
}
