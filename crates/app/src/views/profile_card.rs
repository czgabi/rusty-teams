use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use crate::i18n::{tr, tr_with};
use chrono::Utc;
use gpui_kit::assets::IconName;
use gpui_kit::base::{
    ElementExt as _, GlobalState, POPUP_PRIORITY, SelectableText, TextSelection,
    TextSelectionScopeId,
};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{WindowExt as _, h_flex, tooltip::Tooltip, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use teams_core::{OrgPerson, PROFILE_LINK_PREFIX, PersonProfile, WorkLocationKind};

use super::avatar::{person_avatar, with_presence};
use super::new_chat::Pick;
use super::new_meeting_dialog::open_new_meeting_with;
use super::widgets::icon;
use crate::app_state::{AppHandle, AppState};
use crate::data::{Presence, PresenceKind, presence_kind_of};
use crate::people::resolve_names;
use crate::presence_follow::{notify_when_available, turn_off_notifications};
use crate::profile_model::{
    COPIED_SHOWN, ContactKind, ContactRow, CopiedMark, StatusBox, contact_rows, has_organization,
    local_time_label, mailto_url, status_box, status_line, work_location_label,
};
use crate::profile_state::OverMenu;
use crate::theme::{self, ElevatedSurface as _};

const CARD_WIDTH: f32 = 340.;
const CARD_RADIUS: f32 = 10.;
const CARD_PADDING: f32 = 16.;
const CARD_GAP: f32 = 12.;
const CARD_MARGIN: f32 = 8.;
const CLICK_OFFSET: f32 = 4.;
/// Space between a menu row and the card opened next to it.
const BESIDE_MENU_GAP: f32 = 10.;
/// Key context of a card shown next to an open menu, so keystroke observers can tell an Escape that closes only the
/// card and leaves the menu open.
pub const PROFILE_CARD_OVER_MENU_CONTEXT: &str = "ProfileCardOverMenu";
const PHOTO_SIZE: f32 = 56.;
const PERSON_ROW_AVATAR: f32 = 22.;
const STATUS_LINES: usize = 3;
const REPORTS_MAX_HEIGHT: f32 = 168.;
const ACTION_HEIGHT: f32 = 30.;
const SKELETON_HEIGHT: f32 = 10.;
/// A press that moves less than this before release is a click, not a drag-select.
const CLICK_SLOP: f32 = 4.;

pub enum ProfileCardEvent {
    Close,
}

pub struct ProfileCard {
    app: Entity<AppState>,
    user_id: String,
    history: Vec<String>,
    anchor: Point<Pixels>,
    contact_open: bool,
    organization_open: bool,
    reports_open: bool,
    copied: CopiedMark,
    /// Set by a left press on selectable text, read by the card's own press
    /// handler further up the same event, which then lets the selection start.
    text_press: Rc<Cell<bool>>,
    /// Card text selects only within the card while it is open. The scope
    /// closes when the card is released, however it closes.
    selection_scope: TextSelectionScopeId,
    focus_handle: FocusHandle,
    /// The menu the card was opened next to (see [`open_profile_beside_menu`]); drawn above it.
    over_menu: Option<OverMenu>,
    /// Set when Escape closed the card, so focus goes back to the menu rather than the window.
    closed_by_escape: bool,
    _observation: Subscription,
}

impl EventEmitter<ProfileCardEvent> for ProfileCard {}

pub fn open_profile(user_id: &str, position: Point<Pixels>, cx: &mut App) {
    let Some(handle) = cx.try_global::<AppHandle>() else {
        return;
    };
    let (app, user_id) = (handle.0.clone(), user_id.to_owned());
    app.update(cx, |state, cx| {
        state.open_profile_card(&user_id, position, cx)
    });
}

/// Opens the card next to a (sub)menu drawn at `menu_bounds`, level with the picked row at `row_top`, and keeps the
/// menu open (see [`beside_menu_anchor`]). Escape on the card returns focus to `menu` while it is open.
pub fn open_profile_beside_menu(
    user_id: &str,
    row_top: Pixels,
    menu_bounds: Bounds<Pixels>,
    parent_bounds: Option<Bounds<Pixels>>,
    menu: OverMenu,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(handle) = cx.try_global::<AppHandle>() else {
        return;
    };
    let anchor = beside_menu_anchor(
        menu_bounds,
        parent_bounds,
        row_top,
        window.viewport_size().width,
    );
    let (app, user_id) = (handle.0.clone(), user_id.to_owned());
    app.update(cx, |state, cx| {
        state.open_profile_card_over(&user_id, anchor, Some(menu), cx)
    });
}

/// The card's anchor beside the menu's outer edge, its top level with the row: on the side away from the parent menu
/// (right when the submenu opened to the right of it, left when it flipped left), on the other side when it does not
/// fit there, and on the preferred side when it fits on neither (the card then snaps into the window). The card adds
/// `CLICK_OFFSET` to its anchor.
fn beside_menu_anchor(
    menu: Bounds<Pixels>,
    parent: Option<Bounds<Pixels>>,
    row_top: Pixels,
    viewport_width: Pixels,
) -> Point<Pixels> {
    let needed = px(BESIDE_MENU_GAP + CARD_WIDTH + CARD_MARGIN);
    let fits_right = viewport_width - menu.right() >= needed;
    let fits_left = menu.left() >= needed;
    let prefer_left = parent.is_some_and(|parent| parent.left() > menu.left());
    let left = if prefer_left {
        fits_left || !fits_right
    } else {
        !fits_right && fits_left
    };
    let x = if left {
        menu.left() - px(BESIDE_MENU_GAP + CARD_WIDTH)
    } else {
        menu.right() + px(BESIDE_MENU_GAP)
    };
    point(x - px(CLICK_OFFSET), row_top - px(CLICK_OFFSET))
}

/// `true` when the link was a profile link and has been handled.
pub fn open_profile_link(url: &str, position: Point<Pixels>, cx: &mut App) -> bool {
    match url.strip_prefix(PROFILE_LINK_PREFIX) {
        Some(user_id) => {
            open_profile(user_id, position, cx);
            true
        }
        None => false,
    }
}

pub fn opens_profile(element: Stateful<Div>, user_id: Option<&str>) -> Stateful<Div> {
    match user_id {
        Some(user_id) => {
            let user_id = user_id.to_owned();
            element.cursor_pointer().on_click(move |event, _, cx| {
                cx.stop_propagation();
                open_profile(&user_id, event.position(), cx)
            })
        }
        None => element,
    }
}

/// Opens a selection overlay scope for a card's text and closes it when the card is
/// released, which hands selection back to the chat and drops what the card selected.
fn open_card_selection<T: 'static>(
    window: &mut Window,
    cx: &mut Context<T>,
) -> TextSelectionScopeId {
    let scope = TextSelectionScopeId::new();
    window.open_selection_overlay(scope, cx);
    cx.on_release_in(window, move |_, window, cx| {
        window.close_selection_overlay(scope, cx)
    })
    .detach();
    scope
}

