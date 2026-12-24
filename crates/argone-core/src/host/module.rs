use super::engine::Watch;
use super::{Engine, Limits, Permit, Refused, State};
use futures_channel::{mpsc, oneshot};
use futures_executor::block_on;
use futures_util::StreamExt;
use futures_util::future::{BoxFuture, Either, select};
use std::future::poll_fn;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::sync::Arc;
use std::thread;
use wasmtime::component::{Accessor, Component, Instance, Linker};
use wasmtime::{Result, Trap};

#[derive(Debug, Eq, PartialEq)]
pub enum Ended {
    Stopped,
    Overran,
    Failed(String),
}

pub type Answer<T> = BoxFuture<'static, Result<T, Refused>>;
pub type Call<T> = Box<
    dyn for<'a> FnOnce(&'a Accessor<State>, Instance) -> BoxFuture<'a, Result<(T, usize)>> + Send,
>;

type Delivery = Box<dyn FnOnce(&Accessor<State>, Instance) -> Result<()> + Send>;

type Reply<T> = oneshot::Sender<Result<(T, Permit), Refused>>;

struct Queued<T>(Option<Reply<T>>);

impl<T> Queued<T> {
    fn start(mut self) -> Reply<T> {
        self.0.take().unwrap()
    }
}

impl<T> Drop for Queued<T> {
    fn drop(&mut self) {
        if let Some(send) = self.0.take() {
            let _ = send.send(Err(Refused::Unavailable));
        }
    }
}

pub struct Module {
    queue: mpsc::UnboundedSender<Delivery>,
    watch: Arc<Watch>,
    _stop: oneshot::Sender<()>,
}

impl Module {
    /// Queue work even while the module loads. The permit covers the request.
    /// The call returns its answer and the number of bytes in that answer.
    pub fn request<T: Send + 'static>(&self, mut permit: Permit, call: Call<T>) -> Answer<T> {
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
                let (answer, bytes) = call(cx, instance).await?;
                watch.reset();
                let result = permit.grow(bytes).map(|()| (answer, permit));
                let _ = send.send(result);
                Ok(())
            })?;
            Ok(())
        });
        let _ = self.queue.unbounded_send(delivery);
        Box::pin(async move {
            let (answer, _) = receive.await.map_err(|_| Refused::Interrupted)??;
            Ok(answer)
        })
    }

    /// Stop this module even during a computation. Dropping it does the same.
    pub fn stop(self) {
        drop(self);
    }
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
/// cannot start, the caller receives the report on its own thread.
pub fn start(
    engine: &Engine,
    limits: Limits,
    load: impl FnOnce(&wasmtime::Engine) -> Result<Component> + Send + 'static,
    link: impl FnOnce(&mut Linker<State>) -> Result<()> + Send + 'static,
    ended: impl FnOnce(Ended) + Send + 'static,
) -> Module {
    let watch = Arc::new(Watch::new(engine, limits.ticks));
    let (queue, calls) = mpsc::unbounded();
    let (stop, stopped) = oneshot::channel();
    let module = Module {
        queue,
        watch: watch.clone(),
        _stop: stop,
    };
    let report = Report(Some(ended));
    let _ = thread::Builder::new().spawn(move || {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let engine = &watch.engine;
            let component = load(engine)?;
            let mut linker = Linker::new(engine);
            link(&mut linker)?;
            let mut store = limits.store(engine);
            let deadline = watch.clone();
            store.epoch_deadline_callback(move |_| Ok(deadline.deadline()));
            store.set_epoch_deadline(1);
            if watch.stopped() {
                return Ok(());
            }
            let run = async {
                let instance = linker.instantiate_async(&mut store, &component).await?;
                store
                    .run_concurrent(async |cx| serve(cx, instance, calls).await)
                    .await?
            };
            let mut run = pin!(run);
            let work = poll_fn(|cx| {
                let _work = engine.working();
                watch.reset();
                run.as_mut().poll(cx)
            });
            match block_on(select(stopped, work)) {
                Either::Left(_) => Ok(()),
                Either::Right((result, _)) => result,
            }
        }));
        report.finish(match result {
            Ok(Ok(())) => Ended::Stopped,
            Ok(Err(error)) if matches!(error.downcast_ref::<Trap>(), Some(Trap::Interrupt)) => {
                if watch.stopped() {
                    Ended::Stopped
                } else {
                    Ended::Overran
                }
            }
            Ok(Err(error)) => Ended::Failed(plain(&format!("{error:#}"))),
            Err(_) => Ended::Failed("A host function panicked.".into()),
        });
    });
    module
}

async fn serve(
    cx: &Accessor<State>,
    instance: Instance,
    mut calls: mpsc::UnboundedReceiver<Delivery>,
) -> Result<()> {
    while let Some(delivery) = calls.next().await {
        delivery(cx, instance)?;
    }
    Ok(())
}

fn plain(message: &str) -> String {
    let mut text = String::new();
    for c in message.chars() {
        if text.len() + c.len_utf8() > 1024 {
            break;
        }
        text.push(if c.is_control() { ' ' } else { c });
    }
    text
}

struct Report<F: FnOnce(Ended)>(Option<F>);

impl<F: FnOnce(Ended)> Report<F> {
    fn finish(mut self, end: Ended) {
        if let Some(report) = self.0.take() {
            report(end);
        }
    }
}

impl<F: FnOnce(Ended)> Drop for Report<F> {
    fn drop(&mut self) {
        if let Some(report) = self.0.take() {
            report(Ended::Failed("Could not start the module thread.".into()));
        }
    }
}
