//! One counting rule for visible text runs from both typesetters.
pub(crate) fn words(text: &str) -> usize {
    let mut total = 0;
    let mut in_word = false;
    for c in text.chars() {
        match c {
            // Ideographs and kana count individually, even without spaces.
            '\u{3005}'
            | '\u{3007}'
            | '\u{3041}'..='\u{3096}'
            | '\u{30a1}'..='\u{30fa}'
            | '\u{30fc}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{2fa1f}'
            | '\u{30000}'..='\u{3347f}' => {
                total += 1;
                in_word = false;
            }
            '\'' | '’' | '-' | '‐' | '‑' | '\u{300}'..='\u{36f}' => {}
            _ if c.is_alphanumeric() => {
                total += usize::from(!in_word);
                in_word = true;
            }
            _ => in_word = false,
        }
    }
    total
}