impl ProfileCard {
    pub fn new(
        app: Entity<AppState>,
        user_id: String,
        anchor: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        let observation = cx.observe(&app, |_, _, cx| cx.notify());
        let selection_scope = open_card_selection(window, cx);
        ProfileCard {
            app,
            user_id,
            history: Vec::new(),
            anchor,
            contact_open: true,
            organization_open: true,
            reports_open: false,
            copied: CopiedMark::default(),
            text_press: Rc::default(),
            selection_scope,
            focus_handle,
            over_menu: None,
            closed_by_escape: false,
            _observation: observation,
        }
    }

    /// Marks the card as opened next to `menu` (or not, with `None`): while that menu is open the card draws above
    /// it, and Escape closes only the card and hands focus back to the menu.
    pub fn set_over_menu(&mut self, menu: Option<OverMenu>, cx: &mut Context<Self>) {
        self.over_menu = menu;
        cx.notify();
    }

    fn open_menu(&self) -> Option<&OverMenu> {
        self.over_menu.as_ref().filter(|menu| menu.is_open())
    }

    /// Where focus goes once the card has closed: the menu it was opened next to, when Escape closed it and that
    /// menu is still open. `None` means the window's usual focus.
    pub fn focus_after_close(&self) -> Option<FocusHandle> {
        self.closed_by_escape
            .then(|| self.open_menu()?.focus.upgrade())
            .flatten()
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub fn move_to(&mut self, user_id: String, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        self.history.clear();
        self.anchor = anchor;
        self.show(user_id, false, cx);
    }

    fn show(&mut self, user_id: String, remember: bool, cx: &mut Context<Self>) {
        if remember {
            self.history
                .push(std::mem::replace(&mut self.user_id, user_id));
        } else {
            self.user_id = user_id;
        }
        self.reports_open = false;
        self.copied.clear();
        let id = self.user_id.clone();
        self.app.update(cx, |state, cx| {
            state.request_profile(&id, false, cx);
            state.request_avatars(vec![id.clone()], cx);
        });
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(previous) = self.history.pop() {
            self.show(previous, false, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.closed_by_escape = true;
            cx.emit(ProfileCardEvent::Close);
        }
    }

    pub fn selection_scope(&self) -> TextSelectionScopeId {
        self.selection_scope
    }

    /// The id carries the person, so the next profile shown in the card
    /// starts without the previous one's selection. `order` is the field's
    /// place top to bottom, so a drag between two fields selects only what
    /// lies between them.
    fn selectable(
        &self,
        element: Div,
        field: &str,
        order: u64,
        text: impl Into<SharedString>,
    ) -> Div {
        let id = ElementId::Name(format!("profile-{field}-{}", self.user_id).into());
        selectable_text(element, id, order, text.into(), &self.text_press)
    }

    fn display_name(&self, profile: Option<&PersonProfile>, cx: &App) -> String {
        profile
            .and_then(|profile| profile.display_name.clone())
            .or_else(|| {
                resolve_names(self.app.read(cx), std::slice::from_ref(&self.user_id))
                    .remove(&self.user_id)
            })
            .unwrap_or_else(|| tr("profile_card.unknown_person"))
    }

    fn presence(&self, profile: Option<&PersonProfile>, cx: &App) -> Presence {
        let directory = self.app.read(cx).directory.presence_of(&self.user_id);
        match (directory, profile.and_then(|profile| profile.availability)) {
            (Presence::Live(kind), _) if kind != PresenceKind::Unknown => directory,
            (_, Some(availability)) => Presence::Live(presence_kind_of(availability)),
            _ => directory,
        }
    }

    fn header(&self, profile: Option<&PersonProfile>, failed: bool, cx: &App) -> Div {
        let name = self.display_name(profile, cx);
        let presence = self.presence(profile, cx);
        let directory = &self.app.read(cx).directory;
        let photo = with_presence(
            person_avatar(directory, Some(&self.user_id), &name, PHOTO_SIZE),
            presence,
            PHOTO_SIZE,
            theme::surface_raised(),
        );
        let availability = directory.status_label(&self.user_id, presence);
        let local_time = profile.and_then(|profile| local_time_label(profile, Utc::now()));
        let subline = status_line(&availability, local_time.as_deref());
        let details = v_flex()
            .gap(px(1.))
            .children(profile.into_iter().flat_map(|profile| {
                [
                    ("job-title", 3, &profile.job_title),
                    ("department", 4, &profile.department),
                ]
                .into_iter()
                .filter_map(|(field, order, text)| Some((field, order, text.as_ref()?)))
                .filter(|(_, _, text)| !text.trim().is_empty())
                .map(|(field, order, text)| {
                    self.selectable(muted_line(), field, order, text.clone())
                })
                .collect::<Vec<_>>()
            }));
        let work_location = profile
            .and_then(|profile| profile.work_location)
            .map(|location| {
                let glyph = match location.kind {
                    WorkLocationKind::Office => IconName::Building2,
                    WorkLocationKind::Remote => IconName::House,
                };
                h_flex()
                    .gap(px(5.))
                    .items_center()
                    .child(icon(glyph, 13., theme::text_muted()))
                    .child(self.selectable(
                        muted_line(),
                        "work-location",
                        2,
                        work_location_label(location),
                    ))
            });
        let loading = profile.is_none() && !failed;
        h_flex().gap(px(12.)).items_center().child(photo).child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    self.selectable(
                        div()
                            .truncate()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text()),
                        "name",
                        0,
                        name,
                    ),
                )
                .when(!subline.is_empty(), |column| {
                    column.child(self.selectable(muted_line(), "status-line", 1, subline))
                })
                .children(work_location)
                .child(details)
                .when(loading, |column| column.child(skeleton(0.6))),
        )
    }

    fn status_box(&self, status: &StatusBox) -> AnyElement {
        let (background, foreground) = if status.out_of_office {
            (theme::amber().opacity(0.12), theme::amber())
        } else {
            (theme::surface(), theme::text_soft())
        };
        let full_text = status.text.clone();
        div()
            .id("profile-status")
            .w_full()
            .px(px(10.))
            .py(px(8.))
            .rounded(theme::radius(6.))
            .bg(background)
            .text_color(foreground)
            .text_size(px(12.))
            .line_height(relative(1.4))
            .child(self.selectable(
                div().line_clamp(STATUS_LINES).text_ellipsis(),
                "status",
                5,
                status.text.clone(),
            ))
            .tooltip(move |window, cx| Tooltip::new(full_text.clone()).build(window, cx))
            .into_any_element()
    }

    fn actions(&self, email: Option<String>, cx: &mut Context<Self>) -> Div {
        let is_me = self
            .app
            .read(cx)
            .directory
            .me
            .as_ref()
            .is_some_and(|me| me.user_id == self.user_id);
        let profile = self
            .app
            .read(cx)
            .profiles
            .get(&self.user_id)
            .and_then(|entry| entry.profile.clone());
        let name = self.display_name(profile.as_deref(), cx);
        let user_id = self.user_id.clone();
        let mail_email = email.clone();
        let invitee = Pick {
            user_id: user_id.clone(),
            name: name.clone(),
            mail: email,
            organization: None,
        };
        let chat_id = user_id.clone();
        let (video_id, audio_id) = (user_id.clone(), user_id.clone());
        let followed = self.app.read(cx).is_presence_followed(&user_id);
        let (follow_id, follow_name) = (user_id.clone(), name.clone());
        h_flex()
            .gap(px(8.))
            .when(!is_me, |row| {
                row.child(
                    action_button(
                        "profile-chat",
                        tr("common.chat"),
                        IconName::MessageSquare,
                        true,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let user_id = chat_id.clone();
                        this.app
                            .update(cx, |state, cx| state.open_chat_with(&user_id, cx));
                        cx.emit(ProfileCardEvent::Close);
                    })),
                )
                .child(
                    icon_action(
                        "profile-video-call",
                        IconName::Video,
                        video_call_tooltip(&name),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let user_id = video_id.clone();
                        this.app
                            .update(cx, |state, cx| state.call_person(&user_id, true, cx));
                        cx.emit(ProfileCardEvent::Close);
                    })),
                )
                .child(
                    icon_action(
                        "profile-audio-call",
                        IconName::Phone,
                        audio_call_tooltip(&name),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let user_id = audio_id.clone();
                        this.app
                            .update(cx, |state, cx| state.call_person(&user_id, false, cx));
                        cx.emit(ProfileCardEvent::Close);
                    })),
                )
                .child(
                    icon_action(
                        "profile-schedule-meeting",
                        IconName::Calendar,
                        tr("profile_card.schedule_meeting"),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        open_new_meeting_with(this.app.clone(), vec![invitee.clone()], window, cx);
                        cx.emit(ProfileCardEvent::Close);
                    })),
                )
                .child(
                    icon_action(
                        "profile-follow-presence",
                        if followed {
                            IconName::BellOff
                        } else {
                            IconName::BellRing
                        },
                        if followed {
                            turn_off_notifications()
                        } else {
                            notify_when_available()
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (user_id, name) = (follow_id.clone(), follow_name.clone());
                        this.app.update(cx, |state, cx| {
                            state.set_presence_followed(&user_id, &name, !followed, cx)
                        });
                    })),
                )
            })
            .when_some(mail_email, |row, address| {
                row.child(
                    icon_action("profile-email", IconName::Mail, tr("profile_card.email"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            app_base::open_link::open_url(cx, &mailto_url(&address));
                            cx.emit(ProfileCardEvent::Close);
                        })),
                )
            })
    }

    fn section_header(
        &self,
        id: &'static str,
        label: String,
        open: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        h_flex()
            .id(id)
            .gap(px(4.))
            .items_center()
            .cursor_pointer()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::text_muted())
            .child(icon(
                if open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                },
                14.,
                theme::text_muted(),
            ))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                match id {
                    "profile-contact-header" => this.contact_open = !this.contact_open,
                    _ => this.organization_open = !this.organization_open,
                }
                cx.notify();
            }))
    }

    fn contact_section(&self, rows: Vec<ContactRow>, cx: &mut Context<Self>) -> Div {
        let open = self.contact_open;
        v_flex()
            .gap(px(6.))
            .child(self.section_header(
                "profile-contact-header",
                tr("profile_card.contact"),
                open,
                cx,
            ))
            .when(open, |section| {
                section.children(
                    rows.into_iter()
                        .enumerate()
                        .map(|(index, row)| self.contact_row(index, row, cx)),
                )
            })
    }

    fn contact_row(&self, index: usize, row: ContactRow, cx: &mut Context<Self>) -> Stateful<Div> {
        let copied = self.copied.shows(&row);
        let glyph = if copied {
            IconName::Check
        } else {
            match row.kind {
                ContactKind::Email => IconName::Mail,
                ContactKind::WorkPhone => IconName::Phone,
                ContactKind::MobilePhone => IconName::Smartphone,
                ContactKind::Office => IconName::MapPin,
            }
        };
        let glyph_color = if copied {
            theme::green()
        } else {
            theme::text_muted()
        };
        let copyable = row.kind.copyable();
        let copy = row.clone();
        h_flex()
            .id(ElementId::Name(format!("profile-contact-{index}").into()))
            .gap(px(8.))
            .px(px(4.))
            .py(px(3.))
            .items_center()
            .rounded(theme::radius(6.))
            .child(icon(glyph, 14., glyph_color))
            .child(
                self.selectable(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.5))
                        .text_color(theme::text()),
                    &format!("contact-{index}"),
                    6 + index as u64,
                    row.value,
                ),
            )
            .when(copyable, |row| {
                row.cursor_pointer()
                    .hover(|row| row.bg(theme::row_hover()))
                    .tooltip(|window, cx| Tooltip::new(tr("app_menu.copy")).build(window, cx))
                    .on_click(cx.listener(move |this, event, window, cx| {
                        if copies_on_click(event, window, cx) {
                            this.copy_contact(copy.clone(), cx)
                        }
                    }))
            })
    }

    /// Copies a contact value as shown and swaps the row's icon for a check
    /// mark for `COPIED_SHOWN`. The timer holds only a weak handle, so a card
    /// closed meanwhile just ends it.
    fn copy_contact(&mut self, row: ContactRow, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(row.value.clone()));
        let token = self.copied.mark(row);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_SHOWN).await;
            this.update(cx, |card, cx| {
                if card.copied.expire(token) {
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn person_row(
        &self,
        id: String,
        person: &OrgPerson,
        caption: Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = person.display_name.clone().unwrap_or_default();
        let subtitle = caption
            .or_else(|| person.job_title.clone())
            .filter(|text| !text.is_empty());
        let target = person.id.clone();
        let directory = &self.app.read(cx).directory;
        h_flex()
            .id(ElementId::Name(id.into()))
            .gap(px(8.))
            .px(px(4.))
            .py(px(3.))
            .items_center()
            .rounded(theme::radius(6.))
            .cursor_pointer()
            .hover(|row| row.bg(theme::row_hover()))
            .child(person_avatar(
                directory,
                Some(&person.id),
                &name,
                PERSON_ROW_AVATAR,
            ))
            .child(
                div()
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(theme::text())
                    .child(name),
            )
            .children(
                subtitle.map(|text| div().flex_1().min_w_0().truncate().child(muted_text(text))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.show(target.clone(), true, cx)))
    }

    fn organization_section(&self, profile: &PersonProfile, cx: &mut Context<Self>) -> Div {
        let open = self.organization_open;
        let mut section = v_flex().gap(px(4.)).child(self.section_header(
            "profile-organization-header",
            tr("profile_card.organization"),
            open,
            cx,
        ));
        if !open {
            return section;
        }
        if let Some(manager) = &profile.manager {
            section = section.child(self.person_row(
                "profile-manager".to_owned(),
                manager,
                Some(tr("profile_card.manager")),
                cx,
            ));
        }
        let count = profile.direct_reports.len();
        if count > 0 {
            let label = match count {
                1 => tr("profile_card.one_direct_report"),
                count => tr_with(
                    "profile_card.direct_reports",
                    &[("count", &count.to_string())],
                ),
            };
            let reports_open = self.reports_open;
            section = section.child(
                h_flex()
                    .id("profile-reports-toggle")
                    .gap(px(4.))
                    .px(px(4.))
                    .py(px(3.))
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(12.5))
                    .text_color(theme::text_soft())
                    .child(label)
                    .child(icon(
                        if reports_open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        },
                        14.,
                        theme::text_muted(),
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reports_open = !this.reports_open;
                        cx.notify();
                    })),
            );
            if reports_open {
                let rows: Vec<Stateful<Div>> = profile
                    .direct_reports
                    .iter()
                    .enumerate()
                    .map(|(index, person)| {
                        self.person_row(format!("profile-report-{index}"), person, None, cx)
                    })
                    .collect();
                section = section.child(
                    v_flex()
                        .id("profile-reports")
                        .max_h(px(REPORTS_MAX_HEIGHT))
                        .overflow_y_scrollbar()
                        .children(rows),
                );
            }
        }
        section
    }

    fn loading_sections(&self) -> Div {
        v_flex()
            .gap(px(8.))
            .child(skeleton(1.))
            .child(skeleton(0.8))
            .child(skeleton(0.5))
    }

    fn failure(&self, cx: &mut Context<Self>) -> Div {
        h_flex()
            .gap(px(6.))
            .text_size(px(12.))
            .text_color(theme::red_soft())
            .child(tr("profile_card.load_failed"))
            .child(
                div()
                    .id("profile-retry")
                    .cursor_pointer()
                    .underline()
                    .text_color(theme::red_tint())
                    .child(tr("common.retry"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        let id = this.user_id.clone();
                        this.app
                            .update(cx, |state, cx| state.request_profile(&id, true, cx));
                    })),
            )
    }

    fn body(&self, entry_state: EntryState, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let EntryState { profile, failed } = entry_state;
        let mut parts: Vec<AnyElement> = Vec::new();
        let Some(profile) = profile else {
            parts.push(self.actions(None, cx).into_any_element());
            parts.push(if failed {
                self.failure(cx).into_any_element()
            } else {
                self.loading_sections().into_any_element()
            });
            return parts;
        };
        if let Some(status) = status_box(&profile) {
            parts.push(self.status_box(&status));
        }
        parts.push(self.actions(profile.email.clone(), cx).into_any_element());
        let rows = contact_rows(&profile);
        if !rows.is_empty() {
            parts.push(self.contact_section(rows, cx).into_any_element());
        }
        if has_organization(&profile) {
            parts.push(self.organization_section(&profile, cx).into_any_element());
        }
        if failed {
            parts.push(self.failure(cx).into_any_element());
        }
        parts
    }
}

