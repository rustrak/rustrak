//! Sentry's "Data Scrubber" at ingest: on for a new project, per project
//! (`scrub_data`, `scrub_defaults`, `sensitive_fields`, `safe_fields`) and
//! for the whole instance (`RUSTRAK_SCRUB_DATA` and the rest).

use actix_web::dev::{Service, ServiceResponse};
use actix_web::http::StatusCode;
use actix_web::test;
use serde_json::{Value, json};

use crate::common::{TestDb, create_ingest_project, create_test_token};

struct Project {
    id: i32,
    key: String,
    token: String,
}

async fn project(db: &TestDb) -> Project {
    let (id, key) = create_ingest_project(&db.pool, "Private").await;
    Project {
        id,
        key,
        token: create_test_token(&db.pool).await,
    }
}

async fn patch<S>(app: &S, project: &Project, body: Value) -> (StatusCode, Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let req = test::TestRequest::patch()
        .uri(&format!("/api/projects/{}", project.id))
        .insert_header(("Authorization", format!("Bearer {}", project.token)))
        .set_json(body)
        .to_request();
    let resp = test::call_service(app, req).await;
    (resp.status(), test::read_body_json(resp).await)
}

async fn send<S>(app: &S, project: &Project, item_type: &str, item: &Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let body = item.to_string();
    let header = json!({ "type": item_type, "length": body.len() });
    let event_id = uuid::Uuid::new_v4().simple().to_string();
    let envelope = format!("{}\n{header}\n{body}", json!({ "event_id": event_id }));
    let req = test::TestRequest::post()
        .uri(&format!(
            "/api/{}/envelope/?sentry_key={}&sentry_version=7",
            project.id, project.key
        ))
        .set_payload(envelope)
        .to_request();
    let resp = test::call_service(app, req).await;
    assert_eq!(resp.status(), 200);
}

fn error_event(extra: Value) -> Value {
    json!({
        "event_id": uuid::Uuid::new_v4().simple().to_string(),
        "timestamp": chrono::Utc::now().timestamp() as f64,
        "platform": "python",
        "level": "error",
        "exception": { "values": [{ "type": "ValueError", "value": "password hunter2 rejected" }] },
        "extra": extra,
    })
}

async fn stored_event(db: &TestDb, project: &Project) -> Value {
    let id: uuid::Uuid = crate::common::eventually(|| async {
        sqlx::query_scalar("SELECT id FROM events WHERE project_id = $1")
            .bind(project.id)
            .fetch_optional(&db.pool)
            .await
            .unwrap()
    })
    .await;
    crate::common::stored_json(&db.pool, "events", id).await
}

#[actix_web::test]
async fn a_new_project_scrubs_with_the_defaults() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    let (status, body) = patch(&app, &project, json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["scrub_data"], true);
    assert_eq!(body["scrub_defaults"], true);
    assert_eq!(body["sensitive_fields"], json!([]));
    assert_eq!(body["safe_fields"], json!([]));

    send(
        &app,
        &project,
        "event",
        &error_event(json!({ "password": "hunter2", "plan": "pro" })),
    )
    .await;
    let event = stored_event(&db, &project).await;
    assert_eq!(
        event["extra"],
        json!({ "password": "[Filtered]", "plan": "pro" })
    );
    // What was filtered, kept with the event for the dashboard to show.
    assert_eq!(
        event["_meta"]["extra"]["password"][""]["rem"],
        json!([["@password:filter", "s", 0, 10]])
    );
    assert_eq!(
        event["exception"]["values"][0]["value"],
        "password hunter2 rejected"
    );
}

#[actix_web::test]
async fn a_project_sets_its_scrubbing() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    let settings = json!({
        "scrub_defaults": false,
        "sensitive_fields": ["pin", " ", "plan"],
        "safe_fields": ["plan"],
    });
    let (status, body) = patch(&app, &project, settings).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["scrub_defaults"], false);
    assert_eq!(body["sensitive_fields"], json!(["pin", "plan"]));
    assert_eq!(body["safe_fields"], json!(["plan"]));

    let extra = json!({ "password": "hunter2", "pin": "1234", "plan": "pro" });
    send(&app, &project, "event", &error_event(extra)).await;
    let event = stored_event(&db, &project).await;
    assert_eq!(
        event["extra"],
        json!({ "password": "hunter2", "pin": "[Filtered]", "plan": "pro" })
    );
}

