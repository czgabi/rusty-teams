use crate::i18n::tr;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::base::PopoverState;
use gpui_kit::component::{
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;

use super::customize_reactions::open_customize_reactions;
use super::skin_tone_choices::{tone_badge, tone_choices};
use super::widgets::icon;
use crate::app_state::{AppEvent, AppState};
use crate::emoji;
use crate::emoticons;
use crate::rows::{custom_emoji_image, reaction_glyph};
use crate::theme;
use crate::views::image_memory::bounded;

const PICKER_QUICK: [&str; 6] = [
    "\u{1F44D}",
    "\u{2764}",
    "\u{1F602}",
    "\u{1F62E}",
    "\u{1F622}",
    "\u{1F64F}",
];
const FALLBACK_RECENT: [&str; 16] = [
    "\u{1F389}",
    "\u{1F525}",
    "\u{1F440}",
    "\u{2705}",
    "\u{1F4AF}",
    "\u{1F680}",
    "\u{1F605}",
    "\u{1F914}",
    "\u{1F44F}",
    "\u{1F64C}",
    "\u{1F60A}",
    "\u{1F4A1}",
    "\u{1F4CC}",
    "\u{1F41E}",
    "\u{1F9EA}",
    "\u{2615}",
];
const PICKER_WIDTH: f32 = 296.;
const CELL_SIZE: f32 = 32.;
const GRID_COLUMNS: usize = 8;
const GRID_LIMIT: usize = 32;
/// Header and emoji rows share this height: the active tab is worked out from it.
const ROW_HEIGHT: f32 = CELL_SIZE + 2.;
const VISIBLE_ROWS: usize = 7;
const TAB_SIZE: f32 = 24.;

pub type PickHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;
pub type DoneHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A titled part of the grid; each one has a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Recent,
    Custom,
    Category(emoji::Category),
}

impl Section {
    fn label(self) -> String {
        match self {
            Section::Recent => tr("fun_picker.recent"),
            Section::Custom => tr("fun_picker.custom"),
            Section::Category(category) => tr(category.label_key()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GridRow {
    Header(Section),
    /// `first` is the index of the row's first cell across the whole grid.
    Cells {
        first: usize,
        glyphs: Vec<String>,
    },
}

#[derive(Clone)]
struct PickTarget {
    on_pick: PickHandler,
    on_done: DoneHandler,
    popover: WeakEntity<PopoverState>,
}

pub struct ReactionPicker {
    app: Entity<AppState>,
    input: Entity<InputState>,
    query: String,
    rows: Vec<GridRow>,
    scroll: UniformListScrollHandle,
    recent: Entity<emoji::Recent>,
    selected: HashSet<String>,
    target: Option<PickTarget>,
    skin_tone: u8,
    tone_menu: Option<(String, Point<Pixels>)>,
    customizing: bool,
    _subscriptions: [Subscription; 2],
}

impl ReactionPicker {
    pub fn new(
        app: Entity<AppState>,
        recent: Entity<emoji::Recent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&input, window, Self::on_input_event);
        let images = cx.subscribe(&app, |this, _, event: &AppEvent, cx| {
            if this.target.is_some() && !this.customizing {
                match event {
                    AppEvent::CustomEmoji => this.refresh_in_place(cx),
                    AppEvent::Images(_) if !this.custom(cx).is_empty() => cx.notify(),
                    _ => {}
                }
            }
        });
        ReactionPicker {
            app,
            input,
            query: String::new(),
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            recent,
            selected: HashSet::new(),
            target: None,
            skin_tone: 0,
            tone_menu: None,
            customizing: false,
            _subscriptions: [subscription, images],
        }
    }

    pub fn for_customizing(mut self) -> Self {
        self.customizing = true;
        self
    }

    pub fn set_target(
        &mut self,
        on_pick: PickHandler,
        on_done: DoneHandler,
        popover: WeakEntity<PopoverState>,
        selected: HashSet<String>,
    ) {
        self.target = Some(PickTarget {
            on_pick,
            on_done,
            popover,
        });
        self.selected = selected
            .iter()
            .map(|glyph| emoticons::without_tone(glyph))
            .collect();
    }

    pub fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.app.read(cx).store.clone();
        self.skin_tone = teams_core::skin_tone(&store);
        self.tone_menu = None;
        self.recent.update(cx, |recent, cx| {
            recent.reload(&store);
            cx.notify();
        });
        self.query.clear();
        if !self.customizing {
            self.app.update(cx, AppState::load_custom_emoji);
        }
        self.refresh_results(cx);
        self.input.update(cx, |state, cx| {
            state.set_value("", window, cx);
            state.set_placeholder(tr("fun_picker.search_emoji"), window, cx);
            state.focus(window, cx);
        });
    }

    fn custom<'a>(&self, cx: &'a App) -> &'a [String] {
        if self.customizing {
            &[]
        } else {
            &self.app.read(cx).custom_emoji
        }
    }

