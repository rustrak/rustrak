//! The issues Sentry raises from what a replay recorded: a rage click and a
//! React hydration error.

use super::replay_ingest_test::{Setup, items, post_envelope, segment_with, setup};
use crate::common::create_test_token;
use actix_web::test;
use rustrak::db::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

/// A click on `selector` repeated `clicks` times that nothing answered.
fn rage_click(selector: &str, clicks: u32, url: Option<&str>) -> Value {
    json!({
        "type": 5,
        "timestamp": 1797016020000u64,
        "data": {"tag": "breadcrumb", "payload": {
            "timestamp": 1797016020.5,
            "type": "default",
            "category": "ui.slowClickDetected",
            "message": selector,
            "data": {
                "node": {
                    "id": 7,
                    "tagName": "button",
                    "textContent": "Pay",
                    "attributes": {
                        "id": "pay",
                        "class": "btn primary",
                        "aria-label": "Pay now",
                        "data-sentry-component": "PayButton",
                    },
                },
                "nodeId": 7,
                "url": url,
                "endReason": "timeout",
                "timeAfterClickMs": 7000,
                "clickCount": clicks,
            },
        }},
    })
}

fn hydration_error(url: Option<&str>) -> Value {
    json!({
        "type": 5,
        "timestamp": 1797016021000u64,
        "data": {"tag": "breadcrumb", "payload": {
            "timestamp": 1797016021.0,
            "type": "default",
            "category": "replay.hydrate-error",
            "data": {"url": url},
        }},
    })
}

const PAY: &str = "https://shop.example.com/pay";

#[derive(Debug, sqlx::FromRow)]
struct IssueRow {
    id: Uuid,
    issue_type: String,
    issue_category: String,
    calculated_type: String,
    calculated_value: String,
    culprit: String,
    level: Option<String>,
    priority: Option<String>,
    digested_event_count: i32,
}

