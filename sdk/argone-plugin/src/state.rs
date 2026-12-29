//! State that a module instance keeps between calls.

use std::sync::Mutex;

/// A value shared by calls to the same module instance.
pub struct State<T> {
    value: Mutex<Option<T>>,
    create: fn() -> T,
}

impl<T> State<T> {
    /// Declare a state whose first use calls `create`.
    pub const fn new(create: fn() -> T) -> Self {
        Self {
            value: Mutex::new(None),
            create,
        }
    }

    /// Borrow the value until the closure returns. Take what you need
    /// from it before awaiting another call.
    ///
    /// # Panics
    ///
    /// Panics if this state is already in use, including during creation.
    #[track_caller]
    pub fn with<R>(&self, use_value: impl FnOnce(&mut T) -> R) -> R {
        let Ok(mut value) = self.value.try_lock() else {
            panic!("this module state is already in use");
        };
        use_value(value.get_or_insert_with(self.create))
    }
}

#[cfg(test)]
mod tests {
    use crate::State;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn the_first_call_creates_the_value_and_the_next_sees_the_change() {
        static STARTS: AtomicUsize = AtomicUsize::new(0);
        static COUNT: State<u32> = State::new(|| {
            STARTS.fetch_add(1, Ordering::Relaxed);
            41
        });
        assert_eq!(STARTS.load(Ordering::Relaxed), 0);
        COUNT.with(|value| *value += 1);
        assert_eq!(COUNT.with(|value| *value), 42);
        assert_eq!(STARTS.load(Ordering::Relaxed), 1);
    }

    #[test]
    #[should_panic(expected = "this module state is already in use")]
    fn the_same_state_cannot_be_entered_twice() {
        let state = State::new(|| ());
        state.with(|_| state.with(|_| ()));
    }

    #[test]
    #[should_panic(expected = "this module state is already in use")]
    fn the_initializer_cannot_enter_its_own_state() {
        static VALUE: State<()> = State::new(|| VALUE.with(|_| ()));
        VALUE.with(|_| ());
    }

    #[test]
    fn different_states_can_nest() {
        let left = State::new(|| 20);
        let right = State::new(|| 22);
        assert_eq!(left.with(|a| right.with(|b| *a + *b)), 42);
    }
}
