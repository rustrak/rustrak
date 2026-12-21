//! Integration tests for the MCP endpoint at `/mcp` and the switch that turns
//! it on.
//!
//! Requests are shaped the way a `2026-07-28` client sends them: stateless,
//! with no `initialize` handshake, the protocol version carried in `_meta`.

use crate::common::TestDb;
use crate::common::create_test_token;
use crate::common::{call_tool, set_mcp};
use actix_web::test;
use rustrak::db::DbPool;
use rustrak::models::{CreateAuthToken, CreateProject, CreateUserRequest, UserRole};
use rustrak::services::{AuthTokenService, ProjectService, UsersService};
use serde_json::{Value, json};

async fn seed_member_token(pool: &DbPool, email: &str) -> (i32, String) {
    let user = UsersService::create_user(
        pool,
        &CreateUserRequest {
            email: email.to_string(),
            password: "password123".to_string(),
        },
        UserRole::Member,
    )
    .await
    .expect("seed user");
    let token = AuthTokenService::create_for_user(pool, CreateAuthToken::default(), Some(user.id))
        .await
        .expect("seed token")
        .token;
    (user.id, token)
}

async fn seed_project(pool: &DbPool, name: &str) -> i32 {
    ProjectService::create(
        pool,
        CreateProject {
            name: name.to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .expect("seed project")
    .id
}

/// The JSON a tool printed, out of the JSON-RPC envelope around it.
fn tool_output(body: &Value) -> Value {
    let text = body["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("no text content in {body}"));
    serde_json::from_str(text).expect("tool output is JSON")
}

#[actix_web::test]
async fn mcp_is_off_until_an_admin_turns_it_on() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let (_, member) = seed_member_token(&db.pool, "member@example.com").await;
    let app = crate::common::app(&db.pool).await;

    let resp = test::call_service(
        &app,
        call_tool(Some(&admin), "list_projects", json!({})).to_request(),
    )
    .await;
    assert_eq!(
        resp.status(),
        404,
        "a fresh install does not answer on /mcp"
    );

    let resp = test::call_service(&app, set_mcp(&member, true).to_request()).await;
    assert_eq!(resp.status(), 403, "only an instance admin may turn it on");

    let resp = test::call_service(&app, set_mcp(&admin, true).to_request()).await;
    assert_eq!(resp.status(), 200);

    let req = test::TestRequest::get()
        .uri("/api/settings/mcp")
        .insert_header(("Authorization", format!("Bearer {admin}")))
        .to_request();
    let body: Value = test::call_and_read_body_json(&app, req).await;
    // No PUBLIC_URL, so no URL to vouch for: the dashboard falls back to its
    // own origin rather than advertise the bind address.
    assert_eq!(body, json!({ "enabled": true, "url": null }));

    let resp = test::call_service(
        &app,
        call_tool(Some(&admin), "list_projects", json!({})).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 200);

    test::call_service(&app, set_mcp(&admin, false).to_request()).await;
    let resp = test::call_service(
        &app,
        call_tool(Some(&admin), "list_projects", json!({})).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 404, "turning it off closes it again");
}

#[actix_web::test]
async fn mcp_requires_a_bearer_token() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let resp = test::call_service(
        &app,
        call_tool(None, "list_projects", json!({})).to_request(),
    )
    .await;
    assert_eq!(resp.status(), 401);
}

#[actix_web::test]
async fn list_projects_only_shows_the_callers_projects() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let (user_id, member) = seed_member_token(&db.pool, "member@example.com").await;
    let mine = seed_project(&db.pool, "Mine").await;
    seed_project(&db.pool, "Not mine").await;
    crate::common::grant_project_role(&db.pool, mine, user_id, "Viewer")
        .await
        .unwrap();
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(Some(&member), "list_projects", json!({})).to_request(),
    )
    .await;
    let output = tool_output(&body);
    let names: Vec<&str> = output["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Mine"]);
}

#[actix_web::test]
async fn a_project_the_caller_cannot_see_is_a_tool_error_not_a_leak() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let (_, member) = seed_member_token(&db.pool, "member@example.com").await;
    let hidden = seed_project(&db.pool, "Hidden").await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&member),
            "list_issues",
            json!({ "project_id": hidden }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
}

