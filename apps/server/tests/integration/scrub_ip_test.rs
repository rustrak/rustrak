//! Not storing the client's IP address (#707), Sentry's "Prevent Storing of
//! IP Addresses": per project (`scrub_ip_addresses`) or for the whole
//! instance (`RUSTRAK_SCRUB_IP_ADDRESSES`).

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

#[actix_web::test]
async fn a_project_stores_addresses_until_told_not_to() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    let (status, body) = patch(&app, &project, json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["scrub_ip_addresses"], false);

    let (status, body) = patch(&app, &project, json!({ "scrub_ip_addresses": true })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["scrub_ip_addresses"], true);
}

const CLIENT: &str = "203.0.113.7";

/// Sends `item` as the envelope's only item from [`CLIENT`], as a reverse
/// proxy reports it.
async fn send<S>(app: &S, project: &Project, item_type: &str, item: &Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    send_item(app, project, json!({ "type": item_type }), item).await;
}

/// [`send`] with the item's own headers, for the types that need a
/// `content_type`.
async fn send_item<S>(app: &S, project: &Project, mut header: Value, item: &Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    let body = item.to_string();
    header["length"] = body.len().into();
    let event_id = item
        .get("event_id")
        .and_then(Value::as_str)
        .map_or_else(|| uuid::Uuid::new_v4().simple().to_string(), str::to_string);
    let envelope = format!("{}\n{header}\n{body}", json!({ "event_id": event_id }));
    let req = test::TestRequest::post()
        .uri(&format!(
            "/api/{}/envelope/?sentry_key={}&sentry_version=7",
            project.id, project.key
        ))
        .insert_header(("X-Forwarded-For", CLIENT))
        .set_payload(envelope)
        .to_request();
    let resp = test::call_service(app, req).await;
    assert_eq!(resp.status(), 200);
}

/// An error event whose payload carries an address in every field Relay
/// knows to hold one.
fn error_event() -> Value {
    json!({
        "event_id": uuid::Uuid::new_v4().simple().to_string(),
        "timestamp": chrono::Utc::now().timestamp() as f64,
        "platform": "javascript",
        "level": "error",
        "exception": { "values": [{ "type": "TypeError", "value": "x is undefined" }] },
        "user": { "id": "42", "ip_address": "198.51.100.1" },
        "request": { "url": "https://app.example.com/", "env": { "REMOTE_ADDR": "198.51.100.2" } },
        "sdk": { "name": "sentry.javascript.browser", "version": "10.0.0", "client_ip": "198.51.100.3" },
    })
}

/// The stored event's `remote_addr` and payload, once the digest stored it.
async fn stored_event(db: &TestDb, project: &Project) -> (Option<String>, Value) {
    let (id, remote_addr): (uuid::Uuid, Option<String>) = crate::common::eventually(|| async {
        sqlx::query_as("SELECT id, remote_addr FROM events WHERE project_id = $1")
            .bind(project.id)
            .fetch_optional(&db.pool)
            .await
            .unwrap()
    })
    .await;
    (
        remote_addr,
        crate::common::stored_json(&db.pool, "events", id).await,
    )
}

#[actix_web::test]
async fn an_event_keeps_its_addresses_by_default() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    send(&app, &project, "event", &error_event()).await;

    let (remote_addr, data) = stored_event(&db, &project).await;
    assert_eq!(remote_addr.as_deref(), Some(CLIENT));
    assert_eq!(data["user"]["ip_address"], "198.51.100.1");
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_an_event() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    patch(&app, &project, json!({ "scrub_ip_addresses": true })).await;

    send(&app, &project, "event", &error_event()).await;

    let (remote_addr, data) = stored_event(&db, &project).await;
    assert_eq!(remote_addr, None);
    // Each field stays, emptied, with what took it out, as Relay leaves it.
    assert_eq!(
        data["user"],
        json!({ "id": "42", "ip_address": null }),
        "{data}"
    );
    assert_eq!(data["request"]["env"]["REMOTE_ADDR"], Value::Null, "{data}");
    assert_eq!(data["sdk"]["client_ip"], Value::Null, "{data}");
    let meta = &data["_meta"];
    assert_eq!(
        meta["user"]["ip_address"][""]["rem"],
        json!([["@ip:replace", "s", 0, 4], ["@anything:remove", "x"]]),
        "{data}"
    );
    assert_eq!(
        meta["request"]["env"]["REMOTE_ADDR"][""]["rem"][1][0],
        "@anything:remove"
    );
    assert_eq!(
        meta["sdk"]["client_ip"][""]["rem"][1][0],
        "@anything:remove"
    );
}

