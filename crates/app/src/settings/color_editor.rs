//! Settings > Appearance > Theme: the mode, the theme cards and below them
//! the customizer. Only an own theme can change: its name, contrast,
//! roundness, icon size and one colour field per palette entry that matters
//! visually, for the variant chosen under "Editing" (the one on screen until
//! the user picks the other). A built-in theme offers Duplicate.
//! High contrast keeps its fixed colours and shows neither.

use app_base::format::decimal_label;
use app_base::ui_locale::tr_with;
use gpui_kit::assets::IconName;
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState, ColorSelect};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::rows::{Choice, caption, control_row, row, select_with_width, text_button, titled};
use super::theme_cards::{self, app_store, theme_name};
use crate::active_appearance::{self, ThemeNameError};
use crate::app_state::AppState;
use crate::appearance;
use crate::i18n::tr;
use crate::theme::{self, ColorField, ColorGroup, CustomTheme, Palette, Shade, ShadeOverrides};
use crate::views::widgets::icon;

const PICKER_WIDTH: f32 = 148.;
const FIELD_WIDTH: f32 = 240.;
const RESET_SIZE: f32 = 28.;
const RESET_ICON_SIZE: f32 = 14.;
const SWATCH_SIZE: f32 = 12.;
pub const EDITOR_TAG: &str = "settings/colors";
pub const TOGGLE_TAG: &str = "settings/colors/toggle";
pub const FIRST_PICKER_TAG: &str = "settings/colors/picker";

pub struct ColorEditor {
    app: Entity<AppState>,
    open: bool,
    pickers: Vec<(ColorField, Entity<ColorPickerState>)>,
    /// The palette the pickers last took, so they are only rewritten when it
    /// changes instead of on every frame.
    synced: Option<Palette>,
    /// The chosen own theme's name, made on first show.
    name: Option<Entity<InputState>>,
    /// The theme name the field last showed or saved.
    name_for: Option<String>,
    /// Why the typed name is not saved.
    name_error: Option<ThemeNameError>,
    /// The variant the customizer edits; `None` is the one on screen. Chosen
    /// here, so editing the other variant never changes the mode.
    editing: Option<Shade>,
    _subscriptions: Vec<Subscription>,
}

/// `0xrrggbb` of a picked colour; the picker's alpha is ignored.
fn hex_of(color: Hsla) -> u32 {
    let rgb = color.to_rgb();
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    (channel(rgb.r) << 16) | (channel(rgb.g) << 8) | channel(rgb.b)
}

fn scale_choices(
    app: &Entity<AppState>,
    steps: &[f32],
    current: f32,
    label: fn(f32) -> &'static str,
    choose: fn(f32, &std::sync::Arc<store::Store>, &mut App),
) -> Vec<Choice> {
    steps
        .iter()
        .map(|&step| {
            let app = app.clone();
            Choice::new(
                tr(label(step)),
                (step - current).abs() < f32::EPSILON,
                move |cx| choose(step, &app_store(&app, cx), cx),
            )
        })
        .collect()
}

/// Why a typed theme name is not saved, in words.
fn name_error_text(error: ThemeNameError) -> String {
    match error {
        ThemeNameError::Empty => tr("settings.appearance.themes.name_empty"),
        ThemeNameError::Invalid => tr_with(
            "settings.appearance.themes.name_invalid",
            &[("count", &theme::THEME_NAME_MAX.to_string())],
        ),
        ThemeNameError::Builtin => tr("settings.appearance.themes.name_builtin"),
        ThemeNameError::Taken => tr("settings.appearance.themes.name_taken"),
    }
}

fn base_palette(shade: Shade) -> Palette {
    *theme::scheme().palette(shade)
}

/// The scheme with the user's own colours but before the contrast step: what
/// the pickers show, so contrast never feeds back into a picked colour.
fn chosen_palette(overrides: &ShadeOverrides, shade: Shade) -> Palette {
    theme::resolve_palette(
        &base_palette(shade),
        &ShadeOverrides {
            colors: overrides.colors.clone(),
            contrast: 0,
        },
    )
}

impl ColorEditor {
    pub fn new(app: Entity<AppState>) -> Self {
        ColorEditor {
            app,
            open: false,
            pickers: Vec::new(),
            synced: None,
            name: None,
            name_for: None,
            name_error: None,
            editing: None,
            _subscriptions: Vec::new(),
        }
    }

