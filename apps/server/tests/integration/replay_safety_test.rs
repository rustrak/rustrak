//! What keeps a replay whole when things cross or fail: its row and its
//! recording go together, a segment counts once, and one bad file does not
//! stop the rest.

use super::replay_ingest_test::{
    SNAPSHOT, Setup, arrived, items, post_envelope, segment_with, setup,
};
use actix_web::test;
use chrono::{Duration, Utc};
use rustrak::services::replay::{ReplaySegment, ReplayService, ReplayStore};
use serde_json::json;
use tokio::sync::oneshot;
use uuid::Uuid;

const NEXT: &str = r#"[{"type":3,"data":{},"timestamp":1797016021000}]"#;

/// The envelope a segment came in, sent to the server.
async fn send(s: &Setup, body: Vec<u8>) {
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let status = test::call_service(&app, post_envelope(s, body))
        .await
        .status();
    assert_eq!(status, 200);
}

/// Ingests a segment and stops it between its recording and its row, until
/// the sender speaks.
async fn held(
    s: &Setup,
    store: &ReplayStore,
    id: Uuid,
    number: u16,
) -> (oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let (event, recording) = items(id, number, NEXT);
    let (reached, at_row) = oneshot::channel();
    let (go, wait) = oneshot::channel::<()>();
    let (pool, store, project_id) = (s.db.pool.clone(), store.clone(), s.project_id);
    let ingest = tokio::spawn(async move {
        ReplayService::ingest(
            &pool,
            &store,
            project_id,
            Some(&id.to_string()),
            ReplaySegment {
                scrubber: None,
                event: Some(event.into()),
                recording: recording.into(),
                video: None,
            },
            &arrived(Utc::now()),
            async |_| Ok(()),
            async {
                reached.send(()).unwrap();
                wait.await.unwrap();
            },
        )
        .await
        .unwrap();
    });
    at_row.await.unwrap();
    (go, ingest)
}

#[actix_web::test]
async fn a_replay_deleted_while_a_segment_arrives_goes_whole() {
    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let id = Uuid::new_v4();
    send(&s, segment_with(id, 0, SNAPSHOT, json!({}))).await;
    let (go, ingest) = held(&s, &store, id, 1).await;

    let delete = tokio::spawn({
        let (pool, store, project_id) = (s.db.pool.clone(), store.clone(), s.project_id);
        async move { ReplayService::delete(&pool, &store, project_id, id).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    go.send(()).unwrap();
    ingest.await.unwrap();
    delete.await.unwrap().unwrap();

    let row = ReplayService::get(&s.db.pool, s.project_id, id).await;
    assert!(row.is_err(), "listed, with no recording left to play");
    assert!(store.segments(s.project_id, id).await.is_err());
}

/// An old file with no row can be about to get it: from the retry of the
/// segment whose row was never written.
#[actix_web::test]
async fn the_sweep_spares_a_file_whose_row_is_being_written() {
    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let id = Uuid::new_v4();
    store
        .append(s.project_id, id, 0, NEXT.into(), None)
        .await
        .unwrap();
    let (go, ingest) = held(&s, &store, id, 0).await;

    let sweep = tokio::spawn({
        let (pool, store) = (s.db.pool.clone(), store.clone());
        async move { ReplayService::sweep_files(&pool, &store, Utc::now() + Duration::hours(2)).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    go.send(()).unwrap();
    ingest.await.unwrap();

    assert_eq!(sweep.await.unwrap().unwrap(), 0);
    ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert!(store.segments(s.project_id, id).await.is_ok());
}

/// The row of segment 1 was never written, and later ones were: each resent
/// segment is told apart by its number, not by how many there are.
#[actix_web::test]
async fn a_resent_segment_only_adds_what_was_missing() {
    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let id = Uuid::new_v4();
    let urls = |url: &str| json!({ "urls": [url] });
    send(&s, segment_with(id, 0, SNAPSHOT, urls("/first"))).await;
    store
        .append(s.project_id, id, 1, NEXT.into(), None)
        .await
        .unwrap();
    send(&s, segment_with(id, 2, NEXT, urls("/third"))).await;

    send(&s, segment_with(id, 0, SNAPSHOT, urls("/first"))).await;
    let count_urls = || async {
        let replay = ReplayService::get(&s.db.pool, s.project_id, id)
            .await
            .unwrap();
        (replay.segment_count, replay.count_urls)
    };
    assert_eq!(count_urls().await, (2, 2), "segment 0 was stored already");

    send(&s, segment_with(id, 1, NEXT, urls("/second"))).await;
    assert_eq!(count_urls().await, (3, 3), "segment 1 was not");
}

/// A directory where a file should be: nothing can remove or read it as one.
fn unusable(s: &Setup, id: Uuid) {
    std::fs::create_dir_all(
        s.config
            .replay_storage_path
            .join(s.project_id.to_string())
            .join(id.simple().to_string())
            .join("in the way"),
    )
    .unwrap();
}

#[actix_web::test]
async fn a_file_that_cannot_be_removed_does_not_stop_the_sweep() {
    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let orphans: Vec<Uuid> = (0..8).map(|_| Uuid::new_v4()).collect();
    for id in &orphans {
        store
            .append(s.project_id, *id, 0, NEXT.into(), None)
            .await
            .unwrap();
    }
    for _ in 0..8 {
        unusable(&s, Uuid::new_v4());
    }

    let later = Utc::now() + Duration::hours(2);
    let removed = ReplayService::sweep_files(&s.db.pool, &store, later)
        .await
        .unwrap();

    assert_eq!(removed, orphans.len());
}

#[actix_web::test]
async fn only_the_replays_compacted_are_counted() {
    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let (good, bad) = (Uuid::new_v4(), Uuid::new_v4());
    for id in [good, bad] {
        send(&s, segment_with(id, 0, SNAPSHOT, json!({}))).await;
    }
    store.remove(s.project_id, bad).await.unwrap();
    unusable(&s, bad);

    let later = Utc::now() + Duration::minutes(16);
    let compacted = ReplayService::compact_idle(&s.db.pool, &store, later)
        .await
        .unwrap();

    assert_eq!(compacted, 1);
}

/// The issues a segment raises are queued before its row says it is stored:
/// when that fails, the retry raises them again, under the same ids.
#[actix_web::test]
async fn issues_that_could_not_be_queued_are_raised_by_the_retry() {
    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let id = Uuid::new_v4();
    let crumb = json!([{"type": 5, "timestamp": 1797016020000u64, "data": {
        "tag": "breadcrumb",
        "payload": {"timestamp": 1797016020.0, "category": "replay.hydrate-error",
                    "data": {"url": "https://example.com/"}},
    }}]);
    let mut raised = Vec::new();
    for fails in [true, false, false] {
        let (event, recording) = items(id, 0, &crumb.to_string());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let stored = ReplayService::ingest(
            &s.db.pool,
            &store,
            s.project_id,
            Some(&id.to_string()),
            ReplaySegment {
                scrubber: None,
                event: Some(event.into()),
                recording: recording.into(),
                video: None,
            },
            &arrived(Utc::now()),
            async |events| {
                for (event_id, _) in events {
                    tx.send(event_id).unwrap();
                }
                match fails {
                    true => Err(rustrak::error::AppError::Internal("disk full".into())),
                    false => Ok(()),
                }
            },
            async {},
        )
        .await;
        assert_eq!(stored.is_err(), fails);
        raised.push(rx.try_recv().ok());
    }

    assert!(raised[0].is_some());
    assert_eq!(raised, [raised[0], raised[0], None]);
}
