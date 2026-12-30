//! Mobile replays: one `replay_video` item per segment, a msgpack map of its
//! event, its recording and the MP4 of the screen, as the Android and iOS
//! SDKs send it.

use super::replay_ingest_test::{Setup, items, post_envelope, segment, setup};
use crate::common::create_test_token;
use actix_web::test;
use rustrak::services::replay::{ReplayService, ReplayStore};
use serde_json::{Value, json};
use uuid::Uuid;

const MP4: &[u8] = b"\0\0\0\x18ftypmp42 the screen of the phone";

/// A msgpack map as sentry-java writes it: `str 8` keys, `bin 32` values.
pub(crate) fn msgpack(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = vec![0x80 | entries.len() as u8];
    for (key, value) in entries {
        out.extend([0xd9, key.len() as u8]);
        out.extend(key.as_bytes());
        out.push(0xc6);
        out.extend((value.len() as u32).to_be_bytes());
        out.extend(*value);
    }
    out
}

fn recording(segment_id: u16, at: u64) -> String {
    json!([
        {"type": 4, "timestamp": at, "data": {"href": "", "width": 400, "height": 800}},
        {"type": 5, "timestamp": at, "data": {"tag": "video", "payload": {
            "segmentId": segment_id, "size": MP4.len(), "duration": 5000,
            "encoding": "h264", "container": "mp4", "width": 400, "height": 800,
            "frameCount": 5, "frameRate": 1, "frameRateType": "constant",
            "left": 0, "top": 0,
        }}},
    ])
    .to_string()
}

pub(crate) fn envelope(id: Uuid, payload: &[u8]) -> Vec<u8> {
    let mut body = format!(
        "{{\"event_id\":\"{}\"}}\n{{\"type\":\"replay_video\",\"length\":{}}}\n",
        id.simple(),
        payload.len()
    )
    .into_bytes();
    body.extend(payload);
    body
}

fn video_segment(id: Uuid, segment_id: u16, video: &[u8]) -> Vec<u8> {
    let (event, _) = items(id, segment_id, "[]");
    let mut event: Value = serde_json::from_slice(&event).unwrap();
    event["type"] = json!("replay_video");
    event["urls"] = json!(["CartActivity"]);
    event["contexts"] = json!({"os": {"name": "Android", "version": "16"}});
    // Android sends the recording as it is, without compressing it.
    let rrweb = format!(
        "{{\"segment_id\":{segment_id}}}\n{}",
        recording(segment_id, 1797016016162)
    );
    envelope(
        id,
        &msgpack(&[
            ("replay_event", event.to_string().as_bytes()),
            ("replay_recording", rrweb.as_bytes()),
            ("replay_video", video),
        ]),
    )
}

fn get(uri: &str, token: &str) -> test::TestRequest {
    test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
}

fn videos_of(s: &Setup, id: Uuid) -> std::path::PathBuf {
    s.config
        .replay_storage_path
        .join(s.project_id.to_string())
        .join(format!("{}.videos", id.simple()))
}

