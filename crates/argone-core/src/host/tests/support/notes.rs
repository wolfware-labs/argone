//! Stand in for a second module at the other end of the notes contract.

pub use super::refusal::Refusal;
use crate::host::State;
use argone_policy::chain::Chain;
use futures_channel::oneshot;
use std::pin::Pin;
use std::sync::mpsc::Sender;
use std::task::{Context, Poll};
use wasmtime::StoreContextMut;
use wasmtime::component::{
    Accessor, FutureConsumer, FutureReader, Linker, Resource, Source, StreamConsumer, StreamReader,
    StreamResult, Val,
};

pub const MANIFEST: &str = r#"
id = "test.contracts"
name = "Contracts"
version = "1.0.0"
interface = "0.1.0"
services = [{name = "argone:test/notes@0.1", requires = [], reveals = []}]
commands = [
    { id = "four", label = "four", requires = [], reveals = [] },
    { id = "wrong-stream", label = "wrong-stream", requires = [], reveals = [] },
    { id = "upload-writer-cancel", label = "upload-writer-cancel", requires = [], reveals = [] },
    { id = "download-writer-cancel", label = "download-writer-cancel", requires = [], reveals = [] },
    { id = "upload-forward-sizes", label = "upload-forward-sizes", requires = [], reveals = [] },
    { id = "download-forward-sizes", label = "download-forward-sizes", requires = [], reveals = [] },
    { id = "upload-forward-leave", label = "upload-forward-leave", requires = [], reveals = [] },
    { id = "download-forward-leave", label = "download-forward-leave", requires = [], reveals = [] },
    { id = "download-continue", label = "download-continue", requires = [], reveals = [] },
    { id = "upload-exact", label = "upload-exact", requires = [], reveals = [] },
    { id = "download-exact", label = "download-exact", requires = [], reveals = [] },
    { id = "upload-exact-held", label = "upload-exact-held", requires = [], reveals = [] },
    { id = "download-exact-held", label = "download-exact-held", requires = [], reveals = [] },
    { id = "upload-exact-late", label = "upload-exact-late", requires = [], reveals = [] },
    { id = "download-exact-late", label = "download-exact-late", requires = [], reveals = [] },
    { id = "upload-exact-more", label = "upload-exact-more", requires = [], reveals = [] },
    { id = "download-exact-more", label = "download-exact-more", requires = [], reveals = [] },
    { id = "upload-exact-unread", label = "upload-exact-unread", requires = [], reveals = [] },
    { id = "download-exact-unread", label = "download-exact-unread", requires = [], reveals = [] },
    { id = "upload-exact-empty", label = "upload-exact-empty", requires = [], reveals = [] },
    { id = "download-exact-empty", label = "download-exact-empty", requires = [], reveals = [] },
    { id = "upload-forward-exact", label = "upload-forward-exact", requires = [], reveals = [] },
    { id = "download-forward-exact", label = "download-forward-exact", requires = [], reveals = [] },
    { id = "upload-forward-exact-late", label = "upload-forward-exact-late", requires = [], reveals = [] },
    { id = "download-forward-exact-late", label = "download-forward-exact-late", requires = [], reveals = [] },
    { id = "upload-forward-exact-more", label = "upload-forward-exact-more", requires = [], reveals = [] },
    { id = "download-forward-exact-more", label = "download-forward-exact-more", requires = [], reveals = [] },
    { id = "upload-forward-release", label = "upload-forward-release", requires = [], reveals = [] },
    { id = "download-forward-release", label = "download-forward-release", requires = [], reveals = [] },
    { id = "upload-forward-release-full", label = "upload-forward-release-full", requires = [], reveals = [] },
    { id = "download-forward-release-full", label = "download-forward-release-full", requires = [], reveals = [] },
    { id = "upload-forward-stop-relay", label = "upload-forward-stop-relay", requires = [], reveals = [] },
    { id = "download-forward-stop-relay", label = "download-forward-stop-relay", requires = [], reveals = [] },
    { id = "upload-forward-transfer", label = "upload-forward-transfer", requires = [], reveals = [] },
    { id = "download-forward-transfer", label = "download-forward-transfer", requires = [], reveals = [] },
    { id = "download-error", label = "download-error", requires = [], reveals = [] },
    { id = "download-charge", label = "download-charge", requires = [], reveals = [] },
    { id = "download-lost", label = "download-lost", requires = [], reveals = [] },
    { id = "upload-refused", label = "upload-refused", requires = [], reveals = [] },
    { id = "upload-refused-large", label = "upload-refused-large", requires = [], reveals = [] },
    { id = "download-lost-large", label = "download-lost-large", requires = [], reveals = [] },
    { id = "upload-withdraw-first", label = "upload-withdraw-first", requires = [], reveals = [] },
    { id = "download-withdraw-first", label = "download-withdraw-first", requires = [], reveals = [] },
    { id = "upload-sizes", label = "upload-sizes", requires = [], reveals = [] },
    { id = "upload-slow", label = "upload-slow", requires = [], reveals = [] },
    { id = "upload-tiny", label = "upload-tiny", requires = [], reveals = [] },
    { id = "upload-gather", label = "upload-gather", requires = [], reveals = [] },
    { id = "upload-transfer", label = "upload-transfer", requires = [], reveals = [] },
    { id = "upload-withdraw", label = "upload-withdraw", requires = [], reveals = [] },
    { id = "upload-busy", label = "upload-busy", requires = [], reveals = [] },
    { id = "upload-interrupt", label = "upload-interrupt", requires = [], reveals = [] },
    { id = "upload-cancel", label = "upload-cancel", requires = [], reveals = [] },
    { id = "upload-drop", label = "upload-drop", requires = [], reveals = [] },
    { id = "upload-stop-writer", label = "upload-stop-writer", requires = [], reveals = [] },
    { id = "upload-stop-reader", label = "upload-stop-reader", requires = [], reveals = [] },
    { id = "upload-stop-writer-large", label = "upload-stop-writer-large", requires = [], reveals = [] },
    { id = "upload-stop-reader-large", label = "upload-stop-reader-large", requires = [], reveals = [] },
    { id = "download-sizes", label = "download-sizes", requires = [], reveals = [] },
    { id = "download-slow", label = "download-slow", requires = [], reveals = [] },
    { id = "download-tiny", label = "download-tiny", requires = [], reveals = [] },
    { id = "download-gather", label = "download-gather", requires = [], reveals = [] },
    { id = "download-transfer", label = "download-transfer", requires = [], reveals = [] },
    { id = "download-withdraw", label = "download-withdraw", requires = [], reveals = [] },
    { id = "download-busy", label = "download-busy", requires = [], reveals = [] },
    { id = "download-interrupt", label = "download-interrupt", requires = [], reveals = [] },
    { id = "download-cancel", label = "download-cancel", requires = [], reveals = [] },
    { id = "download-drop", label = "download-drop", requires = [], reveals = [] },
    { id = "download-stop-writer", label = "download-stop-writer", requires = [], reveals = [] },
    { id = "download-stop-reader", label = "download-stop-reader", requires = [], reveals = [] },
    { id = "download-stop-writer-large", label = "download-stop-writer-large", requires = [], reveals = [] },
    { id = "download-stop-reader-large", label = "download-stop-reader-large", requires = [], reveals = [] },
    { id = "patch", label = "patch", requires = [], reveals = [] },
    { id = "wrong-name", label = "wrong-name", requires = [], reveals = [] },
    { id = "wrong-caller", label = "wrong-caller", requires = [], reveals = [] },
    { id = "wrong-param", label = "wrong-param", requires = [], reveals = [] },
    { id = "wrong-result", label = "wrong-result", requires = [], reveals = [] },
    { id = "absent", label = "absent", requires = [], reveals = [] },
    { id = "small", label = "small", requires = [], reveals = [] },
    { id = "cancel-number", label = "Cancel number", requires = [], reveals = [] },
    { id = "inspect", label = "inspect", requires = [], reveals = [] },
    { id = "values", label = "values", requires = [], reveals = [] },
    { id = "many", label = "many", requires = [], reveals = [] },
    { id = "bounce", label = "bounce", requires = [], reveals = [] },
    { id = "refuse", label = "refuse", requires = [], reveals = [] },
    { id = "first", label = "first", requires = [], reveals = [] },
    { id = "second", label = "second", requires = [], reveals = [] },
    { id = "message", label = "message", requires = [], reveals = [] },
    { id = "data", label = "data", requires = [], reveals = [] },
    { id = "unchecked", label = "unchecked", requires = [], reveals = [] },
    { id = "oversize", label = "oversize", requires = [], reveals = [] },
    { id = "alive", label = "alive", requires = [], reveals = [] },
    { id = "count", label = "count", requires = [], reveals = [] },
    { id = "too-many", label = "too many", requires = [], reveals = [] },
    { id = "entries", label = "entries", requires = [], reveals = [] },
    { id = "extra-entry", label = "extra entry", requires = [], reveals = [] },
    { id = "size", label = "size", requires = [], reveals = [] },
    { id = "use-kept", label = "use kept", requires = [], reveals = [] },
    { id = "write", label = "write", requires = [], reveals = [] },
    { id = "interrupt", label = "interrupt", requires = [], reveals = [] },
    { id = "read", label = "read", requires = [], reveals = [] },
    { id = "empty", label = "empty", requires = [], reveals = [] },
    { id = "short", label = "short", requires = [], reveals = [] },
    { id = "resume", label = "resume", requires = [], reveals = [] },
    { id = "own-limit", label = "own limit", requires = [], reveals = [] },
    { id = "withheld-empty", label = "withheld empty", requires = [], reveals = [] },
    { id = "withheld", label = "withheld", requires = [], reveals = [] },
    { id = "withheld-end", label = "withheld end", requires = [], reveals = [] },
    { id = "at-limit", label = "at limit", requires = [], reveals = [] },
    { id = "over-limit", label = "over limit", requires = [], reveals = [] },
    { id = "large-read", label = "large read", requires = [], reveals = [] },
    { id = "large-write", label = "large write", requires = [], reveals = [] },
]
"#;

