//! Rules for text the core draws for a module.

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
