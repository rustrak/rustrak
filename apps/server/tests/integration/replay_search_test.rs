//! Sorting and searching a project's replays.

use super::replay_ingest_test::{post_envelope, segment_with, setup};
use crate::common::create_test_token;
use actix_web::test;
use serde_json::{Value, json};
use uuid::Uuid;

fn click(selector: &str, clicks: u32) -> Value {
    json!({
        "type": 5,
        "timestamp": 1797016020000u64,
        "data": {"tag": "breadcrumb", "payload": {
            "timestamp": 1797016020.0,
            "category": "ui.slowClickDetected",
            "message": selector,
            "data": {
                "node": {"id": 7, "tagName": "button"},
                "endReason": "timeout",
                "timeAfterClickMs": 7000,
                "clickCount": clicks,
            },
        }},
    })
}

/// Sends one segment and expects it accepted.
macro_rules! send {
    ($app:expr, $s:expr, $id:expr, $segment:expr, [$($event:expr),*], $fields:expr) => {
        assert_eq!(
            test::call_service(
                &$app,
                post_envelope(
                    &$s,
                    segment_with($id, $segment, &json!([$($event),*]).to_string(), $fields)
                )
            )
            .await
            .status(),
            200
        )
    };
}

/// The names of the replays a list answers, in its order.
macro_rules! list {
    ($app:expr, $s:expr, $token:expr, $names:expr, $query:expr) => {{
        let uri = format!("/api/projects/{}/replays?{}", $s.project_id, $query);
        let request = test::TestRequest::get()
            .uri(&uri)
            .insert_header(("Authorization", format!("Bearer {}", $token)))
            .to_request();
        let resp = test::call_service(&$app, request).await;
        assert_eq!(resp.status(), 200, "{uri}");
        let body: Value = test::read_body_json(resp).await;
        let names: Vec<&str> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let id = r["id"].as_str().unwrap();
                $names.iter().find(|(_, n)| n.to_string() == id).unwrap().0
            })
            .collect();
        assert_eq!(body["total_count"], names.len(), "{uri}");
        names
    }};
}

const START: f64 = 1797016000.0;

#[actix_web::test]
async fn replays_sort_by_every_figure_the_list_shows() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let names = [
        ("short", Uuid::new_v4()),
        ("long", Uuid::new_v4()),
        ("angry", Uuid::new_v4()),
    ];
    let at = |start: f64, seconds: f64, browser: &str, os: &str, urls: Value| {
        json!({
            "replay_start_timestamp": START + start,
            "timestamp": START + start + seconds,
            "urls": urls,
            "contexts": {"browser": {"name": browser}, "os": {"name": os}},
        })
    };
    let pages = json!(["https://a.example.com/1", "https://a.example.com/2"]);
    send!(
        app,
        s,
        names[0].1,
        0,
        [],
        at(0.0, 5.0, "Firefox", "Windows", json!([]))
    );
    send!(
        app,
        s,
        names[1].1,
        0,
        [],
        at(10.0, 90.0, "Chrome", "Android", pages)
    );
    send!(
        app,
        s,
        names[2].1,
        0,
        [click("button#a", 1), click("button#b", 6)],
        at(
            20.0,
            30.0,
            "Safari",
            "Mac OS X",
            json!(["https://a.example.com/1"])
        )
    );

    for (query, expected) in [
        ("", ["angry", "long", "short"]),
        ("sort=started_at&order=asc", ["short", "long", "angry"]),
        ("sort=duration", ["long", "angry", "short"]),
        ("sort=duration&order=asc", ["short", "angry", "long"]),
        ("sort=browser&order=asc", ["long", "short", "angry"]),
        ("sort=os&order=asc", ["long", "angry", "short"]),
        // The rest tie, and a tie is the latest first whatever the order.
        ("sort=count_dead_clicks", ["angry", "long", "short"]),
        (
            "sort=count_dead_clicks&order=asc",
            ["long", "short", "angry"],
        ),
        (
            "sort=count_rage_clicks&order=asc",
            ["long", "short", "angry"],
        ),
        ("sort=activity", ["long", "angry", "short"]),
    ] {
        assert_eq!(list!(app, s, token, names, query), expected, "{query}");
    }
}

