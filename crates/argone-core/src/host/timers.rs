//! Drive one module's future and wake its waits on the module thread.

use std::collections::BTreeMap;
use std::pin::{Pin, pin};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Timers {
    entries: Mutex<BTreeMap<(Instant, u64), Waker>>,
    next: AtomicU64,
}

impl Timers {
    #[cfg(test)]
    pub fn sleeping(&self) -> bool {
        !self.entries.lock().unwrap().is_empty()
    }

    pub fn block_on<F: Future>(&self, future: F) -> F::Output {
        let _guard = futures_executor::enter().expect("nested executor on the module thread");
        let thread = Arc::new(ModuleThread {
            handle: thread::current(),
            woken: AtomicBool::new(true),
        });
        let waker = Waker::from(thread.clone());
        let mut cx = Context::from_waker(&waker);
        let mut future = pin!(future);
        loop {
            if thread.woken.swap(false, Ordering::Acquire)
                && let Poll::Ready(result) = future.as_mut().poll(&mut cx)
            {
                return result;
            }

            let mut entries = self.entries.lock().unwrap();
            let next = entries.first_key_value().map(|(&(time, _), _)| time);
            if next.is_some_and(|time| time <= Instant::now()) {
                let (_, wake) = entries.pop_first().unwrap();
                drop(entries);
                wake.wake();
                continue;
            }
            drop(entries);

            // A poll can park and consume the thread's wake token itself.
            if !thread.woken.load(Ordering::Acquire) {
                match next {
                    Some(time) => {
                        thread::park_timeout(time.saturating_duration_since(Instant::now()))
                    }
                    None => thread::park(),
                }
            }
        }
    }

    pub fn wait(&self, deadline: Option<Instant>) -> impl Future<Output = ()> {
        Wait {
            timers: self,
            key: deadline.map(|time| (time, self.next.fetch_add(1, Ordering::Relaxed))),
            registered: false,
        }
    }
}

struct ModuleThread {
    handle: thread::Thread,
    woken: AtomicBool,
}

impl Wake for ModuleThread {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        if !self.woken.swap(true, Ordering::Release) {
            self.handle.unpark();
        }
    }
}

struct Wait<'a> {
    timers: &'a Timers,
    key: Option<(Instant, u64)>,
    registered: bool,
}

impl Future for Wait<'_> {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let Some(key) = self.key else {
            return Poll::Pending;
        };
        if self.registered {
            let mut entries = self.timers.entries.lock().unwrap();
            let Some(waker) = entries.get_mut(&key) else {
                return Poll::Ready(());
            };
            waker.clone_from(cx.waker());
        } else {
            self.timers
                .entries
                .lock()
                .unwrap()
                .insert(key, cx.waker().clone());
            self.registered = true;
        }
        Poll::Pending
    }
}

impl Drop for Wait<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key {
            self.timers.entries.lock().unwrap().remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::tests::support::{WAIT, within};
    use futures_util::stream::{FuturesUnordered, StreamExt};
    use std::future::poll_fn;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn the_earlier_deadline_wakes_first() {
        within(|| {
            let timers = Timers::default();
            timers.block_on(async {
                let now = Instant::now();
                let mut later = pin!(timers.wait(now.checked_add(WAIT)));
                let mut earlier = pin!(timers.wait(now.checked_add(Duration::from_millis(10))));
                poll_fn(|cx| {
                    assert!(later.as_mut().poll(cx).is_pending());
                    earlier.as_mut().poll(cx)
                })
                .await;
                assert!(now.elapsed() >= Duration::from_millis(10));
            });
        });
    }

    #[test]
    fn both_waits_on_one_deadline_wake() {
        within(|| {
            let timers = Timers::default();
            timers.block_on(async {
                let deadline = Instant::now().checked_add(Duration::from_millis(10));
                let mut waits = FuturesUnordered::new();
                waits.push(timers.wait(deadline));
                waits.push(timers.wait(deadline));
                assert_eq!(waits.next().await, Some(()));
                assert_eq!(waits.next().await, Some(()));
            });
        });
    }

    #[test]
    fn dropping_a_wait_removes_it() {
        let timers = Timers::default();
        let mut wait = Box::pin(timers.wait(Instant::now().checked_add(WAIT)));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        assert_eq!(timers.entries.lock().unwrap().len(), 1);
        drop(wait);
        assert!(timers.entries.lock().unwrap().is_empty());
    }

    #[test]
    fn an_unrepresentable_deadline_never_fires() {
        let timers = Timers::default();
        let mut wait = pin!(timers.wait(None));
        assert!(
            wait.as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert!(timers.entries.lock().unwrap().is_empty());
    }

    #[test]
    fn another_thread_can_wake_a_waiter() {
        let (send, ready) = mpsc::channel::<Waker>();
        thread::spawn(move || ready.recv_timeout(WAIT).unwrap().wake());
        within(move || {
            let mut send = Some(send);
            Timers::default().block_on(poll_fn(|cx| {
                if let Some(send) = send.take() {
                    send.send(cx.waker().clone()).unwrap();
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }));
        });
    }

    #[test]
    fn parking_during_a_poll_does_not_lose_a_wake() {
        within(|| {
            let mut first = true;
            Timers::default().block_on(poll_fn(|cx| {
                if first {
                    first = false;
                    cx.waker().wake_by_ref();
                    thread::park_timeout(Duration::from_millis(10));
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            }));
        });
    }
}
