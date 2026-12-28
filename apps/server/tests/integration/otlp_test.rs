//! OpenTelemetry traces sent straight to a DSN (#523): the OTLP endpoint
//! Relay has at `/api/{project_id}/integration/otlp/v1/traces`.
//!
//! An OTLP span names its parent but not its segment, and an exporter sends
//! spans as they end, so a request's root often comes after its children.

use crate::common::{TestDb, create_ingest_project, create_test_token};
use actix_web::http::header::HeaderMap;
use actix_web::test;
use chrono::Utc;
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value::Value as Any};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span, Status, TracesData};
use prost::Message;
use rustrak::db::DbPool;
use serde_json::{Value, json};

const TRACE: [u8; 16] = [0xda; 16];
const PROTOBUF: &str = "application/x-protobuf";

/// `SpanFlags`: the parent's context is known to be remote or local.
const LOCAL: u32 = 0x100;
const REMOTE: u32 = 0x300;

fn id(n: u8) -> Vec<u8> {
    vec![0, 0, 0, 0, 0, 0, 0, n]
}

fn hex(n: u8) -> String {
    format!("{n:016x}")
}

fn attribute(key: &str, value: Any) -> KeyValue {
    KeyValue {
        key: key.to_string(),
        value: Some(AnyValue { value: Some(value) }),
        ..Default::default()
    }
}

fn text(key: &str, value: &str) -> KeyValue {
    attribute(key, Any::StringValue(value.to_string()))
}

/// Span `n` under `parent`, which is 0 for none. Later ones start later.
fn span(n: u8, parent: u8, name: &str) -> Span {
    let start = Utc::now().timestamp() as u64 * 1_000_000_000 + u64::from(n) * 1_000_000;
    Span {
        trace_id: TRACE.to_vec(),
        span_id: id(n),
        parent_span_id: if parent == 0 { Vec::new() } else { id(parent) },
        flags: LOCAL,
        name: name.to_string(),
        kind: 1,
        start_time_unix_nano: start,
        end_time_unix_nano: start + 500_000_000,
        ..Default::default()
    }
}

fn export(spans: Vec<Span>) -> TracesData {
    TracesData {
        resource_spans: vec![ResourceSpans {
            resource: Some(Resource {
                attributes: vec![
                    text("service.name", "shop"),
                    text("service.version", "1.4.0"),
                    text("deployment.environment.name", "production"),
                    text("telemetry.sdk.language", "nodejs"),
                ],
                ..Default::default()
            }),
            scope_spans: vec![ScopeSpans {
                spans,
                ..Default::default()
            }],
            ..Default::default()
        }],
    }
}

struct Answer {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Answer {
    fn content_type(&self) -> &str {
        self.headers.get("content-type").unwrap().to_str().unwrap()
    }
}

async fn post(pool: &DbPool, uri: &str, auth: &str, content_type: &str, body: Vec<u8>) -> Answer {
    let app = crate::common::app(pool).await;
    let request = test::TestRequest::post()
        .uri(uri)
        .insert_header(("X-Sentry-Auth", auth))
        .insert_header(("Content-Type", content_type))
        .set_payload(body)
        .to_request();
    let response = test::call_service(&app, request).await;
    Answer {
        status: response.status().as_u16(),
        headers: response.headers().clone(),
        body: test::read_body(response).await.to_vec(),
    }
}

struct Project<'a> {
    pool: &'a DbPool,
    token: String,
    id: i32,
    key: String,
}

impl<'a> Project<'a> {
    async fn new(pool: &'a DbPool, name: &str) -> Self {
        let token = create_test_token(pool).await;
        let (id, key) = create_ingest_project(pool, name).await;
        Self {
            pool,
            token,
            id,
            key,
        }
    }

    fn uri(&self) -> String {
        format!("/api/{}/integration/otlp/v1/traces", self.id)
    }

    async fn post(&self, content_type: &str, body: Vec<u8>) -> Answer {
        let auth = format!("Sentry sentry_key={}", self.key);
        post(self.pool, &self.uri(), &auth, content_type, body).await
    }

    async fn send(&self, spans: Vec<Span>) {
        let answer = self.post(PROTOBUF, export(spans).encode_to_vec()).await;
        assert_eq!(answer.status, 200, "{:?}", answer.body);
    }

