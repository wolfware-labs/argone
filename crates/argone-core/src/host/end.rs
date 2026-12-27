//! Record why a module ended and contain failures during cleanup.

use super::wasi::Exited;
use futures_util::task::AtomicWaker;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};
use std::task::Waker;
use wasmtime::{Error, Result};

/// The outcome reported once a module ends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ended {
    /// The module was stopped explicitly or its handle was dropped.
    Stopped,
    /// The module called WASI exit with this status code.
    Exited(u8),
    /// Continuous computation reached the tick limit.
    Overran,
    /// Loading, execution or a host function failed. The text describes the error.
    Failed(String),
}

impl Ended {
    pub(super) fn failed(error: &Error) -> Self {
        Self::Failed(plain(error))
    }
}

/// Only the module's end can confirm that a failure has been recorded.
#[derive(Debug)]
pub(super) struct Recorded(());

impl fmt::Display for Recorded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("The host recorded a failure.")
    }
}

impl std::error::Error for Recorded {}

#[derive(Default)]
pub(super) struct End {
    cause: OnceLock<Ended>,
    thread: AtomicWaker,
}

impl End {
    pub fn register(&self, waker: &Waker) {
        self.thread.register(waker);
    }

    pub fn record(&self, cause: Ended) {
        let _ = self.cause.set(cause);
        self.thread.wake();
    }

    pub fn is_set(&self) -> bool {
        self.cause.get().is_some()
    }

    pub fn report(&self) -> Ended {
        self.cause.get().cloned().unwrap_or(Ended::Stopped)
    }

    fn fail(&self, error: &Error) {
        if let Some(Exited(code)) = error.downcast_ref::<Exited>() {
            self.record(Ended::Exited(*code));
        } else {
            self.record(Ended::failed(error));
        }
    }

    pub fn attempt<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T, Recorded> {
        let result = catch(|| match f() {
            Ok(value) => Ok(value),
            Err(error) => {
                self.fail(&error);
                Err(Recorded(()))
            }
        });
        result.unwrap_or_else(|panic| {
            self.fail(&panic);
            Err(Recorded(()))
        })
    }

    pub fn discard(&self, value: impl Sized) {
        let _ = self.attempt(|| {
            drop(value);
            Ok(())
        });
    }
}

/// Drop a call or its future without interrupting cleanup of the other requests.
pub(super) struct Guarded<T> {
    end: Arc<End>,
    value: Option<T>,
}

impl<T> Guarded<T> {
    pub fn new(end: Arc<End>, value: Option<T>) -> Self {
        Self { end, value }
    }

    pub fn value(&mut self) -> &mut Option<T> {
        &mut self.value
    }
}

impl<T> Drop for Guarded<T> {
    fn drop(&mut self) {
        self.end.discard(self.value.take());
    }
}

fn catch<T>(f: impl FnOnce() -> T) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|payload| {
        if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
            // The second payload's destructor could panic too.
            std::mem::forget(second);
        }
        Error::msg("A host function panicked.")
    })
}

fn plain(error: &wasmtime::Error) -> String {
    let message = if error.chain().nth(1).is_some() {
        format!("{}: {error:#}", error.root_cause())
    } else {
        error.to_string()
    };
    let mut text = String::new();
    for c in message.chars() {
        let c = if c.is_control()
            || matches!(
                c,
                '\u{2028}' | '\u{2029}' | '\u{061c}' | '\u{200e}' | '\u{200f}'
                    | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            ) {
            ' '
        } else {
            c
        };
        if text.len() + c.len_utf8() > 1024 {
            break;
        }
        text.push(c);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_cause_stays() {
        #[derive(Clone, Copy, Debug)]
        enum Cause {
            Stop,
            Exit(u8),
            Limit,
            Error,
            Panic,
        }

        fn finish(end: &End, cause: Cause) {
            match cause {
                Cause::Stop => end.record(Ended::Stopped),
                Cause::Exit(code) => {
                    let _ = end.attempt::<()>(|| Err(Exited(code).into()));
                }
                Cause::Limit => end.record(Ended::Overran),
                Cause::Error => {
                    let _ = end.attempt::<()>(|| wasmtime::bail!("call failed"));
                }
                Cause::Panic => {
                    let _ = end.attempt::<()>(|| panic!("test failure"));
                }
            }
        }

        let causes = [
            Cause::Stop,
            Cause::Exit(0),
            Cause::Exit(3),
            Cause::Limit,
            Cause::Error,
            Cause::Panic,
        ];
        for first in causes {
            let expected = match first {
                Cause::Stop => Ended::Stopped,
                Cause::Exit(code) => Ended::Exited(code),
                Cause::Limit => Ended::Overran,
                Cause::Error => Ended::Failed("call failed".into()),
                Cause::Panic => Ended::Failed("A host function panicked.".into()),
            };
            for second in causes {
                let end = End::default();
                finish(&end, first);
                finish(&end, second);
                assert_eq!(end.report(), expected, "{first:?} then {second:?}");
            }
        }
    }

    #[test]
    fn a_panic_while_dropping_a_panic_payload_is_reported() {
        use std::panic::panic_any;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Payload {
            drops: Arc<AtomicUsize>,
            nested: bool,
        }

        impl Drop for Payload {
            fn drop(&mut self) {
                self.drops.fetch_add(1, Ordering::Relaxed);
                if self.nested {
                    panic_any(Payload {
                        drops: self.drops.clone(),
                        nested: false,
                    });
                }
                panic!("payload cleanup failed");
            }
        }

        for nested in [false, true] {
            let end = End::default();
            let drops = Arc::new(AtomicUsize::new(0));
            let payload = Payload {
                drops: drops.clone(),
                nested,
            };
            let result = end.attempt::<()>(|| panic_any(payload));
            assert!(result.is_err(), "nested = {nested}");
            assert_eq!(drops.load(Ordering::Relaxed), 1, "nested = {nested}");
            assert_eq!(
                end.report(),
                Ended::Failed("A host function panicked.".into()),
                "nested = {nested}"
            );
        }
    }

    #[test]
    fn recorded_displays_the_host_failure_message() {
        assert_eq!(Recorded(()).to_string(), "The host recorded a failure.");
    }

    #[test]
    fn a_failed_launch_reports_plain_text() {
        let error = std::io::Error::other("a\nb");
        assert_eq!(Ended::failed(&error.into()), Ended::Failed("a b".into()));
    }

    #[test]
    fn error_text_keeps_whole_characters_up_to_the_byte_limit() {
        let prefix = "x".repeat(1022);
        let exact = format!("{prefix}é");
        assert_eq!(plain(&wasmtime::Error::msg(format!("{exact}!"))), exact);
        let short = "x".repeat(1023);
        assert_eq!(plain(&wasmtime::Error::msg(format!("{short}é"))), short);
    }
}
