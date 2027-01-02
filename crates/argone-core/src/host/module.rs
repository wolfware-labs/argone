//! Load a component, deliver requests and report how the module ended.

use super::caller::link_callers;
use super::end::{End, Guarded};
use super::engine::Watch;
use super::request::{Caller, Request, Requests};
use super::table::Origin;
use super::wasi::link_wasi;
use super::{Ended, Limits, Permit, RequestError, State, TimedEngine};
use argone_policy::chain::Chain;
use futures_channel::mpsc;
use futures_executor::block_on_stream;
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::Poll;
use std::thread;
use wasmtime::Result;
use wasmtime::component::{Accessor, Component, Instance, Linker, Resource};

/// A pending reply. Dropping it ends the wait but does not cancel the work.
pub type Answer<T> = BoxFuture<'static, Result<T, RequestError>>;

/// Work on the receiver that returns an answer and its size in bytes.
/// Pass the owned caller handle to the guest or release it with [`State::take_caller`].
/// Work started through a separate `accessor.spawn` does not count toward this request.
/// An `Err`, including a missing export, stops the receiver for every caller.
/// If the call itself drops the module's last handle before it fails,
/// the module reports [`Ended::Stopped`].
/// Return expected errors inside the answer.
pub type Call<T> = Box<
    dyn for<'a> FnOnce(
            &'a Accessor<State>,
            Instance,
            Resource<Chain>,
        ) -> BoxFuture<'a, Result<(T, usize)>>
        + Send,
>;

type Delivery = Box<dyn FnOnce(&Accessor<State>, Instance) -> Result<()> + Send>;

/// Handle to a module on its own thread. Dropping the handle stops it.
pub(crate) struct Module {
    pub(super) mailbox: Mailbox,
}

/// A delivery handle does not own the run. Stopping it closes the queue.
#[derive(Clone)]
pub(super) struct Mailbox {
    queue: mpsc::UnboundedSender<Delivery>,
    pub(super) requests: Requests,
    pub(super) watch: Arc<Watch>,
}

impl Module {
    pub(super) fn end(&self) -> &Arc<End> {
        &self.mailbox.watch.end
    }

    pub(super) fn reserve(&self, permit: Permit) -> Result<(Mailbox, Arc<Request>), RequestError> {
        let request = self.mailbox.requests.reserve(permit)?;
        Ok((self.mailbox.clone(), request))
    }

    #[cfg(test)]
    pub fn request<T: Send + 'static>(
        &self,
        permit: Permit,
        chain: Chain,
        call: Call<T>,
    ) -> Answer<T> {
        match self.reserve(permit) {
            Ok((mailbox, request)) => mailbox.deliver(request, chain, call, Caller::Core),
            Err(error) => Box::pin(async move { Err(error) }),
        }
    }

    #[cfg(test)]
    pub fn stop(self) {}
}

impl Mailbox {
    pub(super) fn deliver<T: Send + 'static>(
        self,
        request: Arc<Request>,
        chain: Chain,
        call: Call<T>,
        caller: Caller,
    ) -> Answer<T> {
        let requests = self.requests;
        // The receiver answers only for work it has accepted.
        let mut call = Guarded::new(self.watch.end.clone(), Some(call));
        let watch = self.watch;
        let missed = match &caller {
            Caller::Event(mark) => Some(mark.clone()),
            Caller::Core | Caller::Module(..) => None,
        };
        let (ticket, answer) = requests.wait(
            request,
            watch.engine.working(),
            watch.end.clone(),
            watch.engine.now(),
            caller,
        );
        let Some(ticket) = ticket else {
            return answer;
        };
        let delivery: Delivery = Box::new(move |accessor, instance| {
            accessor.spawn(async move |cx| {
                if watch.end.is_set() {
                    return Ok(());
                }
                watch.reset();
                let Ok(caller) = cx.with(|mut cx| cx.data_mut().callers.push(chain)) else {
                    if let Some(missed) = missed {
                        missed.store(true, Ordering::Relaxed);
                    }
                    requests.refuse(ticket, RequestError::Busy);
                    return Ok(());
                };
                let answer = requests
                    .run(&ticket, || {
                        call.value().take().unwrap()(cx, instance, caller)
                    })
                    .await;
                watch.reset();
                // An error ends the run in this poll, before another ready call can answer.
                requests.answer(ticket, answer?);
                Ok(())
            })?;
            Ok(())
        });
        let _ = self.queue.unbounded_send(delivery);
        answer
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        self.end().record(Ended::Stopped);
        self.mailbox.watch.engine.wasmtime().increment_epoch();
    }
}

