//! The replays API the dashboard reads: `/api/projects/{id}/replays`.

use super::replay_ingest_test::{SNAPSHOT, post_envelope, segment, segment_with, setup};
use crate::common::create_test_token;
use actix_web::test;
use serde_json::Value;
use uuid::Uuid;

fn get(uri: &str, token: &str) -> actix_http::Request {
    test::TestRequest::get()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request()
}

#[actix_web::test]
async fn replays_are_listed_newest_first() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
    for id in [first, second] {
        test::call_service(&app, post_envelope(&s, segment(id, 0, SNAPSHOT))).await;
    }
    test::call_service(&app, post_envelope(&s, segment(second, 1, "[]"))).await;

    let resp = test::call_service(
        &app,
        get(&format!("/api/projects/{}/replays", s.project_id), &token),
    )
    .await;
    assert_eq!(resp.status(), 200);
    let body: Value = test::read_body_json(resp).await;

    assert_eq!(body["total_count"], 2);
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [second.to_string(), first.to_string()]);
    assert_eq!(body["items"][0]["segment_count"], 2);
    assert_eq!(body["items"][0]["duration"], 6);
}

#[actix_web::test]
async fn a_replay_is_read_with_its_recording() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let next = r#"[{"type":3,"data":{"source":2}}]"#;
    for body in [segment(id, 1, next), segment(id, 0, SNAPSHOT)] {
        test::call_service(&app, post_envelope(&s, body)).await;
    }
    let uri = format!("/api/projects/{}/replays/{id}", s.project_id);

    let replay: Value =
        test::read_body_json(test::call_service(&app, get(&uri, &token)).await).await;
    assert_eq!(replay["id"], id.to_string());
    assert_eq!(replay["segment_count"], 2);

    let resp = test::call_service(&app, get(&format!("{uri}/recording"), &token)).await;
    assert_eq!(resp.status(), 200);
    let segments: Value = test::read_body_json(resp).await;
    let expected: Value = serde_json::from_str(&format!("[{SNAPSHOT},{next}]")).unwrap();
    assert_eq!(segments, expected, "every segment, in order");

    let unknown = format!("/api/projects/{}/replays/{}", s.project_id, Uuid::new_v4());
    assert_eq!(
        test::call_service(&app, get(&unknown, &token))
            .await
            .status(),
        404
    );
    let recording = format!("{unknown}/recording");
    assert_eq!(
        test::call_service(&app, get(&recording, &token))
            .await
            .status(),
        404
    );
}

#[actix_web::test]
async fn a_deleted_replay_is_gone_with_its_recording() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    test::call_service(&app, post_envelope(&s, segment(id, 0, SNAPSHOT))).await;
    let uri = format!("/api/projects/{}/replays/{id}", s.project_id);

    let delete = test::TestRequest::delete()
        .uri(&uri)
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    assert_eq!(test::call_service(&app, delete).await.status(), 204);

    assert_eq!(
        test::call_service(&app, get(&uri, &token)).await.status(),
        404
    );
    let store = rustrak::services::replay::ReplayStore::new(&s.config.replay_storage_path);
    assert!(
        store.segments(s.project_id, id).await.is_err(),
        "file removed"
    );
}

/// Sentry's rule: a replay with no first segment has no page to play, so it
/// is not shown.
#[actix_web::test]
async fn a_replay_shows_once_its_first_segment_arrives() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let list = format!("/api/projects/{}/replays", s.project_id);

    for (number, total, status) in [(1, 0, 404), (0, 1, 200)] {
        test::call_service(&app, post_envelope(&s, segment(id, number, SNAPSHOT))).await;
        let page: Value =
            test::read_body_json(test::call_service(&app, get(&list, &token)).await).await;
        assert_eq!(page["total_count"], total);
        for part in ["", "/recording", "/errors", "/tags", "/traces"] {
            let part = format!("{list}/{id}{part}");
            let answer = test::call_service(&app, get(&part, &token)).await;
            assert_eq!(answer.status(), status, "{part}");
        }
    }
}

