//! Check which characters the core can draw in module text.

use argone_policy::text::is_drawable;

#[test]
fn refuses_controls_line_breaks_and_direction_marks() {
    let refused = ('\u{0000}'..='\u{001f}')
        .chain('\u{007f}'..='\u{009f}')
        .chain(['\u{061c}', '\u{200e}', '\u{200f}'])
        .chain('\u{2028}'..='\u{202e}')
        .chain('\u{2066}'..='\u{2069}');
    for c in refused {
        assert!(!is_drawable(c), "U+{:04X}", c as u32);
    }
}

#[test]
fn accepts_neighbors_and_other_text() {
    for c in [
        ' ',
        '~',
        '\u{00a0}',
        '\u{061b}',
        '\u{061d}',
        '\u{200d}',
        '\u{2010}',
        '\u{2027}',
        '\u{202f}',
        '\u{2065}',
        '\u{206a}',
        'a',
        'é',
        '\u{200b}',
        '\u{1f600}',
    ] {
        assert!(is_drawable(c), "U+{:04X}", c as u32);
    }
}
