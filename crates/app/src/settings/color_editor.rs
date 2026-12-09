//! Settings > Appearance > Custom colors: one colour field per palette entry
//! that matters visually, a contrast stepper and resets. Overrides belong to
//! the current shade (dark or light); high contrast keeps its fixed colours.

use app_base::format::decimal_label;
use app_base::ui_locale::tr_with;
use gpui_kit::assets::IconName;
use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState, ColorSelect};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::rows::{caption, control_row, row, text_button, titled};
use super::saved_themes;
use crate::active_appearance;
use crate::app_state::AppState;
use crate::i18n::tr;
use crate::theme::{self, ColorField, ColorGroup, Palette, Shade, ShadeOverrides};
use crate::views::widgets::icon;

const PICKER_WIDTH: f32 = 148.;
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
    _subscriptions: Vec<Subscription>,
}

/// `0xrrggbb` of a picked colour; the picker's alpha is ignored.
fn hex_of(color: Hsla) -> u32 {
    let rgb = color.to_rgb();
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    (channel(rgb.r) << 16) | (channel(rgb.g) << 8) | channel(rgb.b)
}

fn base_palette() -> Palette {
    *theme::scheme().palette(theme::shade())
}

/// The scheme with the user's own colours but before the contrast step: what
/// the pickers show, so contrast never feeds back into a picked colour.
fn chosen_palette(overrides: &ShadeOverrides) -> Palette {
    theme::resolve_palette(
        &base_palette(),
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
            _subscriptions: Vec::new(),
        }
    }

    /// The pickers are built on first open, so Settings opens as fast as before.
    fn ensure_pickers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.pickers.is_empty() {
            return;
        }
        let overrides = active_appearance::colors(cx)
            .shade(theme::shade())
            .cloned()
            .unwrap_or_default();
        let palette = chosen_palette(&overrides);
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
        let store = self.app.read(cx).store.clone();
        active_appearance::set_picker_tab(tab, &store, cx);
        for (_, picker) in &self.pickers {
            picker.update(cx, |picker, cx| picker.set_active_tab(tab, cx));
        }
    }

    /// Applies a change. `live` edits (a picker drag) paint at once and save
    /// after a pause; buttons save at once. An unchanged result does nothing.
    fn edit(
        &mut self,
        live: bool,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut ShadeOverrides),
    ) {
        let current = active_appearance::colors(cx);
        let mut colors = current.clone();
        let Some(overrides) = colors.shade_mut(theme::shade()) else {
            return;
        };
        change(overrides);
        if colors == current {
            return;
        }
        let store = self.app.read(cx).store.clone();
        if live {
            active_appearance::preview_colors(colors, &store, cx);
        } else {
            active_appearance::set_colors(colors, &store, cx);
        }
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
        let base = field.get(&base_palette());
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
    /// scheme or the shade switching.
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

impl Render for ColorEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editable = theme::shade() != Shade::HighContrast;
        let colors = active_appearance::colors(cx);
        let overrides = colors.shade(theme::shade()).cloned().unwrap_or_default();
        let detail = if editable {
            tr("settings.appearance.colors.detail")
        } else {
            tr("settings.appearance.colors.detail_high_contrast")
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
        let customized = active_appearance::differs_from_default(cx);
        let header = control_row(
            tr("settings.appearance.colors.title"),
            detail,
            h_flex()
                .flex_none()
                .gap(px(8.))
                .when(editable && customized, |slot| {
                    slot.child(saved_themes::reset_button(&self.app))
                })
                .when(editable, |slot| slot.child(toggle)),
        );
        let editor = v_flex()
            .debug_selector(|| EDITOR_TAG.into())
            .w_full()
            .when(editable, |editor| {
                editor.child(saved_themes::themes_row(&self.app, cx))
            })
            .child(header);
        if !(editable && self.open) {
            return editor;
        }
        let palette = theme::palette();
        let chosen = chosen_palette(&overrides);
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
        let mut editor = editor
            .child(self.contrast_row(&overrides, cx))
            .children(warning);
        for group in ColorGroup::ALL {
            editor = editor.child(caption(tr(group.locale_key())));
            for (field, picker) in self
                .pickers
                .iter()
                .filter(|(field, _)| field.group() == group)
            {
                let overridden = overrides.colors.contains_key(field);
                editor =
                    editor.child(self.field_row(*field, picker, &chosen, &palette, overridden, cx));
            }
        }
        editor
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
