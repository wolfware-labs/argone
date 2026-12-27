//! Move a stream between stores through a single channel slot.

use super::{State, Stats, StreamEvent};
use futures_channel::{mpsc, oneshot};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};
use wasmtime::component::types::Type;
use wasmtime::component::{
    ComponentType, Destination, FutureConsumer, FutureReader, Lift, Lower, Source, StreamAny,
    StreamConsumer, StreamProducer, StreamReader, StreamResult, Val, VecBuffer,
};
use wasmtime::{Result, StoreContextMut};

#[derive(ComponentType, Lift, Lower)]
#[component(record)]
pub(super) struct Piece {
    document: u64,
    bytes: Vec<u8>,
}

#[derive(Clone, Copy, ComponentType, Lift, Lower)]
#[component(enum)]
#[repr(u8)]
#[expect(dead_code, reason = "only guests construct the first three cases")]
enum Refusal {
    #[component(name = "unavailable")]
    Unavailable,
    #[component(name = "different-type")]
    DifferentType,
    #[component(name = "unsupported-type")]
    UnsupportedType,
    #[component(name = "interrupted")]
    Interrupted,
}

type Completion = Result<(), Refusal>;

pub(super) fn item(ty: &Type) -> Option<Type> {
    let Type::Tuple(tuple) = ty else {
        return None;
    };
    let mut fields = tuple.types();
    let (Some(Type::Stream(stream)), Some(Type::Future(done)), None) =
        (fields.next(), fields.next(), fields.next())
    else {
        return None;
    };
    let Type::Result(result) = done.ty()? else {
        return None;
    };
    if result.ok().is_some() || !super::route::is_refusal(&result.err()?) {
        return None;
    }
    stream.ty()
}

pub(super) fn supported(ty: &Type) -> bool {
    match item(ty) {
        Some(Type::U8) => true,
        Some(Type::Record(record)) => {
            let mut fields = record.fields();
            fields
                .next()
                .is_some_and(|f| f.name == "document" && f.ty == Type::U64)
                && fields.next().is_some_and(|f| {
                    f.name == "bytes" && matches!(f.ty, Type::List(list) if list.ty() == Type::U8)
                })
                && fields.next().is_none()
        }
        _ => false,
    }
}

struct Finish(Option<oneshot::Sender<Completion>>);

impl FutureConsumer<State> for Finish {
    type Item = Completion;

    fn poll_consume(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        store: StoreContextMut<'_, State>,
        mut source: Source<'_, Completion>,
        finish: bool,
    ) -> Poll<Result<()>> {
        if !finish {
            let mut value = None;
            source.read(store, &mut value)?;
            let _ = self.0.take().unwrap().send(value.unwrap());
        }
        Poll::Ready(Ok(()))
    }
}

fn pair(
    mut store: StoreContextMut<'_, State>,
    stream: StreamAny,
    done: oneshot::Receiver<Completion>,
) -> Result<Val> {
    let result = FutureReader::new(&mut store, async move {
        Ok::<_, wasmtime::Error>(done.await.unwrap_or(Err(Refusal::Interrupted)))
    })?
    .try_into_future_any(store)?;
    Ok(Val::Tuple(vec![Val::Stream(stream), Val::Future(result)]))
}

struct InFlight {
    stats: Arc<Stats>,
    bytes: usize,
}

impl InFlight {
    fn add(stats: &Arc<Stats>, bytes: usize) -> Self {
        let total = stats.in_flight.fetch_add(bytes, Ordering::Relaxed) + bytes;
        stats.peak_in_flight.fetch_max(total, Ordering::Relaxed);
        Self {
            stats: Arc::clone(stats),
            bytes,
        }
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.stats
            .in_flight
            .fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

struct Drain {
    in_flight: Option<InFlight>,
    done: oneshot::Sender<()>,
}

type Packet<T> = (Vec<T>, Drain);

pub(super) struct Pipe {
    items: Items,
    done: oneshot::Receiver<Completion>,
}

enum Items {
    Bytes(mpsc::Receiver<Packet<u8>>),
    Pieces(mpsc::Receiver<Packet<Piece>>),
}

pub(super) fn native(mut store: StoreContextMut<'_, State>, bytes: abi::ByteStream) -> Result<Val> {
    let (finish, done) = oneshot::channel();
    let reader = StreamReader::new(
        &mut store,
        NativeBytes {
            bytes,
            finish: Some(finish),
        },
    )?
    .try_into_stream_any(&mut store)?;
    pair(store, reader, done)
}

struct NativeBytes {
    bytes: abi::ByteStream,
    finish: Option<oneshot::Sender<Completion>>,
}

impl StreamProducer<State> for NativeBytes {
    type Item = u8;
    type Buffer = VecBuffer<u8>;

    fn poll_produce<'a>(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: StoreContextMut<'a, State>,
        mut destination: Destination<'a, u8, Self::Buffer>,
        finish: bool,
    ) -> Poll<Result<StreamResult>> {
        if finish {
            return Poll::Ready(Ok(StreamResult::Cancelled));
        }
        let Some(bytes) = self.bytes.next() else {
            let _ = self.finish.take().unwrap().send(Ok(()));
            return Poll::Ready(Ok(StreamResult::Dropped));
        };
        destination.set_buffer(bytes.into());
        Poll::Ready(Ok(StreamResult::Completed))
    }
}

impl Pipe {
    pub(super) fn take(mut store: StoreContextMut<'_, State>, pair: Vec<Val>) -> Result<Self> {
        let Ok([Val::Stream(stream), Val::Future(result)]) = <[Val; 2]>::try_from(pair) else {
            return Err(wasmtime::Error::msg("expected a stream and final result"));
        };
        let (finish, done) = oneshot::channel();
        result
            .try_into_future_reader::<Completion>()?
            .pipe(&mut store, Finish(Some(finish)))?;
        let items = if let Ok(reader) = stream.clone().try_into_stream_reader::<u8>() {
            let (send, receive) = mpsc::channel(0);
            reader.pipe(
                store,
                Forward {
                    send,
                    drained: None,
                    reported: false,
                    limit: 65536,
                    observe: |state, items: &[u8]| Some(InFlight::add(&state.stats, items.len())),
                },
            )?;
            Items::Bytes(receive)
        } else {
            let reader = stream.try_into_stream_reader::<Piece>()?;
            let (send, receive) = mpsc::channel(0);
            reader.pipe(
                store,
                Forward {
                    send,
                    drained: None,
                    reported: false,
                    limit: 1,
                    observe: |state, items: &[Piece]| {
                        state
                            .stats
                            .documents
                            .lock()
                            .unwrap()
                            .extend(items.iter().map(|item| item.document));
                        None
                    },
                },
            )?;
            Items::Pieces(receive)
        };
        Ok(Self { items, done })
    }

