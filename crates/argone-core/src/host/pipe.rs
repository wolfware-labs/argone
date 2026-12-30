//! Relay a byte stream and its final result between two module stores.

use super::refusal::Refusal;
use super::request::Request;
use super::{Host, State};
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use futures_channel::oneshot;
use futures_util::future::{Either, select};
use std::any::{Any, TypeId};
use std::collections::{BTreeSet, VecDeque};
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicUsize, Ordering};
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
    upstream: Option<Arc<Mutex<Buffer>>>,
    bytes: VecDeque<u8>,
    request: Option<Arc<Request>>,
    #[cfg(test)]
    held: Option<Arc<AtomicUsize>>,
    ended: bool,
    drained: Option<oneshot::Sender<Outcome>>,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

impl Buffer {
    #[cfg(test)]
    fn track_bytes(&self) {
        self.held
            .as_ref()
            .unwrap()
            .store(self.bytes.len(), Ordering::Relaxed);
    }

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
        #[cfg(test)]
        self.held.take();
    }
}

struct Input {
    buffer: Arc<Mutex<Buffer>>,
    in_flight: Option<Arc<AtomicUsize>>,
}

struct Output {
    buffer: Arc<Mutex<Buffer>>,
    in_flight: Option<Arc<AtomicUsize>>,
    check: Arc<Check>,
    cancel: Option<oneshot::Sender<()>>,
}

struct Finish(Option<oneshot::Sender<Outcome>>);

pub(super) struct Pipe {
    output: Output,
    result: FinalResult,
}

struct FinalResult {
    #[cfg(test)]
    _waiting: Arc<()>,
    upstream: Option<oneshot::Sender<()>>,
    canceled: oneshot::Receiver<()>,
    drained: oneshot::Receiver<Outcome>,
    status: oneshot::Receiver<Outcome>,
}

impl FinalResult {
    async fn deliver(mut self) -> Result<Outcome> {
        let result = pin!(async {
            match (&mut self.drained).await {
                Ok(Ok(())) => (&mut self.status)
                    .await
                    .unwrap_or(Err(Refusal::Interrupted)),
                Ok(Err(reason)) => Err(reason),
                Err(_) => Err(Refusal::Interrupted),
            }
        });
        let outcome = match select(&mut self.canceled, result).await {
            Either::Left((Ok(()), _)) => return Ok(Err(Refusal::Interrupted)),
            Either::Left((Err(_), result)) => result.await,
            Either::Right((outcome, _)) => outcome,
        };
        self.upstream = None;
        Ok(outcome)
    }
}

impl Drop for FinalResult {
    fn drop(&mut self) {
        if let Some(cancel) = self.upstream.take() {
            let _ = cancel.send(());
        }
    }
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
        #[cfg(test)]
        let (held, waiting) = cx
            .with(|mut store| store.data_mut().host().map(|host| host.track_pipe()))
            .unwrap_or_default();
        let buffer = Arc::new(Mutex::new(Buffer {
            upstream: None,
            bytes: VecDeque::with_capacity(CAPACITY),
            request: Some(request.clone()),
            #[cfg(test)]
            held: Some(held),
            ended: false,
            drained: Some(send),
            reader: None,
            writer: None,
        }));
        let (finish, status) = oneshot::channel();
        let (cancel, canceled) = oneshot::channel();
        let mut pipe = Self {
            output: Output {
                buffer,
                in_flight: None,
                check,
                cancel: Some(cancel),
            },
            result: FinalResult {
                #[cfg(test)]
                _waiting: waiting,
                upstream: None,
                canceled,
                drained,
                status,
            },
        };
        cx.with(|mut store| {
            let mut input = Input {
                buffer: pipe.output.buffer.clone(),
                in_flight: None,
            };
            let reader = bytes.clone().try_into_stream_reader::<u8>()?;
            let reader = match reader.try_into::<Output>(&mut store) {
                Ok(mut output) => {
                    // Both ends run on the forwarding module's thread, so relaxed ordering suffices.
                    let in_flight = Arc::new(AtomicUsize::new(0));
                    output.in_flight = Some(in_flight.clone());
                    input.in_flight = Some(in_flight);
                    input.buffer.lock().unwrap().upstream = Some(output.buffer.clone());
                    pipe.result.upstream = output.cancel.take();
                    StreamReader::new(&mut store, output)?
                }
                Err(reader) => reader,
            };
            reader.pipe(&mut store, input)?;
            done.clone()
                .try_into_future_reader::<Outcome>()?
                .pipe(&mut store, Finish(Some(finish)))
        })?;
        Ok(pipe)
    }

    pub fn open(self, cx: &Accessor<State>) -> Result<Val> {
        cx.with(|mut store| {
            let bytes =
                StreamReader::new(&mut store, self.output)?.try_into_stream_any(&mut store)?;
            let done = FutureReader::new(&mut store, self.result.deliver())?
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
        let mut buffer = self.buffer.lock().unwrap();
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
        #[cfg(test)]
        buffer.track_bytes();
        source.mark_read(count);
        if let Some(in_flight) = &self.in_flight {
            in_flight.fetch_sub(count, Ordering::Relaxed);
        }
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
        let mut buffer = self.buffer.lock().unwrap();
        buffer.ended = true;
        let drained = buffer.finish_if_drained();
        let (drained, outcome) = if self
            .in_flight
            .as_ref()
            .is_some_and(|count| count.load(Ordering::Relaxed) != 0)
        {
            (
                drained.or_else(|| buffer.drained.take()),
                Err(Refusal::Interrupted),
            )
        } else {
            (drained, Ok(()))
        };
        let reader = buffer.reader.take();
        drop(buffer);
        if let Some(send) = drained {
            let _ = send.send(outcome);
        }
        if let Some(reader) = reader {
            reader.wake();
        }
    }
}

impl Output {
    fn close(&self, mut reason: Refusal) {
        let mut next = Some(self.buffer.clone());
        while let Some(current) = next {
            let mut buffer = current.lock().unwrap();
            next = buffer.upstream.take();
            let drained = if buffer.bytes.is_empty() {
                None
            } else {
                buffer.drained.take()
            };
            buffer.release();
            let reader = buffer.reader.take();
            let writer = buffer.writer.take();
            drop(buffer);
            if let Some(send) = drained {
                let _ = send.send(Err(reason));
            }
            if let Some(reader) = reader {
                reader.wake();
            }
            if let Some(writer) = writer {
                writer.wake();
            }
            reason = Refusal::Interrupted;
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

    fn try_into(
        me: Pin<Box<Self>>,
        buffer: Self::Buffer,
        ty: TypeId,
    ) -> Result<Box<dyn Any>, (Pin<Box<Self>>, Self::Buffer)> {
        if ty == TypeId::of::<Self>() {
            debug_assert!(buffer.is_none(), "the producer never fills this buffer");
            Ok(Pin::<Box<Self>>::into_inner(me))
        } else {
            Err((me, buffer))
        }
    }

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
        if buffer.request.is_none() {
            return Poll::Ready(Ok(StreamResult::Dropped));
        }
        let count = bytes.len().min(buffer.bytes.len());
        let (front, back) = buffer.bytes.as_slices();
        let first = front.len().min(count);
        bytes[..first].copy_from_slice(&front[..first]);
        bytes[first..count].copy_from_slice(&back[..count - first]);
        buffer.bytes.drain(..count);
        #[cfg(test)]
        buffer.track_bytes();
        destination.mark_written(count);
        if let Some(in_flight) = &self.in_flight {
            in_flight.fetch_add(count, Ordering::Relaxed);
        }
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