async fn issues(pool: &DbPool, project_id: i32) -> Vec<IssueRow> {
    sqlx::query_as(
        "SELECT id, issue_type, issue_category, calculated_type, calculated_value, culprit, \
         level, priority, digested_event_count \
         FROM issues WHERE project_id = $1 ORDER BY digest_order",
    )
    .bind(project_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// The project's issues once the digest has taken everything ingest spooled.
async fn digested(s: &Setup, events: i32) -> Vec<IssueRow> {
    crate::common::eventually(|| async {
        let rows = issues(&s.db.pool, s.project_id).await;
        let counted: i32 = rows.iter().map(|r| r.digested_event_count).sum();
        (counted >= events && !crate::common::has_files(&s.config.ingest_dir)).then_some(rows)
    })
    .await
}

/// Sends one segment holding `events`, and expects it accepted.
macro_rules! send {
    ($app:expr, $s:expr, $id:expr, $segment:expr, $events:expr, $fields:expr) => {
        assert_eq!(
            test::call_service(
                &$app,
                post_envelope(
                    &$s,
                    segment_with($id, $segment, &json!($events).to_string(), $fields)
                )
            )
            .await
            .status(),
            200
        )
    };
}

#[actix_web::test]
async fn a_rage_click_becomes_an_issue_that_leads_back_to_its_replay() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let replay = Uuid::new_v4();
    send!(
        app,
        s,
        replay,
        0,
        [rage_click("button#pay", 5, Some(PAY))],
        json!({
            "platform": "javascript",
            "release": "web@1.2.0",
            "environment": "staging",
            "user": {"email": "jane@example.com"},
            "tags": {"plan": "pro"},
            "trace_ids": ["0123456789abcdef0123456789abcdef"],
            "contexts": {
                "browser": {"name": "Firefox"},
                "replay": {"replay_id": "ffffffffffffffffffffffffffffffff"},
            },
        })
    );

    let rows = digested(&s, 1).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    let issue = &rows[0];
    assert_eq!(issue.issue_type, "replay_click_rage");
    assert_eq!(issue.issue_category, "frontend");
    assert_eq!(issue.calculated_type, "Rage Click");
    assert_eq!(issue.calculated_value, "button#pay");
    assert_eq!(issue.culprit, PAY);
    assert_eq!(issue.level.as_deref(), Some("error"));
    assert_eq!(issue.priority.as_deref(), Some("medium"));

    let (id, event_type): (Uuid, String) =
        sqlx::query_as("SELECT id, event_type FROM events WHERE issue_id = $1")
            .bind(issue.id)
            .fetch_one(&s.db.pool)
            .await
            .unwrap();
    assert_eq!(event_type, "generic", "kept out of the error counts");
    let data = crate::common::stored_json(&s.db.pool, "events", id).await;
    assert_eq!(
        data["contexts"]["trace"]["trace_id"],
        "0123456789abcdef0123456789abcdef"
    );
    assert_eq!(data["platform"], "javascript");
    assert_eq!(data["release"], "web@1.2.0");
    assert_eq!(data["environment"], "staging");
    assert_eq!(data["user"]["email"], "jane@example.com");
    assert_eq!(data["tags"]["plan"], "pro");
    assert_eq!(data["tags"]["url"], PAY);
    assert_eq!(data["tags"]["replayId"], json!(replay.simple().to_string()));
    // The SDK's own contexts stay, but never in place of the replay it came from.
    assert_eq!(data["contexts"]["browser"]["name"], "Firefox");
    assert_eq!(
        data["contexts"]["replay"]["replay_id"],
        json!(replay.simple().to_string())
    );
    assert_eq!(data["timestamp"].as_f64(), Some(1797016020.5));
    let evidence = &data["occurrence"]["evidence"];
    assert_eq!(evidence["selector"], "button#pay");
    assert_eq!(evidence["component_name"], "PayButton");
    assert_eq!(
        evidence["clicked_element"],
        r#"button#pay.btn.primary[aria="Pay now"][data-sentry-component="PayButton"]"#
    );

    // The issue lists the replay, and a list of its category lists it.
    let get = |uri: String| {
        test::TestRequest::get()
            .uri(&uri)
            .insert_header(("Authorization", format!("Bearer {token}")))
            .to_request()
    };
    let base = format!("/api/projects/{}", s.project_id);
    let replays: Value = test::read_body_json(
        test::call_service(&app, get(format!("{base}/replays?issue_id={}", issue.id))).await,
    )
    .await;
    assert_eq!(replays["items"][0]["id"], replay.to_string());
    // As in Sentry, the replay does not count it among its errors.
    assert_eq!(replays["items"][0]["count_errors"], 0);
    assert_eq!(replays["items"][0]["count_rage_clicks"], 1);
    let errors: Value = test::read_body_json(
        test::call_service(&app, get(format!("{base}/replays/{replay}/errors"))).await,
    )
    .await;
    assert_eq!(errors, json!([]));
    for (query, expected) in [("category=frontend", 1), ("category=error", 0)] {
        let list: Value = test::read_body_json(
            test::call_service(&app, get(format!("{base}/issues?{query}"))).await,
        )
        .await;
        assert_eq!(list["total_count"], expected, "{query}");
    }
}

#[actix_web::test]
async fn rage_clicks_group_by_selector_and_a_retry_adds_none() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
    let pay = || rage_click("button#pay", 5, Some(PAY));
    send!(app, s, first, 0, [pay()], json!({}));
    // The same segment again, as an SDK retries it.
    send!(app, s, first, 0, [pay()], json!({}));
    send!(
        app,
        s,
        second,
        0,
        [pay(), rage_click("a.help", 6, Some(PAY))],
        json!({})
    );

    let rows = digested(&s, 3).await;
    let mut counts: Vec<(&str, i32)> = rows
        .iter()
        .map(|r| (&*r.calculated_value, r.digested_event_count))
        .collect();
    counts.sort_unstable();
    assert_eq!(counts, [("a.help", 1), ("button#pay", 2)]);
}

