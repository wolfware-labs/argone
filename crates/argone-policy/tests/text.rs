//! Check which characters the core can draw in module text.

use argone_policy::text::{drawable, is_drawable, shorten};

#[test]
fn only_an_undrawable_character_becomes_a_space() {
    assert_eq!(drawable('é'), 'é');
    assert_eq!(drawable('\n'), ' ');
}

#[test]
fn keeps_up_to_sixty_characters_and_cuts_longer_text_in_the_middle() {
    for text in ["", "   ", "\u{200b}", &"é".repeat(60)] {
        assert_eq!(shorten(text), text);
    }
    let first = "é".repeat(30);
    let last = "😀".repeat(29);
    assert_eq!(
        shorten(&format!("{first}xy{last}")),
        format!("{first}…{last}")
    );
    let path = format!("{}main.rs", "src/".repeat(1024));
    assert_eq!(
        shorten(&path),
        format!("{}…{}", &path[..30], &path[path.len() - 29..])
    );
}

#[test]
fn replaces_each_undrawable_character_on_both_sides_of_the_cut() {
    let marks = "\n\0\u{2028}\u{202e}\u{2066}";
    assert_eq!(shorten(marks), "     ");
    let title = format!("{marks}{}{marks}", "x".repeat(51));
    assert_eq!(
        shorten(&title),
        format!("     {}…{}     ", "x".repeat(25), "x".repeat(24))
    );
}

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
