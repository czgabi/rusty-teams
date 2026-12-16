//! Confirms the new time of an event that was dragged on the hour grid. Nothing is saved before.

use std::rc::Rc;

use chatsvc::CalendarEvent;
use chrono::Local;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dialog::{Dialog, DialogFooter};
use gpui_kit::component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::series_scope::{note, scope_options, series_warnings};
use crate::app_state::AppState;
use crate::call::event_change::problem_text;
use crate::call::{EditScope, EditSubject, EventMove, LoadedEdit, move_label, series_move_problem};
use crate::i18n::tr;
use crate::theme;

const DIALOG_WIDTH: f32 = 420.;
const FIELD_GAP: f32 = 12.;
const TIME_LABEL_WIDTH: f32 = 64.;
const TEXT_SIZE: f32 = 13.;

enum Phase {
    /// The event is being read again from the server.
    Checking,
    Ready(Box<LoadedEdit>),
    Saving(Box<LoadedEdit>),
    /// Final: the drag has to be done again on what the calendar shows now.
    Failed(String),
}

struct EventTimeForm {
    state: Entity<AppState>,
    event: CalendarEvent,
    change: EventMove,
    scope: EditScope,
    phase: Phase,
    /// Puts the block back where the calendar has it.
    on_end: Rc<dyn Fn(&mut App)>,
}

impl EventTimeForm {
    fn new(
        state: Entity<AppState>,
        event: CalendarEvent,
        change: EventMove,
        on_end: Rc<dyn Fn(&mut App)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let loading = state.update(cx, |state, cx| state.load_event_for_edit(event.clone(), cx));
        cx.spawn(async move |this, cx| {
            let outcome = loading
                .await
                .unwrap_or_else(|_| Err(tr("calls.meeting.err_cancelled")));
            this.update(cx, |form, cx| form.loaded(outcome, cx)).ok();
        })
        .detach();
        EventTimeForm {
            state,
            event,
            change,
            scope: EditScope::default(),
            phase: Phase::Checking,
            on_end,
        }
    }

    fn loaded(&mut self, outcome: Result<LoadedEdit, String>, cx: &mut Context<Self>) {
        match outcome {
            Ok(loaded) => {
                let now = &loaded.event.event;
                if (now.start, now.end) == self.change.old {
                    self.phase = Phase::Ready(Box::new(loaded));
                } else {
                    self.state
                        .update(cx, |state, cx| state.refresh_calendar(cx));
                    self.fail(problem_text(&chatsvc::SaveError::Changed), cx);
                }
            }
            Err(message) => self.fail(message, cx),
        }
        cx.notify();
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        self.phase = Phase::Failed(message);
        self.end(cx);
        cx.notify();
    }

    /// Deferred: the calendar view that gets the call may be the one opening this dialog.
    fn end(&self, cx: &mut App) {
        let on_end = self.on_end.clone();
        cx.defer(move |cx| on_end(cx));
    }

    fn in_series(&self) -> bool {
        match &self.phase {
            Phase::Ready(loaded) | Phase::Saving(loaded) => loaded.series.is_some(),
            Phase::Checking => self.event.series,
            Phase::Failed(_) => false,
        }
    }

    fn chosen_series(&self) -> Option<&EditSubject> {
        match &self.phase {
            Phase::Ready(loaded) | Phase::Saving(loaded) => loaded
                .series
                .as_ref()
                .filter(|_| self.scope == EditScope::WholeSeries),
            Phase::Checking | Phase::Failed(_) => None,
        }
    }

    fn sends_updates(&self) -> bool {
        match &self.phase {
            Phase::Ready(loaded) | Phase::Saving(loaded) => loaded.subject(self.scope).invites,
            Phase::Checking | Phase::Failed(_) => false,
        }
    }

