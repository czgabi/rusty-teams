use crate::input::InputModeKind;
use std::ops::Range;

use gpui::{Context, Window};
use ropey::Rope;
use sum_tree::Bias;

use super::cursor::CursorSelection;
use super::{InputBaseState, RopeExt as _};
use crate::text_boundary::word_range_at;

/// Unique identifier for a cursor/selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub(super) struct CursorId(usize);

impl CursorId {
    pub(super) fn new(id: usize) -> Self {
        Self(id)
    }
}

impl<M: InputModeKind> InputBaseState<M> {
    /// Select the word at the given offset on double-click.
    ///
    /// The offset is the UTF-8 offset.
    pub(super) fn select_word(&mut self, offset: usize, _: &mut Window, cx: &mut Context<Self>) {
        // A masked value renders as one unbroken run of mask characters, so it
        // has no word boundaries to select by. Take all of it instead, rather
        // than let the selection highlight reveal where the words are.
        let range = if self.masked {
            0..self.text.len()
        } else {
            let Some(range) = TextSelector::word_range(&self.text, offset) else {
                return;
            };
            range
        };

        self.undo_manager.break_transaction_coalescing();
        self.selections.remove_all_but_active();
        self.set_selection(range.start, range.end);
        self.selected_word_range = Some(*self.active_selection());
        self.selected_unit = SelectionUnit::Word;
        cx.notify()
    }

    /// Select the line at the given offset on triple-click.
    ///
    /// The offset is the UTF-8 offset.
    pub(super) fn select_line(&mut self, offset: usize, _: &mut Window, cx: &mut Context<Self>) {
        let range = TextSelector::line_range(&self.text, offset);
        self.undo_manager.break_transaction_coalescing();
        self.selections.remove_all_but_active();
        self.set_selection(range.start, range.end);
        // A drag from here grows the selection a whole line at a time.
        self.selected_word_range = Some(*self.active_selection());
        self.selected_unit = SelectionUnit::Line;
        cx.notify()
    }

    /// Moves a dragged selection end at `offset` out to the edge of the word or
    /// line under it, away from the unit the multi-click selected first, the
    /// way a Windows text field does after a double or triple click.
    pub(super) fn snap_to_selected_unit(&self, offset: usize, anchor: &CursorSelection) -> usize {
        if self.masked {
            return offset;
        }
        let unit_range = |at: usize| match self.selected_unit {
            SelectionUnit::Word => TextSelector::word_range(&self.text, at),
            SelectionUnit::Line => Some(TextSelector::line_range(&self.text, at)),
        };
        if offset > anchor.end {
            // The unit the pointer is in, read from the character before it.
            let before = self.text.clip_offset(offset - 1, Bias::Left);
            match self.selected_unit {
                SelectionUnit::Word => unit_range(before).map_or(offset, |range| range.end),
                SelectionUnit::Line => unit_range(offset).map_or(offset, |range| range.end),
            }
        } else if offset < anchor.start {
            unit_range(offset).map_or(offset, |range| range.start)
        } else {
            offset
        }
    }
}

/// What a drag after a multi-click selects by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum SelectionUnit {
    /// After a double click.
    #[default]
    Word,
    /// After a triple click.
    Line,
}

struct TextSelector;
impl TextSelector {
    /// Select a line in the given text at the specified offset.
    ///
    /// The offset is the UTF-8 offset.
    ///
    /// Returns the start and end offsets of the selected line.
    pub(crate) fn line_range(text: &Rope, offset: usize) -> Range<usize> {
        let offset = text.clip_offset(offset, Bias::Left);
        let row = text.offset_to_point(offset).row;
        let start = text.line_start_offset(row);
        let end = text.line_end_offset(row);

        start..end
    }