    fn on_input_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                self.query = input.read(cx).value().trim().to_owned();
                self.refresh_results(cx);
            }
            InputEvent::PressEnter { .. } => {
                if let Some(first) = first_glyph(&self.rows).map(str::to_owned) {
                    self.pick(&first, false, window, cx);
                }
            }
            _ => {}
        }
    }

    fn refresh_results(&mut self, cx: &mut Context<Self>) {
        self.rows = self.grid(cx);
        self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Rebuild after the custom emoji load. The grid keeps its place: unchanged
    /// rows leave the scroll alone, and rows added above the top shift it.
    fn refresh_in_place(&mut self, cx: &mut Context<Self>) {
        if !self.query.is_empty() {
            self.refresh_results(cx);
            return;
        }
        let rows = self.grid(cx);
        if rows == self.rows {
            return;
        }
        if self.scroll.0.borrow().deferred_scroll_to_item.is_some() {
            // A tab was just clicked: land on its header in the new rows.
            let header = self
                .current_section()
                .and_then(|section| header_row(&rows, section));
            self.rows = rows;
            match header {
                Some(row) => self.scroll.scroll_to_item_strict(row, ScrollStrategy::Top),
                None => self.scroll.0.borrow_mut().deferred_scroll_to_item = None,
            }
            cx.notify();
            return;
        }
        let offset = self.scroll.0.borrow().base_handle.offset();
        let top = (f32::from(-offset.y).max(0.) / ROW_HEIGHT) as usize;
        let shift = rows_added_above(&self.rows, &rows, top);
        self.rows = rows;
        if shift != 0 {
            let handle = self.scroll.0.borrow().base_handle.clone();
            handle.set_offset(point(offset.x, offset.y - px(shift as f32 * ROW_HEIGHT)));
        }
        cx.notify();
    }

    fn grid(&self, cx: &App) -> Vec<GridRow> {
        let custom = self.custom(cx);
        let recent = self.recent.read(cx).reaction_glyphs(custom);
        if self.query.is_empty() {
            let fill = FALLBACK_RECENT
                .iter()
                .map(|glyph| (*glyph).to_owned())
                .filter(|glyph| !recent.contains(glyph));
            let recent: Vec<String> = recent
                .iter()
                .cloned()
                .chain(fill)
                .take(GRID_LIMIT)
                .collect();
            return browse_rows(&recent, custom, &reaction_categories());
        }
        result_rows(search_reactions(&self.query, &recent, custom))
    }

    /// Section of the row nearest the top edge; a pending tab jump counts as done.
    fn current_section(&self) -> Option<Section> {
        let state = self.scroll.0.borrow();
        let top = match &state.deferred_scroll_to_item {
            Some(deferred) => deferred.item_index,
            None => {
                let scrolled = f32::from(-state.base_handle.offset().y).max(0.);
                (scrolled / ROW_HEIGHT + 0.5) as usize
            }
        };
        section_at(&self.rows, top)
    }

    fn jump_to(&mut self, section: Section, cx: &mut Context<Self>) {
        if let Some(row) = header_row(&self.rows, section) {
            self.scroll.scroll_to_item_strict(row, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn pick(&mut self, glyph: &str, keep_open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = if keep_open {
            self.target.clone()
        } else {
            self.target.take()
        };
        let Some(target) = target else {
            return;
        };
        self.tone_menu = None;
        let normalized = emoticons::without_tone(&reaction_glyph(glyph));
        if !self.selected.remove(&normalized) {
            self.selected.insert(normalized);
        }
        (target.on_pick)(glyph, window, cx);
        if keep_open {
            cx.notify();
            return;
        }
        target
            .popover
            .update(cx, |state, cx| state.dismiss(window, cx))
            .ok();
        (target.on_done)(window, cx);
    }

    fn pick_tone(&mut self, glyph: &str, tone: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.skin_tone = tone;
        if !self.customizing {
            self.app
                .update(cx, |state, cx| state.set_skin_tone(tone, cx));
        }
        self.pick(&emoticons::with_tone(glyph, tone), false, window, cx);
    }

    fn open_customize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.target.take() {
            target
                .popover
                .update(cx, |state, cx| state.dismiss(window, cx))
                .ok();
            (target.on_done)(window, cx);
        }
        open_customize_reactions(self.app.clone(), window, cx);
    }

    fn customize_button(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (!self.customizing).then(|| {
            div()
                .id("customize-reactions-trigger")
                .size(px(CELL_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(|button| button.bg(theme::popup_hover()))
                .child(icon(IconName::Settings, 16., theme::text_soft()))
                .tooltip(|window, cx| {
                    Tooltip::new(tr("reactions.customize_tooltip")).build(window, cx)
                })
                .on_click(cx.listener(|this, _, window, cx| this.open_customize(window, cx)))
                .into_any_element()
        })
    }

    fn tone_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (base, position) = self.tone_menu.clone()?;
        let (pick_view, dismiss_view) = (cx.entity().downgrade(), cx.entity().downgrade());
        let glyph = base.clone();
        Some(tone_choices(
            "reaction-picker-tones",
            position,
            &glyph,
            self.skin_tone,
            Rc::new(move |tone, window, cx| {
                pick_view
                    .update(cx, |this, cx| this.pick_tone(&base, tone, window, cx))
                    .ok();
            }),
            Rc::new(move |_, cx| {
                dismiss_view
                    .update(cx, |this, cx| {
                        this.tone_menu = None;
                        cx.notify();
                    })
                    .ok();
            }),
        ))
    }

    fn cell(
        &self,
        glyph: String,
        id: (&'static str, usize),
        toned: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let toneable = toned && emoticons::is_toneable(&glyph);
        let shown = if toneable {
            emoticons::with_tone(&glyph, self.skin_tone)
        } else {
            glyph.clone()
        };
        let picked = shown.clone();
        let selected = self
            .selected
            .contains(&emoticons::without_tone(&reaction_glyph(&glyph)));
        div()
            .id(id)
            .relative()
            .flex_none()
            .size(px(CELL_SIZE))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .text_size(px(20.))
            .font_family(theme::EMOJI_FONT_FAMILY)
            .cursor_pointer()
            .when(selected, |cell| cell.bg(theme::reaction_on_own()))
            .hover(|cell| cell.bg(theme::popup_hover()))
            .map(|cell| {
                let Some(emoji) = chatsvc::custom_emoji(&shown) else {
                    return cell.child(emoticons::emoji_presentation(&shown));
                };
                let label = format!(":{}:", emoji.name);
                let cell =
                    cell.tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx));
                match self.app.read(cx).directory.image(&emoji.image_url()) {
                    Some(image) => cell.child(
                        img(bounded(image.path.clone()))
                            .size(px(22.))
                            .object_fit(ObjectFit::Contain),
                    ),
                    None => cell.child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .child(emoji.name.to_owned()),
                    ),
                }
            })
            .when(toneable, |cell| {
                let base = glyph.clone();
                cell.child(tone_badge()).on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.tone_menu = Some((base.clone(), event.position));
                        cx.notify();
                    }),
                )
            })
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.pick(&picked, event.modifiers().shift, window, cx)
            }))
    }

    fn grid_rows(&self, range: std::ops::Range<usize>, cx: &mut Context<Self>) -> Vec<Div> {
        let mut images = Vec::new();
        let rows = range
            .map(|row| match &self.rows[row] {
                GridRow::Header(section) => div()
                    .h(px(ROW_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_end()
                    .pb(px(4.))
                    .text_size(px(11.))
                    .text_color(theme::text_muted())
                    .child(section.label()),
                GridRow::Cells { first, glyphs } => {
                    let cells = glyphs.iter().enumerate().map(|(column, glyph)| {
                        if let Some(image) = custom_emoji_image(glyph)
                            && self.app.read(cx).directory.image(&image.url).is_none()
                        {
                            images.push(image);
                        }
                        let id = ("reaction-picker-cell", first + column);
                        self.cell(glyph.clone(), id, true, cx)
                    });
                    h_flex()
                        .h(px(ROW_HEIGHT))
                        .flex_none()
                        .gap(px(2.))
                        .children(cells)
                }
            })
            .collect();
        if !images.is_empty() {
            let app = self.app.clone();
            cx.defer(move |cx| app.update(cx, |state, cx| state.request_images(images, cx)));
        }
        rows
    }

    fn tab(&self, section: Section, active: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let label = section.label();
        let tab = div()
            .id(match section {
                Section::Recent => ElementId::from("reaction-tab-recent"),
                Section::Custom => ElementId::from("reaction-tab-custom"),
                Section::Category(category) => ("reaction-tab", category as usize).into(),
            })
            .size(px(TAB_SIZE))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .when(active, |tab| tab.bg(theme::popup_hover()))
            .hover(|tab| tab.bg(theme::popup_hover()))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.jump_to(section, cx)));
        let color = if active {
            theme::accent_text()
        } else {
            theme::text_soft()
        };
        match section {
            Section::Recent => tab.child(icon(IconName::Clock, 15., color)),
            Section::Custom => tab.child(icon(IconName::Building2, 15., color)),
            Section::Category(category) => tab
                .text_size(px(15.))
                .font_family(theme::EMOJI_FONT_FAMILY)
                .child(emoticons::emoji_presentation(category.icon())),
        }
    }

    fn tabs(&self, cx: &mut Context<Self>) -> Div {
        let current = self.current_section();
        let tabs = sections(&self.rows)
            .into_iter()
            .map(|section| self.tab(section, current == Some(section), cx))
            .collect::<Vec<_>>();
        h_flex().gap(px(1.)).children(tabs)
    }
}