#[actix_web::test]
async fn replays_are_found_by_anything_they_say() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let names = [("ana", Uuid::new_v4()), ("luis", Uuid::new_v4())];
    send!(
        app,
        s,
        names[0].1,
        0,
        [],
        json!({
            "urls": ["https://shop.example.com/"],
            "user": {"email": "ana@example.com", "id": "u-778"},
            "release": "shop@1.0.0",
            "tags": {"plan": "Enterprise"},
        })
    );
    // A page reached later is in a later segment.
    send!(
        app,
        s,
        names[0].1,
        1,
        [],
        json!({"urls": ["https://shop.example.com/checkout"]})
    );
    send!(
        app,
        s,
        names[1].1,
        0,
        [],
        json!({
            "urls": ["https://shop.example.com/"],
            "user": {"email": "luis@example.com"},
            "release": "shop@2.0.0",
        })
    );

    for (query, expected) in [
        ("query=checkout", vec!["ana"]),
        ("query=enterprise", vec!["ana"]),
        ("query=u-778", vec!["ana"]),
        ("query=shop%402", vec!["luis"]),
        ("query=shop.example.com", vec!["luis", "ana"]),
        ("query=nothing", vec![]),
        ("release=shop%401.0.0", vec!["ana"]),
        ("release=shop%401.0.0,shop%402.0.0", vec!["luis", "ana"]),
    ] {
        let mut found = list!(app, s, token, names, query);
        found.sort_unstable();
        let mut expected = expected;
        expected.sort_unstable();
        assert_eq!(found, expected, "{query}");
    }
    // Its id, as an event's `contexts.replay` and as the address write it.
    let id = names[1].1;
    for query in [format!("query={id}"), format!("query={}", id.simple())] {
        assert_eq!(list!(app, s, token, names, query), ["luis"], "{query}");
    }
}

#[actix_web::test]
async fn replays_are_narrowed_by_how_long_and_how_many() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let names = [("short", Uuid::new_v4()), ("long", Uuid::new_v4())];
    let lasting = |seconds: f64| {
        json!({
            "replay_start_timestamp": START,
            "timestamp": START + seconds,
        })
    };
    send!(app, s, names[0].1, 0, [click("a", 1)], lasting(5.4));
    send!(
        app,
        s,
        names[1].1,
        0,
        [click("a", 1), click("b", 5), click("c", 7)],
        lasting(60.0)
    );

    for (query, expected) in [
        // The seconds the list shows: 5.4 reads as 5.
        ("duration_min=6", "long"),
        ("duration_min=60", "long"),
        ("duration_max=5", "short"),
        ("duration_min=5&duration_max=59", "short"),
        ("dead_clicks_min=2", "long"),
        ("dead_clicks_max=2", "short"),
        ("rage_clicks_min=2", "long"),
        ("rage_clicks_max=0", "short"),
    ] {
        assert_eq!(list!(app, s, token, names, query), [expected], "{query}");
    }
    assert!(list!(app, s, token, names, "errors_min=1").is_empty());
}

/// Postgres indexes no value past 2,700 bytes: one this long made the whole
/// segment fail. Relay cuts a tag at 200 characters.
#[actix_web::test]
async fn a_tag_or_selector_too_long_to_index_is_cut() {
    let s = setup().await;
    let token = create_test_token(&s.db.pool).await;
    let app = crate::common::app_with_config(&s.db.pool, s.config.clone()).await;
    let names = [("one", Uuid::new_v4())];
    // Random enough not to be compressed back under the limit.
    let long: String = (0..400).map(|_| Uuid::new_v4().to_string()).collect();
    send!(
        app,
        s,
        names[0].1,
        0,
        [click(&format!("button#{long}"), 5)],
        json!({
            "urls": [format!("https://shop.example.com/{long}")],
            "trace_ids": [long],
            "tags": {"token": long},
        })
    );
    assert_eq!(list!(app, s, token, names, "rage_clicks_min=1"), ["one"]);
    let value: String = sqlx::query_scalar("SELECT value FROM replay_tags WHERE key = 'token'")
        .fetch_one(&s.db.pool)
        .await
        .unwrap();
    assert_eq!(value.chars().count(), 200);
}