struct EntryState {
    profile: Option<Arc<PersonProfile>>,
    failed: bool,
}

fn muted_text(text: String) -> Div {
    muted_style().child(text)
}

fn muted_style() -> Div {
    div().text_size(px(12.)).text_color(theme::text_muted())
}

fn muted_line() -> Div {
    muted_style().truncate()
}

/// Makes `element` show `text` as selectable text, copied with Ctrl+C like
/// message text. The inner box hugs the text, so the I-beam and a press that
/// starts a selection cover the text and not the blank space beside it.
fn selectable_text(
    element: Div,
    id: ElementId,
    order: u64,
    text: SharedString,
    press: &Rc<Cell<bool>>,
) -> Div {
    let press = press.clone();
    element.flex().child(
        div()
            .min_w_0()
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, _, _| press.set(true))
            .child(SelectableText::new(id, text).document_order(order)),
    )
}

/// The card's own left press. On its text the press goes on to the window
/// selection layer; anywhere else it must not start a selection.
fn card_press(text_press: Rc<Cell<bool>>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) {
    move |_, _, cx| {
        if text_press.take() {
            return;
        }
        GlobalState::suppress_text_selection(cx);
        cx.stop_propagation();
    }
}

/// A contact row copies its whole value only on a plain click, not at the end
/// of a drag that selected part of it.
fn copies_on_click(event: &ClickEvent, window: &mut Window, cx: &mut App) -> bool {
    is_plain_click(event) && TextSelection::selected_text(window, cx).is_empty()
}

