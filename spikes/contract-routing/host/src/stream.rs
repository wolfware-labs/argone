//! Move a stream between stores through a single channel slot.

use super::{State, StreamEvent};
use futures_channel::{mpsc, oneshot};
use std::pin::{Pin, pin};
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};
use wasmtime::component::types::Type;
use wasmtime::component::{
    ComponentType, Destination, Lift, Lower, Source, StreamAny, StreamConsumer, StreamProducer,
    StreamReader, StreamResult, VecBuffer,
};
use wasmtime::{Result, StoreContextMut};

#[derive(ComponentType, Lift, Lower)]
#[component(record)]
pub(super) struct Piece {
    document: u64,
    bytes: Vec<u8>,
}

pub(super) fn supported(ty: &Type) -> bool {
    let Type::Stream(stream) = ty else {
        return false;
    };
    match stream.ty() {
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

type Packet<T> = (Vec<T>, oneshot::Sender<()>);

pub(super) enum Pipe {
    Bytes(mpsc::Receiver<Packet<u8>>),
    Pieces(mpsc::Receiver<Packet<Piece>>),
}

pub(super) struct NativeBytes(pub(super) abi::ByteStream);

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
        let Some(bytes) = self.0.next() else {
            return Poll::Ready(Ok(StreamResult::Dropped));
        };
        destination.set_buffer(bytes.into());
        Poll::Ready(Ok(StreamResult::Completed))
    }
}

impl Pipe {
    pub(super) fn take(store: StoreContextMut<'_, State>, stream: StreamAny) -> Result<Self> {
        if let Ok(reader) = stream.clone().try_into_stream_reader::<u8>() {
            let (send, receive) = mpsc::channel(0);
            reader.pipe(
                store,
                Forward {
                    send,
                    drained: None,
                    reported: false,
                    limit: 65536,
                    observe: |state, items: &[u8]| {
                        state.stats.peak.fetch_max(items.len(), Ordering::Relaxed);
                    },
                },
            )?;
            Ok(Self::Bytes(receive))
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
                    },
                },
            )?;
            Ok(Self::Pieces(receive))
        }
    }

    pub(super) fn open(self, mut store: StoreContextMut<'_, State>) -> Result<StreamAny> {
        match self {
            Self::Bytes(rx) => {
                StreamReader::new(&mut store, Read(rx, None))?.try_into_stream_any(store)
            }
            Self::Pieces(rx) => {
                StreamReader::new(&mut store, Read(rx, None))?.try_into_stream_any(store)
            }
        }
    }
}

struct Forward<T> {
    send: mpsc::Sender<Packet<T>>,
    drained: Option<oneshot::Receiver<()>>,
    reported: bool,
    limit: usize,
    observe: fn(&State, &[T]),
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
            (self.observe)(store.data(), &items);
            let (done, drained) = oneshot::channel();
            self.drained = Some(drained);
            if self.send.start_send((items, done)).is_err() {
                let _ = store.data().stream_event.try_send(StreamEvent::Closed);
                return Poll::Ready(Ok(StreamResult::Dropped));
            }
        }
        Poll::Ready(Ok(StreamResult::Completed))
    }
}

struct Read<T>(mpsc::Receiver<Packet<T>>, Option<oneshot::Sender<()>>);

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
        if let Some(done) = self.1.take() {
            let _ = done.send(());
        }
        let next = pin!(self.0.recv()).poll(cx);
        match next {
            Poll::Ready(Ok((items, done))) => {
                self.1 = Some(done);
                destination.set_buffer(items.into());
                Poll::Ready(Ok(StreamResult::Completed))
            }
            Poll::Ready(Err(_)) => Poll::Ready(Ok(StreamResult::Dropped)),
            Poll::Pending => Poll::Pending,
        }
    }
}
