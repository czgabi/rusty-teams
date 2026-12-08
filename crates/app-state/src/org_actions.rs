use app_base::orgs::{
    MAIN_WINDOW_PLACEMENT_KEY, OPEN_CONVERSATION_FLAG, Org, Orgs, REFUSED_ORG_FLAG,
    WINDOW_PLACEMENT_FLAG,
};
use gpui_kit::Context;

use crate::app_state::AppState;

impl AppState {
    pub(crate) fn take_org_list(&mut self, list: Vec<Org>) -> bool {
        if self.orgs.list == list {
            return false;
        }
        self.orgs.replace_list(list);
        self.save_orgs(&self.orgs);
        true
    }

    /// A guest org has no calendar for the account, like in Teams.
    pub fn calendar_available(&self) -> bool {
        self.orgs.active_guest().is_none()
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

    /// Restarts the app on `org`: its own cache opens at once and the backend signs in to its tenant.
    /// `open_conversation` opens that chat once the org has loaded.
    pub fn switch_org(
        &mut self,
        org: &Org,
        open_conversation: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.orgs.is_active(org) || self.refuse_restart_in_call(cx) {
            return;
        }
        // A switch the user asks for reports its own failure.
        self.org_restart_failure_shown = false;
        let mut next = self.orgs.clone();
        next.activate(org);
        let added =
            open_conversation.map(|conversation_id| (OPEN_CONVERSATION_FLAG, conversation_id));
        self.restart_on(next, added, cx);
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
        if self.call.is_some() {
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
        // Only Linux and macOS open the guest org's own sign-in before leaving it.
        let key = if cfg!(any(target_os = "linux", target_os = "macos")) {
            "notice.refused_org"
        } else {
            "notice.refused_org_no_sign_in"
        };
        let text = app_base::ui_locale::tr(key).replace("%{name}", &org.name);
        self.raise_notice(text, None, cx);
        true
    }

    /// The restart would end the call without hanging up, so a switch the user asks for waits for it.
    fn refuse_restart_in_call(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.in_call() {
            return false;
        }
        self.raise_notice(app_base::ui_locale::tr("notice.switch_org_in_call"), None, cx);
        true
    }

    fn restart_on(&mut self, next: Orgs, added: Option<(&str, &str)>, cx: &mut Context<Self>) {
        if !self.save_orgs(&next) {
            if !self.mode.demo {
                self.raise_restart_failure(&format!("{} not saved", app_base::orgs::ORGS_FILE), cx);
            }
            return;
        }
        let placement = self.store.meta(MAIN_WINDOW_PLACEMENT_KEY).ok().flatten();
        match std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .args(app_base::start_flags::current_restart_arguments(
                    &restart_flags(placement.as_deref(), added),
                ))
                .env(
                    app_base::updater::RELAUNCH_ENV,
                    std::process::id().to_string(),
                )
                .spawn()
        }) {
            Ok(_) => {
                self.orgs = next;
                cx.quit()
            }
            // The window still shows the old org, so the in-memory state keeps it too.
            Err(error) => {
                crate::diagnostics::record(format!("orgs: restart for the switch failed: {error}"));
                self.raise_restart_failure(&crate::notice::short_error(&error), cx);
            }
        }
    }

    fn raise_restart_failure(&mut self, detail: &str, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.org_restart_failure_shown, true) {
            return;
        }
        let text = app_base::ui_locale::tr("notice.generic_detail").replace("%{detail}", detail);
        self.raise_notice(text, None, cx);
    }

    fn save_orgs(&self, orgs: &Orgs) -> bool {
        if self.mode.demo {
            return false;
        }
        let saved = Orgs::path().map(|path| orgs.save(&path));
        if let Some(Err(error)) = &saved {
            crate::diagnostics::record(format!(
                "orgs: {} not saved: {error}",
                app_base::orgs::ORGS_FILE
            ));
        }
        matches!(saved, Some(Ok(())))
    }
}

/// The flags the restart adds: the window's placement, since the other org's cache has its own,
/// and `added`.
fn restart_flags<'a>(
    placement: Option<&'a str>,
    added: Option<(&'a str, &'a str)>,
) -> Vec<(&'a str, &'a str)> {
    placement
        .map(|placement| (WINDOW_PLACEMENT_FLAG, placement))
        .into_iter()
        .chain(added)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_carries_the_window_placement_and_the_chat_to_open() {
        assert_eq!(
            restart_flags(
                Some("maximized 0 0 1300 850"),
                Some((OPEN_CONVERSATION_FLAG, "19:x"))
            ),
            [
                (WINDOW_PLACEMENT_FLAG, "maximized 0 0 1300 850"),
                (OPEN_CONVERSATION_FLAG, "19:x"),
            ]
        );
        assert_eq!(
            restart_flags(None, Some((REFUSED_ORG_FLAG, "bbbb-02"))),
            [(REFUSED_ORG_FLAG, "bbbb-02")]
        );
        assert!(restart_flags(None, None).is_empty());
    }
}
