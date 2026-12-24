//! Compare the editor's byte offsets and history with plain strings.

use std::ops::Range;

use argone_editor::text::{Buffer, DEFAULT_UNDO_LIMIT, Edit, InvalidEdit};
use proptest::prelude::*;

fn edit(range: Range<usize>, text: &str) -> Edit {
    Edit {
        range,
        text: text.to_owned(),
    }
}

fn document(max_bytes: usize) -> impl Strategy<Value = String> {
    let alphabet: &[char] = &[
        'a',
        'é',
        '中',
        '\u{1f980}',
        '\n',
        '\r',
        '\u{85}',
        '\u{2028}',
    ];
    (
        prop::collection::vec(prop::sample::select(alphabet), 1..=64),
        0..=max_bytes,
    )
        .prop_map(|(chars, bytes)| {
            let pattern: String = chars.into_iter().collect();
            let mut text = pattern.repeat(bytes / pattern.len() + 1);
            text.truncate(text.floor_char_boundary(bytes));
            text
        })
}

#[derive(Clone, Debug)]
enum Action {
    Edit(Vec<(usize, usize, String)>),
    Undo,
    Redo,
}

fn action() -> impl Strategy<Value = Action> {
    let replacement = prop_oneof![7 => document(12), 1 => document(2048)];
    let changes = prop::collection::vec((0..65536usize, 0..65536usize, replacement), 0..=4);
    prop_oneof![
        3 => changes.prop_map(Action::Edit),
        2 => Just(Action::Undo),
        1 => Just(Action::Redo),
    ]
}

fn valid_edits(text: &str, changes: Vec<(usize, usize, String)>) -> Vec<Edit> {
    let mut cursor = 0;
    let mut edits = Vec::new();
    for (skip, width, replacement) in changes {
        let start = text.floor_char_boundary(cursor + skip % (text.len() - cursor + 1));
        cursor = text.floor_char_boundary(start + width % (text.len() - start + 1));
        edits.push(Edit {
            range: start..cursor,
            text: replacement,
        });
    }
    edits
}

fn apply(mut text: String, edits: &[Edit]) -> String {
    let mut end = 0;
    for edit in edits {
        assert!(edit.range.start >= end);
        assert!(text.get(edit.range.clone()).is_some());
        end = edit.range.end;
    }
    for edit in edits.iter().rev() {
        text.replace_range(edit.range.clone(), &edit.text);
    }
    text
}

fn check_document(buffer: &Buffer, text: &str, offsets: &[u16; 16]) {
    assert_eq!(buffer.len_bytes(), text.len());
    assert_eq!(buffer.text(0..text.len()).as_deref(), Some(text));
    let mut starts = vec![0];
    starts.extend(text.match_indices('\n').map(|(index, _)| index + 1));
    assert_eq!(buffer.line_count(), starts.len());
    assert_eq!(buffer.line_start(starts.len()), None);
    let check_line = |byte| {
        let expected =
            (byte <= text.len()).then(|| starts.partition_point(|&start| start <= byte) - 1);
        assert_eq!(buffer.line_at(byte), expected);
    };
    for (line, &start) in starts.iter().enumerate() {
        assert_eq!(buffer.line_start(line), Some(start));
        check_line(start.saturating_sub(1));
        check_line(start);
        check_line(start + 1);
    }
    check_line(text.len());
    check_line(text.len() + 1);
    for &offset in offsets {
        check_line(usize::from(offset) % (text.len() + 2));
    }
}

