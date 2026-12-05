//! Forwarding a project's incoming events to a Sentry DSN, so someone trying
//! Rustrak keeps their Sentry until they decide to switch (#714).

use std::io::Write as _;
use std::time::Duration;

use actix_web::dev::{Service, ServiceResponse};
use actix_web::http::header::HeaderMap;
use actix_web::http::StatusCode;
use actix_web::{test, web, App, HttpRequest, HttpResponse, HttpServer};
use rustrak::config::{Config, RateLimitConfig};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::common::{create_ingest_project, create_test_token, TestDb};

const TARGET_KEY: &str = "0123456789abcdef0123456789abcdef";
const ITEMS: &str = "{\"type\":\"event\",\"length\":20}\n{\"message\":\"hello\"}\n";

/// What the fake Sentry was sent.
struct Received {
    path: String,
    query: String,
    headers: HeaderMap,
    body: web::Bytes,
}

impl Received {
    /// The envelope's header and everything after its line.
    fn split(&self) -> (Value, &[u8]) {
        let end = self.body.iter().position(|&b| b == b'\n').unwrap();
        (
            serde_json::from_slice(&self.body[..end]).unwrap(),
            &self.body[end + 1..],
        )
    }
}

/// A Sentry that records every request and answers `status`. Returns the
/// DSN of its project 42.
async fn fake_sentry(status: u16) -> (String, mpsc::UnboundedReceiver<Received>) {
    sentry_on_loopback(Some(status)).await
}

/// A Sentry that records every request and never answers it.
async fn hanging_sentry() -> (String, mpsc::UnboundedReceiver<Received>) {
    sentry_on_loopback(None).await
}

async fn sentry_on_loopback(status: Option<u16>) -> (String, mpsc::UnboundedReceiver<Received>) {
    // Forwards follow the alerts' network rule; the fake lives on loopback.
    rustrak::services::notification::allow_private_destinations(true);
    let (tx, rx) = mpsc::unbounded_channel();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = HttpServer::new(move || {
        let tx = tx.clone();
        App::new()
            .app_data(web::PayloadConfig::new(64 << 20))
            .default_service(web::to(move |req: HttpRequest, body: web::Bytes| {
                let tx = tx.clone();
                async move {
                    tx.send(Received {
                        path: req.path().to_string(),
                        query: req.query_string().to_string(),
                        headers: req.headers().clone(),
                        body,
                    })
                    .ok();
                    let Some(status) = status else {
                        return std::future::pending().await;
                    };
                    HttpResponse::build(StatusCode::from_u16(status).unwrap()).finish()
                }
            }))
    })
    .workers(1)
    .disable_signals()
    .listen(listener)
    .unwrap()
    .run();
    actix_web::rt::spawn(server);
    (format!("http://{TARGET_KEY}@{addr}/42"), rx)
}

async fn next(rx: &mut mpsc::UnboundedReceiver<Received>) -> Received {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the fake Sentry received nothing")
        .unwrap()
}

async fn nothing_sent(rx: &mut mpsc::UnboundedReceiver<Received>) {
    let got = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await;
    assert!(got.is_err(), "the fake Sentry was sent something");
}

/// A project of its own, with its id, ingest key and an API token.
struct Project {
    id: i32,
    key: String,
    token: String,
}