/// Sentry archives a deleted replay for good. A browser still recording goes
/// on sending it, and may retry what it sent before: none of it is stored.
#[actix_web::test]
async fn a_deleted_replay_stays_deleted_whatever_arrives() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let list = format!("/api/projects/{}/replays", s.project_id);
    let shown = async || {
        let page: Value =
            test::read_body_json(test::call_service(&app, get(&list, &token)).await).await;
        let one = test::call_service(&app, get(&format!("{list}/{id}"), &token)).await;
        (page["total_count"].as_i64().unwrap(), one.status().as_u16())
    };

    test::call_service(&app, post_envelope(&s, segment(id, 0, SNAPSHOT))).await;
    assert_eq!(shown().await, (1, 200));
    let delete = test::TestRequest::delete()
        .uri(&format!("{list}/{id}"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    assert_eq!(test::call_service(&app, delete).await.status(), 204);
    for number in [1, 0] {
        let late = test::call_service(&app, post_envelope(&s, segment(id, number, SNAPSHOT))).await;
        assert_eq!(late.status(), 200);
        assert_eq!(shown().await, (0, 404));
    }
    let store = rustrak::services::replay::ReplayStore::new(&s.config.replay_storage_path);
    assert!(store.segments(s.project_id, id).await.is_err(), "no file");
}

/// An SDK names the replay an error happened in in its envelope's trace
/// header (the dynamic sampling context); Relay copies it into the event's
/// `contexts.replay`. The replay then counts the error, and the issue lists
/// the replay.
#[actix_web::test]
async fn an_error_sent_during_a_replay_is_linked_to_it() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let (replay, other) = (Uuid::new_v4(), Uuid::new_v4());
    for id in [replay, other] {
        test::call_service(&app, post_envelope(&s, segment(id, 0, SNAPSHOT))).await;
    }
    let event_id = Uuid::new_v4().simple();
    let event = format!(
        r#"{{"event_id":"{event_id}","exception":{{"values":[{{"type":"Error","value":"boom"}}]}}}}"#
    );
    let body = format!(
        "{{\"event_id\":\"{event_id}\",\"trace\":{{\"trace_id\":\"{}\",\"replay_id\":\"{}\"}}}}\n{{\"type\":\"event\",\"length\":{}}}\n{event}",
        Uuid::new_v4().simple(),
        replay.simple(),
        event.len()
    );
    assert_eq!(
        test::call_service(&app, post_envelope(&s, body.into_bytes()))
            .await
            .status(),
        200
    );
    let issue_id: Uuid = crate::common::eventually(|| async {
        sqlx::query_scalar("SELECT issue_id FROM events WHERE project_id = $1")
            .bind(s.project_id)
            .fetch_optional(&s.db.pool)
            .await
            .unwrap()
    })
    .await;

    let base = format!("/api/projects/{}/replays", s.project_id);
    let detail: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}/{replay}"), &token)).await,
    )
    .await;
    assert_eq!(detail["count_errors"], 1);
    let of_issue: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}?issue_id={issue_id}"), &token)).await,
    )
    .await;
    let ids: Vec<&str> = of_issue["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [replay.to_string()]);

    // The replay's own errors, for its timeline: each with its issue.
    let errors: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}/{replay}/errors"), &token)).await,
    )
    .await;
    assert_eq!(errors.as_array().unwrap().len(), 1, "{errors}");
    assert_eq!(errors[0]["issue_id"], issue_id.to_string());
    assert_eq!(errors[0]["calculated_type"], "Error");
    assert_eq!(errors[0]["calculated_value"], "boom");
    assert!(errors[0]["timestamp"].is_string());
    let none: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}/{other}/errors"), &token)).await,
    )
    .await;
    assert_eq!(none, serde_json::json!([]));
}