    /// The variant the customizer edits.
    fn editing_shade(&self) -> Shade {
        match (self.editing, theme::shade()) {
            (_, Shade::HighContrast) => Shade::HighContrast,
            (Some(shade), _) => shade,
            (None, shown) => shown,
        }
    }

    /// The pickers are built on first open, so Settings opens as fast as before.
    fn ensure_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pickers.is_empty() {
            return;
        }
        let shade = self.editing_shade();
        let overrides = active_appearance::colors(cx)
            .shade(shade)
            .cloned()
            .unwrap_or_default();
        let palette = chosen_palette(&overrides, shade);
        let tab = active_appearance::picker_tab(cx);
        for &field in ColorField::ALL {
            let color = theme::color(field.get(&palette));
            // The hue a grey or black was picked with stays across reopening.
            let previous = active_appearance::picked_hsv(field, cx).unwrap_or_default();
            let picker = cx.new(|cx| {
                let mut picker = ColorPickerState::new(window, cx)
                    .previous_hsv(previous)
                    .default_value(color);
                picker.set_active_tab(tab, cx);
                picker
            });
            self._subscriptions.push(cx.subscribe_in(
                &picker,
                window,
                move |editor, picker, event: &ColorPickerEvent, _, cx| match event {
                    ColorPickerEvent::Change(Some(color)) => {
                        let hsv = picker.read(cx).hsv();
                        active_appearance::remember_picked_hsv(field, hsv, cx);
                        editor.set_color(field, Some(hex_of(*color)), true, cx);
                    }
                    ColorPickerEvent::TabChange(tab) => editor.remember_tab(*tab, cx),
                    ColorPickerEvent::Change(None) => {}
                },
            ));
            self.pickers.push((field, picker));
        }
    }

    /// The panel chosen in one picker becomes the one every picker opens with.
    fn remember_tab(&mut self, tab: usize, cx: &mut Context<Self>) {
        active_appearance::set_picker_tab(tab, &app_store(&self.app, cx), cx);
        for (_, picker) in &self.pickers {
            picker.update(cx, |picker, cx| picker.set_active_tab(tab, cx));
        }
    }

    /// Changes the edited variant of the chosen own theme. `live` edits (a
    /// picker drag) paint at once and save after a pause; buttons save at
    /// once. An unchanged result does nothing.
    fn edit(
        &mut self,
        live: bool,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ShadeOverrides),
    ) {
        let shade = self.editing_shade();
        let store = app_store(&self.app, cx);
        active_appearance::edit_selected(live, &store, cx, |theme| {
            if let Some(overrides) = theme.colors.shade_mut(shade) {
                change(overrides);
            }
        });
        cx.notify();
    }

    /// `None` or the scheme's own colour drops the override.
    fn set_color(
        &mut self,
        field: ColorField,
        value: Option<u32>,
        live: bool,
        cx: &mut Context<Self>,
    ) {
        let base = field.get(&base_palette(self.editing_shade()));
        self.edit(live, cx, |overrides| match value {
            Some(value) if value != base => {
                overrides.colors.insert(field, value);
            }
            _ => {
                overrides.colors.remove(&field);
            }
        });
    }

    /// Pickers follow the palette when it changes elsewhere: a reset, another
    /// scheme or the edited variant switching.
    fn sync_pickers(&mut self, palette: &Palette, window: &mut Window, cx: &mut Context<Self>) {
        if self.synced.as_ref() == Some(palette) {
            return;
        }
        self.synced = Some(*palette);
        for (field, picker) in &self.pickers {
            let value = field.get(palette);
            if picker.read(cx).value().map(hex_of) != Some(value) {
                picker.update(cx, |picker, cx| {
                    picker.set_value(theme::color(value), window, cx)
                });
            }
        }
    }

    fn contrast_row(&self, overrides: &ShadeOverrides, cx: &mut Context<Self>) -> Div {
        let contrast = overrides.contrast;
        let value = if contrast == 0 {
            tr("settings.appearance.colors.default")
        } else {
            format!("{contrast:+}")
        };
        let step = |id: &'static str, label: &'static str, tooltip: &'static str, delta: i8| {
            let limit = if delta < 0 {
                theme::CONTRAST_MIN
            } else {
                theme::CONTRAST_MAX
            };
            let button = text_button(id, label)
                .tooltip(move |window, cx| Tooltip::new(tr(tooltip)).build(window, cx));
            if contrast == limit {
                button.cursor_default().opacity(0.4).hover(|button| button)
            } else {
                button.on_click(cx.listener(move |editor, _, _, cx| {
                    editor.edit(false, cx, |overrides| {
                        overrides.set_contrast(overrides.contrast.saturating_add(delta))
                    });
                }))
            }
        };
        control_row(
            tr("settings.appearance.colors.contrast"),
            tr("settings.appearance.colors.contrast_detail"),
            h_flex()
                .flex_none()
                .gap(px(8.))
                .items_center()
                .child(step(
                    "settings-colors-contrast-lower",
                    "\u{2212}",
                    "settings.appearance.colors.contrast_lower",
                    -1,
                ))
                .child(
                    div()
                        .min_w(px(56.))
                        .text_center()
                        .text_size(px(13.))
                        .text_color(theme::text())
                        .child(value),
                )
                .child(step(
                    "settings-colors-contrast-higher",
                    "+",
                    "settings.appearance.colors.contrast_higher",
                    1,
                )),
        )
    }

    fn field_row(
        &self,
        field: ColorField,
        picker: &Entity<ColorPickerState>,
        chosen: &Palette,
        shown: &Palette,
        overridden: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let name = tr(&field.locale_key());
        let detail = if overridden {
            format!(
                "{} \u{b7} {}",
                theme::format_hex(field.get(chosen)),
                tr("settings.appearance.colors.custom")
            )
        } else {
            theme::format_hex(field.get(chosen))
        };
        let reset =
            div()
                .id(SharedString::from(format!(
                    "settings-colors-reset-{}",
                    field.key()
                )))
                .size(px(RESET_SIZE))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(theme::radius(6.))
                .when(overridden, |reset| {
                    reset
                        .cursor_pointer()
                        .hover(|reset| reset.bg(theme::popup_hover()))
                        .tooltip(|window, cx| {
                            Tooltip::new(tr("settings.appearance.colors.reset")).build(window, cx)
                        })
                        .on_click(cx.listener(move |editor, _, _, cx| {
                            editor.set_color(field, None, false, cx)
                        }))
                        .child(icon(IconName::Undo2, RESET_ICON_SIZE, theme::text_muted()))
                });
        row()
            .child(
                div()
                    .size(px(SWATCH_SIZE))
                    .flex_none()
                    .rounded_full()
                    .border_1()
                    .border_color(theme::border_strong())
                    .bg(theme::color(field.get(shown))),
            )
            .child(titled(name.clone(), detail, theme::text_muted()))
            .child(reset)
            .child(
                div()
                    .when(field == ColorField::ALL[0], |slot| {
                        slot.debug_selector(|| FIRST_PICKER_TAG.into())
                    })
                    .w(px(PICKER_WIDTH))
                    .flex_none()
                    .child(
                        ColorSelect::new(picker)
                            .small()
                            .tab_labels(
                                tr("settings.appearance.colors.picker_gradient"),
                                tr("settings.appearance.colors.picker_grid"),
                            )
                            .accessibility_label(name),
                    ),
            )
    }
}