async fn project(db: &TestDb) -> Project {
    let (id, key) = create_ingest_project(&db.pool, "Forwarded").await;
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

async fn set_forward_dsn<S>(app: &S, project: &Project, dsn: Value) -> (StatusCode, Value)
where
    S: Service<actix_http::Request, Response = ServiceResponse, Error = actix_web::Error>,
{
    patch(app, project, json!({ "forward_dsn": dsn })).await
}

/// An envelope whose header names the project's own Rustrak DSN, as SDKs
/// send it.
fn envelope(project: &Project) -> String {
    let own_dsn = format!(
        "http://{}@localhost/{}",
        project.key.replace('-', ""),
        project.id
    );
    format!(
        "{}\n{ITEMS}",
        json!({ "event_id": "9ec79c33ec9942ab8353589fcb2e04dc", "dsn": own_dsn })
    )
}

fn post_envelope(project: &Project) -> test::TestRequest {
    test::TestRequest::post()
        .uri(&format!(
            "/api/{}/envelope/?sentry_key={}&sentry_version=7",
            project.id, project.key
        ))
        .insert_header(("Content-Type", "application/x-sentry-envelope"))
}

#[actix_web::test]
async fn an_envelope_reaches_sentry_with_its_auth_and_the_items_unchanged() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (target, mut received) = fake_sentry(200).await;
    let (status, body) = set_forward_dsn(&app, &project, json!(target)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["forward_dsn"], target.as_str());

    let req = post_envelope(&project)
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);

    let sent = next(&mut received).await;
    assert_eq!(sent.path, "/api/42/envelope/");
    assert!(!sent.query.contains("sentry_key"), "{}", sent.query);
    let auth = sent.headers.get("X-Sentry-Auth").unwrap().to_str().unwrap();
    assert!(auth.contains(&format!("sentry_key={TARGET_KEY}")), "{auth}");
    assert_eq!(
        sent.headers.get("Content-Type").unwrap(),
        "application/x-sentry-envelope"
    );
    let (header, items) = sent.split();
    assert_eq!(header["dsn"], target.as_str());
    assert_eq!(header["event_id"], "9ec79c33ec9942ab8353589fcb2e04dc");
    assert_eq!(items, ITEMS.as_bytes());
}

#[actix_web::test]
async fn a_compressed_envelope_is_sent_decompressed() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (target, mut received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;

    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gzip.write_all(envelope(&project).as_bytes()).unwrap();
    let req = post_envelope(&project)
        .insert_header(("Content-Encoding", "gzip"))
        .set_payload(gzip.finish().unwrap())
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);

    let sent = next(&mut received).await;
    assert!(sent.headers.get("Content-Encoding").is_none());
    let (header, items) = sent.split();
    assert_eq!(header["dsn"], target.as_str());
    assert_eq!(items, ITEMS.as_bytes());
}

#[actix_web::test]
async fn the_clients_origin_agent_and_address_go_along() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (target, mut received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;

    let req = post_envelope(&project)
        .insert_header(("Origin", "https://app.example.com"))
        .insert_header(("User-Agent", "sentry.javascript.browser/10.0.0"))
        .insert_header(("X-Forwarded-For", "203.0.113.7"))
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);

    let sent = next(&mut received).await;
    assert_eq!(
        sent.headers.get("Origin").unwrap(),
        "https://app.example.com"
    );
    assert_eq!(
        sent.headers.get("User-Agent").unwrap(),
        "sentry.javascript.browser/10.0.0"
    );
    assert_eq!(sent.headers.get("X-Forwarded-For").unwrap(), "203.0.113.7");
}

/// The switch stops forwarding and keeps the DSN, so turning it back on needs
/// nothing typed again.
#[actix_web::test]
async fn a_switched_off_forward_sends_nothing_and_keeps_its_dsn() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (target, mut received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;
    let (status, body) = patch(&app, &project, json!({ "forward_enabled": false })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["forward_enabled"], false);
    assert_eq!(body["forward_dsn"], target.as_str());

    let req = post_envelope(&project)
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
    nothing_sent(&mut received).await;

    let (_, body) = patch(&app, &project, json!({ "forward_enabled": true })).await;
    assert_eq!(body["forward_enabled"], true);
    let req = post_envelope(&project)
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
    next(&mut received).await;
}

#[actix_web::test]
async fn a_project_whose_forward_dsn_was_removed_sends_nothing() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (target, mut received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;
    let (status, body) = set_forward_dsn(&app, &project, json!("")).await;
    assert_eq!(status, 200, "{body}");
    assert!(body["forward_dsn"].is_null(), "{body}");

    let req = post_envelope(&project)
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
    nothing_sent(&mut received).await;
}

