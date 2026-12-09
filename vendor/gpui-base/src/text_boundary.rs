use std::ops::Range;

/// What a double-click takes as one unit, like a Windows text field: a run of
/// letters and digits in any script (with its combining marks and an
/// apostrophe inside the word), a run of spaces, a run of punctuation or
/// symbols, a single ideograph or kana (those scripts put no spaces between
/// words), or a single line break.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CharacterKind {
    Word,
    Ideograph,
    Whitespace,
    Newline,
    Other,
}

impl From<char> for CharacterKind {
    fn from(character: char) -> Self {
        if is_ideograph(character) {
            Self::Ideograph
        } else if character == '_' || character.is_alphanumeric() || is_combining(character) {
            Self::Word
        } else if matches!(character, '\n' | '\r') {
            Self::Newline
        } else if character.is_whitespace() {
            Self::Whitespace
        } else {
            Self::Other
        }
    }
}

fn is_ideograph(character: char) -> bool {
    matches!(
        character,
        '\u{2E80}'..='\u{2FDF}'
            | '\u{3040}'..='\u{30FF}'
            | '\u{3100}'..='\u{31FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{3FFFF}'
    )
}

/// Marks that belong to the letter before them, and the joiners that keep
/// Persian and Indic words whole.
fn is_combining(character: char) -> bool {
    matches!(
        character,
        '\u{0300}'..='\u{036F}'
            | '\u{0483}'..='\u{0489}'
            | '\u{0591}'..='\u{05BD}'
            | '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{200C}'..='\u{200D}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

/// An apostrophe between two word characters is part of the word: "don't".
fn is_apostrophe(character: char) -> bool {
    matches!(character, '\'' | '\u{2019}')
}

fn is_word(character: Option<&char>) -> bool {
    character.is_some_and(|character| CharacterKind::from(*character) == CharacterKind::Word)
}

/// The bytes of the characters, read away from the pressed one, that continue
/// a unit of `kind`.
fn unit_extent(kind: CharacterKind, characters: impl Iterator<Item = char>) -> usize {
    let mut characters = characters.take(128).peekable();
    let mut extent = 0;
    while let Some(character) = characters.next() {
        let joins = match kind {
            CharacterKind::Word => {
                CharacterKind::from(character) == CharacterKind::Word
                    || (is_apostrophe(character) && is_word(characters.peek()))
            }
            CharacterKind::Whitespace | CharacterKind::Other => {
                CharacterKind::from(character) == kind
            }
            CharacterKind::Ideograph | CharacterKind::Newline => false,
        };
        if !joins {
            break;
        }
        extent += character.len_utf8();
    }
    extent
}

pub(crate) fn word_range_from_chars(
    offset: usize,
    character: char,
    previous: impl Iterator<Item = char>,
    following: impl Iterator<Item = char>,
) -> Range<usize> {
    let mut previous = previous.peekable();
    let mut following = following.peekable();
    let kind = if is_apostrophe(character) && is_word(previous.peek()) && is_word(following.peek())
    {
        CharacterKind::Word
    } else {
        CharacterKind::from(character)
    };
    let start = offset - unit_extent(kind, previous);
    let end = offset + character.len_utf8() + unit_extent(kind, following);
    start..end
}

pub(crate) fn word_range_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let offset = clip_offset_left(text, offset);
    let character = text[offset..].chars().next()?;
    let end = offset + character.len_utf8();
    Some(word_range_from_chars(
        offset,
        character,
        text[..offset].chars().rev(),
        text[end..].chars(),
    ))
}

pub(crate) fn line_range_at(text: &str, offset: usize) -> Range<usize> {
    let offset = clip_offset_left(text, offset);
    let start = text[..offset].rfind('\n').map_or(0, |newline| newline + 1);
    let end = text[offset..]
        .find('\n')
        .map_or(text.len(), |newline| offset + newline);
    start..end
}

fn clip_offset_left(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::word_range_at;

    fn word(text: &str, offset: usize) -> &str {
        &text[word_range_at(text, offset).unwrap()]
    }

    #[test]
    fn words_follow_unicode_letters_not_only_latin() {
        assert_eq!(word("say καλημέρα now", 6), "καλημέρα");
        assert_eq!(word("שלום עולם", 2), "שלום");
        assert_eq!(word("abc123_x y", 2), "abc123_x");
        assert_eq!(word("e\u{301}cole x", 0), "e\u{301}cole");
    }

    #[test]
    fn apostrophe_inside_a_word_joins_it() {
        assert_eq!(word("I don't know", 4), "don't");
        assert_eq!(word("I don't know", 5), "don't");
        assert_eq!(word("l\u{2019}été", 0), "l\u{2019}été");
        assert_eq!(word("say 'hi'", 4), "'");
    }

    #[test]
    fn punctuation_and_space_runs_are_their_own_units() {
        assert_eq!(word("wait... what", 5), "...");
        assert_eq!(word("a   b", 2), "   ");
        assert_eq!(word("hello[()]", 6), "[()]");
        assert_eq!(word("a\n\nb", 1), "\n");
    }

    #[test]
    fn ideographs_are_single_units() {
        assert_eq!(word("中文 test", 0), "中");
        assert_eq!(word("中文 test", 3), "文");
    }
}