#[actix_web::test]
async fn a_project_can_stop_scrubbing() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (status, body) = patch(&app, &project, json!({ "scrub_data": false })).await;
    assert_eq!(status, 200, "{body}");

    send(
        &app,
        &project,
        "event",
        &error_event(json!({ "password": "hunter2" })),
    )
    .await;
    assert_eq!(
        stored_event(&db, &project).await["extra"]["password"],
        "hunter2"
    );
}

/// The instance's settings add to every project's, as an organization's do
/// in Sentry: a project cannot turn off what the instance requires.
#[actix_web::test]
async fn the_instance_s_settings_apply_to_every_project() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let config = rustrak::config::Config {
        scrub_data: true,
        scrub_defaults: true,
        sensitive_fields: vec!["pin".into()],
        safe_fields: vec!["plan_password".into()],
        pii_config: Some(json!({ "applications": { "extra.note": ["@ip"] } }).to_string()),
        ..crate::common::config()
    };
    let app = crate::common::app_with_config(&db.pool, config).await;
    let (status, body) = patch(&app, &project, json!({ "scrub_data": false })).await;
    assert_eq!(status, 200, "{body}");

    let extra =
        json!({ "password": "x", "pin": "1234", "plan_password": "kept", "note": "from 10.0.0.1" });
    send(&app, &project, "event", &error_event(extra)).await;
    assert_eq!(
        stored_event(&db, &project).await["extra"],
        json!({ "password": "[Filtered]", "pin": "[Filtered]", "plan_password": "kept", "note": "from [ip]" })
    );
}

#[actix_web::test]
async fn a_log_s_attributes_are_scrubbed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let logs = json!({ "items": [{
        "timestamp": chrono::Utc::now().timestamp() as f64,
        "trace_id": "5b8efff798038103d269b633813fc60c",
        "level": "info",
        "body": "reset sent to jane@example.com",
        "attributes": {
            "auth_token": { "type": "string", "value": "abc" },
            "queue": { "type": "string", "value": "emails" },
        },
    }] });

    send(&app, &project, "log", &logs).await;

    let (body, attributes): (String, String) = crate::common::eventually(|| async {
        sqlx::query_as("SELECT body, CAST(attributes AS TEXT) FROM logs WHERE project_id = $1")
            .bind(project.id)
            .fetch_optional(&db.pool)
            .await
            .unwrap()
    })
    .await;
    assert_eq!(body, "reset sent to [email]");
    assert_eq!(
        serde_json::from_str::<Value>(&attributes).unwrap(),
        json!({
            "auth_token": { "type": "string", "value": "[Filtered]" },
            "queue": { "type": "string", "value": "emails" },
        })
    );
}

async fn stored_rows(db: &TestDb, project: &Project, table: &str) -> Vec<Value> {
    let ids: Vec<uuid::Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE project_id = $1"
    )))
    .bind(project.id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    let mut rows = Vec::new();
    for id in ids {
        rows.push(crate::common::stored_json(&db.pool, table, id).await);
    }
    rows
}

#[actix_web::test]
async fn a_transaction_and_its_spans_are_scrubbed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let now = chrono::Utc::now().timestamp() as f64;
    let transaction = json!({
        "type": "transaction",
        "event_id": uuid::Uuid::new_v4().simple().to_string(),
        "transaction": "GET /checkout",
        "start_timestamp": now - 1.0,
        "timestamp": now,
        "contexts": { "trace": {
            "trace_id": "5b8efff798038103d269b633813fc60c",
            "span_id": "b0e6f15b45c36b12",
            "op": "http.server",
        } },
        "extra": { "password": "hunter2" },
        "spans": [{
            "op": "db",
            "span_id": "a0e6f15b45c36b13",
            "parent_span_id": "b0e6f15b45c36b12",
            "trace_id": "5b8efff798038103d269b633813fc60c",
            "start_timestamp": now - 0.5,
            "timestamp": now,
            "data": { "auth_token": "abc", "db.system": "postgresql" },
        }],
    });

    send(&app, &project, "transaction", &transaction).await;

    let stored = stored_rows(&db, &project, "transactions").await;
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0]["extra"]["password"], "[Filtered]",
        "{}",
        stored[0]
    );
    let spans = stored_rows(&db, &project, "spans").await;
    let text = Value::from(spans.clone()).to_string();
    assert!(!text.contains("abc"), "{text}");
    assert!(text.contains("postgresql"), "{text}");
}