    async fn get(&self, path: &str) -> Value {
        let app = crate::common::app(self.pool).await;
        let request = test::TestRequest::get()
            .uri(&format!("/api/projects/{}/{path}", self.id))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), 200, "{path}");
        test::read_body_json(response).await
    }

    async fn disable(&self, product: &str) {
        self.set(json!({ "disabled_products": [product] })).await;
    }

    async fn set(&self, settings: Value) {
        let app = crate::common::app(self.pool).await;
        let request = test::TestRequest::patch()
            .uri(&format!("/api/projects/{}", self.id))
            .insert_header(crate::common::bearer(&self.token))
            .set_json(settings)
            .to_request();
        assert_eq!(test::call_service(&app, request).await.status(), 200);
    }

    /// Every transaction, by name, with its waterfall's span ids in order.
    async fn waterfalls(&self) -> Vec<(String, Vec<String>)> {
        let mut found = Vec::new();
        for item in self.get("transactions").await["items"].as_array().unwrap() {
            let id = item["id"].as_str().unwrap();
            let one = self.get(&format!("transactions/{id}")).await;
            let mut spans: Vec<String> = one["data"]["spans"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|span| span["span_id"].as_str().unwrap().to_string())
                .collect();
            spans.sort();
            let name = item["transaction_name"].as_str().unwrap().to_string();
            found.push((name, spans));
        }
        found.sort();
        found
    }
}

#[actix_web::test]
async fn an_exported_trace_is_a_transaction_with_its_spans() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "OTLP").await;
    let root = Span {
        kind: 2,
        attributes: vec![
            text("http.request.method", "GET"),
            text("url.full", "http://shop.test/items/6"),
        ],
        status: Some(Status {
            code: 2,
            message: "boom".to_string(),
        }),
        ..span(1, 0, "GET /items/{id}")
    };
    let query = Span {
        kind: 3,
        attributes: vec![
            text("db.system.name", "postgresql"),
            text("db.query.text", "SELECT * FROM items WHERE id = $1"),
        ],
        ..span(2, 1, "SELECT items")
    };
    let answer = project
        .post(PROTOBUF, export(vec![query, root]).encode_to_vec())
        .await;
    // An empty `ExportTraceServiceResponse`.
    assert_eq!(answer.status, 200);
    assert_eq!(answer.content_type(), PROTOBUF);
    assert_eq!(answer.body, b"");

    let listed = project.get("transactions").await;
    let listed = listed["items"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{listed:?}");
    let txn = &listed[0];
    assert_eq!(txn["transaction_name"], "GET /items/{id}");
    assert_eq!(txn["status"], "error");
    assert_eq!(txn["platform"], "node");
    assert_eq!(txn["environment"], "production");
    assert_eq!(txn["release"], "1.4.0");
    assert_eq!(txn["duration_ms"], 500.0);

    let id = txn["id"].as_str().unwrap();
    let one = project.get(&format!("transactions/{id}")).await;
    let trace = &one["data"]["contexts"]["trace"];
    assert_eq!(trace["trace_id"], "da".repeat(16));
    assert_eq!(trace["span_id"], hex(1));
    assert_eq!(trace["op"], "http.server");
    assert_eq!(trace["origin"], "auto.otlp.spans");
    assert_eq!(trace["data"]["resource.service.name"], "shop");
    assert_eq!(trace["data"]["sentry.status.message"], "boom");
    assert_eq!(one["data"]["request"]["url"], "http://shop.test/items/6");
    let spans = one["data"]["spans"].as_array().unwrap();
    assert_eq!(spans.len(), 1, "{spans:?}");
    assert_eq!(spans[0]["span_id"], hex(2));
    assert_eq!(spans[0]["parent_span_id"], hex(1));
    assert_eq!(spans[0]["op"], "db");
    assert_eq!(spans[0]["description"], "SELECT items");
}

