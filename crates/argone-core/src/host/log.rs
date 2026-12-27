//! Keep the newest bytes written by a module across its runs.

use argone_policy::text::is_drawable;
use std::collections::VecDeque;
use std::sync::Mutex;

/// A reading of standard output and standard error in arrival order.
#[derive(Debug, Eq, PartialEq)]
pub struct Output {
    /// Text with invalid UTF-8 replaced and undrawable characters changed to spaces.
    pub text: String,
    /// Number of older bytes discarded, up to u64::MAX.
    pub dropped: u64,
}

pub(super) struct Log {
    limit: usize,
    buffer: Mutex<Buffer>,
}

#[derive(Default)]
struct Buffer {
    bytes: VecDeque<u8>,
    dropped: u64,
}

impl Log {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            buffer: Mutex::default(),
        }
    }

    pub fn write(&self, data: &[u8]) {
        let mut buffer = self.buffer.lock().unwrap();
        let available = self.limit - buffer.bytes.len();
        let overflow = data.len().saturating_sub(available);
        buffer.dropped = buffer.dropped.saturating_add(overflow as u64);
        let old = overflow.min(buffer.bytes.len());
        buffer.bytes.drain(..old);
        let incoming = &data[overflow - old..];
        let bytes = &mut buffer.bytes;
        if incoming.len() > bytes.capacity() - bytes.len() {
            // A deque's usual growth can double its capacity past the log limit.
            let growth = incoming.len().max(bytes.capacity());
            bytes.reserve_exact(growth.min(self.limit - bytes.len()));
        }
        bytes.extend(incoming);
    }

    pub fn read(&self) -> Output {
        let (bytes, dropped) = {
            let buffer = self.buffer.lock().unwrap();
            let (front, back) = buffer.bytes.as_slices();
            ([front, back].concat(), buffer.dropped)
        };
        let text = String::from_utf8_lossy(&bytes)
            .chars()
            .map(|c| if c == '\n' || is_drawable(c) { c } else { ' ' })
            .collect();
        Output { text, dropped }
    }
}

#[cfg(test)]
mod tests {
    use super::{Log, Output};

    fn check(log: &Log, text: &str, dropped: u64) {
        assert_eq!(
            log.read(),
            Output {
                text: text.into(),
                dropped
            }
        );
    }

    #[test]
    fn only_the_oldest_bytes_are_dropped() {
        let log = Log::new(5);
        log.write(b"abc");
        check(&log, "abc", 0);
        log.write(b"de");
        check(&log, "abcde", 0);
        log.write(b"f");
        check(&log, "bcdef", 1);
        log.write(b"gh");
        check(&log, "defgh", 3);
    }

    #[test]
    fn a_large_write_replaces_all_earlier_bytes() {
        let log = Log::new(4);
        log.write(b"ab");
        log.write(b"cdefghi");
        check(&log, "fghi", 5);
    }

    #[test]
    fn a_cut_character_and_invalid_utf8_get_replacements() {
        let log = Log::new(3);
        log.write("é".as_bytes());
        log.write(b"a\xff");
        check(&log, "\u{fffd}a\u{fffd}", 1);
    }

    #[test]
    fn only_line_feeds_survive_among_undrawable_characters() {
        let log = Log::new(64);
        log.write("a\u{202e}b\r\nc\0d".as_bytes());
        check(&log, "a b \nc d", 0);
    }

    #[test]
    fn a_zero_limit_counts_every_byte() {
        let log = Log::new(0);
        log.write(b"abc");
        log.write(b"");
        check(&log, "", 3);
    }

    #[test]
    fn a_second_allocation_stays_within_the_limit() {
        let log = Log::new(100);
        log.write(&[b'x'; 60]);
        log.write(&[b'y'; 30]);
        assert!(log.buffer.lock().unwrap().bytes.capacity() <= 100);
    }

    #[test]
    fn filling_the_spare_capacity_does_not_grow_the_log() {
        let log = Log::new(1000);
        log.write(&[b'x'; 10]);
        log.write(b"y");
        let (capacity, spare) = {
            let buffer = log.buffer.lock().unwrap();
            let capacity = buffer.bytes.capacity();
            (capacity, capacity - buffer.bytes.len())
        };
        assert!(spare > 0);
        log.write(&vec![b'z'; spare]);
        assert_eq!(log.buffer.lock().unwrap().bytes.capacity(), capacity);
    }
}
