//! What the user's Refresh (F5, the "..." menu) and the refresh after a long sleep report. The
//! app runs them: the sync loop's forced read of the chat list and the folders, plus a catch-up
//! of the open conversation.

use crate::engine::SidebarSummary;

/// What a refresh did. Each part runs even when another one failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefreshReport {
    /// `None` when the chat list sync failed.
    pub sidebar: Option<SidebarSummary>,
    /// The open conversation was fetched; false when none was asked, it is unknown here, or
    /// its fetch failed.
    pub conversation_fetched: bool,
    /// The first failure (chat list, then folders, then conversation), as text.
    pub failure: Option<String>,
}