#[actix_web::test]
async fn a_json_export_is_read_and_answered_as_json() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "OTLP JSON").await;
    let now = Utc::now().timestamp();
    // Written by hand, as the OTLP/JSON mapping has it: hex ids, 64-bit
    // integers as strings, and a field no schema has.
    let body = json!({ "resourceSpans": [{ "scopeSpans": [{ "spans": [{
        "traceId": "DA".repeat(16), "spanId": hex(1), "name": "job", "kind": 5,
        "startTimeUnixNano": format!("{now}000000000"),
        "endTimeUnixNano": format!("{now}250000000"),
        "attributes": [{ "key": "tries", "value": { "intValue": "3" } }],
        "status": {}, "somethingNew": 1,
    }]}]}]});
    let auth = format!("Sentry sentry_key={}", project.key);
    let uri = format!("{}/", project.uri());
    let answer = post(
        &db.pool,
        &uri,
        &auth,
        "application/json; charset=utf-8",
        body.to_string().into_bytes(),
    )
    .await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.content_type(), "application/json");
    assert_eq!(answer.body, b"{}");
    assert_eq!(project.waterfalls().await, [("job".to_string(), vec![])]);
    let trace: String = sqlx::query_scalar("SELECT trace_id FROM spans")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(trace, "da".repeat(16));
}

/// 1 is the root, 2 and 5 are its children, 3 is under 2 and 4 under 3.
#[actix_web::test]
async fn a_trace_is_whole_in_any_order_its_requests_arrive() {
    let db = TestDb::new().await;
    let tree = [(1, 0), (2, 1), (3, 2), (4, 3), (5, 1)];
    let orders: [&[&[u8]]; 6] = [
        &[&[1, 2, 3, 4, 5]],
        &[&[4, 3], &[5, 2], &[1]],
        &[&[4], &[3], &[2], &[1], &[5]],
        &[&[1], &[4], &[3], &[5], &[2]],
        &[&[1, 3], &[5, 4], &[2]],
        &[&[2, 4], &[1], &[3, 5]],
    ];
    for (at, order) in orders.iter().enumerate() {
        let project = Project::new(&db.pool, &format!("Order {at}")).await;
        for request in *order {
            let spans = request.iter().map(|n| {
                let (_, parent) = tree.iter().find(|(id, _)| id == n).unwrap();
                span(*n, *parent, &format!("span {n}"))
            });
            project.send(spans.collect()).await;
        }
        let expected = vec![hex(2), hex(3), hex(4), hex(5)];
        assert_eq!(
            project.waterfalls().await,
            [("span 1".to_string(), expected)],
            "{order:?}"
        );
    }
}

/// `span` with its segment on it, as a Sentry SDK sends one.
fn in_segment(segment: u8, span: Span) -> Span {
    Span {
        attributes: vec![text("sentry.segment.id", &hex(segment))],
        ..span
    }
}

/// An OpenTelemetry span under one that names its segment, in either order.
#[actix_web::test]
async fn a_child_is_linked_to_a_parent_that_names_its_segment() {
    let db = TestDb::new().await;
    let parents = || {
        vec![
            in_segment(1, span(1, 0, "root")),
            in_segment(1, span(2, 1, "parent")),
        ]
    };
    let children = || vec![span(4, 3, "grandchild"), span(3, 2, "child")];
    for (at, requests) in [[parents(), children()], [children(), parents()]]
        .into_iter()
        .enumerate()
    {
        let project = Project::new(&db.pool, &format!("Named {at}")).await;
        for spans in requests {
            project.send(spans).await;
        }
        assert_eq!(
            project.waterfalls().await,
            [("root".to_string(), vec![hex(2), hex(3), hex(4)])],
            "{at}"
        );
    }
}

/// A `sentry.segment.id` that is no span id names no segment, in one request
/// or in two.
#[actix_web::test]
async fn an_invalid_segment_is_found_from_the_parent() {
    let db = TestDb::new().await;
    let invalid = [
        Any::IntValue(1),
        Any::StringValue("checkout".to_string()),
        Any::StringValue(String::new()),
        Any::StringValue("0".repeat(16)),
        Any::StringValue(format!("+{}", &hex(1)[1..])),
    ];
    for (at, value) in invalid.into_iter().enumerate() {
        let named = |span: Span| Span {
            attributes: vec![attribute("sentry.segment.id", value.clone())],
            ..span
        };
        let (root, child) = (named(span(1, 0, "root")), named(span(2, 1, "child")));
        for (how, requests) in [
            vec![vec![root.clone(), child.clone()]],
            vec![vec![root.clone()], vec![child.clone()]],
            vec![vec![child], vec![root]],
        ]
        .into_iter()
        .enumerate()
        {
            let project = Project::new(&db.pool, &format!("Invalid {at} {how}")).await;
            for spans in requests {
                project.send(spans).await;
            }
            assert_eq!(
                project.waterfalls().await,
                [("root".to_string(), vec![hex(2)])],
                "{at} {how}"
            );
        }
    }
}

