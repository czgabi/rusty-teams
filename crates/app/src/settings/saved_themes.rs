//! Settings > Appearance > Themes: apply a built-in or saved look, save the
//! look on screen under a name, update or delete a saved one, and reset all
//! own colours. Dark and light each keep the theme chosen for them; choosing
//! one never changes the Theme setting. Built-in themes cannot be deleted;
//! saving an edited one makes a copy under a new name.

use app_base::ui_locale::tr_with;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::rows::{control_row, menu_select, row, text_button};
use crate::active_appearance::{self, ThemeNameError};
use crate::app_state::AppState;
use crate::appearance::ThemeChoice;
use crate::i18n::tr;
use crate::theme::{self, PRESETS, Preset, Shade, ThemeRef};

const SELECT_WIDTH: f32 = 240.;
const NAME_DIALOG_WIDTH: f32 = 380.;

fn shade_label(shade: Shade) -> String {
    if shade == Shade::Light {
        tr("settings.appearance.themes.light")
    } else {
        tr("settings.appearance.themes.dark")
    }
}

fn preset_name(preset: &Preset) -> String {
    tr(&preset.locale_key())
}

fn theme_name(theme: &ThemeRef) -> String {
    match theme {
        ThemeRef::Builtin(id) => Preset::by_id(id).map(preset_name).unwrap_or_default(),
        ThemeRef::Saved(name) => name.clone(),
    }
}

fn app_store(app: &Entity<AppState>, cx: &App) -> std::sync::Arc<store::Store> {
    app.read(cx).store.clone()
}

/// Why a typed theme name cannot be saved, in words.
fn name_error_text(error: ThemeNameError, name: &str) -> String {
    match error {
        ThemeNameError::Empty => tr("settings.appearance.themes.name_empty"),
        ThemeNameError::Invalid => tr_with(
            "settings.appearance.themes.name_invalid",
            &[("count", &theme::THEME_NAME_MAX.to_string())],
        ),
        ThemeNameError::Builtin => tr("settings.appearance.themes.name_builtin"),
        ThemeNameError::OtherShade(shade) => {
            let key = if shade == Shade::Light {
                "settings.appearance.themes.name_other_light"
            } else {
                "settings.appearance.themes.name_other_dark"
            };
            tr_with(key, &[("name", name)])
        }
        ThemeNameError::Full => tr_with(
            "settings.appearance.themes.save_full",
            &[("count", &theme::SAVED_THEMES_MAX.to_string())],
        ),
    }
}

/// "<theme> applies in light mode" and a button that switches there, when
/// the theme chosen last is made for the shade that is not shown.
fn applies_elsewhere_row(app: &Entity<AppState>, cx: &App) -> Option<Div> {
    let (chosen, shade) = active_appearance::applied_elsewhere(cx)?;
    let (caption_key, switch_key, choice) = if shade == Shade::Light {
        (
            "settings.appearance.themes.applies_light",
            "settings.appearance.themes.switch_light",
            ThemeChoice::Light,
        )
    } else {
        (
            "settings.appearance.themes.applies_dark",
            "settings.appearance.themes.switch_dark",
            ThemeChoice::Dark,
        )
    };
    let app = app.clone();
    Some(
        row().pt_0().child(
            h_flex()
                .w_full()
                .gap(px(8.))
                .items_center()
                .justify_end()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(theme::text_muted())
                        .child(tr_with(caption_key, &[("name", &theme_name(&chosen))])),
                )
                .child(
                    text_button("settings-themes-switch-shade", tr(switch_key)).on_click(
                        move |_, _, cx| {
                            let store = app_store(&app, cx);
                            active_appearance::set_theme(choice, &store, cx);
                        },
                    ),
                ),
        ),
    )
}

