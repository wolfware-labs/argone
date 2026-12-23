//! Document text and undo history with UTF-8 byte offsets.

use std::collections::VecDeque;
use std::fmt;
use std::ops::Range;

use ropey::Rope;

/// The default undo budget per document, in bytes.
pub const DEFAULT_UNDO_LIMIT: usize = 16 * 1024 * 1024;

/// Estimated bytes the allocator adds to each heap allocation.
/// Charge each step once for its list and once for each edit's text.
const ALLOCATION: usize = 32;

/// A replacement in the document as it stood before the call to [`Buffer::edit`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    /// Half-open byte range on character boundaries. An empty range inserts text.
    pub range: Range<usize>,
    /// The replacement text. An empty string deletes the range.
    pub text: String,
}

/// The zero-based index of the first edit with an invalid or out-of-order range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidEdit(pub usize);

impl fmt::Display for InvalidEdit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid edit at index {}", self.0)
    }
}

impl std::error::Error for InvalidEdit {}

/// One document and its undo and redo steps.
#[derive(Debug)]
pub struct Buffer {
    rope: Rope,
    undo: VecDeque<Vec<Edit>>,
    redo: Vec<Vec<Edit>>,
    undo_bytes: usize,
    undo_limit: usize,
}

impl Buffer {
    /// Opens `text` with an undo limit in bytes. The estimate counts saved text,
    /// edit records, step headers and an allowance for each allocation.
    /// The newest step always stays, even at zero. Redo steps do not count.
    pub fn new(text: &str, undo_limit: usize) -> Self {
        Self {
            rope: Rope::from_str(text),
            undo: VecDeque::new(),
            redo: Vec::new(),
            undo_bytes: 0,
            undo_limit,
        }
    }

    /// Returns the length of the document in UTF-8 bytes.
    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    /// Counts lines separated by `\n`, including an empty last line.
    /// An empty document has one line.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// Returns the first byte offset of a zero-based line, or `None` past the last line.
    pub fn line_start(&self, line: usize) -> Option<usize> {
        (line < self.line_count()).then(|| self.rope.line_to_byte(line))
    }

    /// Returns the zero-based line at a byte offset, even inside a character.
    /// The end offset belongs to the last line. Later offsets return `None`.
    pub fn line_at(&self, offset: usize) -> Option<usize> {
        self.rope.try_byte_to_line(offset).ok()
    }

    /// Copies a half-open byte range. Returns `None` if the range is reversed,
    /// goes past the end or splits a character.
    pub fn text(&self, range: Range<usize>) -> Option<String> {
        self.rope.get_byte_slice(range).map(String::from)
    }

    /// Applies replacements as one undo step. Byte ranges in the original text
    /// must be in order, on character boundaries and within the document.
    /// Ranges may touch but cannot overlap. Inserts at one offset keep their order.
    ///
    /// The first invalid edit rejects the entire call without changing history.
    /// Replacing an empty range with empty text does nothing. Any other edit
    /// clears the redo steps.
    pub fn edit(&mut self, edits: &[Edit]) -> Result<(), InvalidEdit> {
        let mut previous_end = 0;
        for (index, edit) in edits.iter().enumerate() {
            if edit.range.start < previous_end
                || self.rope.get_byte_slice(edit.range.clone()).is_none()
            {
                return Err(InvalidEdit(index));
            }
            previous_end = edit.range.end;
        }

        let inverse = self.apply(edits);
        if !inverse.is_empty() {
            self.redo.clear();
            self.remember(inverse);
        }
        Ok(())
    }

    /// Undoes one step and returns the edits applied to the previous text,
    /// or `None` when no undo step remains.
    pub fn undo(&mut self) -> Option<Vec<Edit>> {
        let step = self.undo.pop_back()?;
        self.undo_bytes -= cost(&step);
        let inverse = self.apply(&step);
        self.redo.push(inverse);
        Some(step)
    }

    /// Redoes one step and returns the edits applied to the previous text,
    /// or `None` when no redo step remains.
    pub fn redo(&mut self) -> Option<Vec<Edit>> {
        let step = self.redo.pop()?;
        let inverse = self.apply(&step);
        self.remember(inverse);
        Some(step)
    }

    fn remember(&mut self, step: Vec<Edit>) {
        self.undo_bytes += cost(&step);
        self.undo.push_back(step);
        while self.undo.len() > 1 && self.undo_bytes > self.undo_limit {
            if let Some(oldest) = self.undo.pop_front() {
                self.undo_bytes -= cost(&oldest);
            }
        }
    }

    fn apply(&mut self, edits: &[Edit]) -> Vec<Edit> {
        let mut inverse = Vec::with_capacity(edits.len());
        let mut old_end = 0;
        let mut new_end = 0;
        for edit in edits {
            if edit.range.is_empty() && edit.text.is_empty() {
                continue;
            }
            let start = new_end + (edit.range.start - old_end);
            let from = self.rope.byte_to_char(start);
            let removed = self.rope.byte_slice(start..start + edit.range.len());
            let to = from + removed.len_chars();
            let text = String::from(removed);
            if from != to {
                self.rope.remove(from..to);
            }
            if !edit.text.is_empty() {
                self.rope.insert(from, &edit.text);
            }
            old_end = edit.range.end;
            new_end = start + edit.text.len();
            inverse.push(Edit {
                range: start..new_end,
                text,
            });
        }
        inverse.shrink_to_fit();
        inverse
    }
}

fn cost(step: &[Edit]) -> usize {
    size_of::<Vec<Edit>>()
        + size_of_val(step)
        + (step.len() + 1) * ALLOCATION
        + step.iter().map(|edit| edit.text.len()).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charges_for_each_allocation() {
        let step = [
            Edit {
                range: 0..0,
                text: "a".to_owned(),
            },
            Edit {
                range: 1..2,
                text: "é".to_owned(),
            },
        ];
        let first = size_of::<Vec<Edit>>() + size_of::<Edit>() + 1 + 2 * ALLOCATION;
        #[cfg(target_pointer_width = "64")]
        assert_eq!(cost(&step[..1]), 129);
        assert_eq!(cost(&step[..1]), first);
        assert_eq!(cost(&step), first + size_of::<Edit>() + 2 + ALLOCATION);
    }

    #[test]
    fn undo_restores_the_previous_byte_count() {
        let mut buffer = Buffer::new("aé", DEFAULT_UNDO_LIMIT);
        let delete = |range| {
            [Edit {
                range,
                text: String::new(),
            }]
        };
        buffer.edit(&delete(0..1)).unwrap();
        let first = buffer.undo_bytes;
        assert!(first > 0);
        buffer.edit(&delete(0..2)).unwrap();

        buffer.undo().unwrap();
        assert_eq!(buffer.undo_bytes, first);
        buffer.undo().unwrap();
        assert_eq!(buffer.undo_bytes, 0);
    }

    #[test]
    fn keeps_steps_up_to_the_limit() {
        let deletion = [Edit {
            range: 0..1,
            text: String::new(),
        }];
        let limit = 2 * cost(&[Edit {
            range: 0..0,
            text: "a".to_owned(),
        }]);
        for (bytes, steps, expected) in [(limit, 2, "ab"), (limit - 1, 1, "b")] {
            let mut buffer = Buffer::new("ab", bytes);
            buffer.edit(&deletion).unwrap();
            buffer.edit(&deletion).unwrap();
            for _ in 0..steps {
                buffer.undo().unwrap();
            }
            assert_eq!(buffer.undo(), None);
            assert_eq!(
                buffer.text(0..buffer.len_bytes()).as_deref(),
                Some(expected)
            );
        }
    }
}
