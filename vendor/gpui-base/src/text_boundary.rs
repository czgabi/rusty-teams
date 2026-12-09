use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation as _;

/// What one word step takes: the Unicode word segments (UAX #29) of the line,
/// with runs of spaces and runs of punctuation or symbols merged into one unit
/// each. Double-click selects one unit, Ctrl+Left/Right stop at the edges of
/// the units that are not whitespace, and Ctrl+Backspace/Delete remove up to
/// the same stops, so all of them agree on what a word is.
///
/// UAX #29 keeps "3.14", "1,000", "don't", words with combining marks or a
/// virama, and emoji sequences (ZWJ, flags, skin tones) whole, and puts every
/// ideograph on its own. Emoji never join a punctuation run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum UnitKind {
    Word,
    Space,
    Punctuation,
    Newline,
    /// Emoji and anything else that stands alone.
    Other,
}

impl UnitKind {
    fn of(segment: &str) -> Self {
        let Some(first) = segment.chars().next() else {
            return Self::Other;
        };
        if matches!(first, '\n' | '\r') {
            Self::Newline
        } else if segment.chars().all(char::is_whitespace) {
            Self::Space
        } else if is_emoji(first) || segment.contains(['\u{200D}', '\u{FE0F}']) {
            Self::Other
        } else if segment.chars().any(|c| c.is_alphanumeric() || c == '_') {
            Self::Word
        } else {
            Self::Punctuation
        }
    }

    fn is_blank(self) -> bool {
        matches!(self, Self::Space | Self::Newline)
    }
}

/// Pictographs and regional indicators: the characters an emoji starts with.
fn is_emoji(character: char) -> bool {
    matches!(
        character,
        '\u{1F000}'..='\u{1FAFF}'
            | '\u{2600}'..='\u{27BF}'
            | '\u{2300}'..='\u{23FF}'
            | '\u{2B00}'..='\u{2BFF}'
            | '\u{00A9}'
            | '\u{00AE}'
            | '\u{203C}'
            | '\u{2049}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{3030}'
            | '\u{303D}'
            | '\u{3297}'
            | '\u{3299}'
    )
}

/// The units of one line, in order, covering all of it.
fn units(line: &str) -> Vec<(Range<usize>, UnitKind)> {
    let mut units: Vec<(Range<usize>, UnitKind)> = Vec::new();
    for (start, segment) in line.split_word_bound_indices() {
        let kind = UnitKind::of(segment);
        let end = start + segment.len();
        match units.last_mut() {
            Some((last, last_kind))
                if *last_kind == kind
                    && matches!(kind, UnitKind::Space | UnitKind::Punctuation) =>
            {
                last.end = end;
            }
            _ => units.push((start..end, kind)),
        }
    }
    units
}

/// The unit a double-click at `offset` selects. Only the line around `offset`
/// is segmented, so this stays cheap in long texts.
pub(crate) fn word_range_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let offset = clip_offset_left(text, offset);
    let character = text[offset..].chars().next()?;
    if character == '\n' {
        return Some(offset..offset + 1);
    }
    let line = line_range_at(text, offset);
    let offset_in_line = offset - line.start;
    units(&text[line.clone()])
        .into_iter()
        .find(|(range, _)| range.contains(&offset_in_line))
        .map(|(range, _)| line.start + range.start..line.start + range.end)
}

/// Where Ctrl+Left (and Ctrl+Backspace) from `offset` in `line` stops: the
/// start of the last unit before `offset` that is not whitespace. `None` when
/// there is none, so the caller goes on to the line above.
pub(crate) fn previous_word_start(line: &str, offset: usize) -> Option<usize> {
    units(line)
        .into_iter()
        .rfind(|(range, kind)| range.start < offset && !kind.is_blank())
        .map(|(range, _)| range.start)
}

/// Where Ctrl+Right (and Ctrl+Delete) from `offset` in `line` stops: the end
/// of the first unit after `offset` that is not whitespace. `None` when there
/// is none, so the caller goes on to the line below.
pub(crate) fn next_word_end(line: &str, offset: usize) -> Option<usize> {
    units(line)
        .into_iter()
        .find(|(range, kind)| range.end > offset && !kind.is_blank())
        .map(|(range, _)| range.end)
}