/// The theme select, Save, Save as new and Delete. The select shows the
/// theme of the shade on screen; the menu marks the themes of both shades.
pub fn themes_row(app: &Entity<AppState>, cx: &App) -> Div {
    let selected = active_appearance::shown_theme(cx);
    let chosen = active_appearance::selected_themes(cx);
    let modified = active_appearance::selected_theme_modified(cx);
    let saved = active_appearance::saved_themes(cx);
    let label = match &selected {
        Some(theme) if modified => tr_with(
            "settings.appearance.themes.edited",
            &[("name", &theme_name(theme))],
        ),
        Some(theme) => theme_name(theme),
        None => tr("settings.appearance.themes.choose"),
    };
    let full = saved.len() >= theme::SAVED_THEMES_MAX;
    let menu_app = app.clone();
    let select = menu_select("settings-themes", label, SELECT_WIDTH, false, move |menu| {
        let item = |theme: ThemeRef, label: String, menu: gpui_kit::component::menu::PopupMenu| {
            let app = menu_app.clone();
            let checked =
                chosen.dark.as_ref() == Some(&theme) || chosen.light.as_ref() == Some(&theme);
            menu.item(
                gpui_kit::component::menu::PopupMenuItem::new(label)
                    .checked(checked)
                    .on_click(move |_, _, cx| {
                        let store = app_store(&app, cx);
                        active_appearance::apply_theme(theme.clone(), &store, cx);
                    }),
            )
        };
        let mut menu = PRESETS.iter().fold(menu, |menu, preset| {
            let label = format!(
                "{} \u{b7} {}",
                preset_name(preset),
                shade_label(preset.shade)
            );
            item(ThemeRef::Builtin(preset.id), label, menu)
        });
        if !saved.is_empty() {
            menu = menu.separator();
        }
        saved.iter().fold(menu, |menu, theme| {
            let label = format!("{} \u{b7} {}", theme.name, shade_label(theme.shade));
            item(ThemeRef::Saved(theme.name.clone()), label, menu)
        })
    });
    let save = match &selected {
        // A saved theme updates in place; a built-in one is copied.
        Some(ThemeRef::Saved(name)) if modified => {
            let (app, name) = (app.clone(), name.clone());
            Some(
                text_button(
                    "settings-themes-save",
                    tr("settings.appearance.themes.save"),
                )
                .on_click(move |_, _, cx| {
                    let store = app_store(&app, cx);
                    active_appearance::save_theme(&name, &store, cx);
                    cx.refresh_windows();
                }),
            )
        }
        Some(ThemeRef::Builtin(id)) if modified && !full => {
            let app = app.clone();
            let suggested = Preset::by_id(id)
                .map(|preset| {
                    tr_with(
                        "settings.appearance.themes.copy_name",
                        &[("name", &preset_name(preset))],
                    )
                })
                .unwrap_or_default();
            Some(
                text_button(
                    "settings-themes-save",
                    tr("settings.appearance.themes.save"),
                )
                .on_click(move |_, window, cx| {
                    open_name_dialog(app.clone(), suggested.clone(), window, cx)
                }),
            )
        }
        _ => None,
    };
    let save_as = (!full).then(|| {
        let app = app.clone();
        text_button(
            "settings-themes-save-as",
            tr("settings.appearance.themes.save_as"),
        )
        .on_click(move |_, window, cx| open_name_dialog(app.clone(), String::new(), window, cx))
    });
    let delete = match &selected {
        Some(ThemeRef::Saved(name)) => {
            let (app, name) = (app.clone(), name.clone());
            Some(
                text_button(
                    "settings-themes-delete",
                    tr("settings.appearance.themes.delete"),
                )
                .text_color(theme::red_soft())
                .on_click(move |_, window, cx| {
                    confirm_delete(app.clone(), name.clone(), window, cx)
                }),
            )
        }
        _ => None,
    };
    let detail = if full {
        tr_with(
            "settings.appearance.themes.save_full",
            &[("count", &theme::SAVED_THEMES_MAX.to_string())],
        )
    } else {
        tr("settings.appearance.themes.detail")
    };
    let buttons: Vec<Stateful<Div>> = save.into_iter().chain(save_as).chain(delete).collect();
    let elsewhere = applies_elsewhere_row(app, cx);
    v_flex()
        .w_full()
        .child(control_row(
            tr("settings.appearance.themes.title"),
            detail,
            select,
        ))
        .when(!buttons.is_empty(), |column| {
            column.child(
                row().pt_0().child(
                    h_flex()
                        .w_full()
                        .flex_wrap()
                        .justify_end()
                        .gap(px(8.))
                        .children(buttons),
                ),
            )
        })
        .children(elsewhere)
}