    /// Only a checked event is saved, and only once: the phase leaves `Ready` right here.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Ready(_)) {
            return;
        }
        let Phase::Ready(loaded) = std::mem::replace(&mut self.phase, Phase::Checking) else {
            return;
        };
        let (start, end) = self.change.new;
        let saved = self.state.update(cx, |state, cx| {
            state.change_event_time(&loaded, self.scope, start, end, cx)
        });
        self.phase = Phase::Saving(loaded);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = saved.await;
            this.update_in(cx, |form, window, cx| match outcome {
                Ok(Ok(())) => {
                    form.end(cx);
                    // Another dialog on top closes instead; this one can be closed by hand then.
                    form.phase = Phase::Checking;
                    cx.notify();
                    window.close_dialog(cx);
                }
                Ok(Err(failure)) => form.fail(failure.message, cx),
                Err(_) => form.fail(tr("calls.meeting.err_unclear"), cx),
            })
            .ok();
        })
        .detach();
    }

    fn footer(form: &Entity<Self>, cx: &App) -> DialogFooter {
        let this = form.read(cx);
        let (ready, saving) = (
            matches!(this.phase, Phase::Ready(_)),
            matches!(this.phase, Phase::Saving(_)),
        );
        let failed = matches!(this.phase, Phase::Failed(_));
        let (closing, submitting) = (form.clone(), form.clone());
        let save_label = if saving {
            tr("calls.meeting.saving")
        } else if this.sends_updates() {
            tr("calls.meeting.send_update")
        } else {
            tr("common.save")
        };
        DialogFooter::new()
            .child(
                Button::new("event-time-cancel")
                    .label(if failed {
                        tr("common.close")
                    } else {
                        tr("common.cancel")
                    })
                    .disabled(saving)
                    .on_click(move |_, window, cx| {
                        let on_end = closing.read(cx).on_end.clone();
                        on_end(cx);
                        window.close_dialog(cx);
                    }),
            )
            .when(!failed, |footer| {
                footer.child(
                    Button::new("event-time-save")
                        .primary()
                        .label(save_label)
                        .disabled(!ready)
                        .on_click(move |_, window, cx| {
                            submitting.update(cx, |form, cx| form.submit(window, cx))
                        }),
                )
            })
    }
}

impl Render for EventTimeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let time_row = |key: &str, moments: (_, _), color: Hsla| {
            h_flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex_none()
                        .w(px(TIME_LABEL_WIDTH))
                        .text_color(theme::text_muted())
                        .child(tr(key)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(color)
                        .child(move_label(moments.0, moments.1)),
                )
        };
        let failed = match &self.phase {
            Phase::Failed(message) => Some(message.clone()),
            _ => None,
        };
        let form = cx.entity();
        v_flex()
            .debug_selector(|| "event-time".into())
            .gap(px(FIELD_GAP))
            .text_size(px(TEXT_SIZE))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(self.event.subject.clone()),
            )
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(time_row(
                        "calls.meeting.time_before",
                        self.change.old,
                        theme::text_soft(),
                    ))
                    .child(time_row(
                        "calls.meeting.time_after",
                        self.change.new,
                        theme::text(),
                    )),
            )
            .when(self.in_series(), |body| {
                let problem = series_move_problem(&self.change, &Local);
                body.child(scope_options(
                    self.scope,
                    problem.as_ref().map(problem_text),
                    matches!(self.phase, Phase::Saving(_)),
                    move |scope, cx| {
                        form.update(cx, |form, cx| {
                            form.scope = scope;
                            cx.notify();
                        })
                    },
                ))
            })
            .when_some(self.chosen_series(), |body, series| {
                body.child(series_warnings(series))
            })
            .when(self.sends_updates(), |body| {
                body.child(note(tr("calls.meeting.update_goes_out")))
            })
            .when(matches!(self.phase, Phase::Checking), |body| {
                body.child(note(tr("calls.meeting.checking")))
            })
            .when_some(failed, |body, message| {
                body.child(div().text_color(theme::red_soft()).child(message))
            })
    }
}

/// `on_end` runs when the dialog is done with the block, saved or not. It can run twice.
pub fn open_event_time_dialog(
    state: Entity<AppState>,
    event: CalendarEvent,
    change: EventMove,
    on_end: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let form = cx.new(|cx| EventTimeForm::new(state, event, change, Rc::new(on_end), cx));
    window.open_dialog(cx, move |dialog: Dialog, _, cx| {
        let saving = matches!(form.read(cx).phase, Phase::Saving(_));
        let failed = matches!(form.read(cx).phase, Phase::Failed(_));
        let (cancelled, closed) = (form.clone(), form.clone());
        dialog
            .title(tr("calls.meeting.time_title"))
            .w(px(DIALOG_WIDTH))
            .close_button(!saving)
            .overlay_closable(false)
            .child(form.clone())
            .footer(EventTimeForm::footer(&form, cx))
            // Enter reaches this before the focused button, so it must never save.
            .on_ok(move |_, _, _| failed)
            .on_cancel(move |_, _, cx| !matches!(cancelled.read(cx).phase, Phase::Saving(_)))
            .on_close(move |_, _, cx| {
                let on_end = closed.read(cx).on_end.clone();
                on_end(cx);
            })
    });
}