#[actix_web::test]
async fn a_span_sent_alone_is_scrubbed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let now = chrono::Utc::now().timestamp() as f64;
    let span = json!({
        "op": "http.client",
        "span_id": "b0e6f15b45c36b12",
        "trace_id": "5b8efff798038103d269b633813fc60c",
        "start_timestamp": now - 1.0,
        "timestamp": now,
        "data": { "auth_token": "abc", "queue": "emails" },
    });

    send(&app, &project, "span", &span).await;

    let text = Value::from(stored_rows(&db, &project, "spans").await).to_string();
    assert!(text.contains("emails"), "{text}");
    assert!(!text.contains("abc"), "{text}");
}

#[actix_web::test]
async fn a_feedback_is_scrubbed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let feedback = json!({
        "type": "feedback",
        "event_id": uuid::Uuid::new_v4().simple().to_string(),
        "timestamp": chrono::Utc::now().timestamp() as f64,
        "platform": "javascript",
        "contexts": { "feedback": { "message": "The checkout button does nothing" } },
        "extra": { "password": "hunter2" },
    });

    send(&app, &project, "feedback", &feedback).await;

    assert_eq!(
        stored_event(&db, &project).await["extra"]["password"],
        "[Filtered]"
    );
}

/// Only an issue the server raised skips the scrubber: an SDK's event that
/// names an `occurrence`, even a null one, is scrubbed like any other.
#[actix_web::test]
async fn an_event_naming_a_null_occurrence_is_scrubbed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    let mut event = error_event(json!({ "password": "hunter2" }));
    event["occurrence"] = Value::Null;
    send(&app, &project, "event", &event).await;

    let stored = stored_event(&db, &project).await;
    assert_eq!(stored["extra"]["password"], "[Filtered]");
}

/// A project's `relay_pii_config` (Sentry's Advanced Data Scrubbing) runs
/// on what arrives, before the data scrubber, and an empty one clears it.
#[actix_web::test]
async fn a_project_s_advanced_rules_scrub_what_arrives() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    let config = json!({
        "rules": { "0": { "type": "pattern", "pattern": r"ord-\d+", "redaction": { "method": "replace", "text": "[order]" } } },
        "applications": { "extra.note": ["0"] },
    })
    .to_string();
    let (status, body) = patch(&app, &project, json!({ "relay_pii_config": config })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["relay_pii_config"], config);

    send(
        &app,
        &project,
        "event",
        &error_event(json!({ "note": "paid ord-77", "password": "x" })),
    )
    .await;
    let stored = stored_event(&db, &project).await;
    assert_eq!(stored["extra"]["note"], "paid [order]");
    assert_eq!(stored["extra"]["password"], "[Filtered]");

    let (status, body) = patch(&app, &project, json!({ "relay_pii_config": "" })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["relay_pii_config"], Value::Null);
}

/// What Sentry refuses to save: advanced rules that Relay could not run,
/// safe fields that are not selectors, too long a list of sensitive fields.
#[actix_web::test]
async fn invalid_scrubbing_settings_are_refused() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    for (body, field) in [
        (json!({ "relay_pii_config": "{" }), "relay_pii_config"),
        (
            json!({ "relay_pii_config": json!({ "rules": { "0": { "type": "pattern", "pattern": "(" } }, "applications": { "$string": ["0"] } }).to_string() }),
            "relay_pii_config",
        ),
        (json!({ "safe_fields": ["extra.ok", "*"] }), "safe_fields"),
        (
            json!({ "sensitive_fields": ["x".repeat(4001)] }),
            "sensitive_fields",
        ),
    ] {
        let (status, response) = patch(&app, &project, body.clone()).await;
        assert_eq!(status, 400, "{body} -> {response}");
        assert_eq!(response["error"]["fields"][0]["field"], field, "{response}");
    }

    // Characters, as Sentry counts them, not bytes.
    let (status, body) = patch(
        &app,
        &project,
        json!({ "sensitive_fields": ["密".repeat(1334)] }),
    )
    .await;
    assert_eq!(status, 200, "{body}");
}

/// A source map that maps every frame to a file in its author's home.
struct HomeSourceMap;

