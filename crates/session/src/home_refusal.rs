//! The home account's refused session, account-wide: one quiet reload per refusal, then a mark
//! that only a renewed token of a refused scope (a sign-in) lifts.
use std::collections::HashSet;
use std::time::Duration;

use tokio::time::Instant;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Fine,
    /// One caller reloads the app tabs and waits for Teams web to renew the session.
    Reloading(Instant),
    /// The reload did not help: the user has to sign in again.
    NeedsSignIn,
}

/// What a caller whose home lookup was refused does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Turn {
    /// Reload the app tabs and wait for a token, then report with `reload_failed`.
    Reload,
    /// Another caller reloads: wait for it, then look once more.
    Wait,
    /// The reload already failed: only a sign-in helps.
    SignIn,
}

/// At most one quiet reload in this long, account-wide: when a tenant renews one scope but
/// keeps refusing another, each refusal would otherwise start an episode and a reload again.
pub(crate) const RELOAD_GAP: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Default)]
pub(crate) struct HomeRefusal {
    phase: Phase,
    /// When the last quiet reload began; survives the end of its episode.
    last_reload: Option<Instant>,
    /// The scopes refused since the session last worked. One of them finding a token again
    /// proves the session renews; an access token another scope still holds does not.
    scopes: HashSet<String>,
}

impl HomeRefusal {
    /// A home lookup of `scope` was refused for the whole account. A reload that outlived
    /// `reload_wait` (its caller stopped) counts as failed.
    pub(crate) fn refused(&mut self, scope: &str, now: Instant, reload_wait: Duration) -> Turn {
        self.scopes.insert(scope.to_owned());
        self.settle(now, reload_wait);
        match self.phase {
            Phase::Fine
                if self
                    .last_reload
                    .is_some_and(|last| now.duration_since(last) < RELOAD_GAP) =>
            {
                self.phase = Phase::NeedsSignIn;
                Turn::SignIn
            }
            Phase::Fine => {
                self.phase = Phase::Reloading(now);
                Turn::Reload
            }
            Phase::Reloading(_) => Turn::Wait,
            Phase::NeedsSignIn => Turn::SignIn,
        }
    }

    /// The reload itself begins now (its caller may have queued first): its wait counts from
    /// here.
    pub(crate) fn reload_started(&mut self, now: Instant) {
        if matches!(self.phase, Phase::Reloading(_)) {
            self.phase = Phase::Reloading(now);
        }
        self.last_reload = Some(now);
    }

    pub(crate) fn reload_failed(&mut self) {
        if matches!(self.phase, Phase::Reloading(_)) {
            self.phase = Phase::NeedsSignIn;
        }
    }

    /// `scope` found a token. Returns whether that ended a refusal: the session works again.
    pub(crate) fn token_found(&mut self, scope: &str) -> bool {
        if !self.scopes.contains(scope) {
            return false;
        }
        *self = HomeRefusal {
            last_reload: self.last_reload,
            ..HomeRefusal::default()
        };
        true
    }

    pub(crate) fn reloading(&mut self, now: Instant, reload_wait: Duration) -> bool {
        self.settle(now, reload_wait);
        matches!(self.phase, Phase::Reloading(_))
    }

    pub(crate) fn needs_sign_in(&mut self, now: Instant, reload_wait: Duration) -> bool {
        self.settle(now, reload_wait);
        self.phase == Phase::NeedsSignIn
    }