/// A browser that only records once something fails
/// (`replaysOnErrorSampleRate`) is not in a replay yet when it sends the
/// error: no trace header names one, only the `replayId` tag, which Sentry
/// falls back on (snuba's `errors.rs`). `contexts.replay` still wins over it.
#[actix_web::test]
async fn the_error_that_started_a_replay_is_linked_by_its_tag() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let (as_object, as_pairs, by_context) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    for id in [as_object, as_pairs, by_context] {
        test::call_service(&app, post_envelope(&s, segment(id, 0, SNAPSHOT))).await;
    }
    for (tags, contexts) in [
        (
            serde_json::json!({ "replayId": as_object.simple() }),
            serde_json::json!({}),
        ),
        (
            serde_json::json!([["plan", "team"], ["replayId", as_pairs.simple()]]),
            serde_json::json!({}),
        ),
        (
            serde_json::json!({ "replayId": as_object.simple() }),
            serde_json::json!({ "replay": { "replay_id": by_context.simple() } }),
        ),
    ] {
        let event_id = Uuid::new_v4().simple();
        let event = serde_json::json!({
            "event_id": event_id,
            "exception": { "values": [{ "type": "Error", "value": "boom" }] },
            "tags": tags,
            "contexts": contexts,
        })
        .to_string();
        let body = format!(
            "{{\"event_id\":\"{event_id}\"}}\n{{\"type\":\"event\",\"length\":{}}}\n{event}",
            event.len()
        );
        test::call_service(&app, post_envelope(&s, body.into_bytes())).await;
    }
    crate::common::eventually(|| async {
        let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events WHERE project_id = $1")
            .bind(s.project_id)
            .fetch_one(&s.db.pool)
            .await
            .unwrap();
        (stored == 3).then_some(())
    })
    .await;

    for id in [as_object, as_pairs, by_context] {
        let uri = format!("/api/projects/{}/replays/{id}", s.project_id);
        let detail: Value =
            test::read_body_json(test::call_service(&app, get(&uri, &token)).await).await;
        assert_eq!(detail["count_errors"], 1, "{detail}");
    }
}

const MAC_CHROME: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const ANDROID_FIREFOX: &str =
    "Mozilla/5.0 (Android 14; Mobile; rv:133.0) Gecko/133.0 Firefox/133.0";

/// A first segment as the browser SDK sends it, with who and where.
fn described(id: Uuid, user_agent: &str, url: &str, email: &str) -> Vec<u8> {
    segment_with(
        id,
        0,
        SNAPSHOT,
        serde_json::json!({
            "urls": [url],
            "request": {"url": url, "headers": {"User-Agent": user_agent}},
            "user": {"id": "42", "email": email},
            "release": "shop@2.4.0",
            "environment": "production",
        }),
    )
}

#[actix_web::test]
async fn a_replay_says_who_was_where_and_on_what() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let first = described(
        id,
        MAC_CHROME,
        "https://shop.example.com/cart",
        "ana@example.com",
    );
    test::call_service(&app, post_envelope(&s, first)).await;
    // A later segment, with less said, does not take any of it back.
    test::call_service(&app, post_envelope(&s, segment(id, 1, "[]"))).await;

    let replay: Value = test::read_body_json(
        test::call_service(
            &app,
            get(
                &format!("/api/projects/{}/replays/{id}", s.project_id),
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(replay["url"], "https://shop.example.com/cart");
    assert_eq!(replay["user"], "ana@example.com");
    assert_eq!(replay["browser"], "Chrome");
    assert_eq!(replay["os"], "Mac OS X");
    assert_eq!(replay["release"], "shop@2.4.0");
    assert_eq!(replay["environment"], "production");
}

#[actix_web::test]
async fn replays_are_filtered_by_who_where_and_what() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let (mac, android) = (Uuid::new_v4(), Uuid::new_v4());
    for envelope in [
        described(
            mac,
            MAC_CHROME,
            "https://shop.example.com/cart",
            "ana@example.com",
        ),
        described(
            android,
            ANDROID_FIREFOX,
            "https://shop.example.com/pay",
            "luis@example.com",
        ),
    ] {
        test::call_service(&app, post_envelope(&s, envelope)).await;
    }
    let base = format!("/api/projects/{}/replays", s.project_id);
    let ids = |body: Value| -> Vec<String> {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect()
    };
    let list = |query: &str| {
        let uri = format!("{base}?{query}");
        let app = &app;
        let token = &token;
        async move { ids(test::read_body_json(test::call_service(app, get(&uri, token)).await).await) }
    };

    assert_eq!(
        list("browser=Firefox%20Mobile").await,
        [android.to_string()]
    );
    assert_eq!(list("os=Mac%20OS%20X,Windows").await, [mac.to_string()]);
    // Free text matches the URL or the user.
    assert_eq!(list("query=pay").await, [android.to_string()]);
    assert_eq!(list("query=ana@").await, [mac.to_string()]);
    assert_eq!(list("environment=staging").await, Vec::<String>::new());

    // What the filters can offer: every value seen, once.
    let facets: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}/facets"), &token)).await,
    )
    .await;
    assert_eq!(
        facets["browser"],
        serde_json::json!(["Chrome", "Firefox Mobile"])
    );
    assert_eq!(facets["os"], serde_json::json!(["Android", "Mac OS X"]));
    assert_eq!(facets["environment"], serde_json::json!(["production"]));
}

