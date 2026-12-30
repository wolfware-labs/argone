//! Relay a byte stream and its final result between two module stores.

use super::refusal::Refusal;
use super::request::Request;
use super::{Host, State};
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use futures_channel::oneshot;
use std::collections::{BTreeSet, VecDeque};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use wasmtime::component::{
    Accessor, Destination, FutureAny, FutureConsumer, FutureReader, Source, StreamAny,
    StreamConsumer, StreamProducer, StreamReader, StreamResult, Val,
};
use wasmtime::{Result, StoreContextMut};

pub(super) const CAPACITY: usize = 64 << 10;
type Outcome = Result<(), Refusal>;

pub(super) struct Check {
    pub chain: Chain,
    pub needed: BTreeSet<Capability>,
}

impl Check {
    pub fn allows(&self, host: &Host) -> bool {
        host.access().check(&self.chain, &self.needed).is_ok()
    }
}

struct Buffer {
    bytes: VecDeque<u8>,
    request: Option<Arc<Request>>,
    ended: bool,
    drained: Option<oneshot::Sender<Outcome>>,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

impl Buffer {
    fn finish_if_drained(&mut self) -> Option<oneshot::Sender<Outcome>> {
        if self.ended && self.bytes.is_empty() {
            self.release();
            self.drained.take()
        } else {
            None
        }
    }

    fn release(&mut self) {
        self.bytes = VecDeque::new();
        self.request = None;
    }
}

struct Input(Arc<Mutex<Buffer>>);

struct Output {
    buffer: Arc<Mutex<Buffer>>,
    check: Arc<Check>,
}

struct Finish(Option<oneshot::Sender<Outcome>>);

pub(super) struct Pipe {
    output: Output,
    drained: oneshot::Receiver<Outcome>,
    status: oneshot::Receiver<Outcome>,
}

impl Pipe {
    pub fn take(
        cx: &Accessor<State>,
        bytes: &StreamAny,
        done: &FutureAny,
        request: &Arc<Request>,
        check: Arc<Check>,
    ) -> Result<Self> {
        let (send, drained) = oneshot::channel();
        let buffer = Arc::new(Mutex::new(Buffer {
            bytes: VecDeque::with_capacity(CAPACITY),
            request: Some(request.clone()),
            ended: false,
            drained: Some(send),
            reader: None,
            writer: None,
        }));
        let (finish, status) = oneshot::channel();
        cx.with(|mut store| {
            bytes
                .clone()
                .try_into_stream_reader::<u8>()?
                .pipe(&mut store, Input(buffer.clone()))?;
            done.clone()
                .try_into_future_reader::<Outcome>()?
                .pipe(&mut store, Finish(Some(finish)))
        })?;
        Ok(Self {
            output: Output { buffer, check },
            drained,
            status,
        })
    }

    pub fn open(self, cx: &Accessor<State>) -> Result<Val> {
        cx.with(|mut store| {
            let bytes =
                StreamReader::new(&mut store, self.output)?.try_into_stream_any(&mut store)?;
            let done = FutureReader::new(&mut store, async move {
                let outcome = match self.drained.await {
                    Ok(Ok(())) => self.status.await.unwrap_or(Err(Refusal::Interrupted)),
                    Ok(Err(reason)) => Err(reason),
                    Err(_) => Err(Refusal::Interrupted),
                };
                wasmtime::error::Ok(outcome)
            })?
            .try_into_future_any(&mut store)?;
            Ok(Val::Tuple(vec![Val::Stream(bytes), Val::Future(done)]))
        })
    }
}

impl FutureConsumer<State> for Finish {
    type Item = Outcome;

    fn poll_consume(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        store: StoreContextMut<State>,
        mut source: Source<'_, Outcome>,
        _: bool,
    ) -> Poll<Result<()>> {
        let mut status = None;
        source.read(store, &mut status)?;
        let outcome = status.unwrap().map_err(|_| Refusal::Interrupted);
        let _ = self.0.take().unwrap().send(outcome);
        Poll::Ready(Ok(()))
    }
}

impl StreamConsumer<State> for Input {
    type Item = u8;

