//! Track computing time and interrupt modules on a shared clock.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use wasmtime::{Config, Result, UpdateDeadline};

/// A Wasmtime engine and the ticker shared by its modules.
#[derive(Clone)]
pub struct TimedEngine(Arc<Ticker>);

/// Create an engine that ticks every 100 ms while it has work.
pub fn engine() -> Result<TimedEngine> {
    let mut ticker = Ticker::new()?;
    let clock = ticker.clock.clone();
    ticker.thread = Some(thread::Builder::new().spawn(move || clock.run())?);
    Ok(TimedEngine(Arc::new(ticker)))
}

/// For tests and benchmarks. Only the returned function advances time.
pub fn engine_with_manual_ticks() -> Result<(TimedEngine, impl Fn() + Send + Sync + 'static)> {
    let ticker = Ticker::new()?;
    let clock = ticker.clock.clone();
    Ok((TimedEngine(Arc::new(ticker)), move || clock.tick()))
}

struct Ticker {
    clock: Arc<Clock>,
    thread: Option<JoinHandle<()>>,
}

impl Ticker {
    fn new() -> Result<Self> {
        let mut config = Config::new();
        config
            .wasm_component_model(true)
            .wasm_component_model_async(true)
            .concurrency_support(true)
            .epoch_interruption(true);
        Ok(Self {
            clock: Arc::new(Clock {
                engine: wasmtime::Engine::new(&config)?,
                tick: AtomicU64::new(0),
                work: Mutex::new(Some(0)),
                wake: Condvar::new(),
            }),
            thread: None,
        })
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            *self.clock.work.lock().unwrap() = None;
            self.clock.wake.notify_one();
            let _ = thread.join();
        }
    }
}

struct Clock {
    engine: wasmtime::Engine,
    tick: AtomicU64,
    work: Mutex<Option<usize>>,
    wake: Condvar,
}

impl Clock {
    fn run(&self) {
        let mut work = self.work.lock().unwrap();
        loop {
            work = self.wake.wait_while(work, |n| *n == Some(0)).unwrap();
            if work.is_none() {
                return;
            }
            work = self.wait_for_tick(work);
        }
    }

    fn wait_for_tick<'a>(
        &self,
        work: MutexGuard<'a, Option<usize>>,
    ) -> MutexGuard<'a, Option<usize>> {
        let (work, timeout) = self
            .wake
            .wait_timeout_while(work, Duration::from_millis(100), |n| {
                n.is_some_and(|n| n > 0)
            })
            .unwrap();
        if timeout.timed_out() {
            self.tick();
        }
        work
    }

    fn tick(&self) {
        self.tick.fetch_add(1, Ordering::Relaxed);
        self.engine.increment_epoch();
    }
}

pub(super) struct Work(Arc<Ticker>);

impl TimedEngine {
    /// Borrow the engine used to compile components and create stores.
    pub fn wasmtime(&self) -> &wasmtime::Engine {
        &self.0.clock.engine
    }

    pub(super) fn working(&self) -> Work {
        let clock = &self.0.clock;
        let mut work = clock.work.lock().unwrap();
        let n = work.as_mut().unwrap();
        *n += 1;
        if *n == 1 {
            clock.wake.notify_one();
        }
        Work(self.0.clone())
    }

    #[cfg(test)]
    pub(super) fn work_count(&self) -> usize {
        self.0.clock.work.lock().unwrap().unwrap()
    }

    fn now(&self) -> u64 {
        self.0.clock.tick.load(Ordering::Relaxed)
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let clock = &self.0.clock;
        let mut work = clock.work.lock().unwrap();
        let n = work.as_mut().unwrap();
        *n -= 1;
        if *n == 0 {
            clock.wake.notify_one();
        }
    }
}

pub(super) struct Watch {
    pub engine: TimedEngine,
    stopped: AtomicBool,
    stopped_at_error: OnceLock<bool>,
    counter: Mutex<Counter>,
    limit: u64,
}

#[derive(Default)]
struct Counter {
    last: u64,
    seen: u64,
}

impl Watch {
    pub fn new(engine: &TimedEngine, limit: u64) -> Self {
        Self {
            engine: engine.clone(),
            stopped: AtomicBool::new(false),
            stopped_at_error: OnceLock::new(),
            counter: Mutex::default(),
            limit,
        }
    }

    pub fn reset(&self) {
        *self.counter.lock().unwrap() = Counter {
            last: self.engine.now(),
            seen: 0,
        };
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.engine.wasmtime().increment_epoch();
    }

    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Record the stop state at the first error, before waking any caller.
    pub fn stopped_first(&self) -> bool {
        *self.stopped_at_error.get_or_init(|| self.stopped())
    }

    pub fn deadline(&self) -> UpdateDeadline {
        let mut counter = self.counter.lock().unwrap();
        let now = self.engine.now();
        if now != counter.last {
            counter.last = now;
            counter.seen += 1;
        }
        if self.stopped() || counter.seen >= self.limit {
            UpdateDeadline::Interrupt
        } else {
            UpdateDeadline::Continue(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn the_ticker_stops_with_the_last_work() {
        let engine = engine().unwrap();
        let advance = || {
            let start = Instant::now();
            let tick = engine.now();
            while engine.now() == tick {
                assert!(start.elapsed() < Duration::from_secs(60));
                thread::yield_now();
            }
        };
        let first = engine.working();
        let second = engine.working();
        advance();
        drop(first);
        advance();
        drop(second);
        assert_eq!(engine.work_count(), 0);
    }
}
