use artic::layout::text::Paragraph;
use std::collections::HashMap;

/// The sample file, its caret and the last view drawn by the editor.
#[derive(Debug)]
pub struct Document {
    pub(crate) lines: Vec<String>,
    pub(crate) line: usize,
    pub(crate) byte: usize,
    pub(crate) first: usize,
    pub(crate) revision: u64,
    pub(crate) drawn: u64,
    pub(crate) cache: HashMap<String, Paragraph>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            lines: sample(),
            line: 0,
            byte: 0,
            first: 0,
            revision: 0,
            drawn: 0,
            cache: HashMap::new(),
        }
    }
}

impl Document {
    /// Start the typing workload halfway through the ASCII text on line 20.
    pub fn for_benchmark() -> Self {
        let mut doc = Self {
            line: 20,
            ..Self::default()
        };
        doc.byte = doc.lines[doc.line].len() / 2;
        doc
    }

    /// Lines without their separators.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// Index of the first visible line.
    pub fn first(&self) -> usize {
        self.first
    }

    /// Number of edits and scrolls that changed the document or view.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Revision recorded into the last scene.
    pub fn drawn(&self) -> u64 {
        self.drawn
    }

    /// Number of distinct lines kept from the last layout.
    pub fn cached(&self) -> usize {
        self.cache.len()
    }

    /// Did the first visible line shape into any glyphs?
    pub fn has_glyphs(&self) -> bool {
        self.cache
            .get(&self.lines[self.first])
            .is_some_and(Paragraph::has_glyphs)
    }

    pub(crate) fn insert(&mut self, text: &str) -> bool {
        if text.is_empty() {
            return false;
        }
        if text.contains(['\r', '\n']) {
            let suffix = self.lines[self.line].split_off(self.byte);
            let normalized = text.replace("\r\n", "\n");
            let mut parts = normalized.split(['\r', '\n']);
            self.lines[self.line].push_str(parts.next().unwrap_or_default());
            for part in parts {
                self.line += 1;
                self.lines.insert(self.line, part.to_owned());
            }
            self.byte = self.lines[self.line].len();
            self.lines[self.line].push_str(&suffix);
        } else {
            self.lines[self.line].insert_str(self.byte, text);
            self.byte += text.len();
        }
        self.revision += 1;
        true
    }

    pub(crate) fn enter(&mut self) -> bool {
        self.insert("\n")
    }

    pub(crate) fn backspace(&mut self) -> bool {
        if self.byte > 0 {
            let line = &mut self.lines[self.line];
            self.byte = line.floor_char_boundary(self.byte - 1);
            line.remove(self.byte);
        } else if self.line > 0 {
            let suffix = self.lines.remove(self.line);
            self.line -= 1;
            self.byte = self.lines[self.line].len();
            self.lines[self.line].push_str(&suffix);
            self.first = self.first.min(self.lines.len() - 1);
        } else {
            return false;
        }
        self.revision += 1;
        true
    }

    pub(crate) fn scroll(&mut self, delta: i32) -> bool {
        let first = self
            .first
            .saturating_add_signed(delta as isize)
            .min(self.lines.len() - 1);
        if self.first == first {
            return false;
        }
        self.first = first;
        self.revision += 1;
        true
    }
}

fn sample() -> Vec<String> {
    (0..10_000)
        .map(|index| {
            let n = format!("{index:05}");
            match index % 10 {
                0 => format!("// step {n}: read the next record and keep its offset"),
                1 => format!("fn step_{n}(input: &str) -> usize {{"),
                2 => format!("    let mut total_{n} = 0;"),
                3 => format!("    for (index_{n}, part) in input.split(' ').enumerate() {{"),
                4 => format!("        if part.len() > index_{n} && part != \"skip\" {{"),
                5 => format!("            total_{n} += part.len() * index_{n};"),
                6 => format!("        }} // {n}"),
                7 => format!("    }} // {n}"),
                8 => format!("    total_{n}.min(LIMIT)"),
                _ => format!("}} // {n}"),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn sample_lines_are_distinct() {
        let lines = sample();
        assert_eq!(lines.len(), 10_000);
        assert_eq!(lines.iter().collect::<HashSet<_>>().len(), 10_000);
        assert!(lines.iter().all(|line| line.is_ascii()));
        assert_eq!(
            lines.iter().map(|line| line.len() + 1).sum::<usize>(),
            366_000
        );
        assert_eq!(
            lines[0],
            "// step 00000: read the next record and keep its offset"
        );
        assert_eq!(lines[9999], "} // 09999");
    }

    #[test]
    fn embedded_line_breaks_keep_the_suffix_and_count_as_one_edit() {
        let mut doc = Document::default();
        assert!(!doc.insert(""));
        assert!(doc.insert("ab\r\né\n"));
        assert_eq!(doc.revision(), 1);
        assert_eq!(
            &doc.lines()[..3],
            &[
                "ab",
                "é",
                "// step 00000: read the next record and keep its offset"
            ]
        );
        assert!(doc.backspace());
        assert_eq!(
            doc.lines()[1],
            "é// step 00000: read the next record and keep its offset"
        );
    }
}