    fn poll_consume(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        store: StoreContextMut<State>,
        source: Source<'_, u8>,
        finish: bool,
    ) -> Poll<Result<StreamResult>> {
        #[cfg(test)]
        let host = store.data().host();
        let mut buffer = self.0.lock().unwrap();
        if buffer.request.is_none() {
            if source.remaining(store)? != 0 {
                let drained = buffer.drained.take();
                drop(buffer);
                if let Some(send) = drained {
                    let _ = send.send(Err(Refusal::Interrupted));
                }
            }
            return Poll::Ready(Ok(StreamResult::Dropped));
        }
        if finish {
            buffer.writer = None;
            return Poll::Ready(Ok(StreamResult::Cancelled));
        }
        let room = CAPACITY - buffer.bytes.len();
        if room == 0 {
            buffer.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let mut source = source.as_direct(store);
        let bytes = source.remaining()?;
        let count = bytes.len().min(room);
        buffer.bytes.extend(&bytes[..count]);
        source.mark_read(count);
        #[cfg(test)]
        if let Some(host) = host {
            host.buffered(buffer.bytes.len());
        }
        let reader = buffer.reader.take();
        drop(buffer);
        if let Some(reader) = reader {
            reader.wake();
        }
        Poll::Ready(Ok(StreamResult::Completed))
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let mut buffer = self.0.lock().unwrap();
        buffer.ended = true;
        let drained = buffer.finish_if_drained();
        let reader = buffer.reader.take();
        drop(buffer);
        if let Some(send) = drained {
            let _ = send.send(Ok(()));
        }
        if let Some(reader) = reader {
            reader.wake();
        }
    }
}

impl Output {
    fn close(&self, reason: Refusal) {
        let mut buffer = self.buffer.lock().unwrap();
        let drained = if buffer.bytes.is_empty() {
            None
        } else {
            buffer.drained.take()
        };
        buffer.release();
        let writer = buffer.writer.take();
        drop(buffer);
        if let Some(send) = drained {
            let _ = send.send(Err(reason));
        }
        if let Some(writer) = writer {
            writer.wake();
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.close(Refusal::Interrupted);
    }
}

impl StreamProducer<State> for Output {
    type Item = u8;
    type Buffer = Option<u8>;

    fn poll_produce<'a>(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut store: StoreContextMut<'a, State>,
        destination: Destination<'a, u8, Self::Buffer>,
        finish: bool,
    ) -> Poll<Result<StreamResult>> {
        let mut buffer = self.buffer.lock().unwrap();
        if finish {
            buffer.reader = None;
            return Poll::Ready(Ok(StreamResult::Cancelled));
        }
        if buffer.bytes.is_empty() {
            if buffer.request.is_none() {
                return Poll::Ready(Ok(StreamResult::Dropped));
            }
            buffer.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        drop(buffer);
        if destination.remaining(&mut store)? == Some(0) {
            return Poll::Ready(Ok(StreamResult::Completed));
        }
        let allowed = store.data().host().is_some_and(|host| {
            #[cfg(test)]
            host.checked_stream();
            self.check.allows(&host)
        });
        if !allowed {
            self.close(Refusal::Withheld);
            return Poll::Ready(Ok(StreamResult::Dropped));
        }
        let mut destination = destination.as_direct(store, CAPACITY);
        let bytes = destination.remaining()?;
        let mut buffer = self.buffer.lock().unwrap();
        let count = bytes.len().min(buffer.bytes.len());
        let (front, back) = buffer.bytes.as_slices();
        let first = front.len().min(count);
        bytes[..first].copy_from_slice(&front[..first]);
        bytes[first..count].copy_from_slice(&back[..count - first]);
        buffer.bytes.drain(..count);
        destination.mark_written(count);
        let drained = buffer.finish_if_drained();
        let writer = buffer.writer.take();
        drop(buffer);
        if let Some(send) = drained {
            let _ = send.send(Ok(()));
        }
        if let Some(writer) = writer {
            writer.wake();
        }
        Poll::Ready(Ok(StreamResult::Completed))
    }
}