/// Sentry raises none for a click that is only dead, one with no URL, and a
/// recording that came without its `replay_event`.
#[actix_web::test]
async fn only_a_rage_click_with_a_url_and_an_event_raises_an_issue() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    send!(
        app,
        s,
        Uuid::new_v4(),
        0,
        [
            rage_click("button#dead", 4, Some(PAY)),
            rage_click("button#nowhere", 5, None),
        ],
        json!({})
    );
    let alone = Uuid::new_v4();
    let events = json!([rage_click("button#alone", 5, Some(PAY))]).to_string();
    let (_, recording) = items(alone, 0, &events);
    let mut body = format!(
        "{{\"event_id\":\"{}\"}}\n{{\"type\":\"replay_recording\",\"length\":{}}}\n",
        alone.simple(),
        recording.len()
    )
    .into_bytes();
    body.extend(recording);
    assert_eq!(
        test::call_service(&app, post_envelope(&s, body))
            .await
            .status(),
        200
    );
    // One that does, so the digest has something to finish.
    send!(
        app,
        s,
        Uuid::new_v4(),
        0,
        [rage_click("button#pay", 5, Some(PAY))],
        json!({})
    );

    let rows = digested(&s, 1).await;
    let values: Vec<&str> = rows.iter().map(|r| &*r.calculated_value).collect();
    assert_eq!(values, ["button#pay"]);
}

#[actix_web::test]
async fn every_hydration_error_of_a_project_is_one_issue() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    for url in [Some(PAY), Some("https://shop.example.com/cart"), None] {
        send!(app, s, Uuid::new_v4(), 0, [hydration_error(url)], json!({}));
    }

    let rows = digested(&s, 3).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].digested_event_count, 3);
    assert_eq!(rows[0].issue_type, "replay_hydration_error");
    assert_eq!(rows[0].issue_category, "frontend");
    assert_eq!(rows[0].calculated_type, "Hydration Error");
    assert_eq!(rows[0].priority.as_deref(), Some("medium"));
    let environment: String = sqlx::query_scalar("SELECT environment FROM events LIMIT 1")
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(environment, "production", "Sentry's default");
}

/// Sentry's `sentry:replay_rage_click_issues` and
/// `sentry:replay_hydration_error_issues`, on by default.
#[actix_web::test]
async fn a_project_turns_each_kind_off() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let patch = |body: Value| {
        test::TestRequest::patch()
            .uri(&format!("/api/projects/{}", s.project_id))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(body)
            .to_request()
    };
    let both = || {
        [
            rage_click("button#pay", 5, Some(PAY)),
            hydration_error(Some(PAY)),
        ]
    };

    let resp = test::call_service(&app, patch(json!({"replay_rage_click_issues": false}))).await;
    assert_eq!(resp.status(), 200);
    let project: Value = test::read_body_json(resp).await;
    assert_eq!(project["replay_rage_click_issues"], false);
    assert_eq!(project["replay_hydration_error_issues"], true);
    send!(app, s, Uuid::new_v4(), 0, both(), json!({}));
    let rows = digested(&s, 1).await;
    let types: Vec<&str> = rows.iter().map(|r| &*r.issue_type).collect();
    assert_eq!(types, ["replay_hydration_error"]);

    let body = json!({
        "replay_rage_click_issues": true,
        "replay_hydration_error_issues": false,
    });
    assert_eq!(test::call_service(&app, patch(body)).await.status(), 200);
    send!(app, s, Uuid::new_v4(), 0, both(), json!({}));
    let rows = digested(&s, 2).await;
    let counts: Vec<(&str, i32)> = rows
        .iter()
        .map(|r| (&*r.issue_type, r.digested_event_count))
        .collect();
    assert_eq!(
        counts,
        [("replay_hydration_error", 1), ("replay_click_rage", 1)]
    );
}

/// A replay does not take from the event quota, so what it raises must:
/// anyone holding the DSN could store events without limit otherwise.
#[actix_web::test]
async fn what_a_replay_raises_takes_from_the_quota() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    sqlx::query("UPDATE projects SET rate_limit_per_hour = 2 WHERE id = $1")
        .bind(s.project_id)
        .execute(&s.db.pool)
        .await
        .unwrap();
    let clicks: Vec<Value> = (0..5)
        .map(|n| rage_click(&format!("button#b{n}"), 5, Some(PAY)))
        .collect();
    send!(app, s, Uuid::new_v4(), 0, clicks, json!({}));

    assert_eq!(digested(&s, 2).await.len(), 2);
}

#[actix_web::test]
async fn one_segment_raises_a_hundred_events_at_most() {
    let s = setup().await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let errors: Vec<Value> = (0..150).map(|_| hydration_error(Some(PAY))).collect();
    send!(app, s, Uuid::new_v4(), 0, errors, json!({}));

    let rows = digested(&s, 100).await;
    assert_eq!(rows[0].digested_event_count, 100);
}
