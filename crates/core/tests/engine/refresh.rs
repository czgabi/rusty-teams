use std::sync::Arc;

use teams_core::SyncConfig;

use super::common::*;
use super::sidebar::many_chats;

#[tokio::test]
async fn a_sync_that_starts_during_a_full_sync_waits_for_it() {
    let fake = Arc::new(Fake::default());
    *fake.chats.lock().unwrap() = many_chats(120);
    let engine = engine_with(&fake, SyncConfig::default());
    let (release, held) = tokio::sync::oneshot::channel();
    *fake.chats_gate.lock().unwrap() = Some(held);

    let (refreshed, synced) = tokio::join!(engine.refresh_sidebar_full(), async {
        let synced = async { engine.refresh_sidebar().await };
        let waiting = async {
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            // Only the held first page of the refresh was asked for: the timer's sync waits.
            assert_eq!(*fake.chat_page_calls.lock().unwrap(), 0);
            release.send(()).unwrap();
        };
        let (synced, ()) = tokio::join!(synced, waiting);
        synced
    });

    assert!(refreshed.unwrap().full_chat_refresh);
    // The waiting sync ran afterwards, on the list the refresh stored: all 120 chats stay.
    synced.unwrap();
    assert_eq!(engine.sidebar().unwrap().chats.len(), 120);
}