/// A click the browser SDK found nothing answered (`ui.slowClickDetected`).
fn slow_click(selector: &str, tag: &str, end: &str, after_ms: u32, clicks: u32) -> String {
    serde_json::json!({
        "type": 5,
        "timestamp": 1797016020000u64,
        "data": {"tag": "breadcrumb", "payload": {
            "timestamp": 1797016020.0,
            "type": "default",
            "category": "ui.slowClickDetected",
            "message": selector,
            "data": {
                "node": {"id": 7, "tagName": tag, "textContent": "Pay", "attributes": {}},
                "nodeId": 7,
                "url": "https://shop.example.com/pay",
                "endReason": end,
                "timeAfterClickMs": after_ms,
                "clickCount": clicks,
            },
        }},
    })
    .to_string()
}

#[actix_web::test]
async fn a_replay_counts_its_dead_and_rage_clicks_as_sentry_does() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let rrweb = format!(
        "[{}]",
        [
            slow_click("button#pay", "button", "timeout", 7000, 1),
            slow_click("button#pay", "button", "timeout", 7000, 5),
            // Not dead: the page answered, the wait was short, or the
            // element is not one a click is expected to do something on.
            slow_click("button#pay", "button", "mutation", 7000, 1),
            slow_click("button#pay", "button", "timeout", 3000, 1),
            slow_click("div.card", "div", "timeout", 7000, 9),
        ]
        .join(",")
    );
    test::call_service(&app, post_envelope(&s, segment(id, 0, &rrweb))).await;

    let replay: Value = test::read_body_json(
        test::call_service(
            &app,
            get(
                &format!("/api/projects/{}/replays/{id}", s.project_id),
                &token,
            ),
        )
        .await,
    )
    .await;
    // A rage click is a dead one too.
    assert_eq!(replay["count_dead_clicks"], 2);
    assert_eq!(replay["count_rage_clicks"], 1);
}

#[actix_web::test]
async fn selectors_rank_the_elements_clicks_went_unanswered_on() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let (first, second, calm) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
    let pay = slow_click("button#pay", "button", "timeout", 7000, 5);
    let menu = slow_click("a.menu", "a", "timeout", 8000, 1);
    for (id, rrweb) in [
        (first, format!("[{pay},{menu}]")),
        (second, format!("[{pay}]")),
        (calm, SNAPSHOT.to_string()),
    ] {
        test::call_service(&app, post_envelope(&s, segment(id, 0, &rrweb))).await;
    }
    let base = format!("/api/projects/{}/replays", s.project_id);

    let body: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}/selectors"), &token)).await,
    )
    .await;
    assert_eq!(body["total_count"], 2);
    assert_eq!(
        body["items"],
        serde_json::json!([
            {"dom_element": "button#pay", "count_dead_clicks": 2, "count_rage_clicks": 2},
            {"dom_element": "a.menu", "count_dead_clicks": 1, "count_rage_clicks": 0},
        ])
    );

    // A selector leads to the replays it was clicked in.
    let body: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}?selector=a.menu"), &token)).await,
    )
    .await;
    assert_eq!(body["total_count"], 1);
    assert_eq!(body["items"][0]["id"], first.to_string());
}

/// A replay compacted while it was still recording: one record holding the
/// first segments, then the ones appended after it, read back as one array.
#[actix_web::test]
async fn a_recording_spans_its_compacted_part_and_what_came_after() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let step = |n: u16| format!(r#"[{{"type":3,"timestamp":{n},"data":{{"source":2}}}}]"#);
    for n in 0..3 {
        test::call_service(&app, post_envelope(&s, segment(id, n, &step(n)))).await;
    }
    let store = rustrak::services::replay::ReplayStore::new(&s.config.replay_storage_path);
    store.compact(s.project_id, id).await.unwrap();
    for n in 3..5 {
        test::call_service(&app, post_envelope(&s, segment(id, n, &step(n)))).await;
    }

    let uri = format!("/api/projects/{}/replays/{id}/recording", s.project_id);
    let resp = test::call_service(&app, get(&uri, &token)).await;
    assert_eq!(resp.status(), 200);
    let segments: Value = test::read_body_json(resp).await;
    let expected: Value = serde_json::from_str(&format!(
        "[{}]",
        (0..5).map(step).collect::<Vec<_>>().join(",")
    ))
    .unwrap();
    assert_eq!(segments, expected);
}

