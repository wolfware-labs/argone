//! Measure document access, editing and history costs.

use std::hint::black_box;
use std::io;

use argone_editor::text::{Buffer, DEFAULT_UNDO_LIMIT, Edit, InvalidEdit};

#[path = "../../../tools/bench/mod.rs"]
mod bench;
#[path = "../../../tools/bench/memory.rs"]
mod memory;

fn record_memory(name: &str) -> io::Result<()> {
    if cfg!(target_os = "linux") {
        memory::snapshot()?.write_record(io::stdout(), name)?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    const LINES: usize = 16_384;
    const KEYS: usize = 10_000;
    const DELETIONS_PER_LINE: usize = 12;
    let line = format!("{}é\u{1f980}\n", "a".repeat(57));
    let document = line.repeat(LINES);
    let open = |text: &str| Buffer::new(black_box(text), black_box(DEFAULT_UNDO_LIMIT));
    let fill_history = |buffer: &mut Buffer, width: usize| {
        let before = buffer.len_bytes();
        for row in (0..LINES).rev() {
            let start = row * width;
            let delete = [Edit {
                range: start..start + 1,
                text: String::new(),
            }];
            for _ in 0..DELETIONS_PER_LINE {
                buffer.edit(&delete).expect("one ASCII byte");
            }
        }
        assert_eq!(buffer.len_bytes(), before - LINES * DELETIONS_PER_LINE);
    };

    let mut history = open(&document);
    record_memory("text.history.empty")?;
    fill_history(&mut history, line.len());
    record_memory("text.history.full")?;
    drop(history);

    let mut buffer = open(&document);
    assert_eq!(buffer.len_bytes(), 1024 * 1024);
    assert_eq!(buffer.line_count(), LINES + 1);
    assert_eq!(
        buffer.line_start(LINES - 1),
        Some(document.len() - line.len())
    );
    assert_eq!(buffer.line_at(document.len() - 1), Some(LINES - 1));
    assert_eq!(buffer.text(0..line.len()).as_deref(), Some(line.as_str()));

    bench::measure("text.new", 100, || open(&document))?;
    bench::measure("text.size", 100_000, || {
        let buffer = black_box(&buffer);
        (buffer.len_bytes(), buffer.line_count())
    })?;
    let mut row = 0;
    bench::measure("text.line_start", 100_000, || {
        row = (row + 997) % LINES;
        buffer.line_start(black_box(row))
    })?;
    let mut offset = 0;
    bench::measure("text.line_at", 100_000, || {
        offset = (offset + 997) % document.len();
        buffer.line_at(black_box(offset))
    })?;
    bench::measure("text.read_line", 100_000, || {
        row = (row + 997) % LINES;
        let start = row * line.len();
        buffer
            .text(black_box(start..start + line.len()))
            .expect("one line")
    })?;

    let keys: Vec<_> = (0..KEYS)
        .rev()
        .map(|i| {
            let start = i * (LINES - 1) / (KEYS - 1) * line.len();
            [Edit {
                range: start..start,
                text: "x".to_owned(),
            }]
        })
        .collect();
    let mut inserts = keys.iter();
    bench::measure("text.edit.key", KEYS as u64, || {
        let next = inserts.next().expect("one insert per key");
        buffer.edit(black_box(next)).expect("line start");
    })?;
    assert_eq!(buffer.len_bytes(), document.len() + KEYS);
    bench::measure("text.undo.key", KEYS as u64, || {
        black_box(&mut buffer).undo().expect("one undo per key")
    })?;
    assert_eq!(buffer.len_bytes(), document.len());
    bench::measure("text.redo.key", KEYS as u64, || {
        black_box(&mut buffer).redo().expect("one redo per key")
    })?;
    assert_eq!(buffer.len_bytes(), document.len() + KEYS);

    let mut buffer = open(&document);
    let cursors: Vec<_> = (0..1000)
        .map(|i| {
            let start = (i * LINES / 1000) * line.len();
            Edit {
                range: start..start + 1,
                text: "é".to_owned(),
            }
        })
        .collect();
    let mut refused = cursors.clone();
    refused.push(Edit {
        range: document.len()..document.len() + 1,
        text: String::new(),
    });
    assert_eq!(buffer.edit(&refused), Err(InvalidEdit(cursors.len())));
    bench::measure("text.edit.refused", 100, || {
        buffer
            .edit(black_box(&refused))
            .expect_err("past the end")
            .to_string()
    })?;
    assert_eq!(buffer.len_bytes(), document.len());
    buffer.edit(&cursors).expect("one replacement per cursor");
    assert_eq!(buffer.len_bytes(), document.len() + cursors.len());
    buffer.undo().expect("all cursors");
    bench::measure("text.edit.cursors", 100, || {
        buffer.edit(black_box(&cursors)).expect("ordered ranges");
        buffer.undo().expect("all cursors")
    })?;
    assert_eq!(buffer.len_bytes(), document.len());

    let delete = [Edit {
        range: 0..document.len(),
        text: String::new(),
    }];
    let paste = [Edit {
        range: 0..0,
        text: document.clone(),
    }];
    bench::measure("text.edit.whole", 100, || {
        buffer.edit(black_box(&delete)).expect("whole document");
        buffer.edit(black_box(&paste)).expect("empty document");
    })?;
    assert_eq!(buffer.len_bytes(), document.len());

    let large = document.repeat(18);
    let padded_line = "a".repeat(DELETIONS_PER_LINE) + &line;
    let padded = padded_line.repeat(LINES) + &document.repeat(17);
    let delete = [Edit {
        range: 0..large.len(),
        text: String::new(),
    }];
    for (name, full) in [("text.edit.large", false), ("text.edit.drop_history", true)] {
        let mut buffers = Vec::new();
        for _ in 0..3 {
            let mut buffer = open(if full { &padded } else { &large });
            if full {
                fill_history(&mut buffer, padded_line.len());
            }
            assert_eq!(buffer.len_bytes(), large.len());
            buffers.push(buffer);
        }

        let mut pending = buffers.iter_mut();
        bench::measure(name, 3, || {
            let buffer = pending.next().expect("one buffer per deletion");
            buffer.edit(black_box(&delete)).expect("whole document");
        })?;
        for mut buffer in buffers {
            assert_eq!(buffer.len_bytes(), 0);
            buffer.undo().expect("latest step");
            assert_eq!(buffer.len_bytes(), large.len());
            assert!(buffer.undo().is_none());
        }
    }
    Ok(())
}