#[actix_web::test]
async fn list_issues_and_get_issue_answer_for_a_visible_project() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let project = seed_project(&db.pool, "Shop").await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "list_issues",
            json!({ "project_id": project }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(tool_output(&body)["total_count"], json!(0), "{body}");

    // Models send unset optional arguments as `null`.
    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "list_issues",
            json!({ "project_id": project, "page": null, "per_page": null, "query": null }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(tool_output(&body)["total_count"], json!(0), "{body}");

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "get_issue",
            json!({ "project_id": project, "issue_id": uuid::Uuid::new_v4() }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
}

fn list_tools(token: &str) -> test::TestRequest {
    test::TestRequest::post()
        .uri("/mcp")
        .insert_header(("Content-Type", "application/json"))
        .insert_header(("Accept", "application/json, text/event-stream"))
        .insert_header(("MCP-Protocol-Version", "2026-07-28"))
        .insert_header(("Mcp-Method", "tools/list"))
        .insert_header(("Authorization", format!("Bearer {token}")))
        .set_payload(
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/list",
                "params": {
                    "_meta": {
                        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                        "io.modelcontextprotocol/clientInfo": { "name": "test", "version": "1.0" },
                        "io.modelcontextprotocol/clientCapabilities": {}
                    }
                }
            })
            .to_string(),
        )
}

async fn seed_issue(pool: &DbPool, project_id: i32) -> uuid::Uuid {
    let denormalized = rustrak::services::grouping::DenormalizedFields {
        calculated_type: "TypeError".to_string(),
        calculated_value: "boom".to_string(),
        transaction: "/api/test".to_string(),
        last_frame_filename: "test.rs".to_string(),
        last_frame_module: "test_module".to_string(),
        last_frame_function: "test_function".to_string(),
        culprit: "test_function".to_string(),
        logger: String::new(),
        release: String::new(),
    };
    rustrak::services::IssueService::create(
        pool,
        project_id,
        chrono::Utc::now(),
        &denormalized,
        Some("error"),
        Some("rust"),
    )
    .await
    .expect("seed issue")
    .id
}

/// Every tool with its description and required arguments, so dropping or
/// reshaping one is a test failure rather than a silent regression for every
/// connected assistant. Adding or removing a tool updates this file.
fn pinned_tools() -> serde_json::Map<String, Value> {
    serde_json::from_str(include_str!("../fixtures/mcp_tools.json")).unwrap()
}

#[actix_web::test]
async fn tools_list_serves_every_tool_with_its_hints() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(&app, list_tools(&admin).to_request()).await;
    let tools = body["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("{body}"));
    let served: serde_json::Map<String, Value> = tools
        .iter()
        .map(|t| {
            let mut required: Vec<&str> = t["inputSchema"]["required"]
                .as_array()
                .map(|r| r.iter().map(|f| f.as_str().unwrap()).collect())
                .unwrap_or_default();
            required.sort_unstable();
            (
                t["name"].as_str().unwrap().to_string(),
                json!({ "description": t["description"], "required": required }),
            )
        })
        .collect();
    assert_eq!(served, pinned_tools());

    let tool = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap();
    assert_eq!(
        tool("list_issues")["annotations"]["readOnlyHint"],
        json!(true)
    );
    assert_eq!(
        tool("delete_issue")["annotations"]["destructiveHint"],
        json!(true)
    );
    assert_eq!(
        tool("resolve_issue")["annotations"]["destructiveHint"],
        json!(false)
    );
    let required = &tool("get_event")["inputSchema"]["required"];
    for field in ["project_id", "issue_id", "event_id"] {
        assert!(
            required.as_array().unwrap().contains(&json!(field)),
            "{required}"
        );
    }
}

#[actix_web::test]
async fn a_write_tool_goes_through_the_rest_handler() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let project = seed_project(&db.pool, "Shop").await;
    let issue = seed_issue(&db.pool, project).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "resolve_issue",
            json!({ "project_id": project, "issue_id": issue }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(tool_output(&body)["status"], json!("resolved"), "{body}");
}

#[actix_web::test]
async fn a_member_cannot_resolve_an_issue_in_a_project_they_only_view() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let (user_id, member) = seed_member_token(&db.pool, "viewer@example.com").await;
    let project = seed_project(&db.pool, "Shop").await;
    crate::common::grant_project_role(&db.pool, project, user_id, "Viewer")
        .await
        .unwrap();
    let issue = seed_issue(&db.pool, project).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&member),
            "resolve_issue",
            json!({ "project_id": project, "issue_id": issue }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
}

