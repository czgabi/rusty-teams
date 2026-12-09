//! Settings > Appearance > Theme: the mode (light, dark, the system's or high
//! contrast) and one card per theme. A card previews the variant on screen;
//! choosing one applies both its variants. Built-in themes come first, then
//! the user's own.

use app_base::ui_locale::tr_with;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::DialogFooter;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::appearance::{TILE_GAP, preview_frame, tile};
use super::rows::{ROW_INSET, control_row, text_button, titled};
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

/// Light, dark, the system's or high contrast, as one segmented control: every
/// state is visible and one click away, where a switch plus a "follow system"
/// toggle would hide that the switch does nothing while following.
pub fn mode_row(app: &Entity<AppState>, cx: &App) -> Div {
    let current = active_appearance::current(cx).theme;
    let segments = MODES.map(|(choice, label)| {
        let active = choice == current;
        let app = app.clone();
        div()
            .id(SharedString::from(format!(
                "settings-mode-{}",
                choice.key()
            )))
            .h(px(28.))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded(theme::radius(6.))
            .text_size(px(13.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if active {
                theme::text()
            } else {
                theme::text_muted()
            })
            .when(active, |segment| segment.bg(theme::popup_hover()))
            .when(!active, |segment| {
                segment
                    .cursor_pointer()
                    .hover(|segment| segment.text_color(theme::text()))
                    .on_click(move |_, _, cx| {
                        let store = app_store(&app, cx);
                        active_appearance::set_theme(choice, &store, cx);
                    })
            })
            .child(tr(label))
    });
    control_row(
        tr("settings.appearance.mode"),
        tr("settings.appearance.mode_detail"),
        h_flex()
            .flex_none()
            .p(px(2.))
            .rounded(theme::radius(8.))
            .bg(theme::surface_raised())
            .children(segments),
    )
}

/// One card per theme, then "Reset to system default" when another theme is
/// chosen. `shade` is the variant the cards preview.
pub fn cards(app: &Entity<AppState>, shade: Shade, cx: &App) -> Div {
    let selected = active_appearance::selected_theme(cx);
    let custom = active_appearance::custom_themes(cx);
    let themes = BUILTIN_THEMES
        .iter()
        .map(|builtin| (ThemeRef::Builtin(builtin.id), builtin.look()))
        .chain(
            custom
                .iter()
                .map(|theme| (ThemeRef::Custom(theme.name.clone()), theme.look())),
        );
    let cards = themes.enumerate().map(|(ix, (theme, look))| {
        let app = app.clone();
        let chosen = theme == selected;
        tile(
            SharedString::from(format!("settings-theme-card-{ix}")),
            theme_name(&theme),
            chosen,
            theme_preview(&palette_of(&look, shade)),
        )
        .on_click(move |_, _, cx| {
            let store = app_store(&app, cx);
            active_appearance::select_theme(theme.clone(), &store, cx);
        })
    });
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
                .w_full()
                .flex_wrap()
                .gap(px(TILE_GAP))
                .children(cards),
        )
}

/// The variant of `look` for `shade`, as it is painted.
fn palette_of(look: &Look, shade: Shade) -> Palette {
    let base = look.scheme.palette(shade);
    look.colors
        .shade(shade)
        .map_or(*base, |overrides| theme::resolve_palette(base, overrides))
}

/// A tiny window: rail, panel with a title and a muted line, a message from
/// someone else, an own message and the accent.
fn theme_preview(palette: &Palette) -> Div {
    let fill = |hex: u32| theme::color(hex);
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
            .rounded(px(6.))
            .bg(fill(ground))
            .child(line(palette.foreground, width * 0.55))
    };
    preview_frame(fill(palette.background)).child(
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
                            .rounded(theme::radius(3.))
                            .bg(fill(palette.surface_raised)),
                    )
                    .child(
                        div()
                            .size(px(10.))
                            .rounded(theme::radius(3.))
                            .bg(fill(palette.accent)),
                    ),
            )
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .p(px(8.))
                    .gap(px(5.))
                    .rounded(theme::radius(6.))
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

/// "Reset to system default": back to the Rusty Teams theme. Nothing is lost,
/// own themes stay, so it needs no confirmation.
fn reset_button(app: &Entity<AppState>) -> Stateful<Div> {
    let app = app.clone();
    text_button(
        "settings-colors-reset-default",
        tr("settings.appearance.colors.reset_default"),
    )
    .on_click(move |_, _, cx| {
        let store = app_store(&app, cx);
        active_appearance::reset_to_default(&store, cx);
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
