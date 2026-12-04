//! The dashboard's uptime monitor API: /api/projects/{id}/uptime.

use crate::common::TestDb;
use actix_web::test;
use rustrak::services::{AuthTokenService, ProjectService};
use serde_json::{json, Value};

macro_rules! setup {
    ($db:ident, $app:ident, $token:ident, $pid:ident) => {
        let $db = TestDb::new().await;
        let $token = AuthTokenService::create(
            &$db.pool,
            rustrak::models::CreateAuthToken {
                description: Some("test".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .token;
        let $pid = ProjectService::create(
            &$db.pool,
            rustrak::models::CreateProject {
                name: "Uptime API".to_string(),
                slug: None,
                platform: None,
            },
        )
        .await
        .unwrap()
        .id;
        let $app = crate::common::app_with_config(&$db.pool, crate::common::config()).await;
    };
}

fn auth(token: &str) -> (&'static str, String) {
    ("Authorization", format!("Bearer {token}"))
}

fn body(name: &str) -> Value {
    json!({
        "name": name,
        "config": {"url": "https://example.com/health", "interval_seconds": 60, "timeout_ms": 5000}
    })
}

macro_rules! create {
    ($app:expr, $token:expr, $pid:expr, $body:expr) => {{
        let req = test::TestRequest::post()
            .uri(&format!("/api/projects/{}/uptime", $pid))
            .insert_header(auth(&$token))
            .set_json($body)
            .to_request();
        test::call_service(&$app, req).await
    }};
}

#[actix_web::test]
async fn create_then_get_and_list() {
    setup!(db, app, token, pid);

    let resp = create!(app, token, pid, body("API health"));
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(created["name"], "API health");
    assert_eq!(created["status"], "active");
    assert_eq!(created["uptime_status"], "ok");
    assert_eq!(created["environment"], "production");
    assert_eq!(created["config"]["method"], "GET");
    assert_eq!(created["config"]["downtime_threshold"], 3);
    let id = created["id"].as_str().unwrap();

    let req = test::TestRequest::get()
        .uri(&format!("/api/projects/{pid}/uptime/{id}"))
        .insert_header(auth(&token))
        .to_request();
    let got: Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(got["id"], created["id"]);

    let req = test::TestRequest::get()
        .uri(&format!("/api/projects/{pid}/uptime"))
        .insert_header(auth(&token))
        .to_request();
    let list: Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    drop(db);
}

#[actix_web::test]
async fn create_rejects_an_invalid_config() {
    setup!(db, app, token, pid);
    let mut bad = body("Bad");
    bad["config"]["interval_seconds"] = json!(30);
    assert_eq!(create!(app, token, pid, bad).status(), 400);

    let mut nameless = body("");
    nameless["name"] = json!("  ");
    assert_eq!(create!(app, token, pid, nameless).status(), 400);
    drop(db);
}

#[actix_web::test]
async fn update_merges_config_and_disables() {
    setup!(db, app, token, pid);
    let created: Value = test::read_body_json(create!(app, token, pid, body("Site"))).await;
    let id = created["id"].as_str().unwrap();

    let req = test::TestRequest::put()
        .uri(&format!("/api/projects/{pid}/uptime/{id}"))
        .insert_header(auth(&token))
        .set_json(
            json!({"name": "Site (prod)", "status": "disabled", "config": {"timeout_ms": 2000}}),
        )
        .to_request();
    let resp = test::call_service(&app, req).await;
    assert_eq!(resp.status(), 200);
    let updated: Value = test::read_body_json(resp).await;
    assert_eq!(updated["name"], "Site (prod)");
    assert_eq!(updated["status"], "disabled");
    assert_eq!(updated["config"]["timeout_ms"], 2000);
    assert_eq!(updated["config"]["interval_seconds"], 60);
    drop(db);
}

#[actix_web::test]
async fn delete_removes_the_monitor() {
    setup!(db, app, token, pid);
    let created: Value = test::read_body_json(create!(app, token, pid, body("Gone"))).await;
    let id = created["id"].as_str().unwrap();

    let req = test::TestRequest::delete()
        .uri(&format!("/api/projects/{pid}/uptime/{id}"))
        .insert_header(auth(&token))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 204);

    let req = test::TestRequest::get()
        .uri(&format!("/api/projects/{pid}/uptime/{id}"))
        .insert_header(auth(&token))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 404);
    drop(db);
}

#[actix_web::test]
async fn a_monitor_of_another_project_is_not_found() {
    setup!(db, app, token, pid);
    let created: Value = test::read_body_json(create!(app, token, pid, body("Mine"))).await;
    let id = created["id"].as_str().unwrap();
    let other = ProjectService::create(
        &db.pool,
        rustrak::models::CreateProject {
            name: "Other".to_string(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap()
    .id;

    let req = test::TestRequest::get()
        .uri(&format!("/api/projects/{other}/uptime/{id}"))
        .insert_header(auth(&token))
        .to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 404);
    drop(db);
}

#[actix_web::test]
async fn header_values_are_never_returned_and_survive_an_edit() {
    setup!(db, app, token, pid);
    let mut b = body("Private");
    b["config"]["headers"] = json!([["Authorization", "Bearer secret"]]);
    let resp = create!(app, token, pid, b);
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(
        created["config"]["headers"],
        json!([["Authorization", "****"]])
    );
    let id = created["id"].as_str().unwrap();

    // The dashboard sends back what it read.
    let req = test::TestRequest::put()
        .uri(&format!("/api/projects/{pid}/uptime/{id}"))
        .insert_header(auth(&token))
        .set_json(json!({"config": {"headers": created["config"]["headers"]}}))
        .to_request();
    let updated: Value = test::call_and_read_body_json(&app, req).await;
    assert_eq!(
        updated["config"]["headers"],
        json!([["Authorization", "****"]])
    );

    let stored: String = sqlx::query_scalar("SELECT CAST(config AS TEXT) FROM uptime_monitors")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert!(stored.contains("Bearer secret"), "{stored}");
    drop(db);
}

#[actix_web::test]
async fn an_assertion_is_returned_and_an_invalid_one_is_refused_naming_its_node() {
    setup!(db, app, token, pid);
    let assertion = json!({"root": {"op": "and", "children": [
        {"op": "status_code_check", "value": 204, "operator": {"cmp": "equals"}},
        {"op": "json_path", "value": "$.data.foo.bar", "operator": {"cmp": "equals"},
         "operand": {"jsonpath_op": "literal", "value": "baz"}}
    ]}});
    let mut b = body("Pinned");
    b["config"]["assertion"] = assertion.clone();
    let resp = create!(app, token, pid, b);
    assert_eq!(resp.status(), 201);
    let created: Value = test::read_body_json(resp).await;
    assert_eq!(created["config"]["assertion"], assertion);

    let mut bad = body("Bad path");
    bad["config"]["assertion"] =
        json!({"root": {"op": "or", "children": [{"op": "json_path", "value": "data.foo"}]}});
    let resp = create!(app, token, pid, bad);
    assert_eq!(resp.status(), 400);
    let err: Value = test::read_body_json(resp).await;
    assert!(err.to_string().contains("root.children[0]"), "{err}");

    // An unknown op is refused, never stored as nothing.
    let mut unknown = body("Unknown op");
    unknown["config"]["assertion"] = json!({"root": {"op": "json_path_check", "path": "$.a"}});
    assert_eq!(create!(app, token, pid, unknown).status(), 400);
}