#[actix_web::test]
async fn an_unconfirmed_destructive_tool_is_refused() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "execute_storage_cleanup",
            json!({ "older_than_days": 1 }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("confirm=true"), "{text}");
}

#[actix_web::test]
async fn a_plugin_retention_window_alone_needs_confirmation() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "update_retention",
            json!({
                "defaults": {}, "overrides": [], "frequency": "daily",
                "hour": 3, "weekday": 0, "plugins": { "hello": 7 }
            }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    let text = body["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("confirm=true"), "{text}");
}

#[actix_web::test]
async fn a_tool_whose_handler_answers_no_content_says_what_it_did() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let doomed = AuthTokenService::create(&db.pool, CreateAuthToken::default())
        .await
        .unwrap();
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "revoke_token",
            json!({ "token_id": doomed.id }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(
        body["result"]["content"][0]["text"],
        json!(format!("Token {} revoked successfully.", doomed.id)),
        "{body}"
    );
}

#[actix_web::test]
async fn a_tool_without_arguments_answers() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(Some(&admin), "get_server_version", json!({})).to_request(),
    )
    .await;
    assert_eq!(
        tool_output(&body)["version"],
        json!(env!("CARGO_PKG_VERSION")),
        "{body}"
    );
}

#[actix_web::test]
async fn a_legacy_get_stream_is_405_not_404() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let req = test::TestRequest::get()
        .uri("/mcp")
        .insert_header(("Accept", "text/event-stream"))
        .insert_header(("Authorization", format!("Bearer {admin}")))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 405);
}

/// A `2025-06-18` client, which most assistants still are: it shakes hands
/// with `initialize`, then calls in separate requests. The server stays
/// stateless for it too, so no session id comes back and none is needed.
#[actix_web::test]
async fn a_legacy_client_initializes_then_lists_and_calls_tools() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    seed_project(&db.pool, "Shop").await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let legacy = |body: Value| {
        test::TestRequest::post()
            .uri("/mcp")
            .insert_header(("Content-Type", "application/json"))
            .insert_header(("Accept", "application/json, text/event-stream"))
            .insert_header(("MCP-Protocol-Version", "2025-06-18"))
            .insert_header(("Authorization", format!("Bearer {admin}")))
            .set_payload(body.to_string())
            .to_request()
    };

    let resp = test::call_service(
        &app,
        legacy(json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "legacy", "version": "1.0" }
            }
        })),
    )
    .await;
    assert_eq!(resp.status(), 200);
    assert!(
        resp.headers().get("mcp-session-id").is_none(),
        "stateless: no session to carry"
    );
    let body: Value = test::read_body_json(resp).await;
    assert_eq!(body["result"]["protocolVersion"], "2025-06-18", "{body}");
    assert_eq!(body["result"]["serverInfo"]["name"], "rustrak", "{body}");

    let body: Value = test::call_and_read_body_json(
        &app,
        legacy(json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {} })),
    )
    .await;
    assert_eq!(
        body["result"]["tools"].as_array().map(Vec::len),
        Some(pinned_tools().len()),
        "{body}"
    );

    let body: Value = test::call_and_read_body_json(
        &app,
        legacy(json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "list_projects", "arguments": {} }
        })),
    )
    .await;
    assert_eq!(tool_output(&body)["items"][0]["name"], "Shop", "{body}");
}