/// Most OpenTelemetry instrumentations still write the names the semantic
/// conventions had before they were stable.
#[actix_web::test]
async fn attributes_are_read_under_their_older_names() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Older names").await;
    let root = Span {
        kind: 2,
        attributes: vec![
            text("http.method", "GET"),
            text("http.url", "http://shop.test/items/6"),
        ],
        ..span(1, 0, "GET /items/{id}")
    };
    let query = |n: u8, name: &str| Span {
        kind: 3,
        attributes: vec![
            text("db.system", "postgresql"),
            text(name, "SELECT * FROM items WHERE id = 6"),
        ],
        ..span(n, 1, "SELECT items")
    };
    project
        .send(vec![
            root,
            query(2, "db.statement"),
            query(3, "db.query.text"),
        ])
        .await;

    let groups: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT query_group FROM spans WHERE op = 'db' ORDER BY span_id")
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert!(groups[0].is_some(), "{groups:?}");
    assert_eq!(groups[0], groups[1]);

    let id = project.get("transactions").await["items"][0]["id"].clone();
    let one = project
        .get(&format!("transactions/{}", id.as_str().unwrap()))
        .await;
    assert_eq!(
        one["data"]["request"],
        json!({ "url": "http://shop.test/items/6", "method": "GET" })
    );
}

/// Relay renames attributes before it scrubs them, so what is filtered under
/// the current name is filtered under the older one too.
#[actix_web::test]
async fn older_names_are_scrubbed_as_their_current_ones() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Scrubbed").await;
    let config = json!({
        "rules": { "0": {
            "type": "anything", "redaction": { "method": "replace", "text": "[rule]" },
        } },
        "applications": { "attributes.'db.query.text'": ["0"] },
    });
    project
        .set(json!({
            "relay_pii_config": config.to_string(),
            "scrub_ip_addresses": true,
        }))
        .await;
    let root = Span {
        attributes: vec![
            text("sentry.user.id", "7"),
            text("sentry.user.ip", "203.0.113.9"),
            text("http.client_ip", "203.0.113.9"),
        ],
        ..span(1, 0, "root")
    };
    let query = Span {
        attributes: vec![
            text("db.system", "postgresql"),
            text("db.statement", "SELECT * FROM items"),
        ],
        ..span(2, 1, "query")
    };
    project.send(vec![root, query]).await;

    let id = project.get("transactions").await["items"][0]["id"].clone();
    let one = project
        .get(&format!("transactions/{}", id.as_str().unwrap()))
        .await;
    let query = &one["data"]["spans"][0]["data"];
    assert_eq!(query["db.query.text"], "[rule]");
    assert_eq!(query.get("db.statement"), None);
    assert_eq!(one["data"]["user"], json!({ "id": "7" }));
    assert!(!one.to_string().contains("203.0.113.9"), "{one}");
}

/// What a rule removes is not filled in again from its older name.
#[actix_web::test]
async fn a_removed_attribute_is_not_restored_from_its_older_name() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Removed").await;
    let config = json!({
        "rules": { "0": { "type": "anything", "redaction": { "method": "remove" } } },
        "applications": { "attributes.'user.email'": ["0"] },
    });
    project
        .set(json!({ "relay_pii_config": config.to_string() }))
        .await;
    let root = Span {
        attributes: vec![
            text("user.id", "7"),
            text("sentry.user.email", "old@example.com"),
            text("user.email", "new@example.com"),
        ],
        ..span(1, 0, "root")
    };
    project.send(vec![root]).await;

    let id = project.get("transactions").await["items"][0]["id"].clone();
    let one = project
        .get(&format!("transactions/{}", id.as_str().unwrap()))
        .await;
    assert_eq!(one["data"]["user"], json!({ "id": "7" }));
}