/// The instance's switch covers every project, whatever its own says.
#[actix_web::test]
async fn an_instance_that_scrubs_stores_no_address_of_any_project() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let config = rustrak::config::Config {
        scrub_ip_addresses: true,
        ..crate::common::config()
    };
    let app = crate::common::app_with_config(&db.pool, config).await;

    send(&app, &project, "event", &error_event()).await;

    let (remote_addr, data) = stored_event(&db, &project).await;
    assert_eq!(remote_addr, None);
    assert_eq!(data["user"].get("ip_address"), Some(&Value::Null), "{data}");
}

/// A scrubbing project with a server, so a test can send it anything.
async fn scrubbing(
    db: &TestDb,
) -> (
    Project,
    impl Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
) {
    let project = project(db).await;
    let app = crate::common::app(&db.pool).await;
    let (status, body) = patch(&app, &project, json!({ "scrub_ip_addresses": true })).await;
    assert_eq!(status, 200, "{body}");
    (project, app)
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_transaction() {
    let db = TestDb::new().await;
    let (project, app) = scrubbing(&db).await;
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
        "user": { "id": "42", "ip_address": "198.51.100.1" },
        "request": { "env": { "REMOTE_ADDR": "198.51.100.2" } },
        "sdk": { "name": "sentry.python", "version": "2.0.0", "client_ip": "198.51.100.3" },
    });

    send(&app, &project, "transaction", &transaction).await;

    let (id, remote_addr): (uuid::Uuid, Option<String>) =
        sqlx::query_as("SELECT id, remote_addr FROM transactions WHERE project_id = $1")
            .bind(project.id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(remote_addr, None);
    let data = crate::common::stored_json(&db.pool, "transactions", id).await;
    assert_eq!(
        data["user"],
        json!({ "id": "42", "ip_address": null }),
        "{data}"
    );
    assert!(!data.to_string().contains("198.51.100"), "{data}");
}

/// Attributes with the address in both keys Relay scrubs, and one that is
/// not an address.
fn attributes() -> Value {
    json!({
        "client.address": { "type": "string", "value": "198.51.100.1" },
        "user.ip_address": { "type": "string", "value": "{{auto}}" },
        "queue": { "type": "string", "value": "emails" },
    })
}