/// A mouse click whose pointer stayed within `CLICK_SLOP`; keyboard and touch
/// clicks always count.
fn is_plain_click(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(click) => within_click_slop(click.down.position, click.up.position),
        _ => true,
    }
}

fn within_click_slop(down: Point<Pixels>, up: Point<Pixels>) -> bool {
    let (dx, dy) = (f32::from(up.x - down.x), f32::from(up.y - down.y));
    dx.hypot(dy) < CLICK_SLOP
}

fn skeleton(width_ratio: f32) -> Div {
    div()
        .h(px(SKELETON_HEIGHT))
        .w(relative(width_ratio))
        .rounded(theme::radius(4.))
        .bg(theme::popup_hover())
}

pub fn video_call_tooltip(name: &str) -> String {
    tr_with("profile_card.video_call_with", &[("name", name)])
}

pub fn audio_call_tooltip(name: &str) -> String {
    tr_with("profile_card.audio_call_with", &[("name", name)])
}

fn icon_action(id: &'static str, glyph: IconName, tooltip: String) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(ACTION_HEIGHT))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(theme::radius(6.))
        .cursor_pointer()
        .bg(theme::popup_hover())
        .hover(|button| button.opacity(0.9))
        .child(icon(glyph, 14., theme::text_soft()))
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
}