#[cfg(test)]
thread_local! {
    /// Refuse the next module thread this thread starts, with this error.
    pub(super) static REFUSAL: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// Start a module and call `ready` after instantiation.
///
/// The module thread calls `ended` once after dropping the store. Forward
/// the report to the window with artic's `Dispatcher::post`. If the thread
/// cannot start, this returns the I/O error without calling `ended`.
pub(crate) fn start(
    engine: &TimedEngine,
    limits: Limits,
    origin: Origin,
    load: impl FnOnce(&wasmtime::Engine) -> Result<Component> + Send + 'static,
    link: impl FnOnce(&mut Linker<State>) -> Result<()> + Send + 'static,
    ready: impl FnOnce(&Component) + Send + 'static,
    ended: impl FnOnce(Ended) + Send + 'static,
) -> std::io::Result<Module> {
    let watch = Arc::new(Watch::new(engine, limits.ticks));
    let (queue, mut calls) = mpsc::unbounded();
    let requests = Requests::new(limits.unfinished);
    let module = Module {
        mailbox: Mailbox {
            queue,
            requests: requests.clone(),
            watch: watch.clone(),
        },
    };
    #[cfg(test)]
    if let Some(error) = REFUSAL.take() {
        return Err(std::io::Error::other(error));
    }
    thread::Builder::new().spawn(move || {
        let end = &watch.end;
        let mut link = Some(link);
        let mut linker = None;
        let mut store = None;
        let _ = end.attempt(|| {
            let engine = watch.engine.wasmtime();
            let component = load(engine)?;
            let linker = linker.insert(Linker::new(engine));
            link_wasi(linker)?;
            link_callers(linker)?;
            super::table::link_tabs(linker)?;
            super::route::link(linker, &component, &origin.events)?;
            link.take().unwrap()(linker)?;
            let store = store.insert(limits.store(engine, origin));
            let timers = store.data().timers.clone();
            store.task_group_hook(requests.clone());
            let deadline = watch.clone();
            store.epoch_deadline_callback(move |_| Ok(deadline.deadline()));
            let run = async {
                let instance = linker.instantiate_async(&mut *store, &component).await?;
                ready(&component);
                store
                    .run_concurrent(async |cx| serve(cx, instance, &mut calls).await)
                    .await?
            };
            let mut run = pin!(run);
            timers.block_on(poll_fn(|cx| {
                end.register(cx.waker());
                if end.is_set() {
                    return Poll::Ready(Ok(()));
                }
                let _work = watch.engine.working();
                watch.reset();
                let _time = watch.start_poll();
                run.as_mut().poll(cx)
            }))
        });
        end.discard(link);
        end.discard(linker);
        end.discard(store);
        calls.close();
        for delivery in block_on_stream(calls) {
            drop(delivery);
        }
        requests.close(end);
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
mod tests {
    use super::*;
    use crate::host::engine_with_manual_ticks;
    use crate::host::tests::support::{WAIT, peer, simple_request, test_permits};
    use futures_util::FutureExt;
    use std::sync::mpsc::channel;

    #[test]
    fn a_request_that_misses_the_queue_is_unavailable() {
        struct PanicOnDrop;

        impl Drop for PanicOnDrop {
            fn drop(&mut self) {
                panic!("call cleanup failed");
            }
        }

        let (engine, _) = engine_with_manual_ticks().unwrap();
        let limits = Limits::default();
        let (queue, calls) = mpsc::unbounded();
        drop(calls);
        let module = Module {
            mailbox: Mailbox {
                queue,
                requests: Requests::new(limits.unfinished),
                watch: Arc::new(Watch::new(&engine, limits.ticks)),
            },
        };
        let guard = PanicOnDrop;
        let answer = simple_request(
            &module,
            test_permits(limits).take(peer(0), 0).unwrap(),
            Box::new(move |_, _| {
                drop(guard);
                Box::pin(async { Ok(((), 0)) })
            }),
        );
        module.mailbox.requests.close(&module.mailbox.watch.end);
        assert_eq!(answer.now_or_never(), Some(Err(RequestError::Unavailable)));
    }

    #[test]
    fn a_stop_prevents_delivery_even_with_the_queue_open() {
        let (engine, _) = engine_with_manual_ticks().unwrap();
        let limits = Limits::default();
        let permits = test_permits(limits);
        let (resume, loading) = channel();
        let (send, reports) = channel();
        let module = start(
            &engine,
            limits,
            Origin::isolated(),
            move |engine| {
                loading.recv_timeout(WAIT).unwrap();
                Component::from_binary(engine, &wat::parse_str("(component)").unwrap())
            },
            |_| Ok(()),
            |_| {},
            move |end| {
                let _ = send.send(end);
            },
        )
        .unwrap();
        let _keep_open = module.mailbox.queue.clone();
        let module = Arc::new(module);
        let last = module.clone();
        let first = simple_request(
            &module,
            permits.take(peer(0), 0).unwrap(),
            Box::new(move |_, _| {
                Box::pin(async move {
                    drop(last);
                    Ok(((), 0))
                })
            }),
        );
        let second = simple_request(
            &module,
            permits.take(peer(0), 0).unwrap(),
            Box::new(|_, _| Box::pin(async { Ok(((), 0)) })),
        );
        drop(module);
        resume.send(()).unwrap();
        assert_eq!(reports.recv_timeout(WAIT).unwrap(), Ended::Stopped);
        assert_eq!(first.now_or_never(), Some(Ok(())));
        assert_eq!(second.now_or_never(), Some(Err(RequestError::Unavailable)));
    }

    #[test]
    fn an_unread_answer_needs_no_ticks() {
        use crate::host::engine::with_starts;
        use crate::host::tests::loop_wait::LOOP_WAIT;
        use std::sync::mpsc::RecvTimeoutError;

        let (engine, starts) = with_starts().unwrap();
        let (resume, loading) = channel();
        let limits = Limits::default();
        let module = start(
            &engine,
            limits,
            Origin::isolated(),
            move |engine| {
                loading.recv_timeout(WAIT).unwrap();
                Component::from_binary(engine, &wat::parse_str("(component)").unwrap())
            },
            |_| Ok(()),
            |_| {},
            |_| {},
        )
        .unwrap();
        let answer = simple_request(
            &module,
            test_permits(limits).take(peer(0), 0).unwrap(),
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
