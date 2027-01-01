//! Size rule for the messages between modules, shared by the core and SDK.

/// Maximum size of a request or answer, in bytes.
/// Add up the request arguments except for the leading caller handle.
/// Count an answer as one value, including everything inside it.
pub const MESSAGE_BYTES: usize = 32 << 20;

/// Charge this many bytes for every value, plus the UTF-8 bytes of a string.
/// A list, record, option, result or variant counts once for itself and
/// once for each value inside it. An absent payload adds nothing.
/// A byte stream and its final result together count as three values.
pub const VALUE_BYTES: usize = 64;

/// Maximum length in bytes of a record field name or case name.
/// A field that holds an enum or variant can carry both names at once.
pub const LABEL_BYTES: usize = 40;

#[cfg(test)]
mod tests {
    use super::{LABEL_BYTES, MESSAGE_BYTES, VALUE_BYTES};

    #[test]
    fn every_module_counts_with_the_same_sizes() {
        assert_eq!(MESSAGE_BYTES, 32 * 1024 * 1024);
        assert_eq!(VALUE_BYTES, 64);
        assert_eq!(LABEL_BYTES, 40);
    }
}
