use std::ffi::OsString;
use std::time::Duration;

use app_base::autostart::AUTOSTART_FLAG;
use app_base::orgs::{
    HANDOVER_FLAG, HANDOVER_TIMEOUT, MAIN_WINDOW_PLACEMENT_KEY, OPEN_CONVERSATION_FLAG, Org, Orgs,
    REFUSED_ORG_FLAG, WINDOW_PLACEMENT_FLAG,
};
use gpui_kit::{App, Context, Global};

use crate::app_state::AppState;

/// How often the replaced process looks whether the new window painted.
const HANDOVER_POLL: Duration = Duration::from_millis(50);

/// Reads the main window's current placement as `--window-placement` text, including a move or
/// resize the cache has not saved yet. Set by the app, which owns the window.
pub struct LiveWindowPlacement(pub fn(&App) -> Option<String>);

impl Global for LiveWindowPlacement {}

impl AppState {
    pub(crate) fn take_org_list(&mut self, list: Vec<Org>) -> bool {
        if self.orgs.list == list {
            return false;
        }
        // During a handover orgs.json names the org the new process opened.
        if let Some(next) = &mut self.org_handover {
            next.replace_list(list.clone());
            let next = next.clone();
            self.save_orgs(&next);
            self.orgs.replace_list(list);
            return true;
        }
        self.orgs.replace_list(list);
        self.save_orgs(&self.orgs);
        true
    }

    /// A guest org has no calendar for the account, like in Teams.
    pub fn calendar_available(&self) -> bool {
        self.orgs.active_guest().is_none() && self.mode.capabilities().calendar()
    }

    /// Orgs to offer in the account menu; a single org needs no switcher, like Teams.
    pub fn switchable_orgs(&self) -> &[Org] {
        if self.orgs.list.len() > 1 {
            &self.orgs.list
        } else {
            &[]
        }
    }

    /// Chats with new messages in `org` since this window opened; zero for the open org.
    pub fn org_unread_count(&self, org: &Org) -> usize {
        self.org_unread.get(&org.id).map_or(0, |chats| chats.len())
    }

    /// Teams marks an org that needs the user to sign in again with a warning sign.
    pub fn org_needs_sign_in(&self, org: &Org) -> bool {
        !self.orgs.is_active(org)
            && (self.org_sign_in.contains(&org.id) || self.refused_org.as_deref() == Some(&org.id))
    }

    /// Whether any org in the switcher needs the user to sign in again.
    pub fn any_org_needs_sign_in(&self) -> bool {
        self.switchable_orgs()
            .iter()
            .any(|org| self.org_needs_sign_in(org))
    }

    /// Restarts the app on `org`: its own cache opens at once and the backend signs in to its tenant.
    /// `open_conversation` opens that chat once the org has loaded. `false` when no switch started,
    /// e.g. during a call or while a switch is already handing over.
    pub fn switch_org(
        &mut self,
        org: &Org,
        open_conversation: Option<&str>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.orgs.is_active(org) || self.refuse_restart_in_call(cx) {
            return false;
        }
        // A switch the user asks for reports its own failure.
        self.org_restart_failure_shown = false;
        let mut next = self.orgs.clone();
        next.activate(org);
        let added =
            open_conversation.map(|conversation_id| (OPEN_CONVERSATION_FLAG, conversation_id));
        self.restart_on(next, added, cx)
    }

    /// The banner's way out of a guest org that cannot connect, e.g. a sign-in the user cannot finish.
    pub fn leave_guest_org(&mut self, cx: &mut Context<Self>) {
        if self.orgs.active_guest().is_none() || self.refuse_restart_in_call(cx) {
            return;
        }
        self.org_restart_failure_shown = false;
        let mut next = self.orgs.clone();
        next.active = None;
        self.restart_on(next, None, cx);
    }

    /// Microsoft refused the open guest org's tokens (e.g. MFA there) and its sign-in did not bring new ones,
    /// or cannot be shown, so the window goes back to the home org and says so.
    /// A running call is not cut: the backend repeats the event, and the restart waits for the call to end.
    pub(crate) fn leave_refused_guest_org(&mut self, tenant_id: &str, cx: &mut Context<Self>) {
        if self.in_call() {
            return;
        }
        let mut next = self.orgs.clone();
        next.active = None;
        self.restart_on(next, Some((REFUSED_ORG_FLAG, tenant_id)), cx);
    }