/// A long recording is mostly repeated DOM: sent compressed to a browser
/// that accepts it, it crosses the network at a fraction of its size.
#[actix_web::test]
async fn a_recording_is_sent_compressed_to_a_browser_that_accepts_it() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let rows: Vec<String> = (0..2000)
        .map(|i| format!(r#"{{"type":3,"timestamp":{i},"data":{{"source":0,"texts":[{{"id":{i},"value":"*****"}}]}}}}"#))
        .collect();
    test::call_service(
        &app,
        post_envelope(&s, segment(id, 0, &format!("[{}]", rows.join(",")))),
    )
    .await;

    let resp = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!(
                "/api/projects/{}/replays/{id}/recording",
                s.project_id
            ))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .insert_header(("Accept-Encoding", "gzip, deflate, br, zstd"))
            .to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert!(resp.headers().get("content-encoding").is_some());
    let sent = test::read_body(resp).await;
    let json = format!("[[{}]]", rows.join(","));
    assert!(
        sent.len() * 10 < json.len(),
        "{} of {}",
        sent.len(),
        json.len()
    );
}

#[actix_web::test]
async fn replays_are_filtered_by_what_went_wrong_in_them() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let (calm, dead, rage, errored) = (
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    for (id, rrweb) in [
        (calm, SNAPSHOT.to_string()),
        (
            dead,
            format!("[{}]", slow_click("a.menu", "a", "timeout", 7000, 1)),
        ),
        (
            rage,
            format!(
                "[{}]",
                slow_click("button#pay", "button", "timeout", 7000, 6)
            ),
        ),
        (errored, SNAPSHOT.to_string()),
    ] {
        test::call_service(&app, post_envelope(&s, segment(id, 0, &rrweb))).await;
    }
    let event_id = Uuid::new_v4().simple();
    let event = format!(
        r#"{{"event_id":"{event_id}","exception":{{"values":[{{"type":"Error","value":"boom"}}]}}}}"#
    );
    let body = format!(
        "{{\"event_id\":\"{event_id}\",\"trace\":{{\"trace_id\":\"{}\",\"replay_id\":\"{}\"}}}}\n{{\"type\":\"event\",\"length\":{}}}\n{event}",
        Uuid::new_v4().simple(),
        errored.simple(),
        event.len()
    );
    test::call_service(&app, post_envelope(&s, body.into_bytes())).await;
    crate::common::eventually(|| async {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT replay_id FROM replay_errors WHERE project_id = $1 AND is_error",
        )
        .bind(s.project_id)
        .fetch_optional(&s.db.pool)
        .await
        .unwrap()
    })
    .await;

    let base = format!("/api/projects/{}/replays", s.project_id);
    let ids = |body: Value| -> Vec<String> {
        let mut ids: Vec<String> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect();
        ids.sort();
        ids
    };
    let sorted = |list: &[Uuid]| {
        let mut ids: Vec<String> = list.iter().map(Uuid::to_string).collect();
        ids.sort();
        ids
    };
    for (has, expected) in [
        ("rage_clicks", sorted(&[rage])),
        // A rage click is a dead one too.
        ("dead_clicks", sorted(&[dead, rage])),
        ("errors", sorted(&[errored])),
        ("rage_clicks,errors", sorted(&[rage, errored])),
    ] {
        let body = test::read_body_json(
            test::call_service(&app, get(&format!("{base}?has={has}"), &token)).await,
        )
        .await;
        assert_eq!(ids(body), expected, "has={has}");
    }
    let body: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}?errors_min=1"), &token)).await,
    )
    .await;
    assert_eq!(ids(body), sorted(&[errored]));
    let body: Value = test::read_body_json(
        test::call_service(&app, get(&format!("{base}?sort=count_errors"), &token)).await,
    )
    .await;
    assert_eq!(body["items"][0]["id"], errored.to_string());
}