#[async_trait::async_trait]
impl rustrak::services::sourcemap::SourceMapProvider for HomeSourceMap {
    async fn fetch_sourcemap(
        &self,
        _project_id: i32,
        _debug_id: &str,
        _file_type: &str,
    ) -> rustrak::error::AppResult<Option<rustrak::services::sourcemap::SourceMapEntry>> {
        let map = json!({
            "version": 3,
            "sources": ["/Users/jane/shop/src/page.tsx"],
            "sourcesContent": ["line 1"],
            "mappings": "AAAA",
        });
        Ok(Some(rustrak::services::sourcemap::SourceMapEntry {
            data: map.to_string().into(),
        }))
    }
}

/// Scrubbed again once source maps have rewritten its frames, as Sentry
/// scrubs again after symbolication: what they bring in is scrubbed too.
#[actix_web::test]
async fn what_symbolication_brings_in_is_scrubbed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let config = json!({ "applications": { "$frame.filename": ["@userpath"] } }).to_string();
    sqlx::query("UPDATE projects SET relay_pii_config = $1 WHERE id = $2")
        .bind(&config)
        .bind(project.id)
        .execute(&db.pool)
        .await
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let event_id = uuid::Uuid::new_v4().simple().to_string();
    let event = json!({
        "event_id": event_id,
        "platform": "javascript",
        "debug_meta": { "images": [{ "type": "sourcemap", "code_file": "app.min.js",
            "debug_id": "c941d872-af1f-4f0c-a7ff-ad3d295fe153" }] },
        "exception": { "values": [{ "type": "TypeError", "value": "x",
            "stacktrace": { "frames": [{ "filename": "app.min.js", "lineno": 1, "colno": 0 }] } }] },
    });
    crate::common::store_event(
        dir.path(),
        project.id,
        &event_id,
        event.to_string().as_bytes(),
    )
    .await
    .unwrap();
    let metadata = rustrak::ingest::EventMetadata {
        event_id: event_id.clone(),
        project_id: project.id,
        ingested_at: chrono::Utc::now(),
        remote_addr: None,
        sent_at: None,
    };
    crate::common::process_error_event(
        &db.pool,
        &metadata,
        dir.path(),
        &Default::default(),
        std::sync::Arc::new(HomeSourceMap),
    )
    .await
    .unwrap();

    let stored = stored_event(&db, &project).await;
    let frame = &stored["exception"]["values"][0]["stacktrace"]["frames"][0];
    assert_eq!(
        frame["filename"], "/Users/[user]/shop/src/page.tsx",
        "{frame}"
    );
}

async fn suggestions<S>(app: &S, project: &Project, query: &str) -> (StatusCode, Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/projects/{}/data-scrubbing-selector-suggestions{query}",
            project.id
        ))
        .insert_header(("Authorization", format!("Bearer {}", project.token)))
        .to_request();
    let resp = test::call_service(app, req).await;
    (resp.status(), test::read_body_json(resp).await)
}

/// An event's fields, as selectors with what they held, to complete a rule's
/// selector, as Sentry's `data-scrubbing-selector-suggestions` does: by the
/// event's id, from what was stored.
#[actix_web::test]
async fn an_event_suggests_selectors_for_rules() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    send(
        &app,
        &project,
        "event",
        &error_event(json!({ "order": "ORD-1" })),
    )
    .await;
    stored_event(&db, &project).await;
    let event_id: uuid::Uuid =
        sqlx::query_scalar("SELECT event_id FROM events WHERE project_id = $1")
            .bind(project.id)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    let (status, body) =
        suggestions(&app, &project, &format!("?event_id={}", event_id.simple())).await;
    assert_eq!(status, 200, "{body}");
    let found = body["suggestions"].as_array().unwrap();
    assert!(
        found.contains(&json!({ "type": "value", "value": "extra.order", "examples": ["ORD-1"] })),
        "{body}"
    );
    // One entry per selector, every example under it.
    let mut values: Vec<_> = found.iter().map(|s| s["value"].as_str().unwrap()).collect();
    let all = values.len();
    values.sort_unstable();
    values.dedup();
    assert_eq!(values.len(), all, "{found:?}");
    let string = found.iter().find(|s| s["value"] == "$string").unwrap();
    assert!(
        string["examples"]
            .as_array()
            .unwrap()
            .contains(&json!("ORD-1")),
        "{body}"
    );

    for query in [
        "",
        "?event_id=",
        "?event_id=not-an-id",
        &format!("?event_id={}", uuid::Uuid::new_v4().simple()),
    ] {
        let (status, body) = suggestions(&app, &project, query).await;
        assert_eq!(
            (status, body),
            (StatusCode::OK, json!({ "suggestions": [] })),
            "{query}"
        );
    }
}

