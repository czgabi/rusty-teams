//! The user's Refresh (F5, the "..." menu) and the refresh after a long sleep: the whole sync a
//! start runs, forced, plus a catch-up of the open conversation.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::engine::{SidebarSummary, SyncEngine};
use crate::error::Error;
use crate::remote::Remote;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    Refreshed(RefreshReport),
    /// Another refresh was still running; this one did nothing.
    AlreadyRunning,
}

/// What a refresh did. Each part runs even when another one failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefreshReport {
    /// `None` when the chat list sync failed.
    pub sidebar: Option<SidebarSummary>,
    /// The open conversation was fetched; false when none was asked, it is unknown here, or
    /// its fetch failed.
    pub conversation_fetched: bool,
    /// The first failure (chat list, then conversation, then folders), as text.
    pub failure: Option<String>,
}

/// Held while a refresh runs; dropping it, also on an error or a cancel, lets the next one in.
struct RunningRefresh<'a>(&'a AtomicBool);

impl<'a> RunningRefresh<'a> {
    fn take(flag: &'a AtomicBool) -> Option<Self> {
        (!flag.swap(true, Ordering::SeqCst)).then_some(RunningRefresh(flag))
    }
}

impl Drop for RunningRefresh<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl<R: Remote> SyncEngine<R> {
    /// Re-syncs the chat list, teams and channels (all chat pages up to `chat_limit`, not only
    /// the changed ones), the folders and channel layout, and fetches what is new in `open`. One
    /// at a time: a call while one runs returns `AlreadyRunning` at once. A failing part does not
    /// stop the others; the report names the first failure.
    pub async fn refresh_now(&self, open: Option<&str>) -> RefreshOutcome {
        let Some(_running) = RunningRefresh::take(&self.refresh_running) else {
            return RefreshOutcome::AlreadyRunning;
        };
        let sidebar = self.refresh_sidebar_full().await;
        let folders = async {
            match self.folder_source {
                Some(_) => self.refresh_folders_with(true).await,
                None => Ok(()),
            }
        };
        let conversation = async {
            match open {
                Some(conversation_id) => match self.fetch_newer(conversation_id).await {
                    Ok(_) => Ok(true),
                    // A conversation the store does not know (left, or not synced yet) has
                    // nothing to catch up.
                    Err(Error::UnknownConversation(_)) => Ok(false),
                    Err(error) => Err(error),
                },
                None => Ok(false),
            }
        };
        let (folders, conversation) = tokio::join!(folders, conversation);
        let failure = [
            sidebar.as_ref().err(),
            conversation.as_ref().err(),
            folders.as_ref().err(),
        ]
        .into_iter()
        .flatten()
        .next()
        .map(ToString::to_string);
        RefreshOutcome::Refreshed(RefreshReport {
            sidebar: sidebar.ok(),
            conversation_fetched: conversation.unwrap_or(false),
            failure,
        })
    }

    pub fn is_refreshing(&self) -> bool {
        self.refresh_running.load(Ordering::SeqCst)
    }
}