/// With agents off an AI span is not stored. What ran under it still is, and
/// stays in the transaction when it comes with the AI span or before it, as
/// an exporter sends it, wherever the root comes.
#[actix_web::test]
async fn a_child_of_a_dropped_ai_span_stays_in_its_transaction() {
    let db = TestDb::new().await;
    let ai = || Span {
        attributes: vec![text("gen_ai.operation.name", "chat")],
        ..span(2, 1, "chat")
    };
    let agent = || Span {
        span_id: span(4, 0, "").span_id,
        parent_span_id: span(2, 0, "").span_id,
        ..ai()
    };
    let under = |parent| span(3, parent, "child");
    let (root, child) = (|| span(1, 0, "root"), || under(2));
    for (at, requests) in [
        vec![vec![child(), ai(), root()]],
        vec![vec![child()], vec![ai(), root()]],
        vec![vec![child()], vec![ai()], vec![root()]],
        vec![vec![child()], vec![root()], vec![ai()]],
        vec![vec![root()], vec![child()], vec![ai()]],
        vec![vec![child(), ai()], vec![root()]],
        vec![vec![root()], vec![child(), ai()]],
        // Under two AI spans.
        vec![vec![under(4)], vec![ai(), agent()], vec![root()]],
        vec![vec![under(4)], vec![agent()], vec![ai()], vec![root()]],
    ]
    .into_iter()
    .enumerate()
    {
        let project = Project::new(&db.pool, &format!("No agents {at}")).await;
        project.disable("agents").await;
        for spans in requests {
            project.send(spans).await;
        }
        assert_eq!(
            project.waterfalls().await,
            [("root".to_string(), vec![hex(3)])],
            "{at}"
        );
    }
}

/// Requests of one trace stored at the same moment: neither sees the other's
/// spans until it commits.
#[actix_web::test]
async fn a_trace_is_whole_when_its_requests_arrive_together() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Together").await;
    let of_trace = |trace: u8, span: Span| Span {
        trace_id: vec![trace; 16],
        ..span
    };
    for trace in 1..=30 {
        // Every other root names its segment itself, as a Sentry SDK's does.
        let root = match trace % 2 {
            0 => span(1, 0, "root"),
            _ => in_segment(1, span(1, 0, "root")),
        };
        let requests = [
            vec![of_trace(trace, root)],
            vec![of_trace(trace, span(2, 1, "child"))],
            vec![of_trace(trace, span(3, 2, "grandchild"))],
            vec![of_trace(trace, span(4, 3, "last"))],
        ];
        futures_util::future::join_all(requests.map(|spans| project.send(spans))).await;
    }
    let waiting: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM spans WHERE segment_id_int IS NULL OR segment_id_int <> 1",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(waiting, 0);
}

/// A span whose parent ran in another service starts a segment of its own,
/// and what runs under it is that segment's, not the caller's.
#[actix_web::test]
async fn a_remote_parent_starts_another_transaction() {
    let db = TestDb::new().await;
    for (at, order) in [[0, 1, 2], [2, 1, 0], [1, 2, 0], [2, 0, 1]]
        .iter()
        .enumerate()
    {
        let project = Project::new(&db.pool, &format!("Remote {at}")).await;
        let called = Span {
            flags: REMOTE,
            ..span(3, 2, "called")
        };
        let requests = [
            vec![span(1, 0, "caller"), span(2, 1, "call")],
            vec![called],
            vec![span(5, 4, "inner"), span(4, 3, "outer")],
        ];
        for request in order {
            project.send(requests[*request].clone()).await;
        }
        assert_eq!(
            project.waterfalls().await,
            [
                ("called".to_string(), vec![hex(4), hex(5)]),
                ("caller".to_string(), vec![hex(2)]),
            ],
            "{order:?}"
        );
    }
}

/// The same ids in another project, or in another trace, are other spans.
#[actix_web::test]
async fn spans_are_only_linked_within_their_trace_and_project() {
    let db = TestDb::new().await;
    let (one, two) = (
        Project::new(&db.pool, "One").await,
        Project::new(&db.pool, "Two").await,
    );
    let other_trace = Span {
        trace_id: vec![0xab; 16],
        ..span(3, 1, "other trace")
    };
    one.send(vec![span(2, 1, "child"), other_trace]).await;
    two.send(vec![span(2, 1, "child")]).await;
    one.send(vec![span(1, 0, "root")]).await;

    assert_eq!(one.waterfalls().await, [("root".to_string(), vec![hex(2)])]);
    let waiting: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM spans WHERE segment_id IS NULL AND segment_id_int IS NULL",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(waiting, 2);
}

/// An exporter resends what it heard no answer to.
#[actix_web::test]
async fn a_resent_export_is_stored_once() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Resent").await;
    for _ in 0..2 {
        project
            .send(vec![span(2, 1, "child"), span(1, 0, "root")])
            .await;
    }
    assert_eq!(
        project.waterfalls().await,
        [("root".to_string(), vec![hex(2)])]
    );
}

