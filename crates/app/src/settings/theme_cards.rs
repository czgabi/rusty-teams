//! Settings > Appearance > Theme: the mode (light, dark, the system's or high
//! contrast) and one card per theme. A card previews the variant on screen;
//! choosing one applies both its variants. Built-in themes come first, then
//! the user's own. Cards and mode segments are radio buttons: focusable,
//! named, Enter or Space chooses.

use std::rc::Rc;

use app_base::ui_locale::tr_with;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::appearance::{PREVIEW_RADIUS, TILE_GAP, preview_frame, tile};
use super::rows::{ROW_INSET, text_button, titled};
use crate::active_appearance;
use crate::app_state::AppState;
use crate::appearance::ThemeChoice;
use crate::i18n::tr;
use crate::theme::{self, BUILTIN_THEMES, Look, Palette, Shade, ThemeRef};

/// The mode choices in the order they are shown.
const MODES: [(ThemeChoice, &str); 4] = [
    (ThemeChoice::Light, "settings.appearance.theme_light"),
    (ThemeChoice::Dark, "settings.appearance.theme_dark"),
    (
        ThemeChoice::FollowOperatingSystem,
        "settings.appearance.theme_system",
    ),
    (
        ThemeChoice::HighContrast,
        "settings.appearance.theme_high_contrast",
    ),
];

pub(super) fn app_store(app: &Entity<AppState>, cx: &App) -> std::sync::Arc<store::Store> {
    app.read(cx).store.clone()
}

/// The name a theme is shown with.
pub(super) fn theme_name(theme: &ThemeRef) -> String {
    match theme {
        ThemeRef::Builtin(id) => theme::BuiltinTheme::by_id(id)
            .map(active_appearance::builtin_name)
            .unwrap_or_default(),
        ThemeRef::Custom(name) => name.clone(),
    }
}

/// A focus handle that lives as long as the element with this id is drawn.
fn focus_handle(id: &str, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state(SharedString::from(format!("{id}/focus")), cx, |_, cx| {
            cx.focus_handle()
        })
        .read(cx)
        .clone()
}

/// Makes `element` a radio button named `label`: focusable, with a focus
/// ring of `ring`, Enter and Space click it.
fn radio_item(
    element: Stateful<Div>,
    label: SharedString,
    selected: bool,
    focus: &FocusHandle,
    ring: Hsla,
) -> Stateful<Div> {
    element
        .role(Role::RadioButton)
        .aria_label(label)
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .aria_selected(selected)
        .track_focus(focus)
        .focus_visible(move |style| style.border_color(ring))
}