    pub(super) fn open(self, mut store: StoreContextMut<'_, State>) -> Result<Val> {
        let stream =
            match self.items {
                Items::Bytes(rx) => StreamReader::new(&mut store, Read(rx, None))?
                    .try_into_stream_any(&mut store)?,
                Items::Pieces(rx) => StreamReader::new(&mut store, Read(rx, None))?
                    .try_into_stream_any(&mut store)?,
            };
        pair(store, stream, self.done)
    }
}

struct Forward<T> {
    send: mpsc::Sender<Packet<T>>,
    drained: Option<oneshot::Receiver<()>>,
    reported: bool,
    limit: usize,
    observe: fn(&State, &[T]) -> Option<InFlight>,
}

impl<T: Lift + Send + Sync + 'static> StreamConsumer<State> for Forward<T> {
    type Item = T;

    fn poll_consume(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut store: StoreContextMut<'_, State>,
        mut source: Source<'_, T>,
        finish: bool,
    ) -> Poll<Result<StreamResult>> {
        if finish {
            return Poll::Ready(Ok(StreamResult::Cancelled));
        }
        let ready = match self.send.poll_ready(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(_)) => Poll::Ready(Err(())),
            Poll::Ready(Ok(())) => match &mut self.drained {
                Some(ack) => Pin::new(ack).poll(cx).map(|r| r.map_err(|_| ())),
                None => Poll::Ready(Ok(())),
            },
        };
        match ready {
            Poll::Pending => {
                if !self.reported {
                    let _ = store.data().stream_event.try_send(StreamEvent::Full);
                    self.reported = true;
                }
                return Poll::Pending;
            }
            Poll::Ready(Err(())) => {
                let _ = store.data().stream_event.try_send(StreamEvent::Closed);
                return Poll::Ready(Ok(StreamResult::Dropped));
            }
            Poll::Ready(Ok(())) => self.drained = None,
        }
        let len = source.remaining(&mut store)?.min(self.limit);
        if len != 0 {
            let mut items = Vec::with_capacity(len);
            source.read(&mut store, &mut items)?;
            let in_flight = (self.observe)(store.data(), &items);
            let (done, drained) = oneshot::channel();
            self.drained = Some(drained);
            let drain = Drain { in_flight, done };
            if self.send.start_send((items, drain)).is_err() {
                let _ = store.data().stream_event.try_send(StreamEvent::Closed);
                return Poll::Ready(Ok(StreamResult::Dropped));
            }
        }
        Poll::Ready(Ok(StreamResult::Completed))
    }
}

struct Read<T>(mpsc::Receiver<Packet<T>>, Option<Drain>);

impl<T: Send + Sync + 'static> StreamProducer<State> for Read<T> {
    type Item = T;
    type Buffer = VecBuffer<T>;

    fn poll_produce<'a>(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        store: StoreContextMut<'a, State>,
        mut destination: Destination<'a, T, Self::Buffer>,
        finish: bool,
    ) -> Poll<Result<StreamResult>> {
        if finish {
            return Poll::Ready(Ok(StreamResult::Cancelled));
        }
        if destination.remaining(store)? == Some(0) {
            return Poll::Ready(Ok(StreamResult::Completed));
        }
        if let Some(drain) = self.1.take() {
            drop(drain.in_flight);
            let _ = drain.done.send(());
        }
        let next = pin!(self.0.recv()).poll(cx);
        match next {
            Poll::Ready(Ok((items, drain))) => {
                self.1 = Some(drain);
                destination.set_buffer(items.into());
                Poll::Ready(Ok(StreamResult::Completed))
            }
            Poll::Ready(Err(_)) => Poll::Ready(Ok(StreamResult::Dropped)),
            Poll::Pending => Poll::Pending,
        }
    }
}