/// A transaction sent during a replay names it too, as Relay normalizes
/// every event's `contexts.replay` from the trace header: what lets a trace
/// lead to the session it was recorded in.
#[actix_web::test]
async fn a_transaction_sent_during_a_replay_names_it() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay = Uuid::new_v4();
    let event_id = Uuid::new_v4().simple();
    let trace_id = Uuid::new_v4().simple();
    let txn = format!(
        r#"{{"event_id":"{event_id}","type":"transaction","transaction":"/checkout","start_timestamp":{},"timestamp":{},"contexts":{{"trace":{{"trace_id":"{trace_id}","span_id":"aaaaaaaaaaaaaaaa","op":"pageload"}}}},"spans":[]}}"#,
        chrono::Utc::now().timestamp() - 1,
        chrono::Utc::now().timestamp(),
    );
    let body = format!(
        "{{\"event_id\":\"{event_id}\",\"trace\":{{\"trace_id\":\"{trace_id}\",\"replay_id\":\"{}\"}}}}\n{{\"type\":\"transaction\",\"length\":{}}}\n{txn}",
        replay.simple(),
        txn.len()
    );
    assert_eq!(
        test::call_service(&app, post_envelope(&s, body.into_bytes()))
            .await
            .status(),
        200
    );

    let list: Value = test::read_body_json(
        test::call_service(
            &app,
            get(
                &format!("/api/projects/{}/transactions", s.project_id),
                &token,
            ),
        )
        .await,
    )
    .await;
    let id = list["items"][0]["id"].as_str().unwrap().to_string();
    let detail: Value = test::read_body_json(
        test::call_service(
            &app,
            get(
                &format!("/api/projects/{}/transactions/{id}", s.project_id),
                &token,
            ),
        )
        .await,
    )
    .await;
    assert_eq!(
        detail["data"]["contexts"]["replay"]["replay_id"],
        replay.simple().to_string()
    );
}

/// More tags than one statement can carry are kept all the same.
#[actix_web::test]
async fn a_segment_with_thousands_of_tags_keeps_them_all() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let own: serde_json::Map<String, Value> = (0..20_000)
        .map(|n| (format!("tag-{n}"), Value::from("x")))
        .collect();
    test::call_service(
        &app,
        post_envelope(
            &s,
            segment_with(id, 0, SNAPSHOT, serde_json::json!({ "tags": own })),
        ),
    )
    .await;

    let tags: Value = test::read_body_json(
        test::call_service(
            &app,
            get(
                &format!("/api/projects/{}/replays/{id}/tags", s.project_id),
                &token,
            ),
        )
        .await,
    )
    .await;
    let kept = tags.as_array().unwrap();
    let kept = kept
        .iter()
        .filter(|tag| tag["key"].as_str().unwrap().starts_with("tag-"));
    assert_eq!(kept.count(), 20_000);
}