/// `list_agent_traces` takes the traces list's filters and rankings: the
/// tool calls the handler, so they mean what they mean on the dashboard.
#[actix_web::test]
async fn list_agent_traces_narrows_and_ranks() {
    use rustrak::digest::processors::{ProcessorCtx, SpanProcessor};

    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let project = seed_project(&db.pool, "Agents").await;
    let ctx = ProcessorCtx {
        pool: db.pool.clone(),
        project_id: project,
        event_id: uuid::Uuid::nil(),
        ingested_at: chrono::Utc::now(),
        remote_addr: None,
        keep_ai_spans: true,
        scrub: Default::default(),
    };
    for (span, trace, tool, tokens) in [
        ("a1", "small", "search", 10),
        ("b1", "large", "refund", 900),
    ] {
        for body in [
            json!({"span_id": format!("{span}00000000000000"), "trace_id": trace, "start_timestamp": 1.0, "timestamp": 2.0,
                   "data": {"gen_ai.operation.type": "tool", "gen_ai.tool.name": tool}}),
            json!({"span_id": format!("{span}11111111111111"), "trace_id": trace, "start_timestamp": 1.0, "timestamp": 2.0,
                   "data": {"gen_ai.operation.type": "ai_client", "gen_ai.request.model": "gpt-4o", "gen_ai.usage.total_tokens": tokens}}),
        ] {
            SpanProcessor
                .process(bytes::Bytes::from(serde_json::to_vec(&body).unwrap()), &ctx)
                .await
                .unwrap();
        }
    }
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let ids = |body: &Value| -> Vec<String> {
        tool_output(body)["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["trace_id"].as_str().unwrap().to_string())
            .collect()
    };
    let call =
        |arguments: Value| call_tool(Some(&admin), "list_agent_traces", arguments).to_request();

    let body: Value =
        test::call_and_read_body_json(&app, call(json!({"project_id": project, "tool": "refund"})))
            .await;
    assert_eq!(ids(&body), ["large"], "{body}");
    let body: Value =
        test::call_and_read_body_json(&app, call(json!({"project_id": project, "sort": "tokens"})))
            .await;
    assert_eq!(ids(&body), ["large", "small"], "{body}");
}

#[actix_web::test]
async fn the_metric_and_trace_tools_answer_through_their_handlers() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let project = seed_project(&db.pool, "Shop").await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;
    let call = |name: &'static str, args: Value| call_tool(Some(&admin), name, args);

    let body: Value = test::call_and_read_body_json(
        &app,
        call(
            "get_metrics_overview",
            json!({ "project_id": project, "period": "24h" }),
        )
        .to_request(),
    )
    .await;
    let overview = tool_output(&body);
    assert_eq!(overview["current"]["samples"], json!(0), "{body}");
    assert!(
        overview["series"].as_array().is_some_and(|s| !s.is_empty()),
        "{body}"
    );

    let body: Value = test::call_and_read_body_json(
        &app,
        call(
            "get_metric_aggregates",
            json!({ "project_id": project, "name": "jobs", "type": "counter", "aggregate": "sum,per_minute" }),
        )
        .to_request(),
    )
    .await;
    let rows = tool_output(&body)["rows"].clone();
    assert_eq!(rows.as_array().map(Vec::len), Some(1), "{body}");
    assert_eq!(
        rows[0]["values"].as_array().map(Vec::len),
        Some(2),
        "{body}"
    );

    let body: Value = test::call_and_read_body_json(
        &app,
        call(
            "get_trace_summary",
            json!({ "project_id": project, "trace_id": "5b8efff798038103d269b633813fc60c" }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(
        tool_output(&body),
        json!({ "errors": 0, "logs": 0, "spans": 0, "metrics": 0 }),
        "{body}"
    );
}

#[actix_web::test]
async fn uptime_monitors_are_created_listed_and_masked_through_mcp() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let project = seed_project(&db.pool, "Status").await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "create_uptime_monitor",
            json!({
                "project_id": project,
                "name": "API",
                "config": {
                    "url": "https://example.com/health",
                    "interval_seconds": 300,
                    "timeout_ms": 5000,
                    "headers": [["Authorization", "Bearer secret"]]
                }
            }),
        )
        .to_request(),
    )
    .await;
    let created = tool_output(&body);
    assert_eq!(created["config"]["headers"][0][1], json!("****"), "{body}");
    let id = created["id"].as_str().unwrap().to_string();

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "get_uptime_monitor",
            json!({ "project_id": project, "monitor_id": id }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(tool_output(&body)["config"]["interval_seconds"], json!(300));

    let body: Value = test::call_and_read_body_json(
        &app,
        call_tool(
            Some(&admin),
            "list_uptime_checks",
            json!({ "project_id": project, "monitor_id": id }),
        )
        .to_request(),
    )
    .await;
    assert_eq!(tool_output(&body)["total_count"], json!(0), "{body}");
}

async fn call(
    app: &impl actix_web::dev::Service<
        actix_http::Request,
        Response = actix_web::dev::ServiceResponse,
        Error = actix_web::Error,
    >,
    token: &str,
    tool: &str,
    args: Value,
) -> Value {
    test::call_and_read_body_json(app, call_tool(Some(token), tool, args).to_request()).await
}

#[actix_web::test]
async fn alert_rules_are_created_read_updated_and_deleted_through_mcp() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let project = seed_project(&db.pool, "Shop").await;
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body = call(
        &app,
        &admin,
        "create_alert_channel",
        json!({
            "name": "Ops",
            "provider_type": "webhook",
            "credentials": { "url": "https://hooks.example.com/ops" }
        }),
    )
    .await;
    let channel = tool_output(&body)["id"].clone();

    let body = call(
        &app,
        &admin,
        "create_alert_rule",
        json!({
            "project_id": project,
            "name": "New issues",
            "alert_type": "new_issue",
            "cooldown_minutes": 5,
            "channels": [{ "integration_id": channel }]
        }),
    )
    .await;
    let created = tool_output(&body);
    assert_eq!(created["integration_ids"], json!([channel]), "{body}");
    let rule = created["id"].clone();

    let body = call(
        &app,
        &admin,
        "update_alert_rule",
        json!({ "project_id": project, "rule_id": rule, "is_enabled": false }),
    )
    .await;
    assert_eq!(tool_output(&body)["is_enabled"], json!(false), "{body}");

    let body = call(
        &app,
        &admin,
        "get_alert_rule",
        json!({ "project_id": project, "rule_id": rule }),
    )
    .await;
    let got = tool_output(&body);
    assert_eq!(got["is_enabled"], json!(false), "{body}");
    assert_eq!(got["cooldown_minutes"], json!(5), "{body}");

    let body = call(
        &app,
        &admin,
        "list_alert_history",
        json!({ "project_id": project, "rule_id": rule }),
    )
    .await;
    assert_eq!(tool_output(&body), json!([]), "{body}");

    let body = call(
        &app,
        &admin,
        "delete_alert_rule",
        json!({ "project_id": project, "rule_id": rule }),
    )
    .await;
    assert_eq!(
        body["result"]["content"][0]["text"],
        json!(format!("Alert rule {rule} deleted successfully.")),
        "{body}"
    );
    let body = call(
        &app,
        &admin,
        "get_alert_rule",
        json!({ "project_id": project, "rule_id": rule }),
    )
    .await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
}

