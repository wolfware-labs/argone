//! Supply the WASI 0.3 imports available to every module.

use super::State;
use super::log::Log;
use futures_channel::oneshot;
use std::fmt;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::{Duration, Instant, SystemTime};
use wasmtime::component::{
    ComponentType, FutureReader, Lift, Linker, Lower, Resource, ResourceType, Source,
    StreamConsumer, StreamReader, StreamResult,
};
use wasmtime::{Result, StoreContextMut};

struct TerminalInput;
struct TerminalOutput;

#[derive(Debug)]
pub(super) struct Exited(pub u8);

impl fmt::Display for Exited {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "module exited with code {}", self.0)
    }
}

impl std::error::Error for Exited {}

#[derive(Clone, Copy, ComponentType, Lower, Lift)]
#[component(enum)]
#[repr(u8)]
#[expect(
    dead_code,
    reason = "WASI requires these cases even for infallible streams"
)]
enum ErrorCode {
    #[component(name = "io")]
    Io,
    #[component(name = "illegal-byte-sequence")]
    IllegalByteSequence,
    #[component(name = "pipe")]
    Pipe,
}

#[derive(ComponentType, Lower)]
#[component(record)]
struct SystemInstant {
    seconds: i64,
    nanoseconds: u32,
}

fn system_time(now: SystemTime) -> SystemInstant {
    let nanos = match now.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    };
    SystemInstant {
        seconds: nanos.div_euclid(1_000_000_000) as i64,
        nanoseconds: nanos.rem_euclid(1_000_000_000) as u32,
    }
}

struct Writer {
    log: Arc<Log>,
    // The result is ready when Wasmtime drops the consumer at end of stream.
    _done: oneshot::Sender<()>,
}

impl StreamConsumer<State> for Writer {
    type Item = u8;

    fn poll_consume(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        store: StoreContextMut<State>,
        source: Source<'_, u8>,
        _: bool,
    ) -> Poll<Result<StreamResult>> {
        let mut source = source.as_direct(store);
        let bytes = source.remaining()?;
        self.log.write(bytes);
        let count = bytes.len();
        source.mark_read(count);
        Poll::Ready(Ok(StreamResult::Completed))
    }
}

fn random_bytes(max: u64) -> Result<Vec<u8>> {
    let mut bytes = vec![0; max.min(64 << 10) as usize];
    getrandom::fill(&mut bytes)?;
    Ok(bytes)
}

