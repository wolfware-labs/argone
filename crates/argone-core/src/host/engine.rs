//! Track computing time and interrupt modules on a shared clock.

use super::Ended;
use super::end::End;
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};
use wasmtime::{Config, Result, UpdateDeadline};

pub(super) const TICK_MILLIS: u64 = 100;

/// A Wasmtime engine and the ticker shared by its modules.
#[derive(Clone)]
pub struct TimedEngine(Arc<Clock>);

struct Clock {
    engine: wasmtime::Engine,
    tick: Arc<AtomicU64>,
    starts: Sender<Receiver<Infallible>>,
    work: Mutex<Weak<Sender<Infallible>>>,
}

/// Create an engine that ticks every 100 ms while it has work.
pub fn engine() -> Result<TimedEngine> {
    let (engine, starts) = with_starts()?;
    let tick = engine.ticker();
    thread::Builder::new().spawn(move || run(starts, Duration::from_millis(TICK_MILLIS), tick))?;
    Ok(engine)
}

/// For tests and benchmarks. Only the returned function advances time.
pub fn engine_with_manual_ticks() -> Result<(TimedEngine, impl Fn() + Send + Sync + 'static)> {
    let (engine, _) = with_starts()?;
    let tick = engine.ticker();
    Ok((engine, tick))
}

pub(super) fn with_starts() -> Result<(TimedEngine, Receiver<Receiver<Infallible>>)> {
    let mut config = Config::new();
    config
        .wasm_component_model(true)
        .wasm_component_model_async(true)
        .concurrency_support(true)
        .epoch_interruption(true);
    let (send, starts) = mpsc::channel();
    let clock = Clock {
        engine: wasmtime::Engine::new(&config)?,
        tick: Arc::default(),
        starts: send,
        work: Mutex::default(),
    };
    Ok((TimedEngine(Arc::new(clock)), starts))
}

fn run(starts: Receiver<Receiver<Infallible>>, every: Duration, mut tick: impl FnMut()) {
    for work in starts {
        while work.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
            tick();
        }
    }
}

/// Dropping the last piece of overlapping work closes the ticker's wait.
pub(super) struct Work {
    _until_idle: Arc<Sender<Infallible>>,
}

impl TimedEngine {
    /// Borrow the engine used to compile components and create stores.
    pub fn wasmtime(&self) -> &wasmtime::Engine {
        &self.0.engine
    }

    pub(super) fn working(&self) -> Work {
        let mut current = self.0.work.lock().unwrap();
        let sender = current.upgrade().unwrap_or_else(|| {
            let (send, work) = mpsc::channel();
            let sender = Arc::new(send);
            *current = Arc::downgrade(&sender);
            let _ = self.0.starts.send(work);
            sender
        });
        Work {
            _until_idle: sender,
        }
    }

    fn ticker(&self) -> impl Fn() + use<> {
        let tick = self.0.tick.clone();
        let engine = self.0.engine.clone();
        move || {
            tick.fetch_add(1, Ordering::Relaxed);
            engine.increment_epoch();
        }
    }

    pub(super) fn now(&self) -> u64 {
        self.0.tick.load(Ordering::Relaxed)
    }
}

pub(super) struct Watch {
    pub engine: TimedEngine,
    pub end: Arc<End>,
    counter: Mutex<Counter>,
    time: Mutex<Time>,
    limit: u64,
}

#[derive(Default)]
struct Time {
    total: Duration,
    started: Option<Instant>,
}

pub(super) struct PollTime<'a>(&'a Mutex<Time>);

impl Drop for PollTime<'_> {
    fn drop(&mut self) {
        let mut time = self.0.lock().unwrap();
        let elapsed = time.started.take().unwrap().elapsed();
        time.total += elapsed;
    }
}

#[derive(Default)]
struct Counter {
    last: u64,
    seen: u64,
}

impl Counter {
    fn observe(&mut self, now: u64) -> u64 {
        if now != self.last {
            self.last = now;
            self.seen += 1;
        }
        self.seen
    }
}

impl Watch {
    pub fn new(engine: &TimedEngine, limit: u64) -> Self {
        Self {
            engine: engine.clone(),
            end: Arc::default(),
            counter: Mutex::default(),
            time: Mutex::default(),
            limit,
        }
    }

    pub fn start_poll(&self) -> PollTime<'_> {
        self.time.lock().unwrap().started = Some(Instant::now());
        PollTime(&self.time)
    }

    pub fn elapsed(&self) -> Duration {
        let time = self.time.lock().unwrap();
        time.total + time.started.map_or(Duration::ZERO, |start| start.elapsed())
    }

    pub fn reset(&self) {
        *self.counter.lock().unwrap() = Counter {
            last: self.engine.now(),
            seen: 0,
        };
    }

    /// Wasmtime sets the next deadline from the epoch after this returns.
    /// A stop that lands in between takes effect at the next tick.
    pub fn deadline(&self) -> UpdateDeadline {
        let seen = self.counter.lock().unwrap().observe(self.engine.now());
        if seen >= self.limit {
            self.end.record(Ended::Overran);
        }
        if self.end.is_set() {
            UpdateDeadline::Interrupt
        } else {
            UpdateDeadline::Continue(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_count_rises_once_per_new_tick() {
        let mut counter = Counter::default();
        assert_eq!(counter.observe(0), 0);
        assert_eq!(counter.observe(1), 1);
        assert_eq!(counter.observe(1), 1);
        assert_eq!(counter.observe(9), 2);

        counter = Counter { last: 9, seen: 0 };
        assert_eq!(counter.observe(9), 0);
        assert_eq!(counter.observe(10), 1);
    }

    #[test]
    fn the_clock_ticks_only_while_there_is_work() {
        let (send, starts) = mpsc::channel();
        let (first, work) = mpsc::channel();
        send.send(work).unwrap();
        let (second, work) = mpsc::channel();
        send.send(work).unwrap();
        drop(send);

        let mut first = Some(first);
        let mut second = Some(second);
        let mut ticks = 0;
        run(starts, Duration::ZERO, || {
            ticks += 1;
            match ticks {
                3 => drop(first.take()),
                5 => drop(second.take()),
                1 | 2 | 4 => {}
                _ => panic!("the clock ticked after the last work ended"),
            }
        });
        assert_eq!(ticks, 5);
    }

    #[test]
    fn overlapping_work_is_one_start() {
        let (engine, starts) = with_starts().unwrap();
        let first = engine.working();
        let second = engine.working();
        let work = starts.recv_timeout(Duration::ZERO).unwrap();
        assert!(matches!(
            starts.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Timeout)
        ));
        drop(first);
        assert_eq!(
            work.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Timeout)
        );
        drop(second);
        assert_eq!(
            work.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Disconnected)
        );

        let _next = engine.working();
        let work = starts.recv_timeout(Duration::ZERO).unwrap();
        drop(engine);
        assert!(matches!(
            starts.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Disconnected)
        ));
        assert_eq!(
            work.recv_timeout(Duration::ZERO),
            Err(RecvTimeoutError::Timeout)
        );
    }
}