#[actix_web::test]
async fn a_project_viewer_cannot_create_an_alert_rule_through_mcp() {
    let db = TestDb::new().await;
    let admin = create_test_token(&db.pool).await;
    let (user_id, member) = seed_member_token(&db.pool, "viewer@example.com").await;
    let project = seed_project(&db.pool, "Shop").await;
    crate::common::grant_project_role(&db.pool, project, user_id, "Viewer")
        .await
        .unwrap();
    let app = crate::common::app(&db.pool).await;
    test::call_service(&app, set_mcp(&admin, true).to_request()).await;

    let body = call(
        &app,
        &member,
        "create_alert_rule",
        json!({ "project_id": project, "name": "Sneaky", "alert_type": "new_issue" }),
    )
    .await;
    assert_eq!(body["result"]["isError"], json!(true), "{body}");
    let rules = rustrak::services::AlertService::list_rules(&db.pool, project)
        .await
        .unwrap();
    assert!(rules.is_empty());
}

#[actix_web::test]
async fn plugin_tools_use_the_registered_route_and_its_permissions() {
    let db = TestDb::new().await;
    let visible = seed_project(&db.pool, "Visible").await;
    let inactive = seed_project(&db.pool, "Inactive").await;
    let deleted = seed_project(&db.pool, "Deleted").await;
    let admin = create_test_token(&db.pool).await;
    let (member, member_token) = seed_member_token(&db.pool, "plugin-member@example.com").await;
    crate::common::grant_project_role(&db.pool, visible, member, "Viewer")
        .await
        .unwrap();
    let state = crate::common::state(&db.pool, crate::common::config()).await;
    state
        .plugins
        .install(
            &db.pool,
            crate::common::plugins::hello_rtp(),
            rustrak::plugins::host::Source::Upload,
        )
        .await
        .unwrap();
    state
        .plugins
        .set_projects(&db.pool, "hello", false, Some(&[visible]))
        .await
        .unwrap();
    let app = crate::common::app_with(&state).await;
    assert_eq!(
        test::call_service(&app, set_mcp(&admin, true).to_request())
            .await
            .status(),
        200
    );

    let tools: Value = test::call_and_read_body_json(&app, list_tools(&admin).to_request()).await;
    let registered = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tool| tool["name"] == "plugin_hello__echo")
        .expect("plugin tool is listed");
    assert_eq!(
        registered["inputSchema"]["properties"]["project_id"]["type"],
        "integer"
    );

    let tools: Value =
        test::call_and_read_body_json(&app, list_tools(&member_token).to_request()).await;
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["name"] != "plugin_hello__echo")
    );

    let role = rustrak::services::RoleService::create(
        &db.pool,
        "Plugin reader",
        "",
        vec![],
        vec![rustrak::models::PluginGrant {
            resource: "hello:stats".into(),
            action: rustrak::models::rbac::Action::Read,
        }],
    )
    .await
    .unwrap();
    let (reader, reader_token) = seed_member_token(&db.pool, "plugin-reader@example.com").await;
    rustrak::services::RoleService::assign(&db.pool, reader, role.id, Some(visible))
        .await
        .unwrap();
    let tools: Value =
        test::call_and_read_body_json(&app, list_tools(&reader_token).to_request()).await;
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "plugin_hello__echo")
    );

    // The permission where the plugin is off, and a project it runs in
    // without it: no project the tool can be called in, so it is not listed.
    let (split, split_token) = seed_member_token(&db.pool, "plugin-split@example.com").await;
    crate::common::grant_project_role(&db.pool, visible, split, "Viewer")
        .await
        .unwrap();
    rustrak::services::RoleService::assign(&db.pool, split, role.id, Some(inactive))
        .await
        .unwrap();
    let tools: Value =
        test::call_and_read_body_json(&app, list_tools(&split_token).to_request()).await;
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["name"] != "plugin_hello__echo"),
        "{tools}"
    );

    for (token, project, error) in [
        (&admin, visible, false),
        (&admin, inactive, true),
        (&member_token, visible, true),
        (&reader_token, visible, false),
        (&reader_token, inactive, true),
    ] {
        let response: Value = test::call_and_read_body_json(
            &app,
            call_tool(
                Some(token),
                "plugin_hello__echo",
                json!({"project_id": project, "message": "hello"}),
            )
            .to_request(),
        )
        .await;
        assert_eq!(
            response["result"]["isError"].as_bool().unwrap_or(false),
            error,
            "{response}"
        );
        if !error {
            assert_eq!(tool_output(&response), json!({"message": "hello"}));
        }
    }
    state
        .plugins
        .set_projects(&db.pool, "hello", true, None)
        .await
        .unwrap();
    sqlx::query("UPDATE projects SET deleted_at = CURRENT_TIMESTAMP WHERE id = $1")
        .bind(deleted)
        .execute(&db.pool)
        .await
        .unwrap();
    for bad_id in [
        json!(deleted),
        json!(i32::MAX),
        json!(0),
        json!(-1),
        json!("1"),
        json!(i64::MAX),
        json!(null),
    ] {
        let response: Value = test::call_and_read_body_json(
            &app,
            call_tool(
                Some(&admin),
                "plugin_hello__echo",
                json!({"project_id": bad_id, "message": "hello"}),
            )
            .to_request(),
        )
        .await;
        assert_eq!(response["result"]["isError"], json!(true), "{response}");
    }
}

