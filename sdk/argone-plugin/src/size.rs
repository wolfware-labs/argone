//! Count the bytes in a contract request or answer.

use crate::{ByteStream, Refusal};
use argone_message_size::{MESSAGE_BYTES, VALUE_BYTES};

const VALUE: u64 = VALUE_BYTES as u64;

/// The number of bytes a value counts toward a contract's message limit.
pub trait Size {
    /// Count this value and everything it contains.
    fn size(&self) -> u64;
}

macro_rules! fixed_size {
    ($bytes:expr; $($ty:ty),+) => {
        $(impl Size for $ty {
            fn size(&self) -> u64 {
                $bytes
            }
        })+
    };
}

fixed_size!(VALUE; bool, u32, u64, i32, i64, f64, Refusal);
fixed_size!(0; ());
fixed_size!(3 * VALUE; ByteStream);

impl Size for String {
    fn size(&self) -> u64 {
        VALUE.saturating_add(self.len() as u64)
    }
}

impl<T: Size> Size for Vec<T> {
    fn size(&self) -> u64 {
        self.iter()
            .fold(VALUE, |sum, item| sum.saturating_add(item.size()))
    }
}

impl<T: Size> Size for Option<T> {
    fn size(&self) -> u64 {
        VALUE.saturating_add(self.as_ref().map_or(0, Size::size))
    }
}

impl<T: Size, E: Size> Size for Result<T, E> {
    fn size(&self) -> u64 {
        VALUE.saturating_add(match self {
            Ok(value) => value.size(),
            Err(error) => error.size(),
        })
    }
}

/// Check all arguments except the caller, or a single answer, before sending.
pub fn check_size(values: &[&dyn Size]) -> Result<(), Refusal> {
    let mut total = 0_u64;
    for value in values {
        total = total.saturating_add(value.size());
        if total > MESSAGE_BYTES as u64 {
            return Err(Refusal::TooLarge);
        }
    }
    Ok(())
}

/// Implement [`Size`] for a generated record, variant or enum.
/// List every field or case so a change to the type fails to compile here.
/// Use `size!(record Note { id, title })` or `size!(variant Event { Closed, Renamed(name) })`.
#[macro_export]
macro_rules! size {
    (record $ty:ident { $($field:ident),* $(,)? }) => {
        impl $crate::Size for $ty {
            fn size(&self) -> u64 {
                let Self { $($field),* } = self;
                ($crate::bindings::VALUE_BYTES as u64)
                    $(.saturating_add($crate::Size::size($field)))*
            }
        }
    };
    (variant $ty:ident { $($case:ident $(($payload:ident))?),+ $(,)? }) => {
        impl $crate::Size for $ty {
            fn size(&self) -> u64 {
                match self {
                    $(Self::$case $(($payload))? => ($crate::bindings::VALUE_BYTES as u64)
                        $(.saturating_add($crate::Size::size($payload)))?,)+
                }
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use crate::{Refusal, Size, check_size};

    struct Note {
        id: u64,
        title: String,
        tags: Vec<String>,
    }
    crate::size!(record Note { id, title, tags });

    enum Event {
        Closed,
        Renamed(String),
    }
    crate::size!(variant Event { Closed, Renamed(name) });

    #[test]
    fn plain_values_count_once_and_text_adds_its_utf8_bytes() {
        for value in [
            &true as &dyn Size,
            &0_u32,
            &0_u64,
            &0_i32,
            &0_i64,
            &0_f64,
            &Refusal::Busy,
        ] {
            assert_eq!(value.size(), 64);
        }
        assert_eq!(String::new().size(), 64);
        assert_eq!(String::from("café").size(), 69);
        assert_eq!(().size(), 0);
    }

    #[test]
    fn containers_count_themselves_and_every_value_inside() {
        let note = Note {
            id: 1,
            title: "One".into(),
            tags: vec!["a".into(), "bc".into()],
        };
        assert_eq!(note.size(), 390);
        assert_eq!(Event::Closed.size(), 64);
        assert_eq!(Event::Renamed("two".into()).size(), 131);
        assert_eq!(Some(1_u32).size(), 128);
        assert_eq!(None::<u32>.size(), 64);
        assert_eq!(Ok::<_, Refusal>(()).size(), 64);
        assert_eq!(Ok::<_, Refusal>(true).size(), 128);
        assert_eq!(Err::<(), _>(Refusal::Busy).size(), 128);
        assert_eq!(Vec::<bool>::new().size(), 64);
        assert_eq!(vec![vec![true, false], vec![]].size(), 320);
    }

    #[test]
    fn all_arguments_share_one_limit() {
        let mut numbers = vec![0_u32; 524_287];
        assert_eq!(check_size(&[]), Ok(()));
        assert_eq!(check_size(&[&numbers]), Ok(()));
        assert_eq!(check_size(&[&true]), Ok(()));
        assert_eq!(check_size(&[&numbers, &true]), Err(Refusal::TooLarge));
        numbers.push(1);
        assert_eq!(check_size(&[&numbers]), Err(Refusal::TooLarge));
    }

    #[test]
    fn a_large_count_cannot_wrap_back_under_the_limit() {
        struct Huge;
        impl Size for Huge {
            fn size(&self) -> u64 {
                u64::MAX
            }
        }

        assert_eq!(vec![Huge].size(), u64::MAX);
        assert_eq!(Some(Huge).size(), u64::MAX);
        assert_eq!(Ok::<_, ()>(Huge).size(), u64::MAX);
        assert_eq!(check_size(&[&true, &Huge]), Err(Refusal::TooLarge));
    }
}