    /// Shown after the restart from [`AppState::leave_refused_guest_org`].
    /// `false` while the org list does not know the org yet.
    pub(crate) fn announce_refused_org(&mut self, tenant_id: &str, cx: &mut Context<Self>) -> bool {
        let Some(org) = self.orgs.list.iter().find(|org| org.id == tenant_id) else {
            return false;
        };
        // Every platform opens the guest org's own sign-in before leaving it.
        let text = app_base::ui_locale::tr("notice.refused_org").replace("%{name}", &org.name);
        self.raise_notice(text, None, cx);
        true
    }

    /// The restart would end the call without hanging up, so a switch the user asks for waits for it.
    fn refuse_restart_in_call(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.in_call() {
            return false;
        }
        self.raise_notice(
            app_base::ui_locale::tr("notice.switch_org_in_call"),
            None,
            cx,
        );
        true
    }

    /// Starts the app on `next` and hands the window over: this process keeps showing its org until
    /// the new window painted (or [`HANDOVER_TIMEOUT`]) and quits then; drafts are saved on quit.
    /// The new process starts sign-in and sync once this one has exited. `false` when none started.
    fn restart_on(
        &mut self,
        next: Orgs,
        added: Option<(&str, &str)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.org_handover.is_some() {
            return false;
        }
        if !self.save_orgs(&next) {
            if !self.mode.demo {
                crate::diagnostics::record(format!(
                    "orgs: {} not saved for the switch",
                    app_base::orgs::ORGS_FILE
                ));
                self.raise_restart_failure(&next, cx);
            }
            return false;
        }
        // Also saved on quit, but a switch straight back can start before this process quits.
        self.save_last_view();
        let live = cx.try_global::<LiveWindowPlacement>().map(|live| live.0);
        let placement = live
            .and_then(|read| read(cx))
            .or_else(|| self.store.meta(MAIN_WINDOW_PLACEMENT_KEY).ok().flatten());
        let own_id = std::process::id().to_string();
        // A marker left by an earlier process with this id would end the handover at once.
        app_base::orgs::take_painted();
        let spawned = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .args(restart_arguments(
                    std::env::args_os().skip(1),
                    placement.as_deref(),
                    &own_id,
                    added,
                ))
                // An inherited relaunch id would make the new process wait for this one's exit
                // (or an older process) before it paints.
                .env_remove(app_base::updater::RELAUNCH_ENV)
                .spawn()
        });
        match spawned {
            Ok(child) => {
                self.org_handover = Some(next);
                self.await_handover(child, cx);
                true
            }
            // The window still shows the old org, so orgs.json goes back to it.
            Err(error) => {
                crate::diagnostics::record(format!("orgs: restart for the switch failed: {error}"));
                self.save_orgs(&self.orgs);
                self.raise_restart_failure(&next, cx);
                false
            }
        }
    }

    fn await_handover(&mut self, mut child: std::process::Child, cx: &mut Context<Self>) {
        let started = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(HANDOVER_POLL).await;
                let exited = child.try_wait().ok().flatten();
                let painted = app_base::orgs::take_painted();
                // A new process that ended unseen leaves this window on its org; one that is
                // still starting (or hidden in the tray) takes over after the timeout.
                let outcome = match exited {
                    _ if painted => Ok(()),
                    Some(status) => Err(status.to_string()),
                    None if started.elapsed() >= HANDOVER_TIMEOUT => Ok(()),
                    None => continue,
                };
                this.update(cx, |state, cx| match outcome {
                    // A call taken in this window during the handover would end with it, and
                    // the new process has no backend yet, so the switch is called off.
                    Ok(()) if state.in_call() => {
                        let _ = child.kill();
                        let _ = child.wait();
                        app_base::orgs::take_painted();
                        crate::diagnostics::record("orgs: switch called off for a call".to_owned());
                        state.handover_failed(cx);
                        state.refuse_restart_in_call(cx);
                    }
                    Ok(()) => cx.quit(),
                    Err(status) => {
                        crate::diagnostics::record(format!(
                            "orgs: the switched process ended early: {status}"
                        ));
                        let next = state.handover_failed(cx);
                        if let Some(next) = next {
                            state.raise_restart_failure(&next, cx);
                        }
                    }
                })
                .ok();
                return;
            }
        })
        .detach();
    }

    /// The new process is gone before it took over, so this one stays on its org and orgs.json
    /// names it again (with the org list as it is now). Returns the orgs the switch aimed at.
    fn handover_failed(&mut self, cx: &mut Context<Self>) -> Option<Orgs> {
        let next = self.org_handover.take();
        self.save_orgs(&self.orgs);
        cx.notify();
        next
    }

    /// Tells once that the switch to `next`'s org did not happen.
    fn raise_restart_failure(&mut self, next: &Orgs, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.org_restart_failure_shown, true) {
            return;
        }
        let text = match next.list.iter().find(|org| next.is_active(org)) {
            Some(org) => {
                app_base::ui_locale::tr("notice.switch_org_failed").replace("%{name}", &org.name)
            }
            None => app_base::ui_locale::tr("notice.generic_detail")
                .replace("%{detail}", app_base::orgs::ORGS_FILE),
        };
        self.raise_notice(text, None, cx);
    }

    fn save_orgs(&self, orgs: &Orgs) -> bool {
        if self.mode.demo {
            return false;
        }
        let saved = Orgs::path(&self.account).map(|path| orgs.save(&path));
        if let Some(Err(error)) = &saved {
            crate::diagnostics::record(format!(
                "orgs: {} not saved: {error}",
                app_base::orgs::ORGS_FILE
            ));
        }
        matches!(saved, Some(Ok(())))
    }
}