    /// Select a word in the given text at the specified offset.
    ///
    /// The offset is the UTF-8 offset.
    ///
    /// Returns the start and end offsets of the selected word.
    pub(crate) fn word_range(text: &Rope, offset: usize) -> Option<Range<usize>> {
        let offset = text.clip_offset(offset, Bias::Left);
        if text.char_at(offset)? == '\n' {
            return Some(offset..offset + 1);
        }

        // Segment only the line around the offset, by the rule Ctrl+arrows use.
        let row = text.offset_to_point(offset).row;
        let start = text.line_start_offset(row);
        let line = text.slice(start..text.line_end_offset(row)).to_string();
        let range = word_range_at(&line, offset - start)?;
        Some(start + range.start..start + range.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ropey::Rope;

    #[test]
    fn test_word_range() {
        use indoc::indoc;

        let rope = Rope::from(indoc! {
            r#"
            test text:
            abcde 中文🎉 test
            hello[()]
            test_connector ____
            Rope
            rök
            grande île
            "#
        });

        let tests = vec![
            (0, 0, Some("test")),
            (0, 4, Some(" ")),
            (1, 0, Some("abcde")),
            (1, 4, Some("abcde")),
            (1, 5, Some(" ")),
            (1, 6, Some("中")),
            (1, 9, Some("文")),
            (1, 13, Some("🎉")),
            (1, 20, Some("test")),
            (2, 5, Some("[()]")),
            (2, 6, Some("[()]")),
            (2, 7, Some("[()]")),
            (2, 8, Some("[()]")),
            (3, 5, Some("test_connector")),
            (3, 14, Some(" ")),
            (3, 16, Some("____")),
            (4, 0, Some("Rope")),
            (5, 0, Some("rök")),
            (6, 8, Some("île")),
        ];

        for (line, column, expected) in tests {
            let line_start_offset = rope.line_start_offset(line);
            let offset = line_start_offset + column;
            let range = TextSelector::word_range(&rope, offset);

            let actual = range.map(|r| rope.slice(r).to_string());
            let expect = expected.map(|s| s.to_string());
            assert_eq!(actual, expect, "line {}, column {}", line, column);
        }
    }

    #[test]
    fn test_line_range() {
        let rope = Rope::from("first line\nsecond line\nthird");
        let tests = vec![
            (0, 0, "first line"),
            (0, 5, "first line"),
            (1, 3, "second line"),
            (2, 1, "third"),
        ];

        for (line, column, expected) in tests {
            let line_start_offset = rope.line_start_offset(line);
            let offset = line_start_offset + column;
            let range = TextSelector::line_range(&rope, offset);

            let actual = rope.slice(range).to_string();
            assert_eq!(actual, expected, "line {}, column {}", line, column);
        }
    }
}

#[cfg(test)]
mod mouse_tests {
    use gpui::{
        AppContext as _, Context, Entity, IntoElement, Modifiers, MouseButton, MouseDownEvent,
        MouseMoveEvent, MouseUpEvent, ParentElement as _, Render, Styled as _, TestAppContext,
        VisualTestContext, Window, div, point, px,
    };

    use crate::input::TextareaState;

    struct Root(Entity<TextareaState>);

    impl Render for Root {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().w(px(400.)).h(px(200.)).child(self.0.clone())
        }
    }

    fn open<'a>(
        cx: &'a mut TestAppContext,
        value: &str,
    ) -> (Entity<TextareaState>, &'a mut VisualTestContext) {
        cx.update(crate::init);
        let value = value.to_string();
        let (root, cx) = cx.add_window_view(move |window, cx| {
            let state = cx.new(|cx| {
                let mut state = TextareaState::new(window, cx);
                state.set_value(value, window, cx);
                state
            });
            Root(state)
        });
        let input = root.read_with(cx, |root, _| root.0.clone());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        (input, cx)
    }