#[actix_web::test]
async fn ingest_answers_as_usual_when_sentry_refuses_or_is_down() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (limited, mut received) = fake_sentry(429).await;
    let down = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{TARGET_KEY}@{}/42", listener.local_addr().unwrap())
    };

    set_forward_dsn(&app, &project, json!(limited)).await;
    let req = post_envelope(&project)
        .set_payload(envelope(&project))
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    assert!(resp.headers().get("Retry-After").is_none());
    next(&mut received).await;

    set_forward_dsn(&app, &project, json!(down)).await;
    let req = post_envelope(&project)
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
}

/// Sentry keeps receiving what it did before Rustrak was in front of it,
/// whatever Rustrak's own quota says.
#[actix_web::test]
async fn an_envelope_past_the_quota_is_still_forwarded() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let state = crate::common::state(
        &db.pool,
        Config {
            rate_limit: RateLimitConfig {
                max_events_per_minute: 100_000,
                max_events_per_hour: 100_000,
                max_events_per_project_per_minute: 1,
                max_events_per_project_per_hour: 100_000,
            },
            ..crate::common::config()
        },
    )
    .await;
    let app = crate::common::app_with(&state).await;
    // Accepted events stay pending, so the second is refused at the door.
    let slots = std::sync::Arc::clone(&state.processors.processing_slot);
    let all = slots.available_permits() as u32;
    let _paused = slots.try_acquire_many_owned(all).unwrap();
    let (target, mut received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;

    // Whether the first one already finds the quota full depends on what
    // else runs at once; past the quota of one, the third surely does.
    let mut statuses = vec![];
    for _ in 0..3 {
        let req = post_envelope(&project)
            .set_payload(envelope(&project))
            .to_request();
        statuses.push(test::call_service(&app, req).await.status());
    }
    assert!(
        statuses.contains(&StatusCode::TOO_MANY_REQUESTS),
        "{statuses:?}"
    );
    for _ in 0..3 {
        next(&mut received).await;
    }
}

#[actix_web::test]
async fn a_store_event_is_forwarded_as_an_envelope() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (target, mut received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;

    let event = r#"{"event_id":"9ec79c33ec9942ab8353589fcb2e04dc","message":"hello"}"#;
    let req = test::TestRequest::post()
        .uri(&format!(
            "/api/{}/store/?sentry_key={}",
            project.id, project.key
        ))
        .insert_header(("Content-Type", "application/json"))
        .set_payload(event)
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);

    let sent = next(&mut received).await;
    assert_eq!(sent.path, "/api/42/envelope/");
    let (header, items) = sent.split();
    assert_eq!(header["dsn"], target.as_str());
    assert!(items.ends_with(event.as_bytes()));
}

#[actix_web::test]
async fn a_forward_dsn_that_is_not_a_dsn_is_refused() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;

    for dsn in [
        "not a url",
        "https://sentry.example.com/42",
        "https://key@sentry.example.com/",
        "https://key@sentry.example.com/project",
        "ftp://key@sentry.example.com/42",
    ] {
        let (status, body) = set_forward_dsn(&app, &project, json!(dsn)).await;
        assert_eq!(status, 400, "{dsn}: {body}");
        assert!(body.to_string().contains("forward_dsn"), "{body}");
    }
    let (status, body) =
        set_forward_dsn(&app, &project, json!("https://key@o1.ingest.sentry.io/42")).await;
    assert_eq!(status, 200, "{body}");
}