/// Sentry's Tags tab: every segment's tags and what the replay says about
/// where it ran, each key with all the values it took.
#[actix_web::test]
async fn a_replays_tags_are_those_of_every_segment() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let fields = |release: &str, page: &str| {
        serde_json::json!({
            "replay_type": "session",
            "platform": "javascript",
            "release": release,
            "environment": "production",
            "tags": {"page": page},
            "sdk": {"name": "sentry.javascript.react", "version": "10.30.0"},
            "contexts": {"browser": {"name": "Chrome", "version": "131.0.0"},
                         "os": {"name": "Mac OS X", "version": "10.15.7"}},
            "user": {"id": 42, "email": "ana@example.com", "ip_address": "10.0.0.1"},
        })
    };
    for (segment, release, page) in [(0, "shop@1.0", "checkout"), (1, "shop@1.1", "cart")] {
        test::call_service(
            &app,
            post_envelope(
                &s,
                segment_with(id, segment, SNAPSHOT, fields(release, page)),
            ),
        )
        .await;
    }

    let tags: Value = test::read_body_json(
        test::call_service(
            &app,
            get(
                &format!("/api/projects/{}/replays/{id}/tags", s.project_id),
                &token,
            ),
        )
        .await,
    )
    .await;
    let read = |key: &str| -> Vec<String> {
        tags.as_array()
            .unwrap()
            .iter()
            .find(|t| t["key"] == key)
            .map(|t| serde_json::from_value(t["values"].clone()).unwrap())
            .unwrap_or_default()
    };
    assert_eq!(read("page"), ["cart", "checkout"]);
    assert_eq!(read("releases"), ["shop@1.0", "shop@1.1"]);
    assert_eq!(read("environment"), ["production"]);
    assert_eq!(read("platform"), ["javascript"]);
    assert_eq!(read("replayType"), ["session"]);
    assert_eq!(read("browser.name"), ["Chrome"]);
    assert_eq!(read("browser.version"), ["131.0.0"]);
    assert_eq!(read("os.name"), ["Mac OS X"]);
    assert_eq!(read("os.version"), ["10.15.7"]);
    assert_eq!(read("sdk.name"), ["sentry.javascript.react"]);
    assert_eq!(read("sdk.version"), ["10.30.0"]);
    assert_eq!(read("user.id"), ["42"]);
    assert_eq!(read("user.email"), ["ana@example.com"]);
    assert_eq!(read("user.ip"), ["10.0.0.1"]);
    // Sorted by key, as the tab lists them.
    let keys: Vec<&str> = tags
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["key"].as_str().unwrap())
        .collect();
    let mut sorted = keys.clone();
    sorted.sort_unstable();
    assert_eq!(keys, sorted);
}

/// Sentry's Trace tab: the transactions of the traces a replay's segments
/// name (`trace_ids`), oldest first; none of another session's.
#[actix_web::test]
async fn a_replay_lists_the_transactions_of_its_traces() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let (ours, later, theirs) = (
        Uuid::new_v4().simple().to_string(),
        Uuid::new_v4().simple().to_string(),
        Uuid::new_v4().simple().to_string(),
    );
    let now = chrono::Utc::now().timestamp() as f64;
    for (segment, trace) in [(0, &ours), (1, &later)] {
        test::call_service(
            &app,
            post_envelope(
                &s,
                segment_with(
                    id,
                    segment,
                    SNAPSHOT,
                    serde_json::json!({
                        "trace_ids": [trace],
                        "replay_start_timestamp": now - 5.0,
                        "timestamp": now,
                    }),
                ),
            ),
        )
        .await;
    }
    for (trace, name, op, at) in [
        (&ours, "/checkout", "pageload", now - 3.0),
        (&later, "/api/pay", "http.client", now - 1.0),
        (&theirs, "/elsewhere", "pageload", now - 2.0),
    ] {
        let event_id = Uuid::new_v4().simple();
        let txn = format!(
            r#"{{"event_id":"{event_id}","type":"transaction","transaction":"{name}","start_timestamp":{at},"timestamp":{},"contexts":{{"trace":{{"trace_id":"{trace}","span_id":"aaaaaaaaaaaaaaaa","op":"{op}","status":"ok"}}}},"spans":[]}}"#,
            at + 0.5
        );
        let body = format!(
            "{{\"event_id\":\"{event_id}\"}}\n{{\"type\":\"transaction\",\"length\":{}}}\n{txn}",
            txn.len()
        );
        test::call_service(&app, post_envelope(&s, body.into_bytes())).await;
    }

    let traces: Value = test::read_body_json(
        test::call_service(
            &app,
            get(
                &format!("/api/projects/{}/replays/{id}/traces", s.project_id),
                &token,
            ),
        )
        .await,
    )
    .await;
    let rows: Vec<(&str, &str, &str)> = traces
        .as_array()
        .unwrap_or_else(|| panic!("{traces}"))
        .iter()
        .map(|t| {
            (
                t["transaction_name"].as_str().unwrap(),
                t["op"].as_str().unwrap(),
                t["trace_id"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("/checkout", "pageload", ours.as_str()),
            ("/api/pay", "http.client", later.as_str())
        ]
    );
    assert_eq!(traces[0]["duration_ms"], 500.0);
}

/// Errors and transactions belong to Issues and Performance: seeing a replay
/// does not show them to who cannot see those.
#[actix_web::test]
async fn a_replays_errors_and_traces_need_their_own_permission() {
    use rustrak::models::{
        Permission,
        rbac::{Action, Resource},
    };
    use rustrak::services::RoleService;

    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    test::call_service(&app, post_envelope(&s, segment(id, 0, SNAPSHOT))).await;

    for (name, also, statuses) in [
        ("none", None, [200, 403, 403]),
        ("issues", Some(Resource::Issues), [200, 200, 403]),
        ("performance", Some(Resource::Performance), [200, 403, 200]),
    ] {
        let user = crate::common::seed_user(
            &s.db.pool,
            &format!("{name}@example.com"),
            rustrak::models::UserRole::Member,
        )
        .await;
        let permissions = [Some(Resource::Replays), also]
            .into_iter()
            .flatten()
            .map(|resource| Permission {
                resource,
                action: Action::Read,
            })
            .collect();
        let role = RoleService::create(&s.db.pool, name, "", permissions, vec![])
            .await
            .unwrap();
        RoleService::assign(&s.db.pool, user.id, role.id, Some(s.project_id))
            .await
            .unwrap();
        let token = crate::common::token_for(&s.db.pool, user.id).await;
        let mut got = Vec::new();
        for path in ["", "/errors", "/traces"] {
            let uri = format!("/api/projects/{}/replays/{id}{path}", s.project_id);
            got.push(
                test::call_service(&app, get(&uri, &token))
                    .await
                    .status()
                    .as_u16(),
            );
        }
        assert_eq!(got, statuses, "{name}");
    }
}

#[actix_web::test]
async fn a_replay_that_does_not_exist_has_no_parts() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    for path in ["errors", "tags", "traces", "recording"] {
        let uri = format!(
            "/api/projects/{}/replays/{}/{path}",
            s.project_id,
            Uuid::new_v4()
        );
        let status = test::call_service(&app, get(&uri, &token)).await.status();
        assert_eq!(status, 404, "{path}");
    }
}