/// A segmented control: one radio button per option in a named group. The
/// chosen segment takes the accent, so it shows in every variant.
pub(super) fn segmented<T: Copy + PartialEq + 'static>(
    id: &str,
    label: String,
    options: Vec<(T, String)>,
    current: T,
    choose: impl Fn(T, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let choose = Rc::new(choose);
    let segments: Vec<_> = options
        .into_iter()
        .enumerate()
        .map(|(ix, (option, text))| {
            let active = option == current;
            let segment_id = format!("{id}-{ix}");
            let focus = focus_handle(&segment_id, window, cx);
            let choose = choose.clone();
            let segment = div()
                .id(SharedString::from(segment_id))
                .h(px(28.))
                .px(px(12.))
                .flex()
                .flex_none()
                .items_center()
                .border_1()
                .border_color(transparent_black())
                .rounded(theme::radius(6.))
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .when(active, |segment| {
                    segment.bg(theme::accent()).text_color(theme::on_accent())
                })
                .when(!active, |segment| {
                    segment
                        .text_color(theme::text_muted())
                        .hover(|segment| segment.text_color(theme::text()))
                })
                .on_click(move |_, _, cx| {
                    if !active {
                        choose(option, cx);
                    }
                })
                .child(text.clone());
            radio_item(segment, text.into(), active, &focus, theme::text())
        })
        .collect();
    h_flex()
        .id(SharedString::from(id.to_owned()))
        .role(Role::RadioGroup)
        .aria_label(label)
        .flex_wrap()
        .gap(px(2.))
        .p(px(2.))
        .rounded(theme::radius(8.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface_raised())
        .children(segments)
}

/// Light, dark, the system's or high contrast, as one segmented control: every
/// state is visible and one click away, where a switch plus a "follow system"
/// toggle would hide that the switch does nothing while following. It sits
/// under its title so it fits the narrowest window in every language.
pub fn mode_row(app: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Div {
    let current = active_appearance::current(cx).theme;
    let options = MODES
        .iter()
        .map(|(choice, label)| (*choice, tr(label)))
        .collect();
    let app = app.clone();
    let control = segmented(
        "settings-mode",
        tr("settings.appearance.mode"),
        options,
        current,
        move |choice, cx| {
            let store = app_store(&app, cx);
            active_appearance::set_theme(choice, &store, cx);
        },
        window,
        cx,
    );
    v_flex()
        .w_full()
        .px(px(ROW_INSET))
        .py(px(12.))
        .gap(px(8.))
        .child(titled(
            tr("settings.appearance.mode"),
            tr("settings.appearance.mode_detail"),
            theme::text_muted(),
        ))
        .child(h_flex().child(control))
}

/// One card per theme under the title, with "Reset to default" beside the
/// title when anything differs from the default. `shade` is the variant the
/// cards preview.
pub fn cards(app: &Entity<AppState>, shade: Shade, window: &mut Window, cx: &mut App) -> Div {
    let selected = active_appearance::selected_theme(cx);
    let custom = active_appearance::custom_themes(cx);
    let themes: Vec<_> = BUILTIN_THEMES
        .iter()
        .map(|builtin| (ThemeRef::Builtin(builtin.id), builtin.look()))
        .chain(
            custom
                .iter()
                .map(|theme| (ThemeRef::Custom(theme.name.clone()), theme.look())),
        )
        .collect();
    let cards: Vec<_> = themes
        .into_iter()
        .map(|(theme, look)| {
            let app = app.clone();
            let chosen = theme == selected;
            let id = format!("settings-theme-card-{}", theme.key());
            let focus = focus_handle(&id, window, cx);
            let name = theme_name(&theme);
            let card = tile(
                SharedString::from(id),
                name.clone(),
                chosen,
                theme_preview(&palette_of(&look, shade), look.corner_radius),
            )
            .on_click(move |_, _, cx| {
                let store = app_store(&app, cx);
                active_appearance::select_theme(theme.clone(), &store, cx);
            });
            radio_item(card, name.into(), chosen, &focus, theme::accent())
        })
        .collect();
    let reset = active_appearance::differs_from_default(cx).then(|| reset_button(app));
    v_flex()
        .w_full()
        .px(px(ROW_INSET))
        .py(px(12.))
        .gap(px(12.))
        .child(
            h_flex()
                .w_full()
                .gap(px(12.))
                .items_center()
                .child(titled(
                    tr("settings.appearance.themes.title"),
                    tr("settings.appearance.themes.detail"),
                    theme::text_muted(),
                ))
                .children(reset),
        )
        .child(
            h_flex()
                .id("settings-theme-cards")
                .role(Role::RadioGroup)
                .aria_label(tr("settings.appearance.themes.title"))
                .w_full()
                .flex_wrap()
                .gap(px(TILE_GAP))
                .children(cards),
        )
}

/// The variant of `look` for `shade`, as it is painted.
pub(super) fn palette_of(look: &Look, shade: Shade) -> Palette {
    let base = look.scheme.palette(shade);
    look.colors
        .shade(shade)
        .map_or(*base, |overrides| theme::resolve_palette(base, overrides))
}

/// A tiny window in the theme's colours and roundness: rail, panel with a
/// title and a muted line, a message from someone else, an own message and
/// the accent.
fn theme_preview(palette: &Palette, roundness: f32) -> Div {
    let fill = |hex: u32| theme::color(hex);
    let radius = |designed: f32| px(designed * roundness);
    let line = |hex: u32, width: f32| {
        div()
            .w(px(width))
            .h(px(4.))
            .flex_none()
            .rounded(px(2.))
            .bg(fill(hex))
    };
    let bubble = |ground: u32, width: f32| {
        div()
            .w(px(width))
            .h(px(12.))
            .px(px(5.))
            .flex()
            .items_center()
            .rounded(radius(6.))
            .bg(fill(ground))
            .child(line(palette.foreground, width * 0.55))
    };
    preview_frame(fill(palette.background))
        .rounded(radius(PREVIEW_RADIUS))
        .child(
            h_flex()
                .size_full()
                .p(px(6.))
                .gap(px(6.))
                .child(
                    v_flex()
                        .w(px(14.))
                        .h_full()
                        .gap(px(4.))
                        .items_center()
                        .child(
                            div()
                                .size(px(10.))
                                .rounded(radius(3.))
                                .bg(fill(palette.surface_raised)),
                        )
                        .child(
                            div()
                                .size(px(10.))
                                .rounded(radius(3.))
                                .bg(fill(palette.accent)),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .h_full()
                        .p(px(8.))
                        .gap(px(5.))
                        .rounded(radius(6.))
                        .bg(fill(palette.surface))
                        .child(line(palette.foreground, 40.))
                        .child(line(palette.text_muted, 60.))
                        .child(h_flex().child(bubble(palette.bubble_other, 64.)))
                        .child(
                            h_flex()
                                .justify_end()
                                .child(bubble(palette.bubble_own, 52.)),
                        )
                        .child(
                            h_flex()
                                .justify_end()
                                .child(div().size(px(12.)).rounded_full().bg(fill(palette.accent))),
                        ),
                ),
        )
}

/// "Reset to default", behind a confirmation: the Rusty Teams theme with its
/// roundness and icon size and the default mode. Own themes stay.
fn reset_button(app: &Entity<AppState>) -> Stateful<Div> {
    let app = app.clone();
    text_button(
        "settings-colors-reset-default",
        tr("settings.appearance.colors.reset_default"),
    )
    .on_click(move |_, window, cx| {
        let app = app.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let app = app.clone();
            let cancel = Button::new("settings-colors-reset-cancel")
                .label(tr("common.cancel"))
                .on_click(|_, window, cx| window.close_dialog(cx));
            let reset = Button::new("settings-colors-reset-confirm")
                .label(tr("settings.appearance.colors.reset_default_confirm"))
                .danger()
                .on_click(move |_, window, cx| {
                    let store = app_store(&app, cx);
                    active_appearance::reset_to_default(&store, cx);
                    window.close_dialog(cx);
                });
            alert
                .title(tr("settings.appearance.colors.reset_default_title"))
                .description(tr("settings.appearance.colors.reset_default_detail"))
                .footer(DialogFooter::new().child(cancel).child(reset))
                .on_ok(|_, _, _| false)
        });
    })
}

/// Deletes an own theme after a confirmation.
pub fn confirm_delete(app: Entity<AppState>, name: String, window: &mut Window, cx: &mut App) {
    let title = tr_with(
        "settings.appearance.themes.delete_title",
        &[("name", &name)],
    );
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (app, name) = (app.clone(), name.clone());
        let cancel = Button::new("settings-themes-delete-cancel")
            .label(tr("common.cancel"))
            .on_click(|_, window, cx| window.close_dialog(cx));
        let delete = Button::new("settings-themes-delete-confirm")
            .label(tr("common.delete"))
            .danger()
            .on_click(move |_, window, cx| {
                let store = app_store(&app, cx);
                active_appearance::delete_theme(&name, &store, cx);
                window.close_dialog(cx);
                cx.refresh_windows();
            });
        alert
            .title(title.clone())
            .description(tr("settings.appearance.themes.delete_detail"))
            .footer(DialogFooter::new().child(cancel).child(delete))
            .on_ok(|_, _, _| false)
    });
}