    fn settle(&mut self, now: Instant, reload_wait: Duration) {
        if let Phase::Reloading(since) = self.phase
            && now.duration_since(since) >= reload_wait
        {
            self.phase = Phase::NeedsSignIn;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(70);
    const IC3: &str = "https://ic3.teams.office.com/Teams.AccessAsUser.All";
    const GRAPH: &str = "https://graph.microsoft.com/User.Read";
    const RARE: &str = "https://outlook.office.com/Calendars.Read";

    #[tokio::test(start_paused = true)]
    async fn one_reload_per_refusal_however_many_scopes_are_refused() {
        let mut refusal = HomeRefusal::default();
        let now = Instant::now();
        assert_eq!(refusal.refused(IC3, now, WAIT), Turn::Reload);
        // Others wait for that reload instead of starting their own, and no one asks for a
        // sign-in before it ended.
        assert_eq!(refusal.refused(GRAPH, now, WAIT), Turn::Wait);
        assert!(refusal.reloading(now, WAIT));
        assert!(!refusal.needs_sign_in(now, WAIT));
        refusal.reload_failed();
        assert!(refusal.needs_sign_in(now, WAIT));
        assert_eq!(refusal.refused(RARE, now, WAIT), Turn::SignIn);
        assert_eq!(refusal.refused(IC3, now, WAIT), Turn::SignIn);
    }

    #[tokio::test(start_paused = true)]
    async fn a_refused_scope_that_renews_ends_the_refusal_for_every_scope() {
        let mut refusal = HomeRefusal::default();
        let now = Instant::now();
        refusal.refused(RARE, now, WAIT);
        refusal.refused(IC3, now, WAIT);
        refusal.reload_failed();
        // An access token Graph still holds proves nothing about the session.
        assert!(!refusal.token_found(GRAPH));
        assert!(refusal.needs_sign_in(now, WAIT));
        // IC3 renews after the sign-in: the rarely asked scope no longer holds the mark.
        assert!(refusal.token_found(IC3));
        assert!(!refusal.needs_sign_in(now, WAIT));
        assert!(!refusal.token_found(RARE));
        // The next refusal gets its own reload.
        assert_eq!(refusal.refused(RARE, now, WAIT), Turn::Reload);
    }

    #[tokio::test(start_paused = true)]
    async fn a_reload_that_worked_leaves_no_mark() {
        let mut refusal = HomeRefusal::default();
        let now = Instant::now();
        refusal.refused(IC3, now, WAIT);
        assert!(refusal.token_found(IC3));
        refusal.reload_failed();
        assert!(!refusal.needs_sign_in(now, WAIT));
    }

    #[tokio::test(start_paused = true)]
    async fn a_scope_that_keeps_being_refused_gets_no_new_reload_soon() {
        let mut refusal = HomeRefusal::default();
        let now = Instant::now();
        assert_eq!(refusal.refused(IC3, now, WAIT), Turn::Reload);
        refusal.reload_started(now);
        refusal.refused(GRAPH, now, WAIT);
        refusal.reload_failed();
        // Graph renews (the tenant refuses only IC3): the episode ends, but IC3's next refusal
        // asks for the sign-in without reloading again.
        assert!(refusal.token_found(GRAPH));
        let soon = now + Duration::from_secs(60);
        assert_eq!(refusal.refused(IC3, soon, WAIT), Turn::SignIn);
        assert!(refusal.needs_sign_in(soon, WAIT));
        assert!(refusal.token_found(IC3));
        assert_eq!(refusal.refused(IC3, now + RELOAD_GAP, WAIT), Turn::Reload);
    }

    #[tokio::test(start_paused = true)]
    async fn the_reload_wait_counts_from_when_the_reload_begins() {
        let mut refusal = HomeRefusal::default();
        let now = Instant::now();
        refusal.refused(IC3, now, WAIT);
        // Its caller queued for a while before reloading.
        let began = now + WAIT / 2;
        refusal.reload_started(began);
        assert!(refusal.reloading(now + WAIT, WAIT));
        assert!(refusal.needs_sign_in(began + WAIT, WAIT));
    }

    #[tokio::test(start_paused = true)]
    async fn a_reload_whose_caller_stopped_counts_as_failed() {
        let mut refusal = HomeRefusal::default();
        let now = Instant::now();
        refusal.refused(IC3, now, WAIT);
        assert!(!refusal.needs_sign_in(now + WAIT / 2, WAIT));
        assert!(refusal.needs_sign_in(now + WAIT, WAIT));
        assert!(!refusal.reloading(now + WAIT, WAIT));
    }
}
