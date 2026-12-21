//! `GET /api/projects/{id}/traces/{trace_id}/summary`: how many errors, logs,
//! spans and metrics a project stored for one trace.

use crate::common::{TestDb, create_test_token, process_error_event};
use actix_web::test;
use chrono::Utc;
use rustrak::db::DbPool;
use rustrak::digest::processors::{LogsProcessor, ProcessorCtx, TraceMetricsProcessor};
use rustrak::ingest::EventMetadata;
use rustrak::models::rbac::{Action, Resource};
use rustrak::models::{CreateAuthToken, CreateProject, CreateUserRequest, Permission, UserRole};
use rustrak::services::{AuthTokenService, ProjectService, RoleService, UsersService};
use serde_json::{Value, json};
use uuid::Uuid;

const TRACE: &str = "5b8efff798038103d269b633813fc60c";
const OTHER: &str = "0123456789abcdef0123456789abcdef";

fn ctx(pool: &DbPool, project_id: i32) -> ProcessorCtx {
    ProcessorCtx {
        pool: pool.clone(),
        project_id,
        event_id: Uuid::new_v4(),
        ingested_at: Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    }
}

fn items(items: Value) -> bytes::Bytes {
    bytes::Bytes::from(serde_json::to_vec(&json!({ "items": items })).unwrap())
}

async fn error_in(pool: &DbPool, project_id: i32, trace_id: &str) {
    let dir = tempfile::tempdir().unwrap();
    let event_id = Uuid::new_v4().simple().to_string();
    let event = json!({
        "event_id": event_id,
        "timestamp": Utc::now().timestamp() as f64,
        "platform": "python",
        "level": "error",
        "exception": {"values": [{"type": "Boom", "value": trace_id}]},
        "contexts": {"trace": {"trace_id": trace_id, "span_id": "b0e6f15b45c36b12"}},
    });
    crate::common::store_event(
        dir.path(),
        project_id,
        &event_id,
        &serde_json::to_vec(&event).unwrap(),
    )
    .await
    .unwrap();
    process_error_event(
        pool,
        &EventMetadata {
            event_id,
            project_id,
            ingested_at: Utc::now(),
            remote_addr: None,
            sent_at: None,
        },
        dir.path(),
        &crate::common::rate_limit(),
        crate::common::null_sourcemap_provider(),
    )
    .await
    .unwrap();
}

/// A project with, in `TRACE`, one error, one log and two metrics, and in
/// another trace one of each.
async fn traced_project(pool: &DbPool) -> i32 {
    let project_id = ProjectService::create(
        pool,
        CreateProject {
            name: format!("Trace {}", Uuid::new_v4()),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id;
    let now = Utc::now().timestamp() as f64;
    LogsProcessor
        .process(
            items(json!([
                {"timestamp": now, "level": "info", "body": "in", "trace_id": TRACE},
                {"timestamp": now, "level": "info", "body": "out", "trace_id": OTHER},
            ])),
            &ctx(pool, project_id),
        )
        .await
        .unwrap();
    TraceMetricsProcessor
        .process(
            items(json!([
                {"timestamp": now, "name": "jobs", "type": "counter", "value": 1, "trace_id": TRACE},
                {"timestamp": now, "name": "jobs", "type": "counter", "value": 1, "trace_id": TRACE},
                {"timestamp": now, "name": "jobs", "type": "counter", "value": 1, "trace_id": OTHER},
            ])),
            &ctx(pool, project_id),
        )
        .await
        .unwrap();
    error_in(pool, project_id, TRACE).await;
    error_in(pool, project_id, OTHER).await;
    project_id
}

async fn summary(pool: &DbPool, project_id: i32, token: &str) -> (u16, Value) {
    let app = crate::common::app_with_config(pool, crate::common::config()).await;
    let req = test::TestRequest::get()
        .uri(&format!(
            "/api/projects/{project_id}/traces/{TRACE}/summary"
        ))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .to_request();
    let resp = test::call_service(&app, req).await;
    let status = resp.status().as_u16();
    (status, test::read_body_json(resp).await)
}

#[actix_web::test]
async fn the_summary_counts_what_the_project_stored_for_the_trace() {
    let db = TestDb::new().await;
    let token = create_test_token(&db.pool).await;
    let project_id = traced_project(&db.pool).await;

    let (status, body) = summary(&db.pool, project_id, &token).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({"errors": 1, "logs": 1, "spans": 0, "metrics": 2})
    );
}

#[actix_web::test]
async fn what_the_actor_cannot_read_is_null() {
    let db = TestDb::new().await;
    let project_id = traced_project(&db.pool).await;
    let user = UsersService::create_user(
        &db.pool,
        &CreateUserRequest {
            email: "metrics@example.com".into(),
            password: "password123".into(),
        },
        UserRole::Member,
    )
    .await
    .unwrap();
    let role = RoleService::create(
        &db.pool,
        "Metrics only",
        "",
        vec![Permission {
            resource: Resource::Metrics,
            action: Action::Read,
        }],
        vec![],
    )
    .await
    .unwrap();
    RoleService::assign(&db.pool, user.id, role.id, Some(project_id))
        .await
        .unwrap();
    let token =
        AuthTokenService::create_for_user(&db.pool, CreateAuthToken::default(), Some(user.id))
            .await
            .unwrap()
            .token;

    let (status, body) = summary(&db.pool, project_id, &token).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({"errors": null, "logs": null, "spans": null, "metrics": 2})
    );

    // A project they cannot see is not found.
    let other = traced_project(&db.pool).await;
    let (status, body) = summary(&db.pool, other, &token).await;
    assert_eq!(status, 404, "{body}");
}