fn check_history(initial: String, actions: Vec<Action>, offsets: [u16; 16]) {
    let mut buffer = Buffer::new(&initial, DEFAULT_UNDO_LIMIT);
    let mut versions = vec![initial];
    let mut index = 0;
    check_document(&buffer, &versions[index], &offsets);
    for action in actions {
        match action {
            Action::Edit(changes) => {
                let edits = valid_edits(&versions[index], changes);
                buffer.edit(&edits).unwrap();
                if edits
                    .iter()
                    .any(|e| !e.range.is_empty() || !e.text.is_empty())
                {
                    let next = apply(versions[index].clone(), &edits);
                    versions.truncate(index + 1);
                    versions.push(next);
                    index += 1;
                }
            }
            Action::Undo if index == 0 => assert_eq!(buffer.undo(), None),
            Action::Redo if index + 1 == versions.len() => assert_eq!(buffer.redo(), None),
            Action::Undo => {
                assert_eq!(
                    apply(versions[index].clone(), &buffer.undo().unwrap()),
                    versions[index - 1]
                );
                index -= 1;
            }
            Action::Redo => {
                assert_eq!(
                    apply(versions[index].clone(), &buffer.redo().unwrap()),
                    versions[index + 1]
                );
                index += 1;
            }
        }
        check_document(&buffer, &versions[index], &offsets);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn matches_a_plain_string(
        initial in document(4096),
        actions in prop::collection::vec(action(), 1..=24),
        offsets in any::<[u16; 16]>(),
    ) {
        check_history(initial, actions, offsets);
    }

    #[test]
    fn refuses_what_a_string_refuses(
        initial in document(32),
        ranges in prop::collection::vec((0usize..36, 0usize..36), 1..=5),
    ) {
        let mut buffer = Buffer::new(&initial, DEFAULT_UNDO_LIMIT);
        let marker = edit(0..0, "!");
        buffer.edit(std::slice::from_ref(&marker)).unwrap();
        buffer.undo().unwrap();
        let edits: Vec<_> = ranges.into_iter().map(|(start, end)| edit(start..end, "X")).collect();
        let mut previous_end = 0;
        let mut refused = None;
        for (index, edit) in edits.iter().enumerate() {
            let slice = initial.get(edit.range.clone());
            assert_eq!(buffer.text(edit.range.clone()).as_deref(), slice);
            if slice.is_none() || edit.range.start < previous_end {
                refused.get_or_insert(InvalidEdit(index));
            }
            previous_end = edit.range.end;
        }
        if let Some(error) = refused {
            assert_eq!(buffer.edit(&edits), Err(error));
            assert_eq!(buffer.text(0..buffer.len_bytes()), Some(initial));
            assert_eq!(buffer.undo(), None);
            assert_eq!(buffer.redo(), Some(vec![marker]));
        } else {
            buffer.edit(&edits).unwrap();
            assert_eq!(buffer.text(0..buffer.len_bytes()), Some(apply(initial, &edits)));
            assert_eq!(buffer.redo(), None);
        }
    }
}

#[test]
fn crosses_rope_leaves() {
    check_history(
        "é\u{1f980}a\n".repeat(512),
        vec![
            Action::Edit(vec![(512, 3072, "中".repeat(512))]),
            Action::Undo,
            Action::Redo,
        ],
        std::array::from_fn(|i| (i * 241) as u16),
    );
}

#[test]
fn undoes_many_edits_as_one_step() {
    let mut buffer = Buffer::new("a\u{1f980}b", DEFAULT_UNDO_LIMIT);
    let edits = vec![edit(0..0, "é"), edit(0..0, "X"), edit(1..5, "")];
    buffer.edit(&edits).unwrap();
    assert_eq!(buffer.text(0..5).as_deref(), Some("éXab"));
    assert_eq!(
        buffer.undo(),
        Some(vec![
            edit(0..2, ""),
            edit(2..3, ""),
            edit(4..4, "\u{1f980}")
        ])
    );
    assert_eq!(buffer.text(0..6).as_deref(), Some("a\u{1f980}b"));
    buffer.edit(&[edit(1..1, "")]).unwrap();
    assert_eq!(buffer.undo(), None);
    assert_eq!(buffer.redo(), Some(edits));
    assert_eq!(buffer.text(0..5).as_deref(), Some("éXab"));
}

#[test]
fn rejects_bad_ranges_before_changing_any_text() {
    let mut buffer = Buffer::new("a\u{1f980}b", DEFAULT_UNDO_LIMIT);
    assert_eq!(buffer.line_at(usize::MAX), None);
    assert_eq!(buffer.line_start(usize::MAX), None);
    for range in [0..0, 2..2, 5..usize::MAX, usize::MAX..usize::MAX] {
        assert_eq!(
            buffer.edit(&[edit(1..1, "!"), edit(range, "")]),
            Err(InvalidEdit(1))
        );
        assert_eq!(
            buffer.text(0..buffer.len_bytes()).as_deref(),
            Some("a\u{1f980}b")
        );
        assert_eq!(buffer.undo(), None);
    }
}

#[test]
fn defaults_to_16_mib_of_undo() {
    assert_eq!(DEFAULT_UNDO_LIMIT, 16_777_216);
}

#[test]
fn drops_the_oldest_steps_at_the_limit() {
    let original: String = (0u8..=100).map(char::from).collect();
    for limit in [0, 1024, usize::MAX] {
        let mut buffer = Buffer::new(&original, limit);
        for _ in 0..100 {
            buffer.edit(&[edit(0..1, "")]).unwrap();
        }
        let mut count = 0;
        for _ in 0..100 {
            if buffer.undo().is_none() {
                break;
            }
            count += 1;
            assert_eq!(
                buffer.text(0..buffer.len_bytes()).as_deref(),
                Some(&original[100 - count..])
            );
        }
        assert_eq!(buffer.undo(), None);
        match limit {
            0 => assert_eq!(count, 1),
            usize::MAX => assert_eq!(count, 100),
            _ => {
                assert!((2..100).contains(&count));
                for _ in 0..count {
                    buffer.redo().unwrap();
                }
                assert_eq!(buffer.redo(), None);
                buffer.edit(&[edit(0..1, "")]).unwrap();
                for _ in 0..count {
                    buffer.undo().unwrap();
                }
                assert_eq!(buffer.undo(), None);
            }
        }
    }
    let mut buffer = Buffer::new(&original, 8);
    buffer.edit(&[edit(0..original.len(), "")]).unwrap();
    buffer.undo().unwrap();
    assert_eq!(buffer.text(0..original.len()), Some(original));
}

#[test]
fn names_the_refused_edit() {
    assert_eq!(InvalidEdit(2).to_string(), "invalid edit at index 2");
}