impl ColorEditor {
    /// The name field, made on first use and set to the chosen own theme's
    /// name whenever another one is chosen.
    fn sync_name(&mut self, custom: &CustomTheme, window: &mut Window, cx: &mut Context<Self>) {
        let field = match &self.name {
            Some(field) => field.clone(),
            None => {
                let field = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(tr("settings.appearance.themes.name_placeholder"))
                        .validate(|text, _| text.chars().count() <= theme::THEME_NAME_MAX)
                });
                self._subscriptions.push(cx.subscribe_in(
                    &field,
                    window,
                    |editor, field, event: &InputEvent, window, cx| match event {
                        InputEvent::Change => {
                            let typed = field.read(cx).value().to_string();
                            let store = app_store(&editor.app, cx);
                            editor.name_error =
                                active_appearance::rename_selected(&typed, &store, cx).err();
                            if editor.name_error.is_none() {
                                editor.name_for =
                                    active_appearance::selected_custom(cx).map(|theme| theme.name);
                            }
                            cx.notify();
                        }
                        // A name that cannot be saved goes back to the saved one.
                        InputEvent::Blur | InputEvent::PressEnter { .. }
                            if editor.name_error.is_some() =>
                        {
                            editor.name_error = None;
                            editor.name_for = None;
                            editor.reset_name(window, cx);
                        }
                        _ => {}
                    },
                ));
                self.name = Some(field.clone());
                field
            }
        };
        if self.name_for.as_deref() != Some(custom.name.as_str()) {
            self.name_for = Some(custom.name.clone());
            self.name_error = None;
            let name = custom.name.clone();
            field.update(cx, |field, cx| field.set_value(name, window, cx));
        }
    }

    fn reset_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(custom) = active_appearance::selected_custom(cx) {
            self.sync_name(&custom, window, cx);
        }
    }

    fn duplicate_button(&self, cx: &App) -> Option<Stateful<Div>> {
        if !active_appearance::can_add_theme(cx) {
            return None;
        }
        let app = self.app.clone();
        Some(
            text_button(
                "settings-themes-duplicate",
                tr("settings.appearance.themes.duplicate"),
            )
            .on_click(move |_, _, cx| {
                let source = active_appearance::selected_theme(cx);
                let base = tr_with(
                    "settings.appearance.themes.copy_name",
                    &[("name", &theme_name(&source))],
                );
                active_appearance::duplicate_theme(&source, &base, &app_store(&app, cx), cx);
            }),
        )
    }

    /// A built-in theme cannot change: say so and offer Duplicate.
    fn builtin_rows(&self, cx: &App) -> Div {
        let detail = if active_appearance::can_add_theme(cx) {
            tr("settings.appearance.themes.builtin_locked")
        } else {
            tr_with(
                "settings.appearance.themes.save_full",
                &[("count", &theme::CUSTOM_THEMES_MAX.to_string())],
            )
        };
        control_row(
            tr("settings.appearance.themes.customize_title"),
            detail,
            h_flex().flex_none().children(self.duplicate_button(cx)),
        )
    }

    /// Name, Duplicate and Delete, which variant is edited, contrast,
    /// roundness and icon size of the chosen own theme.
    fn custom_rows(
        &mut self,
        custom: &CustomTheme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        self.sync_name(custom, window, cx);
        let name_field = self.name.clone().map(|field| {
            div()
                .w(px(FIELD_WIDTH))
                .flex_none()
                .child(Input::new(&field))
        });
        let error = self.name_error.map(|error| {
            row().pt_0().child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(theme::red_soft())
                    .child(name_error_text(error)),
            )
        });
        let editor = cx.entity().downgrade();
        let editing = theme_cards::segmented(
            "settings-themes-editing",
            tr("settings.appearance.themes.editing"),
            vec![
                (Shade::Light, tr("settings.appearance.theme_light")),
                (Shade::Dark, tr("settings.appearance.theme_dark")),
            ],
            self.editing_shade(),
            move |shade, cx| {
                let _ = editor.update(cx, |editor, cx| {
                    editor.editing = Some(shade);
                    cx.notify();
                });
            },
            window,
            cx,
        );
        let delete = {
            let (app, name) = (self.app.clone(), custom.name.clone());
            text_button(
                "settings-themes-delete",
                tr("settings.appearance.themes.delete"),
            )
            .text_color(theme::red_soft())
            .on_click(move |_, window, cx| {
                theme_cards::confirm_delete(app.clone(), name.clone(), window, cx)
            })
        };
        let corner_choices = scale_choices(
            &self.app,
            &appearance::CORNER_RADIUS_STEPS,
            custom.corner_radius,
            appearance::corner_radius_label_key,
            active_appearance::set_corner_radius,
        );
        let icon_choices = scale_choices(
            &self.app,
            &appearance::ICON_SIZE_STEPS,
            custom.icon_size,
            appearance::icon_size_label_key,
            active_appearance::set_icon_size,
        );
        let overrides = custom
            .colors
            .shade(self.editing_shade())
            .cloned()
            .unwrap_or_default();
        v_flex()
            .w_full()
            .child(control_row(
                tr("settings.appearance.themes.name"),
                "",
                h_flex().flex_none().children(name_field),
            ))
            .children(error)
            .child(
                row().pt_0().child(
                    h_flex()
                        .w_full()
                        .gap(px(8.))
                        .items_center()
                        .justify_end()
                        .children(self.duplicate_button(cx))
                        .child(delete),
                ),
            )
            .child(control_row(
                tr("settings.appearance.themes.editing"),
                tr("settings.appearance.themes.editing_detail"),
                editing,
            ))
            .child(self.contrast_row(&overrides, cx))
            .child(control_row(
                tr("settings.appearance.corner_radius.title"),
                tr("settings.appearance.corner_radius.detail"),
                select_with_width(
                    "settings-corner-radius",
                    tr(appearance::corner_radius_label_key(custom.corner_radius)),
                    FIELD_WIDTH,
                    false,
                    corner_choices,
                ),
            ))
            .child(control_row(
                tr("settings.appearance.icon_size.title"),
                tr("settings.appearance.icon_size.detail"),
                select_with_width(
                    "settings-icon-size",
                    tr(appearance::icon_size_label_key(custom.icon_size)),
                    FIELD_WIDTH,
                    false,
                    icon_choices,
                ),
            ))
    }
}