pub(super) fn link_wasi(linker: &mut Linker<State>) -> Result<()> {
    let mut env = linker.instance("wasi:cli/environment@0.3.0")?;
    env.func_wrap("get-environment", |_, ()| {
        Ok((Vec::<(String, String)>::new(),))
    })?;
    env.func_wrap("get-arguments", |_, ()| Ok((Vec::<String>::new(),)))?;
    env.func_wrap("get-initial-cwd", |_, ()| Ok((None::<String>,)))?;

    let mut exit = linker.instance("wasi:cli/exit@0.3.0")?;
    exit.func_wrap("exit", |_, (status,): (Result<(), ()>,)| -> Result<()> {
        Err(Exited(u8::from(status.is_err())).into())
    })?;
    exit.func_wrap("exit-with-code", |_, (code,): (u8,)| -> Result<()> {
        Err(Exited(code).into())
    })?;

    linker.instance("wasi:cli/types@0.3.0")?;
    linker
        .instance("wasi:cli/stdin@0.3.0")?
        .func_wrap("read-via-stream", |mut store, ()| {
            let stream = StreamReader::new(&mut store, std::iter::empty::<u8>())?;
            let done = FutureReader::new(store, async {
                wasmtime::error::Ok(Ok::<(), ErrorCode>(()))
            })?;
            Ok(((stream, done),))
        })?;
    for name in ["wasi:cli/stdout@0.3.0", "wasi:cli/stderr@0.3.0"] {
        linker.instance(name)?.func_wrap(
            "write-via-stream",
            |mut store, (data,): (StreamReader<u8>,)| {
                let (send, received) = oneshot::channel();
                let log = store.data().log();
                data.pipe(&mut store, Writer { log, _done: send })?;
                let done = FutureReader::new(store, async move {
                    let _ = received.await;
                    wasmtime::error::Ok(Ok::<(), ErrorCode>(()))
                })?;
                Ok((done,))
            },
        )?;
    }

    linker.instance("wasi:cli/terminal-input@0.3.0")?.resource(
        "terminal-input",
        ResourceType::host::<TerminalInput>(),
        |_, _| Ok(()),
    )?;
    linker
        .instance("wasi:cli/terminal-output@0.3.0")?
        .resource(
            "terminal-output",
            ResourceType::host::<TerminalOutput>(),
            |_, _| Ok(()),
        )?;
    linker
        .instance("wasi:cli/terminal-stdin@0.3.0")?
        .func_wrap("get-terminal-stdin", |_, ()| {
            Ok((None::<Resource<TerminalInput>>,))
        })?;
    for name in ["terminal-stdout", "terminal-stderr"] {
        linker
            .instance(&format!("wasi:cli/{name}@0.3.0"))?
            .func_wrap(&format!("get-{name}"), |_, ()| {
                Ok((None::<Resource<TerminalOutput>>,))
            })?;
    }

    linker.instance("wasi:clocks/types@0.3.0")?;
    let mut clock = linker.instance("wasi:clocks/monotonic-clock@0.3.0")?;
    let origin = Instant::now();
    clock.func_wrap("now", move |_, ()| {
        Ok((origin.elapsed().as_nanos() as u64,))
    })?;
    clock.func_wrap("get-resolution", |_, ()| Ok((1_u64,)))?;
    clock.func_wrap_concurrent("wait-for", |cx, (delay,)| {
        Box::pin(async move {
            if delay != 0 {
                let timers = cx.with(|mut ctx| ctx.data_mut().timers.clone());
                timers
                    .wait(Instant::now().checked_add(Duration::from_nanos(delay)))
                    .await;
            }
            Ok(())
        })
    })?;
    clock.func_wrap_concurrent("wait-until", move |cx, (mark,)| {
        Box::pin(async move {
            let deadline = origin.checked_add(Duration::from_nanos(mark));
            if deadline.is_none_or(|time| time > Instant::now()) {
                let timers = cx.with(|mut ctx| ctx.data_mut().timers.clone());
                timers.wait(deadline).await;
            }
            Ok(())
        })
    })?;
    let mut system = linker.instance("wasi:clocks/system-clock@0.3.0")?;
    system.func_wrap("now", |_, ()| Ok((system_time(SystemTime::now()),)))?;
    system.func_wrap("get-resolution", |_, ()| Ok((1_u64,)))?;

    for (interface, prefix) in [("random", ""), ("insecure", "insecure-")] {
        let mut random = linker.instance(&format!("wasi:random/{interface}@0.3.0"))?;
        random.func_wrap(&format!("get-{prefix}random-bytes"), |_, (max,)| {
            Ok((random_bytes(max)?,))
        })?;
        random.func_wrap(&format!("get-{prefix}random-u64"), |_, ()| {
            Ok((getrandom::u64()?,))
        })?;
    }
    linker
        .instance("wasi:random/insecure-seed@0.3.0")?
        .func_wrap("get-insecure-seed", |_, ()| {
            Ok(((getrandom::u64()?, getrandom::u64()?),))
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Exited, random_bytes, system_time};
    use std::time::{Duration, SystemTime};

    #[test]
    fn random_bytes_change_between_calls() {
        let first = random_bytes(32).unwrap();
        let second = random_bytes(32).unwrap();
        assert_ne!(first, [0; 32]);
        assert_ne!(second, [0; 32]);
        assert_ne!(first, second);
    }

    #[test]
    fn the_exit_message_includes_the_code() {
        assert_eq!(Exited(3).to_string(), "module exited with code 3");
    }

    #[test]
    fn nanoseconds_always_count_forward() {
        let epoch = SystemTime::UNIX_EPOCH;
        // Windows represents SystemTime in 100 ns steps.
        for (time, seconds, nanoseconds) in [
            (epoch - Duration::from_secs(1), -1, 0),
            (epoch - Duration::from_nanos(100), -1, 999_999_900),
            (epoch, 0, 0),
            (epoch + Duration::from_nanos(100), 0, 100),
        ] {
            let now = system_time(time);
            assert_eq!((now.seconds, now.nanoseconds), (seconds, nanoseconds));
        }
    }
}
