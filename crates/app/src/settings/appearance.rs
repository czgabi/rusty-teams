use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use super::color_editor::ColorEditor;
use super::rows::{Choice, ROW_INSET, caption, control_row, radio, select_with_width, titled};
use crate::active_appearance;
use crate::active_locale;
use crate::app_state::AppState;
use crate::i18n::tr;
use crate::theme;
use app_base::ui_locale::LocalePreference;

const TILE_WIDTH: f32 = 168.;
const TILE_PADDING: f32 = 8.;
pub(super) const TILE_GAP: f32 = 12.;
const TILE_RADIUS: f32 = 12.;
const PREVIEW_HEIGHT: f32 = 96.;
pub(super) const PREVIEW_RADIUS: f32 = TILE_RADIUS - TILE_PADDING;
/// The focus ring (`border_2`) sits inside the padding, so focus moves nothing.
const TILE_RING: f32 = 2.;
const LANGUAGE_SELECT_WIDTH: f32 = 240.;

fn language_label(pref: LocalePreference) -> String {
    match pref {
        LocalePreference::Auto => tr("settings.appearance.language.follow_system"),
        LocalePreference::Fixed(code) => app_base::ui_locale::native_name(code),
    }
}

pub fn render(app: &Entity<AppState>, colors: Option<&Entity<ColorEditor>>, cx: &App) -> Div {
    let current = active_appearance::current(cx);
    let locale_pref = active_locale::current_preference(cx);
    let mut preferences = vec![LocalePreference::Auto];
    preferences.extend(
        app_base::ui_locale::available_locales()
            .iter()
            .copied()
            .map(LocalePreference::Fixed),
    );
    let language_choices = preferences
        .into_iter()
        .map(|pref| {
            let app = app.clone();
            Choice::new(language_label(pref), pref == locale_pref, move |cx| {
                let store = app.read(cx).store.clone();
                active_locale::set_preference(pref, &store, cx);
            })
        })
        .collect();
    v_flex()
        .w_full()
        .child(caption(&tr("settings.caption.language")))
        .child(control_row(
            &tr("settings.appearance.language.title"),
            &tr("settings.appearance.language.detail"),
            select_with_width(
                "settings-language",
                language_label(locale_pref),
                LANGUAGE_SELECT_WIDTH,
                false,
                language_choices,
            ),
        ))
        .child(caption(tr("settings.caption.regional_format")))
        .children(super::regional::rows(app, cx))
        .child(caption(tr("settings.caption.theme")))
        .children(colors.cloned())
}

pub(super) fn tile(
    id: SharedString,
    label: impl Into<SharedString>,
    selected: bool,
    preview: Div,
) -> Stateful<Div> {
    v_flex()
        .id(id)
        .w(px(TILE_WIDTH))
        .flex_none()
        .border_2()
        .border_color(transparent_black())
        .p(px(TILE_PADDING - TILE_RING))
        .gap(px(TILE_PADDING))
        .rounded(theme::radius(TILE_RADIUS))
        .bg(theme::surface_raised())
        .cursor_pointer()
        .hover(|tile| tile.bg(theme::popup_hover()))
        .child(preview)
        .child(
            h_flex()
                .w_full()
                .px(px(TILE_PADDING / 2.))
                .pb(px(TILE_PADDING / 2.))
                .gap(px(TILE_PADDING))
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .text_color(theme::text())
                        .child(label.into()),
                )
                .child(radio(selected)),
        )
}

pub(super) fn preview_frame(background: Hsla) -> Div {
    div()
        .w_full()
        .h(px(PREVIEW_HEIGHT))
        .rounded(theme::radius(PREVIEW_RADIUS))
        .overflow_hidden()
        .bg(background)
}
