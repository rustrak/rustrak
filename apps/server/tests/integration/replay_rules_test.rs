//! What happens to a replay segment on its way in: Relay's rules for its
//! payload, its addresses and its clock, and what a busy database does to it.

use super::replay_ingest_test::{SNAPSHOT, Setup, items, post_envelope, segment_with, setup};
use actix_web::test;
use chrono::{Duration, Utc};
use rustrak::services::ProjectService;
use rustrak::services::replay::{ReplayService, ReplayStore};
use serde_json::{Value, json};
use uuid::Uuid;

const CLIENT: &str = "203.0.113.7";

/// Posts an envelope from [`CLIENT`], as a reverse proxy reports it.
async fn send(s: &Setup, body: Vec<u8>) -> u16 {
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let mut request = post_envelope(s, body);
    request.headers_mut().insert(
        actix_web::http::header::HeaderName::from_static("x-forwarded-for"),
        actix_web::http::header::HeaderValue::from_static(CLIENT),
    );
    test::call_service(&app, request).await.status().as_u16()
}

fn store(s: &Setup) -> ReplayStore {
    ReplayStore::new(&s.config.replay_storage_path)
}

/// An envelope of one `replay_recording`, with `header` as its first line.
fn recording(id: Uuid, header: &str, body: &[u8]) -> Vec<u8> {
    let mut envelope = format!(
        "{{\"event_id\":\"{}\"}}\n{{\"type\":\"replay_recording\",\"length\":{}}}\n{header}\n",
        id.simple(),
        header.len() + 1 + body.len()
    )
    .into_bytes();
    envelope.extend(body);
    envelope
}