#[actix_web::test]
async fn instance_plugin_tools_use_the_instance_permission_and_keep_the_body() {
    let db = TestDb::new().await;
    let state = crate::common::state(&db.pool, crate::common::config()).await;
    state
        .plugins
        .install(
            &db.pool,
            crate::common::plugins::hello_rtp(),
            rustrak::plugins::host::Source::Upload,
        )
        .await
        .unwrap();
    let app = crate::common::app_with(&state).await;
    let admin = create_test_token(&db.pool).await;
    let (_, member) = seed_member_token(&db.pool, "instance-reader@example.com").await;
    assert_eq!(
        test::call_service(&app, set_mcp(&admin, true).to_request())
            .await
            .status(),
        200
    );
    for (token, allowed) in [(&admin, true), (&member, false)] {
        let list: Value = test::call_and_read_body_json(&app, list_tools(token).to_request()).await;
        let listed = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "plugin_hello__instance_echo");
        assert_eq!(listed, allowed);
        let result: Value = test::call_and_read_body_json(
            &app,
            call_tool(
                Some(token),
                "plugin_hello__instance_echo",
                json!({"project_id": "body value"}),
            )
            .to_request(),
        )
        .await;
        assert_eq!(
            result["result"]["isError"].as_bool().unwrap_or(false),
            !allowed,
            "{result}"
        );
        if allowed {
            assert_eq!(tool_output(&result), json!({"project_id": "body value"}));
        }
    }
}
