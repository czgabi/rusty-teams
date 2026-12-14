//! The user's Refresh (F5, the "..." menu) and the refresh after a long sleep: the whole sync a
//! start runs, forced, plus a catch-up of the open conversation.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::engine::{SidebarSummary, SyncEngine};
use crate::error::{Error, Result};
use crate::remote::Remote;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshOutcome {
    Refreshed(SidebarSummary),
    /// Another refresh was still running; this one did nothing.
    AlreadyRunning,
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
    /// Re-syncs the chat list, teams and channels (all pages, not only the changed ones), the
    /// folders and channel layout, and fetches what is new in `open`. One at a time: a call while
    /// one runs returns `AlreadyRunning` at once. The first error is returned; the folders and the
    /// open conversation are still tried when the other one fails.
    pub async fn refresh_now(&self, open: Option<&str>) -> Result<RefreshOutcome> {
        let Some(_running) = RunningRefresh::take(&self.refresh_running) else {
            return Ok(RefreshOutcome::AlreadyRunning);
        };
        let summary = self.refresh_sidebar_full().await?;
        let folders = async {
            match self.folder_source {
                Some(_) => self.refresh_folders_with(true).await,
                None => Ok(()),
            }
        };
        let conversation = async {
            match open {
                // A conversation the store does not know (left, or not synced yet) has nothing
                // to catch up.
                Some(conversation_id) => match self.fetch_newer(conversation_id).await {
                    Ok(_) | Err(Error::UnknownConversation(_)) => Ok(()),
                    Err(error) => Err(error),
                },
                None => Ok(()),
            }
        };
        let (folders, conversation) = tokio::join!(folders, conversation);
        conversation?;
        folders?;
        Ok(RefreshOutcome::Refreshed(summary))
    }

    pub fn is_refreshing(&self) -> bool {
        self.refresh_running.load(Ordering::SeqCst)
    }
}