type Outcome = Result<(), Refusal>;
pub type ByteStream = (StreamReader<u8>, FutureReader<Outcome>);

#[derive(Debug, Eq, PartialEq)]
pub enum Action {
    Count(usize),
    Entries(usize, Vec<(usize, usize)>),
    Read(u32),
    Write(Vec<u8>, Outcome),
}

#[derive(Clone, Copy, Default)]
pub struct Options {
    pub withhold: bool,
    pub drop_after_first: bool,
}

pub fn link_notes(
    calls: Sender<(Chain, Action)>,
    options: Options,
) -> impl Fn(&mut Linker<State>) -> wasmtime::Result<()> {
    move |linker| {
        linker.allow_shadowing(true);
        linker
            .root()
            .func_wrap_concurrent("observed", |cx, (who,): (Resource<Chain>,)| {
                Box::pin(async move {
                    cx.with(|mut store| store.data_mut().take_caller(who))?;
                    Ok(())
                })
            })?;
        let mut notes = linker.instance("argone:test/notes@0.1.0")?;
        for name in ["count", "entries"] {
            let calls = calls.clone();
            notes.func_new_concurrent(name, move |cx, _, args, results| {
                let calls = calls.clone();
                Box::pin(async move {
                    let [Val::Resource(caller), Val::List(items)] = args else {
                        wasmtime::bail!("expected a caller and a list");
                    };
                    let chain = cx.with(|mut store| {
                        let caller = caller.try_into_resource(&mut store)?;
                        store.data_mut().take_caller(caller)
                    })?;
                    let action = if name == "count" {
                        Action::Count(items.len())
                    } else {
                        let Some(Val::Record(fields)) = items.first() else {
                            wasmtime::bail!("expected an entry");
                        };
                        let lengths = fields
                            .iter()
                            .map(|(field, value)| {
                                let Val::Enum(case) = value else {
                                    panic!("expected a kind")
                                };
                                (field.len(), case.len())
                            })
                            .collect();
                        Action::Entries(items.len(), lengths)
                    };
                    calls.send((chain, action)).unwrap();
                    results[0] = Val::Result(Ok(None));
                    Ok(())
                })
            })?;
        }

        let read = calls.clone();
        notes.func_wrap_concurrent("read", move |cx, (caller, size): (Resource<Chain>, u32)| {
            let read = read.clone();
            Box::pin(async move {
                cx.with(|mut store| {
                    let chain = store.data_mut().take_caller(caller)?;
                    read.send((chain, Action::Read(size))).unwrap();
                    let bytes = StreamReader::new(&mut store, vec![7_u8; size as usize])?;
                    let done = FutureReader::new(store, async move {
                        wasmtime::error::Ok(if options.withhold {
                            Err(Refusal::Withheld)
                        } else {
                            Ok(())
                        })
                    })?;
                    Ok((Ok::<_, Refusal>((bytes, done)),))
                })
            })
        })?;

        let write = calls.clone();
        notes.func_wrap_concurrent(
            "write",
            move |cx, (caller, stream): (Resource<Chain>, ByteStream)| {
                let write = write.clone();
                Box::pin(async move {
                    let chain = cx.with(|mut store| store.data_mut().take_caller(caller))?;
                    let (bytes, result) = collect(cx, stream, options.drop_after_first).await?;
                    let count = bytes.len() as u32;
                    write.send((chain, Action::Write(bytes, result))).unwrap();
                    Ok((Ok::<_, Refusal>(count),))
                })
            },
        )?;

        Ok(())
    }
}