impl Render for ColorEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shade = theme::shade();
        let section = v_flex()
            .debug_selector(|| EDITOR_TAG.into())
            .w_full()
            .child(theme_cards::mode_row(&self.app, window, cx));
        if shade == Shade::HighContrast {
            return section.child(
                row().child(
                    div()
                        .flex_1()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(theme::text_muted())
                        .child(tr("settings.appearance.colors.detail_high_contrast")),
                ),
            );
        }
        let section = section.child(theme_cards::cards(&self.app, shade, window, cx));
        let Some(custom) = active_appearance::selected_custom(cx) else {
            self.open = false;
            return section.child(self.builtin_rows(cx));
        };
        let toggle = text_button(
            "settings-colors-toggle",
            if self.open {
                tr("settings.appearance.colors.done")
            } else {
                tr("settings.appearance.colors.customize")
            },
        )
        .debug_selector(|| TOGGLE_TAG.into())
        .on_click(cx.listener(|editor, _, window, cx| {
            editor.open = !editor.open;
            if editor.open {
                editor.ensure_pickers(window, cx);
            }
            cx.notify();
        }));
        let mut section = section
            .child(caption(tr("settings.appearance.themes.customize_caption")))
            .child(self.custom_rows(&custom, window, cx))
            .child(control_row(
                tr("settings.appearance.colors.title"),
                tr("settings.appearance.colors.detail"),
                toggle,
            ));
        if !self.open {
            return section;
        }
        let shade = self.editing_shade();
        let overrides = custom.colors.shade(shade).cloned().unwrap_or_default();
        let palette = theme::resolve_palette(&base_palette(shade), &overrides);
        let chosen = chosen_palette(&overrides, shade);
        self.sync_pickers(&chosen, window, cx);
        let ratio = theme::text_contrast(&palette);
        let warning = (ratio < theme::MIN_TEXT_CONTRAST).then(|| {
            row().child(
                div()
                    .flex_1()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(theme::amber())
                    .child(tr_with(
                        "settings.appearance.colors.low_contrast",
                        &[
                            ("ratio", &decimal_label(shown_ratio(ratio), 1)),
                            ("limit", &decimal_label(theme::MIN_TEXT_CONTRAST, 1)),
                        ],
                    )),
            )
        });
        section = section.children(warning);
        for group in ColorGroup::ALL {
            section = section.child(caption(tr(group.locale_key())));
            for (field, picker) in self
                .pickers
                .iter()
                .filter(|(field, _)| field.group() == group)
            {
                let overridden = overrides.colors.contains_key(field);
                section = section
                    .child(self.field_row(*field, picker, &chosen, &palette, overridden, cx));
            }
        }
        section
    }
}

/// One decimal, rounded down, so a failing 4.46 never reads as the 4.5 it misses.
fn shown_ratio(ratio: f64) -> f64 {
    (ratio * 10.).floor() / 10.
}

#[cfg(test)]
mod tests {
    use super::{hex_of, shown_ratio};
    use crate::theme;

    #[test]
    fn picked_colors_round_trip_to_hex() {
        for hex in [0x000000, 0xffffff, 0xce6a3b, 0x5b5fc7, 0x0f0f10] {
            assert_eq!(hex_of(theme::color(hex)), hex);
        }
    }

    #[test]
    fn a_failing_ratio_never_rounds_up_to_the_limit() {
        assert_eq!(shown_ratio(4.46), 4.4);
        assert_eq!(shown_ratio(4.49999), 4.4);
        assert_eq!(shown_ratio(1.0), 1.0);
    }
}