/// The `attributes` of every row of `table` in the project.
async fn stored_attributes(db: &TestDb, project: &Project, table: &str) -> Vec<Value> {
    let rows: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT CAST(attributes AS TEXT) FROM {table} WHERE project_id = $1"
    )))
    .bind(project.id)
    .fetch_all(&db.pool)
    .await
    .unwrap();
    rows.iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect()
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_log() {
    let db = TestDb::new().await;
    let (project, app) = scrubbing(&db).await;
    let now = chrono::Utc::now().timestamp() as f64;
    let logs = json!({ "items": [{
        "timestamp": now,
        "trace_id": "5b8efff798038103d269b633813fc60c",
        "level": "info",
        "body": "sent",
        "attributes": attributes(),
    }] });

    send(&app, &project, "log", &logs).await;

    let stored = stored_attributes(&db, &project, "logs").await;
    assert_eq!(stored.len(), 1);
    assert_eq!(
        stored[0],
        json!({ "queue": { "type": "string", "value": "emails" } })
    );
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_metric() {
    let db = TestDb::new().await;
    let (project, app) = scrubbing(&db).await;
    let metrics = json!({ "version": 2, "items": [{
        "timestamp": chrono::Utc::now().timestamp(),
        "trace_id": "5b8efff798038103d269b633813fc60c",
        "name": "jobs processed",
        "type": "counter",
        "value": 3,
        "attributes": attributes(),
    }] });
    let header = json!({
        "type": "trace_metric",
        "item_count": 1,
        "content_type": "application/vnd.sentry.items.trace-metric+json",
    });

    send_item(&app, &project, header, &metrics).await;

    let stored = stored_attributes(&db, &project, "trace_metrics").await;
    assert_eq!(stored.len(), 1);
    assert!(stored[0].get("client.address").is_none(), "{}", stored[0]);
    assert!(stored[0].get("user.ip_address").is_none(), "{}", stored[0]);
    assert!(stored[0].get("queue").is_some(), "{}", stored[0]);
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_span() {
    let db = TestDb::new().await;
    let (project, app) = scrubbing(&db).await;
    let now = chrono::Utc::now().timestamp() as f64;
    let spans = json!({ "version": 2, "items": [{
        "trace_id": "5b8efff798038103d269b633813fc60c",
        "span_id": "b0e6f15b45c36b12",
        "name": "GET /checkout",
        "start_timestamp": now - 1.0,
        "end_timestamp": now,
        "status": "ok",
        "is_segment": true,
        "attributes": attributes(),
    }] });
    let header = json!({
        "type": "span",
        "item_count": 1,
        "content_type": "application/vnd.sentry.items.span.v2+json",
    });

    send_item(&app, &project, header, &spans).await;

    let ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM spans WHERE project_id = $1")
        .bind(project.id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
    assert_eq!(ids.len(), 1);
    let data = crate::common::stored_json(&db.pool, "spans", ids[0])
        .await
        .to_string();
    assert!(data.contains("emails"), "{data}");
    assert!(
        !data.contains("198.51.100") && !data.contains("{{auto}}"),
        "{data}"
    );
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_feedback() {
    let db = TestDb::new().await;
    let (project, app) = scrubbing(&db).await;
    let feedback = json!({
        "type": "feedback",
        "event_id": uuid::Uuid::new_v4().simple().to_string(),
        "timestamp": chrono::Utc::now().timestamp() as f64,
        "platform": "javascript",
        "contexts": { "feedback": { "message": "The checkout button does nothing" } },
        "user": { "email": "jane@example.com", "ip_address": "{{auto}}" },
    });

    send(&app, &project, "feedback", &feedback).await;

    let (remote_addr, data) = stored_event(&db, &project).await;
    assert_eq!(remote_addr, None);
    assert_eq!(
        data["user"],
        json!({ "email": "jane@example.com", "ip_address": null }),
        "{data}"
    );
}

/// A span's `data` with the address in both keys, and one that is not.
fn span_data() -> Value {
    json!({
        "client.address": "198.51.100.1",
        "user.ip_address": "198.51.100.2",
        "queue": "emails",
    })
}

/// Every stored span of the project, as text.
async fn stored_spans(db: &TestDb, project: &Project) -> Vec<String> {
    let ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT id FROM spans WHERE project_id = $1")
        .bind(project.id)
        .fetch_all(&db.pool)
        .await
        .unwrap();
    let mut spans = Vec::new();
    for id in ids {
        spans.push(
            crate::common::stored_json(&db.pool, "spans", id)
                .await
                .to_string(),
        );
    }
    spans
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_legacy_span() {
    let db = TestDb::new().await;
    let (project, app) = scrubbing(&db).await;
    let now = chrono::Utc::now().timestamp() as f64;
    let span = json!({
        "op": "http.server",
        "span_id": "b0e6f15b45c36b12",
        "trace_id": "5b8efff798038103d269b633813fc60c",
        "start_timestamp": now - 1.0,
        "timestamp": now,
        "data": span_data(),
    });

    send(&app, &project, "span", &span).await;

    let spans = stored_spans(&db, &project).await;
    assert_eq!(spans.len(), 1);
    assert!(spans[0].contains("emails"), "{}", spans[0]);
    assert!(!spans[0].contains("198.51.100"), "{}", spans[0]);
}

#[actix_web::test]
async fn a_scrubbing_project_stores_no_address_of_a_transactions_spans() {
    let db = TestDb::new().await;
    let (project, app) = scrubbing(&db).await;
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
            "data": span_data(),
        } },
        "spans": [{
            "op": "db",
            "span_id": "a0e6f15b45c36b13",
            "parent_span_id": "b0e6f15b45c36b12",
            "trace_id": "5b8efff798038103d269b633813fc60c",
            "start_timestamp": now - 0.5,
            "timestamp": now,
            "data": span_data(),
        }],
    });

    send(&app, &project, "transaction", &transaction).await;

    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM transactions WHERE project_id = $1")
        .bind(project.id)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let stored = crate::common::stored_json(&db.pool, "transactions", id)
        .await
        .to_string();
    let spans = stored_spans(&db, &project).await;
    assert!(!spans.is_empty());
    for text in spans.iter().chain([&stored]) {
        assert!(!text.contains("198.51.100"), "{text}");
    }
    assert!(spans.iter().any(|s| s.contains("emails")), "{spans:?}");
}
