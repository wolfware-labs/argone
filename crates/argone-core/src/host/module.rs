//! Load a component, deliver requests and report how the module ended.

use super::engine::Watch;
use super::request::{Request, Requests};
use super::{Limits, Permit, RequestError, State, TimedEngine};
use futures_channel::{mpsc, oneshot};
use futures_executor::block_on;
use futures_util::StreamExt;
use futures_util::future::{BoxFuture, Either, select};
use std::future::poll_fn;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::thread;
use wasmtime::component::{Accessor, Component, Instance, Linker};
use wasmtime::{Result, Trap};

/// The outcome reported once a module ends.
#[derive(Debug, Eq, PartialEq)]
pub enum Ended {
    /// The module was stopped explicitly or its handle was dropped.
    Stopped,
    /// Continuous computation reached the tick limit.
    Overran,
    /// Loading, execution or a host function failed. The text describes the error.
    Failed(String),
}

/// A pending reply. Dropping it ends the wait but does not cancel the work.
pub type Answer<T> = BoxFuture<'static, Result<T, RequestError>>;

/// Work on the receiver that returns an answer and its size in bytes.
/// Work started through a separate `accessor.spawn` does not count toward this request.
/// An `Err`, including a missing export, stops the receiver for every caller.
/// Return expected errors inside the answer.
pub type Call<T> = Box<
    dyn for<'a> FnOnce(&'a Accessor<State>, Instance) -> BoxFuture<'a, Result<(T, usize)>> + Send,
>;

type Delivery = Box<dyn FnOnce(&Accessor<State>, Instance) -> Result<()> + Send>;

type Reply<T> = oneshot::Sender<Result<(T, Arc<Request>), RequestError>>;

struct Queued<T>(Option<Reply<T>>);

impl<T> Queued<T> {
    fn start(mut self) -> Reply<T> {
        self.0.take().unwrap()
    }
}

impl<T> Drop for Queued<T> {
    fn drop(&mut self) {
        if let Some(send) = self.0.take() {
            let _ = send.send(Err(RequestError::Unavailable));
        }
    }
}

/// Handle to a module on its own thread. Dropping the handle stops it.
pub struct Module {
    queue: mpsc::UnboundedSender<Delivery>,
    requests: Requests,
    watch: Arc<Watch>,
    _stop: oneshot::Sender<()>,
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
        let queued = Queued(Some(send));
        let watch = self.watch.clone();
        let work = watch.engine.working();
        let delivery: Delivery = Box::new(move |accessor, instance| {
            accessor.spawn(async move |cx| {
                let _work = work;
                if watch.stopped() {
                    return Ok(());
                }
                let send = queued.start();
                watch.reset();
                let (answer, bytes) = requests
                    .track(&request, async { call(cx, instance).await })
                    .await
                    .inspect_err(|_| {
                        watch.stopped_first();
                    })?;
                watch.reset();
                let result = request.grow(bytes).map(|()| (answer, request));
                let _ = send.send(result);
                Ok(())
            })?;
            Ok(())
        });
        let _ = self.queue.unbounded_send(delivery);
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
        self.watch.stop();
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
    let (stop, stopped) = oneshot::channel();
    let requests = Requests::new(limits.unfinished);
    let module = Module {
        queue,
        requests: requests.clone(),
        watch: watch.clone(),
        _stop: stop,
    };
    thread::Builder::new().spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let engine = watch.engine.wasmtime();
            let component = load(engine)?;
            let mut linker = Linker::new(engine);
            link(&mut linker)?;
            let mut store = limits.store(engine);
            store.task_group_hook(requests);
            let deadline = watch.clone();
            store.epoch_deadline_callback(move |_| Ok(deadline.deadline()));
            if watch.stopped() {
                return Ok(());
            }
            let run = async {
                let instance = linker.instantiate_async(&mut store, &component).await?;
                store
                    .run_concurrent(async |cx| serve(cx, instance, &mut calls).await)
                    .await?
            };
            let mut run = pin!(run);
            let work = poll_fn(|cx| {
                let _work = watch.engine.working();
                watch.reset();
                let result = run.as_mut().poll(cx);
                if matches!(result, Poll::Ready(Err(_))) {
                    watch.stopped_first();
                }
                result
            });
            match block_on(select(stopped, work)) {
                Either::Left(_) => Ok(()),
                Either::Right((result, _)) => result,
            }
        }));
        let end = match result {
            Ok(Ok(())) => Ended::Stopped,
            Ok(Err(_)) if watch.stopped_first() => Ended::Stopped,
            Ok(Err(error)) if matches!(error.downcast_ref::<Trap>(), Some(Trap::Interrupt)) => {
                Ended::Overran
            }
            Ok(Err(error)) => Ended::Failed(plain(&error)),
            Err(_) => Ended::Failed("A host function panicked.".into()),
        };
        drop(calls);
        ended(end);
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

fn plain(error: &wasmtime::Error) -> String {
    let message = if error.chain().nth(1).is_some() {
        format!("{}: {error:#}", error.root_cause())
    } else {
        error.to_string()
    };
    let mut text = String::new();
    for c in message.chars() {
        let c = if c.is_control()
            || matches!(
                c,
                '\u{2028}' | '\u{2029}' | '\u{061c}' | '\u{200e}' | '\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            ) {
            ' '
        } else {
            c
        };
        if text.len() + c.len_utf8() > 1024 {
            break;
        }
        text.push(c);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::{Permits, engine_with_manual_ticks};
    use futures_util::FutureExt;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn error_text_keeps_whole_characters_up_to_the_byte_limit() {
        let prefix = "x".repeat(1022);
        let exact = format!("{prefix}é");
        assert_eq!(plain(&wasmtime::Error::msg(format!("{exact}!"))), exact);
        let short = "x".repeat(1023);
        assert_eq!(plain(&wasmtime::Error::msg(format!("{short}é"))), short);
    }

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
        let (engine, _) = engine_with_manual_ticks().unwrap();
        let limits = Limits::default();
        let module = start(
            &engine,
            limits,
            |engine| Component::from_binary(engine, &wat::parse_str("(component)").unwrap()),
            |_| Ok(()),
            |_| {},
        )
        .unwrap();
        let answer = module.request(
            Permits::new(limits).take(0, 0).unwrap(),
            Box::new(|_, _| Box::pin(async { Ok((42, 4)) })),
        );
        engine.wait_until_idle();
        assert_eq!(answer.now_or_never(), Some(Ok(42)));
    }
}
