//! Rules for text the core draws for a module.

/// Maximum characters in a label, tab title or unsaved item name.
pub const LABEL_CHARS: usize = 60;

/// Keep one line of plain text, replacing each undrawable character with
/// a space. Longer names lose their middle so the file extension survives.
pub fn shorten(text: &str) -> String {
    const MIDDLE: usize = LABEL_CHARS / 2;
    let mut chars = text.chars();
    let mut line = [' '; LABEL_CHARS];
    let mut len = 0;
    for (slot, c) in line.iter_mut().zip(chars.by_ref()) {
        *slot = c;
        len += 1;
    }
    if !chars.as_str().is_empty() {
        line[MIDDLE] = '…';
        for (slot, c) in line[MIDDLE + 1..].iter_mut().rev().zip(text.chars().rev()) {
            *slot = c;
        }
    }
    line[..len].iter().copied().map(drawable).collect()
}

/// Keep the character or return a space if the core cannot draw it.
pub fn drawable(c: char) -> char {
    if is_drawable(c) { c } else { ' ' }
}

/// Whether the core can draw `c` in a line of text from a module.
/// False for control, line-break and text-direction characters.
/// A character that draws nothing, such as U+200B, can still be true.
pub fn is_drawable(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '\u{2028}' | '\u{2029}' | '\u{061c}' | '\u{200e}' | '\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}