/// "Reset to system default", behind a confirmation.
pub fn reset_button(app: &Entity<AppState>) -> Stateful<Div> {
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

fn confirm_delete(app: Entity<AppState>, name: String, window: &mut Window, cx: &mut App) {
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

struct ThemeNameForm {
    app: Entity<AppState>,
    name: Entity<InputState>,
    _subscription: Subscription,
}

impl ThemeNameForm {
    fn new(
        app: Entity<AppState>,
        suggested: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("settings.appearance.themes.name_placeholder"))
                .validate(|text, _| text.chars().count() <= theme::THEME_NAME_MAX)
                .default_value(suggested)
        });
        let subscription = cx.subscribe_in(
            &name,
            window,
            |form, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    if form.submit(cx) {
                        window.close_dialog(cx);
                    }
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            },
        );
        ThemeNameForm {
            app,
            name,
            _subscription: subscription,
        }
    }

    /// The cleaned name to save, or why it cannot be saved.
    fn checked_name(&self, cx: &App) -> Result<String, ThemeNameError> {
        active_appearance::check_theme_name(self.name.read(cx).value().as_str(), cx)
    }

    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        if self.checked_name(cx).is_err() {
            return false;
        }
        let name = self.name.read(cx).value().to_string();
        let store = app_store(&self.app, cx);
        let saved = active_appearance::save_theme(&name, &store, cx).is_some();
        if saved {
            cx.refresh_windows();
        }
        saved
    }
}

impl Render for ThemeNameForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self.name.read(cx).value().to_string();
        let themes = active_appearance::saved_themes(cx);
        let note = match self.checked_name(cx) {
            Ok(name) => theme::find_saved(&themes, &name).map(|theme| {
                (
                    tr_with(
                        "settings.appearance.themes.name_replaces",
                        &[("name", &theme.name)],
                    ),
                    theme::amber(),
                )
            }),
            Err(error) => {
                let existing = theme::clean_theme_name(&typed)
                    .and_then(|name| theme::find_saved(&themes, &name).map(|t| t.name.clone()))
                    .unwrap_or_default();
                // An empty field is where every new name starts, not a mistake.
                let color = if error == ThemeNameError::Empty {
                    theme::text_muted()
                } else {
                    theme::red_soft()
                };
                Some((name_error_text(error, &existing), color))
            }
        };
        v_flex()
            .gap(px(8.))
            .child(Input::new(&self.name))
            .when_some(note, |form, (text, color)| {
                form.child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(color)
                        .child(text),
                )
            })
    }
}

fn open_name_dialog(app: Entity<AppState>, suggested: String, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| ThemeNameForm::new(app, suggested, window, cx));
    let field = form.read(cx).name.clone();
    window.open_dialog(cx, move |dialog: Dialog, _, cx| {
        let submit_form = form.clone();
        let valid = form.read(cx).checked_name(cx).is_ok();
        let footer = DialogFooter::new()
            .child(
                Button::new("settings-themes-name-cancel")
                    .label(tr("common.cancel"))
                    .on_click(|_, window, cx| window.close_dialog(cx)),
            )
            .child(
                Button::new("settings-themes-name-save")
                    .primary()
                    .label(tr("common.save"))
                    .disabled(!valid)
                    .on_click(move |_, window, cx| {
                        if submit_form.update(cx, |form, cx| form.submit(cx)) {
                            window.close_dialog(cx);
                        }
                    }),
            );
        dialog
            .title(tr("settings.appearance.themes.name_title"))
            .w(px(NAME_DIALOG_WIDTH))
            .child(form.clone())
            .footer(footer)
    });
    window.defer(cx, move |window, cx| {
        field.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    });
}