/// Spans whose parents go round in a circle belong to no segment.
#[actix_web::test]
async fn a_circle_of_parents_is_stored_and_left_alone() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Circle").await;
    project.send(vec![span(1, 2, "a"), span(2, 1, "b")]).await;
    project.send(vec![span(3, 3, "self")]).await;
    assert_eq!(project.waterfalls().await, []);
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM spans")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored, 3);
}

/// More spans than one item container holds.
#[actix_web::test]
async fn a_large_export_is_stored_whole() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Large").await;
    let mut spans: Vec<Span> = (0..2500u32)
        .map(|n| Span {
            span_id: [&[1, 0, 0, 0][..], &n.to_be_bytes()].concat(),
            ..span(2, 1, "child")
        })
        .collect();
    spans.push(span(1, 0, "root"));
    project.send(spans).await;
    let linked: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM spans WHERE segment_id_int = 1")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(linked, 2501);
}

/// `google.rpc.Status`, the body of an OTLP error.
#[derive(Clone, PartialEq, Message)]
struct RpcStatus {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

#[actix_web::test]
async fn a_refusal_is_an_otlp_status_in_the_format_asked_in() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Refused").await;

    let answer = project.post(PROTOBUF, b"\xff\xff\xff".to_vec()).await;
    assert_eq!((answer.status, answer.content_type()), (400, PROTOBUF));
    let status = RpcStatus::decode(&answer.body[..]).unwrap();
    assert_eq!(status.code, 3, "{status:?}");
    assert!(!status.message.is_empty());

    let answer = project.post("application/json", b"{".to_vec()).await;
    assert_eq!(answer.status, 400);
    let status: Value = serde_json::from_slice(&answer.body).unwrap();
    assert_eq!(status["code"], 3, "{status}");

    let answer = project.post("text/plain", b"x".to_vec()).await;
    assert_eq!(answer.status, 415);

    let wrong_key = "Sentry sentry_key=00000000000000000000000000000000";
    let body = export(vec![span(1, 0, "root")]).encode_to_vec();
    let answer = post(&db.pool, &project.uri(), wrong_key, PROTOBUF, body).await;
    assert_eq!((answer.status, answer.content_type()), (401, PROTOBUF));
    assert_eq!(RpcStatus::decode(&answer.body[..]).unwrap().code, 16);
}

/// A few bytes on the wire can be many times that once decoded.
#[actix_web::test]
async fn an_export_that_expands_too_far_is_refused() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Bomb").await;
    let empty = export(vec![Span::default(); 300_000]).encode_to_vec();
    assert!(empty.len() < 1024 * 1024);
    assert_eq!(project.post(PROTOBUF, empty).await.status, 413);
    let spans = vec!["{}"; 300_000].join(",");
    let body = format!(r#"{{"resourceSpans":[{{"scopeSpans":[{{"spans":[{spans}]}}]}}]}}"#);
    let answer = project.post("application/json", body.into_bytes()).await;
    assert_eq!(answer.status, 413);

    // Every span carries its resource's attributes.
    let mut repeated = export(vec![span(1, 0, "root"); 1000]);
    let resource = repeated.resource_spans[0].resource.as_mut().unwrap();
    resource.attributes.push(text("big", &"x".repeat(500_000)));
    let answer = project.post(PROTOBUF, repeated.encode_to_vec()).await;
    assert_eq!(answer.status, 413);
    // Also when each span has a small value of its own in place of it.
    for span in &mut repeated.resource_spans[0].scope_spans[0].spans {
        span.attributes.push(text("resource.big", ""));
    }
    let answer = project.post(PROTOBUF, repeated.encode_to_vec()).await;
    assert_eq!(answer.status, 413);
}

/// The header as the OpenTelemetry docs and exporters write it.
#[actix_web::test]
async fn the_auth_scheme_is_read_in_any_case() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Lowercase").await;
    let auth = format!("sentry sentry_key={}", project.key);
    let body = export(vec![span(1, 0, "root")]).encode_to_vec();
    let answer = post(&db.pool, &project.uri(), &auth, PROTOBUF, body).await;
    assert_eq!(answer.status, 200);
}

#[actix_web::test]
async fn a_project_with_performance_off_stores_nothing() {
    let db = TestDb::new().await;
    let project = Project::new(&db.pool, "Off").await;
    project.disable("performance").await;
    project.send(vec![span(1, 0, "root")]).await;
    let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM spans")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}