/// A DSN that leads back to a Rustrak, this one or another forwarding here,
/// must not send an event round forever: a forward is marked, and a marked
/// request is stored but never forwarded again.
#[actix_web::test]
async fn a_forwarded_envelope_is_not_forwarded_again() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let app = crate::common::app(&db.pool).await;
    let (target, mut received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;

    let req = post_envelope(&project)
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
    let sent = next(&mut received).await;
    let mark = rustrak::ingest::forward::FORWARDED_HEADER;
    assert!(sent.headers.contains_key(mark));

    let req = post_envelope(&project)
        .insert_header((mark, "1"))
        .set_payload(envelope(&project))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 200);
    nothing_sent(&mut received).await;
}

/// A slow Sentry holds every envelope it has not answered; past a budget of
/// bytes the next one is dropped, so up to 100 MB bodies cannot pile up.
#[actix_web::test]
async fn forwards_a_slow_sentry_holds_stay_within_a_byte_budget() {
    let (target, mut received) = hanging_sentry().await;
    let forwarder = rustrak::ingest::forward::Forwarder::default();
    let req = test::TestRequest::default().to_http_request();
    let big = web::Bytes::from(format!("{{}}\n{}", "x".repeat(20 << 20)));

    forwarder.send(&target, &req, &big);
    next(&mut received).await;
    forwarder.send(&target, &req, &big);
    nothing_sent(&mut received).await;
    forwarder.send(&target, &req, &web::Bytes::from_static(b"{}\n"));
    next(&mut received).await;
}

/// One envelope past the whole budget still goes when nothing else is in
/// flight, and holds the budget until it is answered.
#[actix_web::test]
async fn an_envelope_larger_than_the_budget_is_forwarded_alone() {
    let (target, mut received) = hanging_sentry().await;
    let forwarder = rustrak::ingest::forward::Forwarder::default();
    let req = test::TestRequest::default().to_http_request();
    let huge = web::Bytes::from(format!("{{}}\n{}", "x".repeat(40 << 20)));

    forwarder.send(&target, &req, &huge);
    next(&mut received).await;
    forwarder.send(&target, &req, &web::Bytes::from_static(b"{}\n"));
    nothing_sent(&mut received).await;
}

/// The parser refuses a header past 8 KiB; forwarding does not parse one
/// either, whatever the items behind it weigh.
#[actix_web::test]
async fn an_envelope_with_an_oversized_header_is_not_forwarded() {
    let (target, mut received) = fake_sentry(200).await;
    let forwarder = rustrak::ingest::forward::Forwarder::default();
    let req = test::TestRequest::default().to_http_request();
    let header = json!({ "pad": "x".repeat(9 * 1024) });

    forwarder.send(&target, &req, &web::Bytes::from(format!("{header}\n")));
    nothing_sent(&mut received).await;
}

/// A refused request still answers 429 when its body cannot be read, so the
/// SDK backs off instead of seeing a validation error.
#[actix_web::test]
async fn a_refused_store_with_a_broken_body_still_answers_429() {
    let db = TestDb::new().await;
    let project = project(&db).await;
    let state = crate::common::state(
        &db.pool,
        Config {
            rate_limit: RateLimitConfig {
                max_events_per_minute: 100_000,
                max_events_per_hour: 100_000,
                max_events_per_project_per_minute: 1,
                max_events_per_project_per_hour: 100_000,
            },
            ..crate::common::config()
        },
    )
    .await;
    let app = crate::common::app_with(&state).await;
    let slots = std::sync::Arc::clone(&state.processors.processing_slot);
    let all = slots.available_permits() as u32;
    let _paused = slots.try_acquire_many_owned(all).unwrap();
    let (target, _received) = fake_sentry(200).await;
    set_forward_dsn(&app, &project, json!(target)).await;

    let store = |body: &'static str| {
        test::TestRequest::post()
            .uri(&format!(
                "/api/{}/store/?sentry_key={}",
                project.id, project.key
            ))
            .insert_header(("Content-Type", "application/json"))
            .set_payload(body)
            .to_request()
    };
    for _ in 0..2 {
        test::call_service(&app, store(r#"{"message":"hello"}"#)).await;
    }
    let resp = test::call_service(&app, store("not json")).await;
    assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
}