fn action_button(id: &'static str, label: String, glyph: IconName, filled: bool) -> Stateful<Div> {
    let (foreground, background) = if filled {
        (theme::on_accent(), theme::accent())
    } else {
        (theme::text_soft(), theme::popup_hover())
    };
    h_flex()
        .id(id)
        .h(px(ACTION_HEIGHT))
        .px(px(10.))
        .gap(px(6.))
        .items_center()
        .justify_center()
        .rounded(theme::radius(6.))
        .cursor_pointer()
        .bg(background)
        .text_color(foreground)
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .hover(|button| button.opacity(0.9))
        .child(icon(glyph, 14., foreground))
        .child(label)
}

impl Render for ProfileCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entry_state = self
            .app
            .read(cx)
            .profiles
            .get(&self.user_id)
            .map(|entry| EntryState {
                profile: entry.profile.clone(),
                failed: entry.failed,
            })
            .unwrap_or(EntryState {
                profile: None,
                failed: false,
            });
        let profile = entry_state.profile.clone();
        let header = self.header(profile.as_deref(), entry_state.failed, cx);
        let body = self.body(entry_state, cx);
        let back = (!self.history.is_empty()).then(|| {
            h_flex()
                .id("profile-back")
                .gap(px(4.))
                .items_center()
                .cursor_pointer()
                .text_size(px(12.))
                .text_color(theme::text_muted())
                .hover(|button| button.text_color(theme::text()))
                .child(icon(IconName::ArrowLeft, 14., theme::text_muted()))
                .child(tr("conversation.details.back"))
                .on_click(cx.listener(|this, _, _, cx| this.go_back(cx)))
        });
        let card = v_flex()
            .id("profile-card")
            .when(self.open_menu().is_some(), |card| {
                card.key_context(PROFILE_CARD_OVER_MENU_CONTEXT)
            })
            .track_focus(&self.focus_handle)
            .w(px(CARD_WIDTH))
            .p(px(CARD_PADDING))
            .gap(px(CARD_GAP))
            .rounded(theme::radius(CARD_RADIUS))
            .flyout_surface()
            .text_color(theme::text())
            .occlude()
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, card_press(self.text_press.clone()))
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .children(back)
            .child(header)
            .children(body);
        let offset = point(px(CLICK_OFFSET), px(CLICK_OFFSET));
        div()
            .id("profile-layer")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(ProfileCardEvent::Close)),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|_, _, _, cx| cx.emit(ProfileCardEvent::Close)),
            )
            .child(
                deferred(
                    anchored()
                        .position(self.anchor + offset)
                        .anchor(Anchor::TopLeft)
                        .snap_to_window_with_margin(px(CARD_MARGIN))
                        .child(card.text_selection_scope(self.selection_scope)),
                )
                // Next to an open menu the card draws above it (menus are popups).
                .with_priority(if self.open_menu().is_some() {
                    POPUP_PRIORITY + 10
                } else {
                    2
                }),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui_kit::base::{ElementExt as _, SelectableText, TextSelection, TextSelectionScopeId};
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{
        AnyWindowHandle, AppContext as _, Bounds, ClipboardItem, Context, Entity,
        InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Point, Render,
        StatefulInteractiveElement as _, Styled as _, TestAppContext, Window, WindowBounds,
        WindowOptions, div, point, px, size,
    };

    use super::{
        BESIDE_MENU_GAP, CARD_WIDTH, CLICK_OFFSET, audio_call_tooltip, beside_menu_anchor,
        card_press, copies_on_click, open_card_selection, selectable_text, video_call_tooltip,
        within_click_slop,
    };

    const VALUE: &str = "ann@example.com";

    const CHAT: &str = "chat message";

    /// Chat text with a card over it while the card is open.
    struct CardOverChat {
        card: Option<Entity<Card>>,
    }

    impl Render for CardOverChat {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(
                    div()
                        .absolute()
                        .top(px(60.))
                        .w(px(400.))
                        .child(SelectableText::new("chat", CHAT)),
                )
                .children(self.card.clone())
        }
    }

    /// A card with one copyable contact row and its own selection overlay.
    struct Card {
        press: Rc<Cell<bool>>,
        scope: TextSelectionScopeId,
    }

    impl Render for Card {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let row = div()
                .id("row")
                .w(px(300.))
                .on_click(|event, window, cx| {
                    if copies_on_click(event, window, cx) {
                        cx.write_to_clipboard(ClipboardItem::new_string(VALUE.to_owned()));
                    }
                })
                .child(selectable_text(
                    div(),
                    "value".into(),
                    0,
                    VALUE.into(),
                    &self.press,
                ));
            div()
                .id("card")
                .absolute()
                .top_0()
                .w(px(300.))
                .h(px(40.))
                .occlude()
                .on_mouse_down(MouseButton::Left, card_press(self.press.clone()))
                .child(row)
                .text_selection_scope(self.scope)
        }
    }

    /// Opens the window, then the card with its selection overlay, as the shell does.
    fn mount(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<CardOverChat>) {
        cx.update(gpui_kit::init);
        let (handle, view) = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Point::default(),
                    size: size(px(400.), px(100.)),
                })),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, |_, cx| cx.new(|_| CardOverChat { card: None }))
                .expect("open test window")
        });
        cx.update_window(handle, |_, window, cx| {
            view.update(cx, |this, cx| {
                this.card = Some(cx.new(|cx| Card {
                    press: Rc::default(),
                    scope: open_card_selection(window, cx),
                }));
            })
        })
        .unwrap();
        (handle, view)
    }

    /// Drags from `from` to `to` in the window and answers the selected text.
    fn drag_in(
        cx: &mut TestAppContext,
        handle: AnyWindowHandle,
        from: (f32, f32),
        to: (f32, f32),
    ) -> String {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.drag(point(px(from.0), px(from.1)), point(px(to.0), px(to.1)), cx);
            window.render_frame(cx);
            TextSelection::selected_text(window, cx)
        })
        .unwrap()
    }

    /// Drags from `from` to `to` and answers the selected text and the clipboard.
    fn drag(cx: &mut TestAppContext, from: (f32, f32), to: (f32, f32)) -> (String, Option<String>) {
        let (handle, _) = mount(cx);
        let selected = drag_in(cx, handle, from, to);
        let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
        (selected, clipboard)
    }

    #[gpui_kit::test]
    fn a_drag_inside_a_contact_value_selects_without_copying(cx: &mut TestAppContext) {
        let (selected, clipboard) = drag(cx, (2., 10.), (60., 10.));
        assert!(
            !selected.is_empty() && VALUE.starts_with(&selected),
            "{selected:?}"
        );
        assert_eq!(clipboard, None);
    }

    #[gpui_kit::test]
    fn a_click_on_a_contact_value_copies_all_of_it(cx: &mut TestAppContext) {
        let (selected, clipboard) = drag(cx, (20., 10.), (21., 11.));
        assert_eq!(selected, "");
        assert_eq!(clipboard.as_deref(), Some(VALUE));
    }

    #[gpui_kit::test]
    fn a_press_beside_short_text_selects_nothing(cx: &mut TestAppContext) {
        let (selected, _) = drag(cx, (280., 10.), (200., 68.));
        assert_eq!(selected, "");
    }

    #[gpui_kit::test]
    fn a_drag_from_card_text_selects_nothing_outside_the_card(cx: &mut TestAppContext) {
        let (selected, _) = drag(cx, (2., 10.), (60., 68.));
        assert!(
            !selected.is_empty() && VALUE.starts_with(&selected),
            "{selected:?}"
        );
    }

    #[gpui_kit::test]
    fn chat_text_selects_again_once_the_card_closes(cx: &mut TestAppContext) {
        let (handle, view) = mount(cx);
        assert!(!drag_in(cx, handle, (2., 10.), (60., 10.)).is_empty());
        // Dropping the card releases it, which closes its overlay scope.
        view.update(cx, |this, cx| {
            this.card = None;
            cx.notify();
        });
        let selected = drag_in(cx, handle, (2., 68.), (60., 68.));
        assert!(
            !selected.is_empty() && CHAT.starts_with(&selected),
            "{selected:?}"
        );
    }

    #[test]
    fn only_a_press_that_barely_moved_is_a_click() {
        let down = point(px(10.), px(10.));
        assert!(within_click_slop(down, down));
        assert!(within_click_slop(down, point(px(12.), px(12.))));
        assert!(!within_click_slop(down, point(px(14.), px(10.))));
        assert!(!within_click_slop(down, point(px(10.), px(4.))));
    }

    #[test]
    fn call_tooltips_use_the_teams_wording() {
        assert_eq!(video_call_tooltip("Ann"), "Start a video call with Ann");
        assert_eq!(audio_call_tooltip("Ann"), "Start an audio call with Ann");
    }

    #[test]
    fn card_beside_a_menu_goes_away_from_its_parent_when_it_fits() {
        let menu = Bounds::new(point(px(300.), px(150.)), size(px(240.), px(300.)));
        let row_top = px(200.);
        let parent_left = Bounds::new(point(px(60.), px(100.)), size(px(240.), px(300.)));
        let parent_right = Bounds::new(point(px(540.), px(100.)), size(px(240.), px(300.)));
        // Opened right of its parent, with room: the card starts right of the menu, level with the row.
        let right = beside_menu_anchor(menu, Some(parent_left), row_top, px(1400.));
        assert_eq!(right.x + px(CLICK_OFFSET), px(540. + BESIDE_MENU_GAP));
        assert_eq!(right.y + px(CLICK_OFFSET), row_top);
        // Flipped left of its parent: the card goes left even though the right has room, so it does not cover the
        // parent.
        let left = beside_menu_anchor(menu, Some(parent_right), row_top, px(1400.));
        assert_eq!(
            left.x + px(CLICK_OFFSET) + px(CARD_WIDTH),
            px(300. - BESIDE_MENU_GAP)
        );
        // No room on the preferred side: the other one.
        let near_edge = Bounds::new(point(px(420.), px(150.)), size(px(240.), px(300.)));
        let fallback = beside_menu_anchor(near_edge, Some(parent_left), row_top, px(800.));
        assert_eq!(
            fallback.x + px(CLICK_OFFSET) + px(CARD_WIDTH),
            px(420. - BESIDE_MENU_GAP)
        );
        // Room on neither side: the preferred side, and the card snaps into the window.
        let narrow = Bounds::new(point(px(100.), px(150.)), size(px(240.), px(300.)));
        let snapped = beside_menu_anchor(narrow, None, row_top, px(500.));
        assert_eq!(snapped.x + px(CLICK_OFFSET), px(340. + BESIDE_MENU_GAP));
    }
}
