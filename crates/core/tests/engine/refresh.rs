use std::sync::Arc;

use teams_core::{RefreshOutcome, SyncConfig};

use super::common::*;
use super::folders::FakeFolders;
use super::sidebar::many_chats;

#[tokio::test]
async fn a_refresh_syncs_every_chat_page_the_folders_and_the_open_chat() {
    let fake = Arc::new(Fake::default());
    let source = FakeFolders::new();
    *fake.chats.lock().unwrap() = vec![chat(CHAT, Some("Planning"), 5, 5, ME, false)];
    let engine = engine_with(&fake, small_pages()).with_folder_source(source.clone());
    engine.refresh_sidebar().await.unwrap();
    engine.refresh_folders().await.unwrap();
    assert_eq!(*source.layout_reads.lock().unwrap(), 1);
    // Arrived while the laptop slept: no live event told the app.
    fake.set_chat_messages(numbered(3));

    let outcome = engine.refresh_now(Some(CHAT)).await.unwrap();

    let RefreshOutcome::Refreshed(summary) = outcome else {
        panic!("the refresh did not run: {outcome:?}");
    };
    assert!(summary.full_chat_refresh);
    assert!(summary.teams_refreshed);
    // Read again although the last read is within its 15 minutes.
    assert_eq!(*source.layout_reads.lock().unwrap(), 2);
    let stored = engine.open_conversation(CHAT).unwrap();
    assert_eq!(stored.len(), 3);
    assert!(!engine.is_refreshing());
}

#[tokio::test]
async fn a_second_refresh_while_one_runs_does_nothing_and_the_next_one_runs() {
    let fake = Arc::new(Fake::default());
    let source = FakeFolders::new();
    let engine = engine_with(&fake, SyncConfig::default()).with_folder_source(source.clone());
    let (release, held) = tokio::sync::oneshot::channel();
    *source.slow_read.lock().unwrap() = Some(held);

    let (first, second) = tokio::join!(engine.refresh_now(None), async {
        tokio::task::yield_now().await;
        assert!(engine.is_refreshing());
        let second = engine.refresh_now(None).await;
        release.send(()).unwrap();
        second
    });

    assert!(matches!(first.unwrap(), RefreshOutcome::Refreshed(_)));
    assert_eq!(second.unwrap(), RefreshOutcome::AlreadyRunning);
    assert!(!engine.is_refreshing());
    assert!(matches!(
        engine.refresh_now(None).await.unwrap(),
        RefreshOutcome::Refreshed(_)
    ));
}

#[tokio::test]
async fn a_failing_catch_up_is_the_result_and_frees_the_next_refresh() {
    let fake = Arc::new(Fake::default());
    let engine = chat_engine(&fake, small_pages()).await;
    *fake.chat_messages_fail.lock().unwrap() = true;

    assert!(engine.refresh_now(Some(CHAT)).await.is_err());
    assert!(!engine.is_refreshing());

    *fake.chat_messages_fail.lock().unwrap() = false;
    fake.set_chat_messages(numbered(2));
    assert!(matches!(
        engine.refresh_now(Some(CHAT)).await.unwrap(),
        RefreshOutcome::Refreshed(_)
    ));
    assert_eq!(engine.open_conversation(CHAT).unwrap().len(), 2);
}

#[tokio::test]
async fn a_refresh_without_a_folder_source_still_syncs_the_chats() {
    let fake = Arc::new(Fake::default());
    *fake.chats.lock().unwrap() = vec![chat(CHAT, Some("Planning"), 5, 5, ME, false)];
    let engine = engine_with(&fake, SyncConfig::default());

    assert!(matches!(
        engine.refresh_now(None).await.unwrap(),
        RefreshOutcome::Refreshed(_)
    ));
    assert_eq!(engine.sidebar().unwrap().chats.len(), 1);
}

#[tokio::test]
async fn a_sync_that_starts_during_a_refresh_waits_for_it() {
    let fake = Arc::new(Fake::default());
    *fake.chats.lock().unwrap() = many_chats(120);
    let engine = engine_with(&fake, SyncConfig::default());
    let (release, held) = tokio::sync::oneshot::channel();
    *fake.chats_gate.lock().unwrap() = Some(held);

    let (refreshed, synced) = tokio::join!(engine.refresh_now(None), async {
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

    let RefreshOutcome::Refreshed(summary) = refreshed.unwrap() else {
        panic!("the refresh did not run");
    };
    assert!(summary.full_chat_refresh);
    // The waiting sync ran afterwards, on the list the refresh stored: all 120 chats stay.
    synced.unwrap();
    assert_eq!(engine.sidebar().unwrap().chats.len(), 120);
}