    /// The window point in the middle of the character at `offset`.
    fn at(
        input: &Entity<TextareaState>,
        cx: &VisualTestContext,
        offset: usize,
    ) -> gpui::Point<gpui::Pixels> {
        input.read_with(cx, |state, _| {
            let (_, _, position) = state.line_and_position_for_offset(offset);
            let (_, _, next) = state.line_and_position_for_offset(offset + 1);
            let position = position.unwrap();
            let x = match next.filter(|next| next.y == position.y) {
                Some(next) => (position.x + next.x) / 2.,
                None => position.x + px(2.),
            };
            let position = state.last_bounds.unwrap().origin + point(x, position.y);
            let line_height = state.last_layout.as_ref().unwrap().line_height;
            point(position.x, position.y + line_height / 2.)
        })
    }

    fn press(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>, click_count: usize) {
        cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count,
            first_mouse: false,
        });
    }

    fn release(
        cx: &mut VisualTestContext,
        position: gpui::Point<gpui::Pixels>,
        click_count: usize,
    ) {
        cx.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::default(),
            click_count,
        });
    }

    fn drag(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>) {
        cx.simulate_event(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        });
    }

    fn selected(input: &Entity<TextareaState>, cx: &VisualTestContext) -> String {
        input.read_with(cx, |state, _| state.selected_text().to_string())
    }

    #[gpui::test]
    fn double_click_selects_the_word(cx: &mut TestAppContext) {
        let (input, cx) = open(cx, "quick select value");
        let p = at(&input, cx, 8);
        press(cx, p, 1);
        release(cx, p, 1);
        press(cx, p, 2);
        release(cx, p, 2);
        assert_eq!(selected(&input, cx), "select");
    }

    #[gpui::test]
    fn drag_after_double_click_extends_by_whole_words(cx: &mut TestAppContext) {
        let (input, cx) = open(cx, "quick select value now");
        let p = at(&input, cx, 8);
        press(cx, p, 1);
        release(cx, p, 1);
        press(cx, p, 2);
        drag(cx, at(&input, cx, 15));
        assert_eq!(selected(&input, cx), "select value");
        // Backwards past the anchor: the clicked word stays selected and the
        // moving end snaps to the start of the word under the pointer.
        drag(cx, at(&input, cx, 2));
        assert_eq!(selected(&input, cx), "quick select");
        input.read_with(cx, |state, _| assert!(state.active_selection().reversed));
        // Back inside the clicked word: just the word.
        drag(cx, at(&input, cx, 9));
        assert_eq!(selected(&input, cx), "select");
        release(cx, at(&input, cx, 9), 2);
        assert_eq!(selected(&input, cx), "select");
    }

    #[gpui::test]
    fn triple_click_selects_the_line_and_drag_extends_by_lines(cx: &mut TestAppContext) {
        let (input, cx) = open(cx, "first line\nsecond line\nthird line");
        let p = at(&input, cx, 14);
        press(cx, p, 1);
        release(cx, p, 1);
        press(cx, p, 2);
        release(cx, p, 2);
        press(cx, p, 3);
        assert_eq!(selected(&input, cx), "second line");
        drag(cx, at(&input, cx, 26));
        assert_eq!(selected(&input, cx), "second line\nthird line");
        drag(cx, at(&input, cx, 2));
        assert_eq!(selected(&input, cx), "first line\nsecond line");
        release(cx, at(&input, cx, 2), 3);
    }

    #[gpui::test]
    fn a_plain_drag_after_a_word_drag_is_not_snapped(cx: &mut TestAppContext) {
        let (input, cx) = open(cx, "quick select value");
        let p = at(&input, cx, 8);
        press(cx, p, 1);
        release(cx, p, 1);
        press(cx, p, 2);
        release(cx, p, 2);
        // A new press after the double click's time: char by char again.
        let start = at(&input, cx, 1);
        press(cx, start, 1);
        drag(cx, at(&input, cx, 9));
        let text = selected(&input, cx);
        assert!(
            text.starts_with("uick s") && text.len() < "uick select".len(),
            "{text}"
        );
    }
}