struct Bytes {
    data: Vec<u8>,
    done: Option<oneshot::Sender<Vec<u8>>>,
    drop_after_first: bool,
}

impl StreamConsumer<State> for Bytes {
    type Item = u8;

    fn poll_consume(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        store: StoreContextMut<State>,
        source: Source<'_, u8>,
        _: bool,
    ) -> Poll<wasmtime::Result<StreamResult>> {
        let mut source = source.as_direct(store);
        let bytes = source.remaining()?;
        self.data.extend_from_slice(bytes);
        let count = bytes.len();
        source.mark_read(count);
        Poll::Ready(Ok(if self.drop_after_first && count > 0 {
            StreamResult::Dropped
        } else {
            StreamResult::Completed
        }))
    }
}

impl Drop for Bytes {
    fn drop(&mut self) {
        let _ = self
            .done
            .take()
            .unwrap()
            .send(std::mem::take(&mut self.data));
    }
}

struct Finish(Option<oneshot::Sender<Outcome>>);

impl FutureConsumer<State> for Finish {
    type Item = Outcome;

    fn poll_consume(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        store: StoreContextMut<State>,
        mut source: Source<'_, Outcome>,
        _: bool,
    ) -> Poll<wasmtime::Result<()>> {
        let mut result = None;
        source.read(store, &mut result)?;
        let _ = self.0.take().unwrap().send(result.unwrap());
        Poll::Ready(Ok(()))
    }
}

pub async fn collect(
    cx: &Accessor<State>,
    (stream, done): ByteStream,
    drop_after_first: bool,
) -> wasmtime::Result<(Vec<u8>, Outcome)> {
    let (send, bytes) = oneshot::channel();
    let (finish, result) = oneshot::channel();
    cx.with(|mut store| {
        stream.pipe(
            &mut store,
            Bytes {
                data: Vec::new(),
                done: Some(send),
                drop_after_first,
            },
        )?;
        done.pipe(store, Finish(Some(finish)))
    })?;
    Ok((bytes.await?, result.await?))
}
