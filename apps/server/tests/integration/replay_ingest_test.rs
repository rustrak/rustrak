//! Session Replay from SDKs: `replay_event` and `replay_recording` envelope
//! items, one segment per envelope, as Relay accepts them.

use crate::common::TestDb;
use actix_web::test;
use rustrak::config::Config;
use rustrak::services::ProjectService;
use rustrak::services::replay::{ReplaySegment, ReplayService, ReplayStore};
use std::io::Write;
use uuid::Uuid;

pub(crate) struct Setup {
    pub(crate) db: TestDb,
    pub(crate) project_id: i32,
    key: String,
    pub(crate) config: Config,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

pub(crate) async fn setup() -> Setup {
    let db = TestDb::new().await;
    let project = ProjectService::create(
        &db.pool,
        rustrak::models::CreateProject {
            name: "Replays".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();
    let ingest = tempfile::tempdir().unwrap();
    let replays = tempfile::tempdir().unwrap();
    let config = Config {
        replay_storage_path: replays.path().to_path_buf(),
        ..crate::common::config_with_ingest_dir(ingest.path())
    };
    Setup {
        db,
        project_id: project.id,
        key: project.sentry_key.simple().to_string(),
        config,
        _dirs: (ingest, replays),
    }
}

/// A segment's arrival at `received_at`, with nothing else known of it.
pub(crate) fn arrived(
    received_at: chrono::DateTime<chrono::Utc>,
) -> rustrak::models::trace_metric::Arrival {
    rustrak::models::trace_metric::Arrival {
        received_at,
        sent_at: None,
        client_ip: None,
    }
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// A replay segment's two items, its event and its recording, as the browser
/// SDK writes them.
pub(crate) fn items(replay_id: Uuid, segment_id: u16, rrweb: &str) -> (Vec<u8>, Vec<u8>) {
    let id = replay_id.simple();
    let event = format!(
        r#"{{"type":"replay_event","replay_id":"{id}","segment_id":{segment_id},"timestamp":1797016022.2,"replay_start_timestamp":1797016016.1,"replay_type":"session","urls":[],"error_ids":[],"trace_ids":[]}}"#
    );
    let mut recording = format!("{{\"segment_id\":{segment_id}}}\n").into_bytes();
    recording.extend(zlib(rrweb.as_bytes()));
    (event.into_bytes(), recording)
}

/// A web replay segment the way the browser SDK sends it.
pub(crate) fn segment(replay_id: Uuid, segment_id: u16, rrweb: &str) -> Vec<u8> {
    segment_with(replay_id, segment_id, rrweb, serde_json::json!({}))
}

/// [`segment`] with more fields in its `replay_event`: who, where, on what.
pub(crate) fn segment_with(
    replay_id: Uuid,
    segment_id: u16,
    rrweb: &str,
    fields: serde_json::Value,
) -> Vec<u8> {
    let id = replay_id.simple();
    let (event, recording) = items(replay_id, segment_id, rrweb);
    let mut event: serde_json::Value = serde_json::from_slice(&event).unwrap();
    for (key, value) in fields.as_object().unwrap() {
        event[key] = value.clone();
    }
    let event = serde_json::to_vec(&event).unwrap();
    let mut body =
        format!("{{\"event_id\":\"{id}\"}}\n{{\"type\":\"replay_event\"}}\n").into_bytes();
    body.extend(event);
    body.extend(
        format!(
            "\n{{\"type\":\"replay_recording\",\"length\":{}}}\n",
            recording.len()
        )
        .into_bytes(),
    );
    body.extend(recording);
    body
}

pub(crate) fn post_envelope(s: &Setup, body: Vec<u8>) -> actix_http::Request {
    test::TestRequest::post()
        .uri(&format!("/api/{}/envelope/", s.project_id))
        .insert_header((
            "X-Sentry-Auth",
            format!("Sentry sentry_key={}, sentry_version=7", s.key),
        ))
        .set_payload(body)
        .to_request()
}

pub(crate) const SNAPSHOT: &str = r#"[{"type":4,"data":{"href":"https://example.com/","width":1440,"height":900},"timestamp":1797016016162},{"type":2,"data":{"node":{"type":0,"childNodes":[],"id":1}},"timestamp":1797016016170}]"#;

#[actix_web::test]
async fn a_web_segment_stores_the_replay_and_its_recording() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();

    let resp = test::call_service(&app, post_envelope(&s, segment(replay_id, 0, SNAPSHOT))).await;
    assert_eq!(resp.status(), 200);

    let replay = ReplayService::get(&s.db.pool, s.project_id, replay_id)
        .await
        .unwrap();
    assert_eq!(replay.segment_count, 1);
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let segments = store.segments(s.project_id, replay_id).await.unwrap();
    assert_eq!(segments, vec![SNAPSHOT.as_bytes().to_vec()]);
}

#[actix_web::test]
async fn a_resent_segment_is_kept_once() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();
    let next = r#"[{"type":3,"data":{"source":2,"type":2,"id":7},"timestamp":1797016021000}]"#;

    for body in [
        segment(replay_id, 0, SNAPSHOT),
        segment(replay_id, 1, next),
        segment(replay_id, 1, next),
    ] {
        let resp = test::call_service(&app, post_envelope(&s, body)).await;
        assert_eq!(resp.status(), 200);
    }

    let replay = ReplayService::get(&s.db.pool, s.project_id, replay_id)
        .await
        .unwrap();
    assert_eq!(replay.segment_count, 2);
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let segments = store.segments(s.project_id, replay_id).await.unwrap();
    assert_eq!(
        segments,
        vec![SNAPSHOT.as_bytes().to_vec(), next.as_bytes().to_vec()]
    );
}

/// Relay's `StandaloneRecording`: kept for SDKs that send no replay_event.
#[actix_web::test]
async fn a_recording_without_its_event_is_kept() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();
    let mut recording = b"{\"segment_id\":0}\n".to_vec();
    recording.extend(zlib(SNAPSHOT.as_bytes()));
    let mut body = format!(
        "{{\"event_id\":\"{}\"}}\n{{\"type\":\"replay_recording\",\"length\":{}}}\n",
        replay_id.simple(),
        recording.len()
    )
    .into_bytes();
    body.extend(recording);

    let resp = test::call_service(&app, post_envelope(&s, body)).await;
    assert_eq!(resp.status(), 200);

    let replay = ReplayService::get(&s.db.pool, s.project_id, replay_id)
        .await
        .unwrap();
    assert_eq!(replay.segment_count, 1);
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let segments = store.segments(s.project_id, replay_id).await.unwrap();
    assert_eq!(segments, vec![SNAPSHOT.as_bytes().to_vec()]);
}

#[actix_web::test]
async fn replays_off_drops_the_segment() {
    let s = setup().await;
    ProjectService::update(
        &s.db.pool,
        s.project_id,
        rustrak::models::UpdateProject {
            disabled_products: Some(vec![rustrak::models::Product::Replays]),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();

    let resp = test::call_service(&app, post_envelope(&s, segment(replay_id, 0, SNAPSHOT))).await;
    assert_eq!(resp.status(), 200);

    assert!(
        ReplayService::get(&s.db.pool, s.project_id, replay_id)
            .await
            .is_err()
    );
    let store = ReplayStore::new(&s.config.replay_storage_path);
    assert!(store.segments(s.project_id, replay_id).await.is_err());
}

/// The SDK ends a session after 15 idle minutes: a replay that long without
/// a segment is over, and is compacted once.
#[actix_web::test]
async fn a_replay_is_compacted_once_it_is_over() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();
    let next = r#"[{"type":3,"data":{"source":2,"type":2,"id":7},"timestamp":1797016021000}]"#;
    for body in [segment(replay_id, 0, SNAPSHOT), segment(replay_id, 1, next)] {
        test::call_service(&app, post_envelope(&s, body)).await;
    }
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let now = chrono::Utc::now();
    let compact = |minutes| {
        ReplayService::compact_idle(&s.db.pool, &store, now + chrono::Duration::minutes(minutes))
    };

    assert_eq!(compact(10).await.unwrap(), 0);
    assert_eq!(compact(16).await.unwrap(), 1);
    assert_eq!(compact(17).await.unwrap(), 0);
    let segments = store.segments(s.project_id, replay_id).await.unwrap();
    assert_eq!(
        segments,
        vec![SNAPSHOT.as_bytes().to_vec(), next.as_bytes().to_vec()]
    );
}

#[actix_web::test]
async fn compaction_runs_as_a_scheduled_job() {
    use rustrak::scheduler::engine::Scheduler;
    use rustrak::scheduler::jobs::ReplayCompactionJob;

    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    test::call_service(
        &app,
        post_envelope(&s, segment(Uuid::new_v4(), 0, SNAPSHOT)),
    )
    .await;

    let store = ReplayStore::new(&s.config.replay_storage_path);
    let scheduler = Scheduler::new(vec![std::sync::Arc::new(ReplayCompactionJob::new(store))]);
    // The first tick schedules the job, the next one due runs it.
    let later = chrono::Utc::now() + chrono::Duration::hours(1);
    for now in [later, later + chrono::Duration::minutes(5)] {
        for handle in scheduler.tick(&s.db.pool, now).await.unwrap() {
            handle.await.unwrap();
        }
    }

    let state = Scheduler::job(&s.db.pool, ReplayCompactionJob::KEY)
        .await
        .unwrap();
    assert_eq!(state.last_result, Some(serde_json::json!({"compacted": 1})));
}

/// Rows go first, however they go (a deleted project, retention); their
/// files follow in a sweep. A file younger than an hour may belong to a
/// segment whose row is being written, and is left alone.
#[actix_web::test]
async fn files_without_a_replay_are_swept() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let doomed = Uuid::new_v4();
    test::call_service(&app, post_envelope(&s, segment(doomed, 0, SNAPSHOT))).await;
    let other = ProjectService::create(
        &s.db.pool,
        rustrak::models::CreateProject {
            name: "Bystander".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let kept = Uuid::new_v4();
    store
        .append(other.id, kept, 0, b"[0]".to_vec(), None)
        .await
        .unwrap();
    ProjectService::delete(&s.db.pool, s.project_id)
        .await
        .unwrap();
    rustrak::services::ProjectDeletions::default()
        .drain(&s.db.pool)
        .await
        .unwrap();

    let now = chrono::Utc::now();
    assert_eq!(
        ReplayService::sweep_files(&s.db.pool, &store, now)
            .await
            .unwrap(),
        1
    );
    assert!(store.segments(s.project_id, doomed).await.is_err());
    assert!(
        store.segments(other.id, kept).await.is_ok(),
        "too young to sweep"
    );

    let later = now + chrono::Duration::hours(2);
    assert_eq!(
        ReplayService::sweep_files(&s.db.pool, &store, later)
            .await
            .unwrap(),
        1
    );
    assert!(store.segments(other.id, kept).await.is_err());
}

#[actix_web::test]
async fn the_file_sweep_runs_as_a_scheduled_job() {
    use rustrak::scheduler::engine::Scheduler;
    use rustrak::scheduler::jobs::ReplayFileSweepJob;

    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    store
        .append(s.project_id, Uuid::new_v4(), 0, b"[0]".to_vec(), None)
        .await
        .unwrap();

    let scheduler = Scheduler::new(vec![std::sync::Arc::new(ReplayFileSweepJob::new(store))]);
    let later = chrono::Utc::now() + chrono::Duration::hours(2);
    for now in [later, later + chrono::Duration::hours(1)] {
        for handle in scheduler.tick(&s.db.pool, now).await.unwrap() {
            handle.await.unwrap();
        }
    }

    let state = Scheduler::job(&s.db.pool, ReplayFileSweepJob::KEY)
        .await
        .unwrap();
    assert_eq!(state.last_result, Some(serde_json::json!({"removed": 1})));
}

/// A replay is counted old from its last segment: one still recording stays.
#[actix_web::test]
async fn retention_deletes_replays_past_their_window() {
    use rustrak::models::{RetentionSettings, RetentionWindows};
    use rustrak::services::StorageService;

    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let (old, new) = (Uuid::new_v4(), Uuid::new_v4());
    let now = chrono::Utc::now();
    for (id, at) in [(old, now - chrono::Duration::days(60)), (new, now)] {
        let event = format!(r#"{{"replay_id":"{}","segment_id":0}}"#, id.simple());
        let id = id.simple().to_string();
        ReplayService::ingest(
            &s.db.pool,
            &store,
            s.project_id,
            Some(&id),
            ReplaySegment {
                scrubber: None,
                event: Some(event.into()),
                recording: "{\"segment_id\":0}\n[]".into(),
                video: None,
            },
            &arrived(at),
            async |_| Ok(()),
            async {},
        )
        .await
        .unwrap();
    }
    let settings = RetentionSettings {
        defaults: RetentionWindows {
            replays_days: Some(30),
            ..Default::default()
        },
        ..Default::default()
    };

    assert_eq!(
        StorageService::preview_retention(&s.db.pool, &settings)
            .await
            .unwrap()
            .replays,
        1
    );
    let counts = StorageService::apply_retention_in_batches(&s.db.pool, &settings, 100, |_| {})
        .await
        .unwrap();

    assert_eq!(counts.replays, 1);
    assert!(
        ReplayService::get(&s.db.pool, s.project_id, old)
            .await
            .is_err()
    );
    assert!(
        ReplayService::get(&s.db.pool, s.project_id, new)
            .await
            .is_ok()
    );
}

/// What the storage page reads for a project: its replays, what their files
/// weigh on disk exactly, and how old they are.
#[actix_web::test]
async fn storage_counts_a_projects_replays_and_their_files_on_disk() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    for n in 0..3 {
        test::call_service(&app, post_envelope(&s, segment(id, n, SNAPSHOT))).await;
    }
    let store = ReplayStore::new(&s.config.replay_storage_path);

    let snapshot = rustrak::services::StorageService::snapshot(&s.db.pool)
        .await
        .unwrap();
    let project = snapshot
        .projects
        .iter()
        .find(|p| p.project_id == s.project_id)
        .unwrap();
    let file = store.size(s.project_id, id).await.unwrap() as i64;
    assert_eq!(project.replays_count, 1);
    assert_eq!(project.replays_bytes, file);
    let age = snapshot
        .age
        .projects
        .iter()
        .find(|a| a.project_id == s.project_id)
        .unwrap();
    assert_eq!(age.replays.counts.iter().sum::<i64>(), 1);

    // Compacted, the file shrinks, and so does what the page says.
    ReplayService::compact_idle(
        &s.db.pool,
        &store,
        chrono::Utc::now() + chrono::Duration::hours(1),
    )
    .await
    .unwrap();
    let compacted = store.size(s.project_id, id).await.unwrap() as i64;
    assert!(compacted < file);
    let snapshot = rustrak::services::StorageService::snapshot(&s.db.pool)
        .await
        .unwrap();
    let project = snapshot
        .projects
        .iter()
        .find(|p| p.project_id == s.project_id)
        .unwrap();
    assert_eq!(project.replays_bytes, compacted);
}

/// A request the SDK recorded, with a card number in its URL.
const NETWORK: &str = r#"[{"type":4,"data":{"href":"https://example.com/"},"timestamp":1797016016162},{"type":5,"timestamp":1797016016170,"data":{"tag":"performanceSpan","payload":{"op":"resource.fetch","description":"https://api.example.com/pay?card=4111 1111 1111 1111","startTimestamp":1797016016.1,"endTimestamp":1797016016.2,"data":{"method":"POST"}}}}]"#;

#[actix_web::test]
async fn a_recording_is_scrubbed_before_it_is_stored() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();

    let resp = test::call_service(&app, post_envelope(&s, segment(replay_id, 0, NETWORK))).await;
    assert_eq!(resp.status(), 200);

    let store = ReplayStore::new(&s.config.replay_storage_path);
    let segments = store.segments(s.project_id, replay_id).await.unwrap();
    let stored: serde_json::Value = serde_json::from_slice(&segments[0]).unwrap();
    assert_eq!(
        stored[1]["data"]["payload"]["description"],
        "https://api.example.com/pay?card=[Filtered]"
    );
}

#[actix_web::test]
async fn without_the_data_scrubber_a_recording_is_stored_as_sent() {
    let s = setup().await;
    sqlx::query("UPDATE projects SET scrub_data = FALSE WHERE id = $1")
        .bind(s.project_id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();

    let resp = test::call_service(&app, post_envelope(&s, segment(replay_id, 0, NETWORK))).await;
    assert_eq!(resp.status(), 200);

    let store = ReplayStore::new(&s.config.replay_storage_path);
    let segments = store.segments(s.project_id, replay_id).await.unwrap();
    assert_eq!(segments, vec![NETWORK.as_bytes().to_vec()]);
}

#[actix_web::test]
async fn a_recording_with_an_event_of_no_type_is_dropped_when_scrubbed() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay_id = Uuid::new_v4();

    let bad = r#"[{"timestamp":1797016016162}]"#;
    let resp = test::call_service(&app, post_envelope(&s, segment(replay_id, 0, bad))).await;
    assert_eq!(resp.status(), 200);

    assert!(
        ReplayService::get(&s.db.pool, s.project_id, replay_id)
            .await
            .is_err()
    );
}
