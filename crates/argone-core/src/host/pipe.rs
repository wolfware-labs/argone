//! Relay a byte stream and its final result between modules.

use super::State;
use super::end::{End, Guarded, catch};
use super::refusal::Refusal;
use super::request::Request;
use argone_abi::{Bytes, Stopped};
use argone_policy::access::Access;
use argone_policy::capability::Capability;
use argone_policy::chain::Chain;
use futures_channel::oneshot;
use futures_util::future::{BoxFuture, Either, select};
use std::any::{Any, TypeId};
use std::collections::{BTreeSet, VecDeque};
use std::future::poll_fn;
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
    pub fn allows(&self, access: &Access) -> bool {
        access.check(&self.chain, &self.needed).is_ok()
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

    fn append(&mut self, bytes: &[u8]) -> usize {
        let count = bytes.len().min(CAPACITY - self.bytes.len());
        self.bytes.extend(&bytes[..count]);
        #[cfg(test)]
        self.track_bytes();
        count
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
    fn new(
        _cx: &Accessor<State>,
        request: &Arc<Request>,
        check: Arc<Check>,
    ) -> (Self, Input, oneshot::Sender<Outcome>) {
        let (send, drained) = oneshot::channel();
        #[cfg(test)]
        let (held, waiting) = _cx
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
        let input = Input {
            buffer: buffer.clone(),
            in_flight: None,
        };
        let pipe = Self {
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
        (pipe, input, finish)
    }

    pub fn take(
        cx: &Accessor<State>,
        bytes: &StreamAny,
        done: &FutureAny,
        request: &Arc<Request>,
        check: Arc<Check>,
    ) -> Result<Self> {
        let (mut pipe, mut input, finish) = Self::new(cx, request, check);
        cx.with(|mut store| {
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

    pub fn into_bytes(self, access: Arc<Access>) -> Box<dyn Bytes> {
        Box::new(Upload {
            output: self.output,
            access,
            result: Box::pin(self.result.deliver()),
            end: None,
        })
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
        if buffer.bytes.len() == CAPACITY {
            buffer.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let mut source = source.as_direct(store);
        let count = buffer.append(source.remaining()?);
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
    fn readable(&self, cx: &Context<'_>) -> Poll<bool> {
        let mut buffer = self.buffer.lock().unwrap();
        if !buffer.bytes.is_empty() {
            return Poll::Ready(true);
        }
        if buffer.request.is_none() {
            return Poll::Ready(false);
        }
        buffer.reader = Some(cx.waker().clone());
        Poll::Pending
    }

    fn read(
        &self,
        allowed: bool,
        take: impl FnOnce(&mut VecDeque<u8>) -> Result<()>,
    ) -> Result<StreamResult> {
        if !allowed {
            self.close(Refusal::Withheld);
            return Ok(StreamResult::Dropped);
        }
        let mut buffer = self.buffer.lock().unwrap();
        if buffer.request.is_none() {
            return Ok(StreamResult::Dropped);
        }
        take(&mut buffer.bytes)?;
        #[cfg(test)]
        buffer.track_bytes();
        let drained = buffer.finish_if_drained();
        let writer = buffer.writer.take();
        drop(buffer);
        if let Some(send) = drained {
            let _ = send.send(Ok(()));
        }
        if let Some(writer) = writer {
            writer.wake();
        }
        Ok(StreamResult::Completed)
    }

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
        if finish {
            self.buffer.lock().unwrap().reader = None;
            return Poll::Ready(Ok(StreamResult::Cancelled));
        }
        if !std::task::ready!(self.readable(cx)) {
            return Poll::Ready(Ok(StreamResult::Dropped));
        }
        if destination.remaining(&mut store)? == Some(0) {
            return Poll::Ready(Ok(StreamResult::Completed));
        }
        let host = store.data().host();
        #[cfg(test)]
        if let Some(host) = &host {
            host.checked_stream();
        }
        let allowed = host.is_some_and(|host| self.check.allows(host.access()));
        Poll::Ready(self.read(allowed, |queue| {
            let mut destination = destination.as_direct(store, CAPACITY);
            let bytes = destination.remaining()?;
            let count = bytes.len().min(queue.len());
            let (front, back) = queue.as_slices();
            let first = front.len().min(count);
            bytes[..first].copy_from_slice(&front[..first]);
            bytes[first..count].copy_from_slice(&back[..count - first]);
            queue.drain(..count);
            destination.mark_written(count);
            if let Some(in_flight) = &self.in_flight {
                in_flight.fetch_add(count, Ordering::Relaxed);
            }
            Ok(())
        }))
    }
}

struct Upload {
    output: Output,
    access: Arc<Access>,
    result: BoxFuture<'static, Result<Outcome>>,
    end: Option<Result<(), Stopped>>,
}

impl Bytes for Upload {
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
        if let Some(end) = self.end {
            return Poll::Ready(end.map(|()| None));
        }
        let next = std::task::ready!(self.poll_piece(cx));
        self.end = match next {
            Ok(Some(_)) => None,
            Ok(None) => Some(Ok(())),
            Err(error) => Some(Err(error)),
        };
        Poll::Ready(next)
    }
}

impl Upload {
    fn poll_piece(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
        if std::task::ready!(self.output.readable(cx)) {
            let mut piece = None;
            self.output
                .read(self.output.check.allows(&self.access), |bytes| {
                    let (front, back) = bytes.as_slices();
                    piece = Some([front, back].concat());
                    bytes.clear();
                    Ok(())
                })
                .map_err(|_| Stopped)?;
            if piece.is_some() {
                return Poll::Ready(Ok(piece));
            }
        }
        self.result.as_mut().poll(cx).map(|result| match result {
            Ok(Ok(())) => Ok(None),
            _ => Err(Stopped),
        })
    }
}

pub(super) struct Download {
    source: Guarded<Box<dyn Bytes>>,
    request: Arc<Request>,
    check: Arc<Check>,
    end: Arc<End>,
}

impl Download {
    pub fn new(bytes: Box<dyn Bytes>, request: Arc<Request>, check: Arc<Check>) -> Self {
        let end = Arc::new(End::default());
        Self {
            source: Guarded::new(end.clone(), Some(bytes)),
            request,
            check,
            end,
        }
    }

    pub fn start(self, cx: &Accessor<State>) -> Result<Pipe> {
        let Self {
            mut source,
            request,
            check,
            end,
        } = self;
        let (pipe, input, mut finish) = Pipe::new(cx, &request, check);
        cx.spawn(async move |_| {
            let result = input
                .forward(source.value().as_deref_mut().unwrap(), &mut finish)
                .await;
            drop(source);
            drop(request);
            let outcome = if end.is_set() {
                Err(Refusal::Interrupted)
            } else {
                result
            };
            let _ = finish.send(outcome);
            Ok(())
        })?;
        Ok(pipe)
    }
}

impl Input {
    async fn forward(
        &self,
        source: &mut dyn Bytes,
        finish: &mut oneshot::Sender<Outcome>,
    ) -> Outcome {
        let mut piece = Vec::new();
        let mut offset = 0;
        poll_fn(|cx| {
            let mut buffer = self.buffer.lock().unwrap();
            let closed = buffer.request.is_none();
            if closed && (buffer.drained.is_none() || !piece.is_empty()) {
                return Poll::Ready(Err(Refusal::Interrupted));
            }
            if !closed {
                buffer.writer = Some(cx.waker().clone());
            }
            if buffer.bytes.len() == CAPACITY {
                return Poll::Pending;
            }
            if piece.is_empty() {
                drop(buffer);
                if closed && finish.poll_canceled(cx).is_ready() {
                    return Poll::Ready(Err(Refusal::Interrupted));
                }
                match catch(|| source.poll_next(cx)) {
                    Ok(Poll::Pending) => return Poll::Pending,
                    Ok(Poll::Ready(Ok(None))) => return Poll::Ready(Ok(())),
                    Ok(Poll::Ready(Ok(Some(next)))) => piece = next,
                    _ => return Poll::Ready(Err(Refusal::Interrupted)),
                }
                if piece.is_empty() {
                    cx.waker().wake_by_ref();
                    return Poll::Pending;
                }
                buffer = self.buffer.lock().unwrap();
                if buffer.request.is_none() {
                    return Poll::Ready(Err(Refusal::Interrupted));
                }
            }
            offset += buffer.append(&piece[offset..]);
            let reader = buffer.reader.take();
            let room = buffer.bytes.len() < CAPACITY;
            drop(buffer);
            if offset == piece.len() {
                piece = Vec::new();
                offset = 0;
            }
            if let Some(reader) = reader {
                reader.wake();
            }
            if room {
                cx.waker().wake_by_ref();
            }
            Poll::Pending
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::{CAPACITY, Check, Input, Outcome, Pipe, Refusal};
    use crate::host::request::Requests;
    use crate::host::table::Origin;
    use crate::host::tests::support::{peer, test_permits, wait};
    use crate::host::{Limits, engine_with_manual_ticks};
    use argone_abi::{Bytes, Stopped};
    use argone_policy::chain::Chain;
    use futures_channel::oneshot;
    use std::pin::pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll, Wake, Waker};

    fn pipe() -> (Pipe, Input, oneshot::Sender<Outcome>) {
        let (engine, _) = engine_with_manual_ticks().unwrap();
        let limits = Limits::default();
        let permit = test_permits(limits).take(peer(0), 0).unwrap();
        let request = Requests::new(1).reserve(permit).unwrap();
        let origin = Origin::isolated();
        let check = Arc::new(Check {
            chain: Chain::begin(&origin.identity),
            needed: Default::default(),
        });
        let mut store = limits.store(engine.wasmtime(), origin);
        wait(async move {
            store
                .run_concurrent(async |cx| Pipe::new(cx, &request, check))
                .await
        })
        .unwrap()
    }

    struct Piece(Option<Vec<u8>>);

    impl Bytes for Piece {
        fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<Vec<u8>>, Stopped>> {
            Poll::Ready(Ok(self.0.take()))
        }
    }

    #[derive(Default)]
    struct Woken(AtomicBool);

    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn forwarding_wakes_itself_only_when_the_buffer_has_room() {
        for (size, room) in [(CAPACITY - 1, true), (CAPACITY, false)] {
            let (pipe, input, mut finish) = pipe();
            let mut source = Piece(Some(vec![0; size]));
            let mut forward = pin!(input.forward(&mut source, &mut finish));
            let woken = Arc::new(Woken::default());
            let waker = Waker::from(woken.clone());
            let mut cx = Context::from_waker(&waker);
            assert!(forward.as_mut().poll(&mut cx).is_pending());
            assert_eq!(woken.0.load(Ordering::Relaxed), room, "{size} bytes");
            assert_eq!(pipe.output.buffer.lock().unwrap().bytes.len(), size);
        }
    }

    #[test]
    fn closing_interrupts_forwarding_with_unread_or_unsent_bytes() {
        for size in [CAPACITY, CAPACITY + 1] {
            let (pipe, input, mut finish) = pipe();
            let mut source = Piece(Some(vec![0; size]));
            let mut forward = pin!(input.forward(&mut source, &mut finish));
            let mut cx = Context::from_waker(Waker::noop());
            assert!(forward.as_mut().poll(&mut cx).is_pending());
            if size > CAPACITY {
                pipe.output
                    .read(true, |bytes| {
                        bytes.clear();
                        Ok(())
                    })
                    .unwrap();
            }
            drop(pipe.output);
            assert!(
                matches!(
                    forward.as_mut().poll(&mut cx),
                    Poll::Ready(Err(Refusal::Interrupted))
                ),
                "{size} bytes"
            );
        }
    }
}