pub(crate) fn line_range_at(text: &str, offset: usize) -> Range<usize> {
    let offset = clip_offset_left(text, offset);
    let start = text[..offset].rfind('\n').map_or(0, |newline| newline + 1);
    let end = text[offset..]
        .find('\n')
        .map_or(text.len(), |newline| offset + newline);
    start..end
}

pub(crate) fn clip_offset_left(text: &str, offset: usize) -> usize {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::{next_word_end, previous_word_start, word_range_at};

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

    #[test]
    fn numbers_with_separators_are_one_word() {
        assert_eq!(word("pi is 3.14 ok", 7), "3.14");
        assert_eq!(word("pay 1,000 now", 4), "1,000");
        assert_eq!(word("pay 1,000 now", 6), "1,000");
    }

    #[test]
    fn emoji_sequences_are_never_split() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let text = format!("hi {family} there");
        for offset in 3..3 + family.len() {
            if text.is_char_boundary(offset) {
                assert_eq!(word(&text, offset), family, "offset {offset}");
            }
        }
        let flag = "\u{1F1E9}\u{1F1EA}";
        let text = format!("a {flag} b");
        assert_eq!(word(&text, 2), flag);
        assert_eq!(word(&text, 6), flag);
        let thumbs = "\u{1F44D}\u{1F3FD}";
        let text = format!("ok{thumbs}");
        assert_eq!(word(&text, 2), thumbs);
        assert_eq!(word(&text, 6), thumbs);
    }

    #[test]
    fn a_word_with_a_virama_stays_whole() {
        let hindi = "\u{0928}\u{092E}\u{0938}\u{094D}\u{0924}\u{0947}";
        let text = format!("say {hindi} now");
        for offset in 4..4 + hindi.len() {
            if text.is_char_boundary(offset) {
                assert_eq!(word(&text, offset), hindi, "offset {offset}");
            }
        }
    }

    #[test]
    fn punctuation_runs_stop_at_emoji() {
        let text = "hello!!\u{1F600}";
        assert_eq!(word(text, 0), "hello");
        assert_eq!(word(text, 5), "!!");
        assert_eq!(word(text, 6), "!!");
        assert_eq!(word(text, 7), "\u{1F600}");
        assert_eq!(next_word_end(text, 0), Some(5));
        assert_eq!(next_word_end(text, 5), Some(7));
        assert_eq!(next_word_end(text, 7), Some(text.len()));
        assert_eq!(previous_word_start(text, text.len()), Some(7));
        assert_eq!(previous_word_start(text, 7), Some(5));
        assert_eq!(previous_word_start(text, 5), Some(0));
    }

    #[test]
    fn ctrl_arrow_stops_are_the_double_click_word_edges() {
        let text = "Hello, world! It costs 1,000 or 3.14\u{2026} don't \u{1F1E9}\u{1F1EA}!!";
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        let mut offset = 0;
        while offset < text.len() {
            let range = word_range_at(text, offset).unwrap();
            if !text[range.clone()].trim().is_empty() {
                starts.push(range.start);
                ends.push(range.end);
            }
            offset = range.end;
        }

        let mut right_stops = Vec::new();
        let mut at = 0;
        while let Some(end) = next_word_end(text, at) {
            right_stops.push(end);
            at = end;
        }
        assert_eq!(right_stops, ends);

        let mut left_stops = Vec::new();
        let mut at = text.len();
        while let Some(start) = previous_word_start(text, at) {
            left_stops.push(start);
            at = start;
        }
        left_stops.reverse();
        assert_eq!(left_stops, starts);

        let words: Vec<&str> = starts
            .iter()
            .zip(&ends)
            .map(|(s, e)| &text[*s..*e])
            .collect();
        assert_eq!(
            words,
            [
                "Hello",
                ",",
                "world",
                "!",
                "It",
                "costs",
                "1,000",
                "or",
                "3.14",
                "\u{2026}",
                "don't",
                "\u{1F1E9}\u{1F1EA}",
                "!!",
            ]
        );
    }

    #[test]
    fn ctrl_arrows_skip_spaces_and_report_line_edges() {
        assert_eq!(previous_word_start("one two", 5), Some(4));
        assert_eq!(previous_word_start("   ", 3), None);
        assert_eq!(next_word_end("one two", 5), Some(7));
        assert_eq!(next_word_end("one  ", 3), None);
    }
}