/// An error event with two attachments, `notes.txt` and `other.txt`, each
/// holding `text`.
async fn send_with_attachments<S>(app: &S, project: &Project, text: &[u8])
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let event = error_event(json!({})).to_string();
    let event_id = uuid::Uuid::new_v4().simple().to_string();
    let mut envelope = format!(
        "{}\n{}\n{event}\n",
        json!({ "event_id": event_id }),
        json!({ "type": "event", "length": event.len() })
    )
    .into_bytes();
    for name in ["notes.txt", "other.txt"] {
        let header = json!({ "type": "attachment", "length": text.len(), "filename": name });
        envelope.extend(format!("{header}\n").into_bytes());
        envelope.extend(text);
        envelope.push(b'\n');
    }
    let req = test::TestRequest::post()
        .uri(&format!(
            "/api/{}/envelope/?sentry_key={}&sentry_version=7",
            project.id, project.key
        ))
        .set_payload(envelope)
        .to_request();
    let resp = test::call_service(app, req).await;
    assert_eq!(resp.status(), 200);
}

async fn stored_attachments(db: &TestDb, project: &Project) -> Vec<(String, Vec<u8>)> {
    crate::common::eventually(|| async {
        let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
            "SELECT filename, data FROM event_attachments WHERE project_id = $1 ORDER BY filename",
        )
        .bind(project.id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
        (!rows.is_empty()).then_some(rows)
    })
    .await
}

#[actix_web::test]
async fn an_attachment_a_rule_names_is_scrubbed_before_it_is_stored() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let config = json!({ "applications": { "$attachments.'notes.txt'": ["@ip:mask"] } });
    let (status, body) = patch(
        &app,
        &project,
        json!({ "relay_pii_config": config.to_string() }),
    )
    .await;
    assert_eq!(status, 200, "{body}");

    send_with_attachments(&app, &project, b"from 127.0.0.1 today").await;
    assert_eq!(
        stored_attachments(&db, &project).await,
        vec![
            ("notes.txt".to_string(), b"from ********* today".to_vec()),
            ("other.txt".to_string(), b"from 127.0.0.1 today".to_vec()),
        ]
    );
}

#[actix_web::test]
async fn the_defaults_store_attachments_as_sent() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    send_with_attachments(&app, &project, b"password=hunter2 127.0.0.1").await;
    let sent = b"password=hunter2 127.0.0.1".to_vec();
    assert_eq!(
        stored_attachments(&db, &project).await,
        vec![
            ("notes.txt".to_string(), sent.clone()),
            ("other.txt".to_string(), sent),
        ]
    );
}

#[actix_web::test]
async fn a_request_is_normalized_as_relay_does_before_it_is_scrubbed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let mut event = error_event(json!({}));
    event["request"] = json!({
        "method": "post",
        "url": "https://api.example.com/pay?token=abc&page=2#step2",
        "data": "{\"card_number\":\"4242 4242 4242 4242\",\"plan\":\"pro\"}",
        "headers": [["Cookie", "sessionid=abc; theme=dark"], ["Accept", "*/*"]],
    });

    send(&app, &project, "event", &event).await;

    let request = &stored_event(&db, &project).await["request"];
    assert_eq!(request["method"], "POST", "{request}");
    assert_eq!(request["url"], "https://api.example.com/pay", "{request}");
    assert_eq!(request["fragment"], "step2", "{request}");
    // Parsed first, so each part is scrubbed by its name.
    assert_eq!(
        request["query_string"],
        json!([["token", "[Filtered]"], ["page", "2"]]),
        "{request}"
    );
    assert_eq!(
        request["data"],
        json!({ "card_number": "[Filtered]", "plan": "pro" }),
        "{request}"
    );
    assert_eq!(request["inferred_content_type"], "application/json");
    assert_eq!(
        request["cookies"],
        json!([["sessionid", "[Filtered]"], ["theme", "dark"]]),
        "{request}"
    );
    assert_eq!(request["headers"], json!([["Accept", "*/*"]]), "{request}");
}