fn chunk_rows<T: AsRef<str>>(rows: &mut Vec<GridRow>, glyphs: &[T], next: &mut usize) {
    for chunk in glyphs.chunks(GRID_COLUMNS) {
        rows.push(GridRow::Cells {
            first: *next,
            glyphs: chunk
                .iter()
                .map(|glyph| glyph.as_ref().to_owned())
                .collect(),
        });
        *next += chunk.len();
    }
}

/// Recently used, the organization's own emoji, then the built-in emoji by category.
/// An empty section gets no header and so no tab.
fn browse_rows(
    recent: &[String],
    custom: &[String],
    categories: &[(emoji::Category, Vec<&str>)],
) -> Vec<GridRow> {
    let mut rows = Vec::new();
    let mut next = 0;
    let mut section = |section: Section, glyphs: &[&str]| {
        if !glyphs.is_empty() {
            rows.push(GridRow::Header(section));
            chunk_rows(&mut rows, glyphs, &mut next);
        }
    };
    section(
        Section::Recent,
        &recent.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    section(
        Section::Custom,
        &custom.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    for (category, glyphs) in categories {
        section(Section::Category(*category), glyphs);
    }
    rows
}

/// Only emoji Teams has a reaction for: the others cannot be sent as a reaction
/// in a chat, nor saved as a default reaction. This leaves out the flags.
fn reaction_categories() -> Vec<(emoji::Category, Vec<&'static str>)> {
    emoji::category::grouped()
        .into_iter()
        .map(|(category, glyphs)| {
            let glyphs = glyphs
                .into_iter()
                .filter(|glyph| chatsvc::emotion_key(glyph).is_some())
                .collect();
            (category, glyphs)
        })
        .collect()
}

fn result_rows(results: Vec<String>) -> Vec<GridRow> {
    let mut rows = Vec::new();
    chunk_rows(&mut rows, &results, &mut 0);
    rows
}

fn first_glyph(rows: &[GridRow]) -> Option<&str> {
    rows.iter().find_map(|row| match row {
        GridRow::Cells { glyphs, .. } => glyphs.first().map(String::as_str),
        GridRow::Header(_) => None,
    })
}

fn sections(rows: &[GridRow]) -> Vec<Section> {
    rows.iter()
        .filter_map(|row| match row {
            GridRow::Header(section) => Some(*section),
            GridRow::Cells { .. } => None,
        })
        .collect()
}

fn header_row(rows: &[GridRow], section: Section) -> Option<usize> {
    rows.iter().position(|row| *row == GridRow::Header(section))
}

/// How far the section at row `top` moved down from `old` to `new`, in rows.
fn rows_added_above(old: &[GridRow], new: &[GridRow], top: usize) -> isize {
    section_at(old, top)
        .and_then(|section| {
            Some(header_row(new, section)? as isize - header_row(old, section)? as isize)
        })
        .unwrap_or(0)
}

/// The section the given row belongs to: the last header at or above it.
fn section_at(rows: &[GridRow], row: usize) -> Option<Section> {
    let row = row.min(rows.len().checked_sub(1)?);
    rows[..=row].iter().rev().find_map(|row| match row {
        GridRow::Header(section) => Some(*section),
        GridRow::Cells { .. } => None,
    })
}

fn search_reactions(query: &str, recent: &[String], custom: &[String]) -> Vec<String> {
    emoji::suggestions(
        query.trim_matches(':'),
        recent,
        custom,
        GRID_COLUMNS * VISIBLE_ROWS,
        GRID_COLUMNS,
    )
    .into_iter()
    .map(|found| match found {
        emoji::Suggestion::BuiltIn(found) => found.glyph.to_owned(),
        emoji::Suggestion::Custom { key, .. } => key,
    })
    .collect()
}

impl Render for ReactionPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = if self.query.is_empty() {
            self.tabs(cx)
        } else {
            let empty = self.rows.is_empty();
            h_flex()
                .h(px(TAB_SIZE))
                .flex_none()
                .text_size(px(11.))
                .text_color(theme::text_muted())
                .child(
                    if empty && !self.customizing && self.app.read(cx).custom_emoji_loading() {
                        tr("new_chat.searching")
                    } else if empty {
                        tr("fun_picker.no_emoji_found")
                    } else {
                        tr("fun_picker.results")
                    },
                )
        };
        let quick = PICKER_QUICK
            .iter()
            .enumerate()
            .map(|(index, glyph)| {
                self.cell(
                    (*glyph).to_owned(),
                    ("reaction-picker-quick", index),
                    false,
                    cx,
                )
            })
            .collect::<Vec<_>>();
        let row_count = self.rows.len();
        v_flex()
            .w(px(PICKER_WIDTH))
            .gap(px(8.))
            .p(px(8.))
            .child(h_flex().gap(px(2.)).children(quick))
            .child(
                h_flex()
                    .gap(px(4.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .h(px(32.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .bg(theme::popup_hover())
                            .child(Input::new(&self.input).appearance(false).bordered(false)),
                    )
                    .children(self.customize_button(cx)),
            )
            .child(header)
            .child(
                div()
                    .w_full()
                    .h(px(ROW_HEIGHT * VISIBLE_ROWS as f32))
                    .flex_none()
                    .when(row_count > 0, |area| {
                        area.child(
                            uniform_list(
                                "reaction-grid",
                                row_count,
                                cx.processor(|this, range, _, cx| this.grid_rows(range, cx)),
                            )
                            .track_scroll(&self.scroll)
                            .size_full(),
                        )
                    }),
            )
            .children(self.tone_menu(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        GRID_COLUMNS, GridRow, Section, browse_rows, first_glyph, header_row, result_rows,
        rows_added_above, search_reactions, section_at, sections,
    };
    use crate::emoji::Category;

    fn owned(glyphs: &[&str]) -> Vec<String> {
        glyphs.iter().map(|glyph| (*glyph).to_owned()).collect()
    }

    fn cell_count(rows: &[GridRow]) -> usize {
        rows.iter()
            .map(|row| match row {
                GridRow::Cells { glyphs, .. } => glyphs.len(),
                GridRow::Header(_) => 0,
            })
            .sum()
    }

    #[test]
    fn browsing_shows_recent_custom_then_every_category_with_a_header() {
        let recent = owned(&["👍", "❤️"]);
        let custom = owned(&["party;0-demo-abc"]);
        let smileys: Vec<&str> = vec!["😀"; GRID_COLUMNS + 1];
        let categories = [
            (Category::Smileys, smileys),
            (Category::Animals, vec!["🐶"]),
        ];
        let rows = browse_rows(&recent, &custom, &categories);
        assert_eq!(
            sections(&rows),
            [
                Section::Recent,
                Section::Custom,
                Section::Category(Category::Smileys),
                Section::Category(Category::Animals),
            ]
        );
        assert_eq!(rows[0], GridRow::Header(Section::Recent));
        assert_eq!(
            rows[1],
            GridRow::Cells {
                first: 0,
                glyphs: recent.clone()
            }
        );
        let smileys = header_row(&rows, Section::Category(Category::Smileys)).unwrap();
        assert!(
            matches!(&rows[smileys + 1], GridRow::Cells { first: 3, glyphs } if glyphs.len() == GRID_COLUMNS)
        );
        assert!(
            matches!(&rows[smileys + 2], GridRow::Cells { first, glyphs } if *first == 3 + GRID_COLUMNS && glyphs.len() == 1)
        );
        assert_eq!(cell_count(&rows), 2 + 1 + GRID_COLUMNS + 1 + 1);
    }

    #[test]
    fn empty_sections_get_no_header_or_tab() {
        let rows = browse_rows(
            &[],
            &[],
            &[(Category::Food, vec!["🍇"]), (Category::Flags, vec![])],
        );
        assert_eq!(sections(&rows), [Section::Category(Category::Food)]);
        assert_eq!(header_row(&rows, Section::Custom), None);
    }

    #[test]
    fn the_top_row_names_its_section() {
        let recent = owned(&["👍"; GRID_COLUMNS * 2]);
        let rows = browse_rows(&recent, &[], &[(Category::People, vec!["👋"])]);
        assert_eq!(section_at(&rows, 0), Some(Section::Recent));
        assert_eq!(section_at(&rows, 2), Some(Section::Recent));
        assert_eq!(
            section_at(&rows, 3),
            Some(Section::Category(Category::People))
        );
        assert_eq!(
            section_at(&rows, 99),
            Some(Section::Category(Category::People))
        );
        assert_eq!(section_at(&[], 0), None);
    }

    #[test]
    fn search_results_have_no_headers_and_enter_takes_the_first() {
        let rows = result_rows(owned(&["😂", "🤣"]));
        assert!(sections(&rows).is_empty());
        assert_eq!(first_glyph(&rows), Some("😂"));
        assert_eq!(first_glyph(&result_rows(Vec::new())), None);
        let browse = browse_rows(&[], &[], &[(Category::Smileys, vec!["😀"])]);
        assert_eq!(first_glyph(&browse), Some("😀"));
    }

    #[test]
    fn browsing_offers_only_emoji_teams_can_send_as_a_reaction() {
        let rows = browse_rows(&[], &[], &super::reaction_categories());
        let glyphs: Vec<&str> = rows
            .iter()
            .flat_map(|row| match row {
                GridRow::Cells { glyphs, .. } => glyphs.iter().map(String::as_str).collect(),
                GridRow::Header(_) => Vec::new(),
            })
            .collect();
        assert!(glyphs.len() > 1000, "{}", glyphs.len());
        assert!(
            glyphs
                .iter()
                .all(|glyph| chatsvc::reaction_key(glyph).is_some())
        );
        assert!(glyphs.contains(&"👍") && glyphs.contains(&"😂"));
        let shown = sections(&rows);
        assert!(!shown.contains(&Section::Category(Category::Flags)));
        assert_eq!(shown.len(), Category::ALL.len() - 1);
    }

    #[test]
    fn custom_emoji_loading_keeps_the_place_of_the_section_in_view() {
        let categories = [
            (Category::Smileys, vec!["😂"; GRID_COLUMNS * 3]),
            (Category::People, vec!["👋"; GRID_COLUMNS * 3]),
        ];
        let before = browse_rows(&owned(&["👍"]), &[], &categories);
        let custom = owned(&["party;0-demo-a"; GRID_COLUMNS + 1]);
        let after = browse_rows(&owned(&["👍"]), &custom, &categories);
        let people = header_row(&before, Section::Category(Category::People)).unwrap();
        assert_eq!(rows_added_above(&before, &before, people + 1), 0);
        assert_eq!(rows_added_above(&before, &after, 0), 0);
        assert_eq!(rows_added_above(&before, &after, people + 1), 3);
        assert_eq!(rows_added_above(&after, &before, people + 4), -3);
        assert_eq!(rows_added_above(&[], &after, 5), 0);
    }

    #[test]
    fn every_tab_icon_is_offered_in_its_section() {
        for (category, glyphs) in super::reaction_categories() {
            if !glyphs.is_empty() {
                assert!(glyphs.contains(&category.icon()), "{category:?}");
            }
        }
    }

    #[test]
    fn search_by_name_returns_the_full_key_for_enter_and_never_matches_the_object_id() {
        let custom = ["party;0-demo-abc", "party-hat;0-demo-xyz"].map(str::to_owned);
        let hits = search_reactions(":PARTY:", &[], &custom);
        assert_eq!(hits[0], custom[0]);
        assert!(hits.contains(&custom[1]));
        assert!(hits.iter().any(|hit| chatsvc::custom_emoji(hit).is_none()));
        assert!(search_reactions("0-demo", &[], &custom).is_empty());
        assert!(search_reactions(":", &[], &custom).is_empty());
    }

    #[test]
    fn custom_matches_are_reachable_with_a_full_grid_of_builtin_hits() {
        let custom: Vec<_> = (0..50).map(|i| format!("team-{i};0-demo-{i}")).collect();
        let hits = search_reactions("a", &[], &custom);
        assert!(hits[..=GRID_COLUMNS].contains(&custom[0]));
        assert!(hits.contains(&custom[49]));
    }
}