/// The arguments of the process a switch starts: this process's own without its one-shot flags and
/// `--autostart` (the window must show, not start hidden in the tray), plus the window's
/// placement, since the other org's cache has its own, this process's id for the handover, and
/// `added`.
fn restart_arguments(
    current: impl IntoIterator<Item = OsString>,
    placement: Option<&str>,
    own_id: &str,
    added: Option<(&str, &str)>,
) -> Vec<OsString> {
    let flags: Vec<(&str, &str)> = placement
        .map(|placement| (WINDOW_PLACEMENT_FLAG, placement))
        .into_iter()
        .chain([(HANDOVER_FLAG, own_id)])
        .chain(added)
        .collect();
    let current = current
        .into_iter()
        .filter(|argument| argument != AUTOSTART_FLAG);
    app_base::start_flags::restart_arguments(current, &flags)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    #[test]
    fn a_switch_shows_its_window_where_the_old_one_was() {
        let current = arguments(&[
            "--account",
            "work",
            AUTOSTART_FLAG,
            HANDOVER_FLAG,
            "1111",
            WINDOW_PLACEMENT_FLAG,
            "windowed 1 2 640 480",
            OPEN_CONVERSATION_FLAG,
            "19:old",
        ]);
        assert_eq!(
            restart_arguments(
                current,
                Some("maximized 0 0 1300 850"),
                "4242",
                Some((OPEN_CONVERSATION_FLAG, "19:new"))
            ),
            arguments(&[
                "--account",
                "work",
                WINDOW_PLACEMENT_FLAG,
                "maximized 0 0 1300 850",
                HANDOVER_FLAG,
                "4242",
                OPEN_CONVERSATION_FLAG,
                "19:new",
            ])
        );
    }
}

#[cfg(test)]
mod sign_in_tests {
    use std::sync::Arc;

    use gpui_kit::{AppContext as _, TestAppContext};
    use store::Store;

    use crate::app_state::{AppState, Mode};
    use crate::backend::BackendEvent;
    use crate::backend::ConnectionState;

    const GUEST: &str = "11111111-2222-3333-4444-555555555555";

    #[gpui_kit::test]
    fn an_org_that_refuses_its_session_is_marked_until_it_works_again(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let store = Arc::new(Store::open_in_memory().unwrap());
        let app = cx.update(|cx| cx.new(|_| AppState::new(store, Mode::default())));
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                let org = |id: &str, guest| app_base::orgs::Org {
                    id: id.into(),
                    name: id.into(),
                    guest,
                };
                state.orgs.list = vec![org("home", false), org(GUEST, true)];
                let guest = state.orgs.list[1].clone();
                assert!(!state.any_org_needs_sign_in());
                state.apply(
                    BackendEvent::OrgSignIn {
                        org_id: GUEST.into(),
                        needed: true,
                    },
                    cx,
                );
                assert!(state.org_needs_sign_in(&guest));
                assert!(state.any_org_needs_sign_in());
                state.apply(
                    BackendEvent::OrgSignIn {
                        org_id: GUEST.into(),
                        needed: false,
                    },
                    cx,
                );
                assert!(!state.any_org_needs_sign_in());
                // The guest org this start left because its sign-in was refused counts too,
                // and still does once the notice about it has been shown.
                state.refused_org = Some(GUEST.into());
                assert!(state.org_needs_sign_in(&guest));
                state.apply(BackendEvent::Connection(ConnectionState::Online), cx);
                assert!(state.refused_org.is_none());
                assert!(state.org_needs_sign_in(&guest));
                // The open org is never marked.
                state.orgs.active = Some(GUEST.into());
                assert!(!state.org_needs_sign_in(&guest));
            })
        });
    }
}
