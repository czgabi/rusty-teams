use super::{FontId, FontRun};
use smallvec::SmallVec;
use std::ops::Range;

/// Finds the emoji in a text: sorted byte ranges, each holding one whole sequence
/// (keycap, flag, skin tone, joiner).
pub type FindEmoji = fn(&str) -> Vec<Range<usize>>;

/// The font every emoji sequence is shaped with, whatever font its text has.
///
/// Platform font fallback picks a font per character. It leaves the digit of a keycap in
/// the text font and draws the rest of the sequence over the letters that follow.
pub(crate) struct EmojiFont {
    pub(crate) font_id: FontId,
    pub(crate) find: FindEmoji,
}

/// Every emoji sequence has a character from U+2000 up, so most text is answered by one pass
/// over its bytes.
pub(crate) fn may_hold_emoji(text: &str) -> bool {
    const LEAD_BYTE_OF_U2000: u8 = 0xE2;
    text.bytes().any(|byte| byte >= LEAD_BYTE_OF_U2000)
}

impl EmojiFont {
    /// The emoji in `text`.
    pub(crate) fn ranges(&self, text: &str) -> Vec<Range<usize>> {
        if may_hold_emoji(text) {
            (self.find)(text)
        } else {
            Vec::new()
        }
    }

    /// `runs` with each emoji in one run of the emoji font, or `None` when they are so already.
    pub(crate) fn split_runs(
        &self,
        text: &str,
        runs: &[FontRun],
    ) -> Option<SmallVec<[FontRun; 8]>> {
        let ranges = self.ranges(text);
        if ranges.is_empty() {
            return None;
        }
        let mut ranges = ranges.into_iter().peekable();
        let mut split = SmallVec::new();
        let mut changed = false;
        let mut covered = 0;
        let mut run_end = 0;
        for run in runs {
            run_end += run.len;
            while covered < run_end {
                while ranges.next_if(|range| range.end <= covered).is_some() {}
                let Some(range) = ranges.next_if(|range| range.start < run_end) else {
                    split.push(FontRun {
                        len: run_end - covered,
                        font_id: run.font_id,
                    });
                    covered = run_end;
                    break;
                };
                if covered < range.start {
                    split.push(FontRun {
                        len: range.start - covered,
                        font_id: run.font_id,
                    });
                    covered = range.start;
                }
                changed |= run.font_id != self.font_id || range.end > run_end;
                split.push(FontRun {
                    len: range.end - covered,
                    font_id: self.font_id,
                });
                covered = range.end;
            }
        }
        changed.then_some(split)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: FontId = FontId(1);
    const BOLD: FontId = FontId(2);
    const EMOJI: FontId = FontId(3);

    /// Stands in for the app's search: every keycap sequence `1 U+FE0F U+20E3`.
    fn keycaps(text: &str) -> Vec<Range<usize>> {
        text.match_indices("1\u{fe0f}\u{20e3}")
            .map(|(start, found)| start..start + found.len())
            .collect()
    }

    fn split(text: &str, runs: &[(usize, FontId)]) -> Option<Vec<(usize, FontId)>> {
        let runs: Vec<_> = runs
            .iter()
            .map(|&(len, font_id)| FontRun { len, font_id })
            .collect();
        let emoji = EmojiFont {
            font_id: EMOJI,
            find: keycaps,
        };
        emoji
            .split_runs(text, &runs)
            .map(|runs| runs.iter().map(|run| (run.len, run.font_id)).collect())
    }

    #[test]
    fn text_without_emoji_is_not_searched() {
        let emoji = EmojiFont {
            font_id: EMOJI,
            find: |_| panic!("searched"),
        };
        for text in ["", "plain 1 # *", "Grüsse, señor", "Привет", "שלום"] {
            assert!(emoji.ranges(text).is_empty());
        }
    }

    #[test]
    fn an_emoji_gets_one_run_of_the_emoji_font() {
        let text = "a 1\u{fe0f}\u{20e3}Freeze";
        assert_eq!(
            split(text, &[(text.len(), TEXT)]),
            Some(vec![(2, TEXT), (7, EMOJI), (6, TEXT)])
        );
        assert_eq!(split("10 – 11", &[("10 – 11".len(), TEXT)]), None);
    }

    #[test]
    fn neighbours_and_both_ends_are_covered() {
        let text = "1\u{fe0f}\u{20e3}1\u{fe0f}\u{20e3}";
        assert_eq!(
            split(text, &[(14, TEXT)]),
            Some(vec![(7, EMOJI), (7, EMOJI)])
        );
    }

    #[test]
    fn a_run_boundary_inside_an_emoji_does_not_cut_it() {
        // A search mark or bold part that covers only the digit.
        let text = "a1\u{fe0f}\u{20e3}b";
        assert_eq!(
            split(text, &[(1, TEXT), (1, BOLD), (7, TEXT)]),
            Some(vec![(1, TEXT), (7, EMOJI), (1, TEXT)])
        );
        assert_eq!(
            split(text, &[(1, TEXT), (1, EMOJI), (6, EMOJI), (1, TEXT)]),
            Some(vec![(1, TEXT), (7, EMOJI), (1, TEXT)])
        );
    }

    #[test]
    fn runs_that_already_use_the_emoji_font_stay() {
        let text = "a1\u{fe0f}\u{20e3}b";
        assert_eq!(split(text, &[(1, TEXT), (7, EMOJI), (1, BOLD)]), None);
        assert_eq!(split(text, &[(9, EMOJI)]), None);
    }
}
