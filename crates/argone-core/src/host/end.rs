//! Record why a module ended and contain failures during cleanup.

use futures_util::task::AtomicWaker;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};
use std::task::Waker;
use wasmtime::{Error, Result};

/// The outcome reported once a module ends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Ended {
    /// The module was stopped explicitly or its handle was dropped.
    Stopped,
    /// Continuous computation reached the tick limit.
    Overran,
    /// Loading, execution or a host function failed. The text describes the error.
    Failed(String),
}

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
        self.record(Ended::Failed(plain(error)));
    }

    pub fn attempt<T>(&self, f: impl FnOnce() -> Result<T>) -> Option<T> {
        let result = catch(|| match f() {
            Ok(value) => Some(value),
            Err(error) => {
                self.fail(&error);
                None
            }
        });
        result.unwrap_or_else(|panic| {
            self.fail(&panic);
            None
        })
    }

    pub fn discard(&self, value: impl Sized) {
        self.attempt(|| {
            drop(value);
            Ok(())
        });
    }

    pub fn contain<T>(self: &Arc<Self>, value: T) -> Contained<T> {
        Contained {
            end: self.clone(),
            value: Some(value),
        }
    }
}

fn catch<T>(f: impl FnOnce() -> T) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| Error::msg("A host function panicked."))
}

/// Keep one request's cleanup from interrupting the others.
pub(super) struct Contained<T> {
    end: Arc<End>,
    value: Option<T>,
}

impl<T> Contained<T> {
    pub fn take(mut self) -> T {
        self.value.take().unwrap()
    }

    pub fn get_mut(&mut self) -> &mut T {
        self.value.as_mut().unwrap()
    }
}

impl<T> Drop for Contained<T> {
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            self.end.discard(value);
        }
    }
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
            Limit,
            Error,
            Panic,
        }

        fn finish(end: &End, cause: Cause) {
            match cause {
                Cause::Stop => end.record(Ended::Stopped),
                Cause::Limit => end.record(Ended::Overran),
                Cause::Error => {
                    end.attempt::<()>(|| wasmtime::bail!("call failed"));
                }
                Cause::Panic => {
                    end.attempt::<()>(|| panic!("test failure"));
                }
            }
        }

        let causes = [Cause::Stop, Cause::Limit, Cause::Error, Cause::Panic];
        for first in causes {
            let expected = match first {
                Cause::Stop => Ended::Stopped,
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
    fn error_text_keeps_whole_characters_up_to_the_byte_limit() {
        let prefix = "x".repeat(1022);
        let exact = format!("{prefix}é");
        assert_eq!(plain(&wasmtime::Error::msg(format!("{exact}!"))), exact);
        let short = "x".repeat(1023);
        assert_eq!(plain(&wasmtime::Error::msg(format!("{short}é"))), short);
    }
}