#[actix_web::test]
async fn a_mobile_segment_is_stored_and_its_video_served() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    for segment_id in [0, 1] {
        let resp = test::call_service(
            &app,
            post_envelope(
                &s,
                video_segment(id, segment_id, &[MP4, &[b'0' + segment_id as u8]].concat()),
            ),
        )
        .await;
        assert_eq!(resp.status(), 200);
    }

    let base = format!("/api/projects/{}/replays/{id}", s.project_id);
    let replay: Value =
        test::read_body_json(test::call_service(&app, get(&base, &token).to_request()).await).await;
    assert_eq!(replay["segment_count"], 2);
    assert_eq!(replay["os"], "Android");
    assert_eq!(replay["browser"], Value::Null);
    assert_eq!(replay["url"], "CartActivity");

    let segments: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}/recording"), &token).to_request()).await,
    )
    .await;
    assert_eq!(segments[1][1]["data"]["payload"]["segmentId"], 1);

    let resp = test::call_service(
        &app,
        get(&format!("{base}/videos/1"), &token)
            // A video is compressed already.
            .insert_header(("Accept-Encoding", "gzip, br"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert_eq!(resp.headers().get("content-type").unwrap(), "video/mp4");
    assert_eq!(
        resp.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );
    assert!(resp.headers().get("content-encoding").is_none());
    assert_eq!(resp.headers().get("accept-ranges").unwrap(), "bytes");
    assert_eq!(test::read_body(resp).await, [MP4, b"1"].concat());

    // Safari plays no video it cannot ask for in ranges.
    let resp = test::call_service(
        &app,
        get(&format!("{base}/videos/0"), &token)
            .insert_header(("Range", "bytes=4-7"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 206);
    assert_eq!(
        resp.headers().get("content-range").unwrap(),
        &*format!("bytes 4-7/{}", MP4.len() + 1)
    );
    assert_eq!(test::read_body(resp).await, "ftyp");

    for missing in [
        format!("{base}/videos/2"),
        format!(
            "/api/projects/{}/replays/{}/videos/0",
            s.project_id,
            Uuid::new_v4()
        ),
        format!("/api/projects/{}/replays/{id}/videos/0", s.project_id + 1),
    ] {
        let resp = test::call_service(&app, get(&missing, &token).to_request()).await;
        assert_eq!(resp.status(), 404, "{missing}");
    }
    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("{base}/videos/0"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
async fn a_resent_mobile_segment_keeps_the_first_video() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    for video in [MP4, b"another"] {
        test::call_service(&app, post_envelope(&s, video_segment(id, 0, video))).await;
    }
    let replay = ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert_eq!(replay.segment_count, 1);
    assert_eq!(std::fs::read(videos_of(&s, id).join("0")).unwrap(), MP4);
}

/// The videos are nearly all a mobile replay takes: they count in its size,
/// live through compaction, and go with it.
#[actix_web::test]
async fn videos_are_counted_compacted_around_and_deleted_with_their_replay() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let id = Uuid::new_v4();
    let video = vec![7; 100_000];
    for segment_id in [0, 1] {
        test::call_service(
            &app,
            post_envelope(&s, video_segment(id, segment_id, &video)),
        )
        .await;
    }
    let size = || async {
        sqlx::query_scalar::<_, i64>("SELECT size_bytes FROM replays")
            .fetch_one(&s.db.pool)
            .await
            .unwrap()
    };
    let before = size().await;
    assert!((200_000..210_000).contains(&before), "{before}");

    let later = chrono::Utc::now() + chrono::Duration::hours(1);
    ReplayService::compact_idle(&s.db.pool, &store, later)
        .await
        .unwrap();
    let after = size().await;
    assert!(after >= 200_000 && after < before, "{after}");
    assert!(videos_of(&s, id).join("1").exists());

    let resp = test::call_service(
        &app,
        test::TestRequest::delete()
            .uri(&format!("/api/projects/{}/replays/{id}", s.project_id))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 204);
    assert!(!videos_of(&s, id).exists());
}

/// A crash between the video and its recording leaves a directory no row and
/// no recording names.
#[actix_web::test]
async fn videos_no_replay_names_are_swept() {
    let s = setup().await;
    let store = ReplayStore::new(&s.config.replay_storage_path);
    let dir = videos_of(&s, Uuid::new_v4());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("0"), MP4).unwrap();

    let now = chrono::Utc::now();
    assert_eq!(
        ReplayService::sweep_files(&s.db.pool, &store, now)
            .await
            .unwrap(),
        0,
        "its recording may be being written"
    );
    let later = now + chrono::Duration::hours(2);
    assert_eq!(
        ReplayService::sweep_files(&s.db.pool, &store, later)
            .await
            .unwrap(),
        1
    );
    assert!(!dir.exists());
}

/// What Relay drops, as `a_web_segment...` tests do for the other items.
#[actix_web::test]
async fn an_invalid_mobile_segment_is_dropped() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let mut truncated = msgpack(&[("replay_event", b"{}"), ("replay_recording", b"[]")]);
    truncated.extend([0xd9, 12]);
    let twice = {
        let mut body = video_segment(id, 0, MP4);
        body.push(b'\n');
        let other = video_segment(id, 1, MP4);
        let item = other.iter().position(|b| *b == b'\n').unwrap() + 1;
        body.extend(&other[item..]);
        body
    };
    let beside_a_web_one = {
        let mut body = segment(id, 0, "[]");
        body.push(b'\n');
        let other = video_segment(id, 1, MP4);
        let item = other.iter().position(|b| *b == b'\n').unwrap() + 1;
        body.extend(&other[item..]);
        body
    };
    for (name, body) in [
        ("no video", video_segment(id, 0, b"")),
        ("not msgpack", envelope(id, b"not msgpack")),
        ("truncated", envelope(id, &truncated)),
        (
            "a length past the end",
            envelope(id, &[0x81, 0xd9, 1, b'a', 0xc6, 0xff, 0xff, 0xff, 0xff]),
        ),
        ("no event", envelope(id, &msgpack(&[("replay_video", MP4)]))),
        ("two of them", twice),
        ("beside a web segment", beside_a_web_one),
    ] {
        let resp = test::call_service(&app, post_envelope(&s, body)).await;
        assert_eq!(resp.status(), 200, "{name}");
        let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM replays")
            .fetch_one(&s.db.pool)
            .await
            .unwrap();
        assert_eq!(kept, 0, "{name}");
        assert!(!videos_of(&s, id).exists(), "{name}");
    }
}

/// The escape of a null character, which no database text can hold, is taken
/// out of the event and not out of the package it came in.
#[actix_web::test]
async fn a_null_character_in_a_mobile_event_does_not_lose_the_segment() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let (event, _) = items(id, 0, "[]");
    let mut event: Value = serde_json::from_slice(&event).unwrap();
    event["urls"] = json!(["Cart\u{0}Activity"]);
    let rrweb = format!("{{\"segment_id\":0}}\n{}", recording(0, 1797016016162));
    let payload = msgpack(&[
        ("replay_event", event.to_string().as_bytes()),
        ("replay_recording", rrweb.as_bytes()),
        ("replay_video", MP4),
    ]);
    test::call_service(&app, post_envelope(&s, envelope(id, &payload))).await;

    let replay = ReplayService::get(&s.db.pool, s.project_id, id)
        .await
        .unwrap();
    assert_eq!(replay.url.as_deref(), Some("CartActivity"));
}

#[actix_web::test]
async fn a_mobile_recording_is_scrubbed_before_it_is_stored() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let (event, _) = items(id, 0, "[]");
    let rrweb = json!([{"type": 5, "timestamp": 1797016016162u64, "data": {"tag": "performanceSpan", "payload": {
        "op": "resource.http", "description": "https://api.example.com/?card=4111 1111 1111 1111",
        "startTimestamp": 1797016016.1, "endTimestamp": 1797016016.2,
    }}}]);
    let rrweb = format!("{{\"segment_id\":0}}\n{rrweb}");
    let payload = msgpack(&[
        ("replay_event", &event),
        ("replay_recording", rrweb.as_bytes()),
        ("replay_video", MP4),
    ]);
    let resp = test::call_service(&app, post_envelope(&s, envelope(id, &payload))).await;
    assert_eq!(resp.status(), 200);

    let store = ReplayStore::new(&s.config.replay_storage_path);
    let segments = store.segments(s.project_id, id).await.unwrap();
    let stored: Value = serde_json::from_slice(&segments[0]).unwrap();
    assert_eq!(
        stored[0]["data"]["payload"]["description"],
        "https://api.example.com/?card=[Filtered]"
    );
}