#[actix_web::test]
async fn a_list_stands_any_page_and_a_filter_given_many_times() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let base = format!("/api/projects/{}/replays", s.project_id);
    test::call_service(
        &app,
        post_envelope(&s, segment(Uuid::new_v4(), 0, SNAPSHOT)),
    )
    .await;

    for path in ["", "/selectors"] {
        let uri = format!("{base}{path}?page=4611686018427387905&per_page=4");
        let resp = test::call_service(&app, get(&uri, &token)).await;
        assert_eq!(resp.status(), 200, "{path}");
        let body: Value = test::read_body_json(resp).await;
        assert_eq!(body["items"], serde_json::json!([]), "{path}");
    }
    let uri = format!("{base}?has={}", "errors,".repeat(1100));
    let status = test::call_service(&app, get(&uri, &token)).await.status();
    assert_eq!(status, 200);
}

/// A phone with no signal keeps its replay and its transactions, and sends
/// them hours after they happened.
#[actix_web::test]
async fn transactions_sent_late_are_still_the_replays() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let id = Uuid::new_v4();
    let trace = Uuid::new_v4().simple().to_string();
    let then = chrono::Utc::now().timestamp() as f64 - 6.0 * 3600.0;
    let fields = serde_json::json!({
        "trace_ids": [trace],
        "replay_start_timestamp": then - 5.0,
        "timestamp": then,
    });
    test::call_service(
        &app,
        post_envelope(&s, segment_with(id, 0, SNAPSHOT, fields)),
    )
    .await;
    let event_id = Uuid::new_v4().simple();
    let txn = serde_json::json!({
        "event_id": event_id.to_string(), "type": "transaction", "transaction": "/pay",
        "start_timestamp": then - 2.0, "timestamp": then - 1.0, "spans": [],
        "contexts": {"trace": {"trace_id": trace, "span_id": "aaaaaaaaaaaaaaaa", "op": "ui.load"}},
    })
    .to_string();
    let body = format!(
        "{{\"event_id\":\"{event_id}\"}}\n{{\"type\":\"transaction\",\"length\":{}}}\n{txn}",
        txn.len()
    );
    test::call_service(&app, post_envelope(&s, body.into_bytes())).await;

    let uri = format!("/api/projects/{}/replays/{id}/traces", s.project_id);
    let traces: Value =
        test::read_body_json(test::call_service(&app, get(&uri, &token)).await).await;
    assert_eq!(traces[0]["transaction_name"], "/pay", "{traces}");
}