/// The player reads the recording as one JSON array: a segment that is not
/// one would take the whole replay with it.
#[actix_web::test]
async fn a_segment_that_is_no_json_array_is_dropped_alone() {
    let s = setup().await;
    let id = Uuid::new_v4();
    assert_eq!(
        send(&s, segment_with(id, 0, SNAPSHOT, json!({}))).await,
        200
    );

    for broken in [r#"[{"type":4, "#, "{}", "", "[1] [2]", "[}"] {
        assert_eq!(send(&s, segment_with(id, 1, broken, json!({}))).await, 200);
        let plain = recording(id, r#"{"segment_id":2}"#, broken.as_bytes());
        assert_eq!(send(&s, plain).await, 200);
    }

    let replay = ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert_eq!(replay.segment_count, 1);
    assert_eq!(
        store(&s).segments(s.project_id, id).await.unwrap(),
        [SNAPSHOT.as_bytes()]
    );
}

/// Without the data scrubber, which reads every recording too, a broken
/// one is still found and dropped.
#[actix_web::test]
async fn without_the_data_scrubber_a_broken_segment_is_still_dropped() {
    let s = setup().await;
    sqlx::query("UPDATE projects SET scrub_data = FALSE WHERE id = $1")
        .bind(s.project_id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    let id = Uuid::new_v4();
    assert_eq!(
        send(&s, segment_with(id, 0, SNAPSHOT, json!({}))).await,
        200
    );
    for broken in [r#"[{"type":4, "#, "{}", "[1] [2]", "[}"] {
        assert_eq!(send(&s, segment_with(id, 1, broken, json!({}))).await, 200);
    }
    let replay = ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert_eq!(replay.segment_count, 1);
}

/// The address a replay is stored with, as its `user.ip` tag and as the name
/// the list gives someone with no other.
async fn address_of(s: &Setup, id: Uuid) -> Option<String> {
    let label = ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap()
        .user_label;
    let tag = ReplayService::tags(&s.db.pool, s.project_id, id)
        .await
        .unwrap()
        .into_iter()
        .find(|tag| tag.key == "user.ip")
        .map(|tag| tag.values.join(","));
    assert_eq!(label, tag);
    tag
}

/// Relay's `normalize_ip_addresses`.
#[actix_web::test]
async fn a_replays_address_is_filled_in_as_relay_does() {
    let s = setup().await;
    let auto = json!({"ip_address": "{{auto}}"});
    let own = json!({"ip_address": "198.51.100.1"});
    let infer = |setting: &str| json!({"name": "sdk", "settings": {"infer_ip": setting}});
    let env = |ip: &str| json!({"env": {"REMOTE_ADDR": ip}});
    for (fields, stored) in [
        (json!({"user": auto}), Some(CLIENT)),
        (json!({"user": own}), Some("198.51.100.1")),
        // A browser or an Apple SDK that sends none wants it filled in.
        (json!({"platform": "javascript"}), Some(CLIENT)),
        (json!({"platform": "cocoa", "user": {}}), Some(CLIENT)),
        (json!({"platform": "java"}), None),
        (
            json!({"platform": "java", "sdk": infer("auto")}),
            Some(CLIENT),
        ),
        (
            json!({"platform": "javascript", "sdk": infer("never")}),
            None,
        ),
        (json!({"user": auto, "sdk": infer("never")}), None),
        (
            json!({"user": own, "sdk": infer("never")}),
            Some("198.51.100.1"),
        ),
        (
            json!({"user": auto, "request": env("198.51.100.2"), "sdk": infer("never")}),
            None,
        ),
        // The one the SDK saw comes before the connection's.
        (
            json!({"user": auto, "request": env("198.51.100.2")}),
            Some("198.51.100.2"),
        ),
        (
            json!({"platform": "java", "request": env("198.51.100.2")}),
            Some("198.51.100.2"),
        ),
        (
            json!({"platform": "java", "request": env("{{auto}}")}),
            Some(CLIENT),
        ),
    ] {
        let id = Uuid::new_v4();
        send(&s, segment_with(id, 0, SNAPSHOT, fields.clone())).await;
        assert_eq!(address_of(&s, id).await.as_deref(), stored, "{fields}");
    }
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_replay() {
    let s = setup().await;
    ProjectService::update(
        &s.db.pool,
        s.project_id,
        rustrak::models::UpdateProject {
            scrub_ip_addresses: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    for address in ["{{auto}}", "198.51.100.1"] {
        let fields = json!({"platform": "javascript", "user": {"ip_address": address}});
        let web = Uuid::new_v4();
        send(&s, segment_with(web, 0, SNAPSHOT, fields.clone())).await;
        assert_eq!(address_of(&s, web).await, None, "{address}");

        let phone = Uuid::new_v4();
        let (event, recording) = items(phone, 0, SNAPSHOT);
        let mut event: Value = serde_json::from_slice(&event).unwrap();
        event["platform"] = json!("cocoa");
        event["user"] = fields["user"].clone();
        let video = super::replay_video_test::envelope(
            phone,
            &super::replay_video_test::msgpack(&[
                ("replay_event", event.to_string().as_bytes()),
                ("replay_recording", &recording),
                ("replay_video", b"mp4"),
            ]),
        );
        send(&s, video).await;
        assert_eq!(address_of(&s, phone).await, None, "{address} in a video");
    }
}

/// Sentry's consumer files a segment under its recording's own number
/// (`parse_headers`), and drops one whose header has none.
#[actix_web::test]
async fn a_segments_number_is_its_recordings() {
    let s = setup().await;
    let event = |id: Uuid, header: &str| {
        let id = id.simple();
        let event = json!({"replay_id": id.to_string(), "segment_id": 4}).to_string();
        format!(
            "{{\"event_id\":\"{id}\"}}\n{{\"type\":\"replay_event\",\"length\":{}}}\n{event}\n\
             {{\"type\":\"replay_recording\",\"length\":{}}}\n{header}\n[]",
            event.len(),
            header.len() + 3
        )
        .into_bytes()
    };
    let (numbered, without) = (Uuid::new_v4(), Uuid::new_v4());
    send(&s, event(numbered, r#"{"segment_id":7}"#)).await;
    // Already there, under the number it was filed with.
    send(&s, recording(numbered, r#"{"segment_id":"7"}"#, b"[1]")).await;
    send(&s, event(without, "{}")).await;

    assert_eq!(
        store(&s).segments(s.project_id, numbered).await.unwrap(),
        [b"[]"]
    );
    let stored = ReplayService::get(&s.db.pool, s.project_id, without).await;
    assert!(stored.is_err());
}

/// Relay's `eap::time::normalize`: a device whose clock is 55 minutes off or
/// more has its replay moved by as much, so it is listed when it happened
/// and next to the errors it saw, which are moved too.
#[actix_web::test]
async fn a_drifted_device_clock_is_corrected() {
    let s = setup().await;
    let now = Utc::now();
    let two_days = Duration::days(2);
    // Sent by a clock two days behind, two days ahead, and ten minutes off.
    for (off, stored) in [
        (-two_days, Duration::zero()),
        (two_days, Duration::zero()),
        (Duration::minutes(-10), Duration::minutes(-10)),
    ] {
        let id = Uuid::new_v4();
        let device = now + off;
        let fields = json!({
            "replay_start_timestamp": (device - Duration::seconds(30)).timestamp(),
            "timestamp": device.timestamp(),
        });
        let body = segment_with(id, 0, SNAPSHOT, fields);
        let header = format!("{{\"event_id\":\"{}\"", id.simple());
        let mut envelope = format!("{header},\"sent_at\":\"{}\"", device.to_rfc3339()).into_bytes();
        envelope.extend(&body[header.len()..]);
        send(&s, envelope).await;

        let replay = ReplayService::get(&s.db.pool, s.project_id, id)
            .await
            .unwrap();
        let late = replay.finished_at - (now + stored);
        assert!(late.abs() < Duration::minutes(1), "{off}: {late} off");
        assert_eq!(
            replay.finished_at - replay.started_at,
            Duration::seconds(30)
        );
    }
}

/// The server can die, or the SDK hang up, between a segment's file and its
/// row: the retry finds the file there and still writes the row.
#[actix_web::test]
async fn a_segment_whose_row_was_never_written_gets_it_from_the_retry() {
    let s = setup().await;
    let id = Uuid::new_v4();
    let next = r#"[{"type":3,"data":{},"timestamp":1797016021000}]"#;
    send(&s, segment_with(id, 0, SNAPSHOT, json!({}))).await;
    store(&s)
        .append(s.project_id, id, 1, next.into(), None)
        .await
        .unwrap();

    for _ in 0..2 {
        send(&s, segment_with(id, 1, next, json!({"urls": ["/a"]}))).await;
    }

    let replay = ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert_eq!((replay.segment_count, replay.count_urls), (2, 1));
}

/// While a compaction holds one of their tables, replays are turned away and
/// the SDK told so; the rest of the envelope is kept.
#[actix_web::test]
async fn a_replay_is_turned_away_while_its_tables_are_compacted() {
    let s = setup().await;
    let processors =
        std::sync::Arc::new(crate::common::processors_with_config(&s.db.pool, &s.config));
    let project = ProjectService::get_by_id(&s.db.pool, s.project_id)
        .await
        .unwrap();
    let id = Uuid::new_v4();
    let (_, turned_away) = rustrak::ingest::pipeline::process_envelope(
        &processors,
        &s.db.pool,
        &project,
        segment_with(id, 0, SNAPSHOT, json!({})).into(),
        None,
        &Default::default(),
        Utc::now(),
        (),
        rustrak::ingest::pipeline::shed_by("replays"),
    )
    .await
    .unwrap();

    assert!(turned_away);
    assert!(store(&s).segments(s.project_id, id).await.is_err());
}

/// SQLite has one writer. Inflating a segment, compressing it and waiting for
/// the disk take far longer than its row: none of it may hold the errors up.
#[cfg(feature = "sqlite")]
#[actix_web::test]
async fn a_segments_file_is_written_without_the_write_turn() {
    let s = setup().await;
    let processors =
        std::sync::Arc::new(crate::common::processors_with_config(&s.db.pool, &s.config));
    let project = ProjectService::get_by_id(&s.db.pool, s.project_id)
        .await
        .unwrap();
    let id = Uuid::new_v4();
    let envelope = segment_with(id, 0, SNAPSHOT, json!({}));

    let turn = processors.errors.write_turn().await;
    let ingest = tokio::spawn({
        let (processors, pool) = (processors.clone(), s.db.pool.clone());
        async move {
            rustrak::ingest::pipeline::process_envelope(
                &processors,
                &pool,
                &project,
                envelope.into(),
                None,
                &Default::default(),
                Utc::now(),
                (),
                &[],
            )
            .await
        }
    });
    crate::common::eventually(|| async { store(&s).segments(s.project_id, id).await.ok() }).await;
    assert!(!ingest.is_finished(), "its row waits for the turn");

    drop(turn);
    ingest.await.unwrap().unwrap();
    assert!(
        ReplayService::get(&s.db.pool, s.project_id, id)
            .await
            .is_ok()
    );
}

/// A few KB of zlib can inflate to 100 MB: only so many segments are read at
/// once, however many arrive together.
#[actix_web::test]
async fn a_segment_waits_while_others_are_in_memory() {
    use rustrak::services::replay::{ReplaySegment, SEGMENTS_IN_MEMORY};

    let s = setup().await;
    let store = store(&s);
    let mut reading = Vec::new();
    for _ in 0..SEGMENTS_IN_MEMORY {
        reading.push(store.segment_slot().await);
    }
    let id = Uuid::new_v4();
    let (event, recording) = items(id, 0, SNAPSHOT);
    let waiting = tokio::spawn({
        let (pool, store, project_id) = (s.db.pool.clone(), store.clone(), s.project_id);
        async move {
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
                &super::replay_ingest_test::arrived(Utc::now()),
                async |_| Ok(()),
                async {},
            )
            .await
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!waiting.is_finished());

    reading.pop();
    waiting.await.unwrap().unwrap();
}

/// A replay's event goes through the data scrubber, on for a new project.
#[actix_web::test]
async fn a_replays_event_is_scrubbed() {
    let s = setup().await;
    let id = Uuid::new_v4();
    let fields = json!({"platform": "javascript", "user": {"username": "my_password"}});
    send(&s, segment_with(id, 0, SNAPSHOT, fields)).await;
    let label = ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap()
        .user_label;
    assert_eq!(label.as_deref(), Some("[Filtered]"));
}
