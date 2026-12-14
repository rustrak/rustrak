//! Core access: a plugin reads and changes Rustrak's own data (`ctx.issues()`,
//! `ctx.projects()`) through the same handlers the API runs, only in the
//! projects it is active in, with the permissions its manifest declares.

use chrono::Utc;
use rustrak::app::AppState;
use rustrak::ingest::EventMetadata;
use rustrak::models::UserRole;
use rustrak::plugins::host::Source;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::common::{self, EventBuilder, TestDb, plugins::hello_rtp};

struct Fixture {
    db: TestDb,
    state: AppState,
    project: i32,
    token: String,
    owner: i32,
    ingest: TempDir,
}

/// `hello` installed from `rtp` and active in one project, `web`, with an
/// owner's token to call it.
async fn fixture_with(rtp: Vec<u8>) -> Fixture {
    let db = TestDb::new().await;
    let ingest = TempDir::new().unwrap();
    let state = common::state(&db.pool, common::config_with_ingest_dir(ingest.path())).await;
    let (project, _) = common::create_ingest_project(&db.pool, "web").await;
    state
        .plugins
        .install(&db.pool, rtp, Source::Upload)
        .await
        .unwrap();
    state
        .plugins
        .set_projects(&db.pool, "hello", false, Some(&[project]))
        .await
        .unwrap();
    let owner = common::seed_user(&db.pool, "owner@example.com", UserRole::Admin).await;
    let token = common::token_for(&db.pool, owner.id).await;
    Fixture {
        db,
        state,
        project,
        token,
        owner: owner.id,
        ingest,
    }
}

async fn fixture() -> Fixture {
    fixture_with(hello_rtp()).await
}

impl Fixture {
    /// A new issue in `project`, digested as ingest would: its id.
    async fn issue(&self, project: i32, message: &str) -> String {
        self.issue_from(project, |e| e.with_exception("TypeError", message).build())
            .await
    }

    /// Digests the event `build` makes, and answers its issue's id.
    async fn issue_from(&self, project: i32, build: impl FnOnce(EventBuilder) -> Value) -> String {
        let event_id = uuid::Uuid::new_v4().simple().to_string();
        let event = build(EventBuilder::new().with_event_id(&event_id));
        common::store_event(
            self.ingest.path(),
            project,
            &event_id,
            event.to_string().as_bytes(),
        )
        .await
        .unwrap();
        let metadata = EventMetadata {
            event_id,
            project_id: project,
            ingested_at: Utc::now(),
            remote_addr: None,
            sent_at: None,
        };
        self.state
            .processors
            .errors
            .digest(&self.db.pool, &metadata)
            .await
            .unwrap();
        let id: (uuid::Uuid,) = sqlx::query_as(
            "SELECT id FROM issues WHERE project_id = $1 ORDER BY first_seen DESC LIMIT 1",
        )
        .bind(project)
        .fetch_one(&self.db.pool)
        .await
        .unwrap();
        id.0.to_string()
    }

    /// Asks hello's `/core` route, in `project`, to run `op` as `token`'s
    /// owner: its status and body.
    async fn core_as(&self, token: &str, project: i32, op: Value) -> (u16, Value) {
        let app = common::app_with(&self.state).await;
        let req = actix_web::test::TestRequest::post()
            .uri(&format!("/api/projects/{project}/plugins/hello/core"))
            .insert_header(("Authorization", format!("Bearer {token}")))
            .set_json(op)
            .to_request();
        let resp = actix_web::test::call_service(&app, req).await;
        let status = resp.status().as_u16();
        let body = actix_web::test::read_body(resp).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn core(&self, op: Value) -> (u16, Value) {
        self.core_as(&self.token, self.project, op).await
    }

    /// The issue as the API answers it.
    async fn api_issue(&self, project: i32, id: &str) -> Value {
        let app = common::app_with(&self.state).await;
        let req = actix_web::test::TestRequest::get()
            .uri(&format!("/api/projects/{project}/issues/{id}"))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .to_request();
        actix_web::test::call_and_read_body_json(&app, req).await
    }

    /// The issue's activity as the API answers it, newest first.
    async fn activity(&self, project: i32, id: &str) -> Vec<Value> {
        let app = common::app_with(&self.state).await;
        let req = actix_web::test::TestRequest::get()
            .uri(&format!("/api/projects/{project}/issues/{id}/activity"))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .to_request();
        let body: Value = actix_web::test::call_and_read_body_json(&app, req).await;
        body.as_array().unwrap().clone()
    }
}

#[actix_web::test]
async fn a_plugin_resolves_an_issue_as_the_api_does_and_signs_the_change() {
    let f = fixture().await;
    let issue = f.issue(f.project, "cannot read cart").await;

    let (status, body) = f.core(json!({ "op": "resolve", "issue": issue })).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(body["status"], "resolved");
    assert_eq!(f.api_issue(f.project, &issue).await["status"], "resolved");
    // Recorded like a person's change, by the person who asked, through
    // the plugin.
    let activity = f.activity(f.project, &issue).await;
    let change = activity
        .iter()
        .find(|a| a["type"] == "set_status")
        .expect("the status change in the activity");
    assert_eq!(change["user_id"], f.owner);
    assert_eq!(change["plugin_id"], "hello");
}

#[actix_web::test]
async fn acting_alone_the_change_is_the_plugins_with_nobody_behind_it() {
    let f = fixture().await;
    // hello resolves, from its `issue.created` handler, any new issue whose
    // message asks for it.
    let issue = f.issue(f.project, "please auto-resolve me").await;
    f.state
        .plugins
        .deliver_events(&f.db.pool, Utc::now())
        .await
        .unwrap();

    assert_eq!(f.api_issue(f.project, &issue).await["status"], "resolved");
    let activity = f.activity(f.project, &issue).await;
    let change = activity
        .iter()
        .find(|a| a["type"] == "set_status")
        .expect("the status change in the activity");
    assert_eq!(change["user_id"], Value::Null);
    assert_eq!(change["plugin_id"], "hello");
}

#[actix_web::test]
async fn a_project_the_plugin_is_not_active_in_is_not_found_and_stays_as_it_was() {
    let f = fixture().await;
    let (elsewhere, _) = common::create_ingest_project(&f.db.pool, "api").await;
    let issue = f.issue(elsewhere, "cannot read cart").await;

    let (status, _) = f.core(json!({ "op": "resolve", "issue": issue })).await;
    assert_eq!(status, 404);
    let (status, _) = f.core(json!({ "op": "get", "issue": issue })).await;
    assert_eq!(status, 404);
    let (status, _) = f.core(json!({ "op": "list", "project": elsewhere })).await;
    assert_eq!(status, 404);
    let (status, _) = f
        .core(json!({ "op": "project", "project": elsewhere }))
        .await;
    assert_eq!(status, 404);

    assert_eq!(f.api_issue(elsewhere, &issue).await["status"], "unresolved");
    assert!(f.activity(elsewhere, &issue).await.is_empty());
}

#[actix_web::test]
async fn a_plugin_does_only_what_its_manifest_declares() {
    let f = fixture_with(common::plugins::hello_rtp_with(|m| {
        m.replace(
            r#"core = ["issues:read", "issues:update"]"#,
            r#"core = ["issues:read"]"#,
        )
    }))
    .await;
    let issue = f.issue(f.project, "cannot read cart").await;

    // An owner asks, and the plugin still cannot.
    let (status, _) = f.core(json!({ "op": "resolve", "issue": issue })).await;
    assert_eq!(status, 403);
    let (status, _) = f
        .core(json!({ "op": "comment", "issue": issue, "text": "hi" }))
        .await;
    assert_eq!(status, 403);
    assert_eq!(f.api_issue(f.project, &issue).await["status"], "unresolved");
    assert!(f.activity(f.project, &issue).await.is_empty());

    // What it declares, it does.
    let (status, body) = f.core(json!({ "op": "get", "issue": issue })).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["id"], issue);
}

#[actix_web::test]
async fn on_its_route_the_plugin_does_only_what_the_person_calling_it_may() {
    let f = fixture().await;
    let viewer = common::seed_user(&f.db.pool, "viewer@example.com", UserRole::Member).await;
    common::grant_project_role(&f.db.pool, f.project, viewer.id, "Viewer")
        .await
        .unwrap();
    let token = common::token_for(&f.db.pool, viewer.id).await;
    let issue = f.issue(f.project, "cannot read cart").await;

    let (status, _) = f
        .core_as(
            &token,
            f.project,
            json!({ "op": "resolve", "issue": issue }),
        )
        .await;
    assert_eq!(status, 403);
    assert_eq!(f.api_issue(f.project, &issue).await["status"], "unresolved");

    // Reading, which a viewer may, goes through.
    let (status, body) = f
        .core_as(&token, f.project, json!({ "op": "get", "issue": issue }))
        .await;
    assert_eq!(status, 200, "{body}");
}

#[actix_web::test]
async fn a_plugin_reads_issues_their_latest_event_and_its_projects() {
    let f = fixture().await;
    // Not active there: not among its projects.
    common::create_ingest_project(&f.db.pool, "api").await;
    let open = f.issue(f.project, "cannot read cart").await;
    let fixed = f.issue(f.project, "cannot pay").await;
    f.core(json!({ "op": "resolve", "issue": fixed })).await;

    let (status, issue) = f.core(json!({ "op": "get", "issue": open })).await;
    assert_eq!(status, 200, "{issue}");
    let api = f.api_issue(f.project, &open).await;
    assert_eq!(issue["short_id"], api["short_id"]);
    assert_eq!(issue["status"], "unresolved");

    // The API's own query: its filter applies.
    let (status, page) = f.core(json!({ "op": "list", "filter": "resolved" })).await;
    assert_eq!(status, 200, "{page}");
    let ids: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [fixed.as_str()]);
    assert_eq!(page["total_count"], 1);
    let (status, page) = f
        .core(json!({ "op": "list", "filter": "all", "per_page": 1 }))
        .await;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["total_count"], 2);
    assert_eq!(page["total_pages"], 2);

    let (status, event) = f.core(json!({ "op": "latest-event", "issue": open })).await;
    assert_eq!(status, 200, "{event}");
    assert_eq!(event["exception"]["type"], "TypeError");
    assert_eq!(event["exception"]["value"], "cannot read cart");
    assert_eq!(event["id"].as_str().unwrap().len(), 32);

    let (_, projects) = f.core(json!({ "op": "projects" })).await;
    assert_eq!(
        projects,
        json!([{ "id": f.project, "slug": "web", "name": "web" }])
    );
    let (status, project) = f
        .core(json!({ "op": "project", "project": f.project }))
        .await;
    assert_eq!(status, 200);
    assert_eq!(project["slug"], "web");
}

#[actix_web::test]
async fn a_plugin_comments_assigns_and_prioritizes_as_the_api_does() {
    let f = fixture().await;
    let issue = f.issue(f.project, "cannot read cart").await;
    let member = common::seed_user(&f.db.pool, "oncall@example.com", UserRole::Member).await;
    common::grant_project_role(&f.db.pool, f.project, member.id, "Viewer")
        .await
        .unwrap();
    common::seed_user(&f.db.pool, "stranger@example.com", UserRole::Member).await;

    let (status, _) = f
        .core(json!({ "op": "comment", "issue": issue, "text": "Paged on-call" }))
        .await;
    assert_eq!(status, 200);
    let activity = f.activity(f.project, &issue).await;
    let note = activity.iter().find(|a| a["type"] == "note").unwrap();
    assert!(note["data"].as_str().unwrap().contains("Paged on-call"));
    assert_eq!(note["plugin_id"], "hello");

    let (status, body) = f
        .core(json!({ "op": "assign", "issue": issue, "text": "oncall@example.com" }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        f.api_issue(f.project, &issue).await["assigned_to"],
        member.id
    );
    // Someone who does not see the project cannot be given its issues.
    let (status, _) = f
        .core(json!({ "op": "assign", "issue": issue, "text": "stranger@example.com" }))
        .await;
    assert_eq!(status, 400);
    assert_eq!(
        f.api_issue(f.project, &issue).await["assigned_to"],
        member.id
    );
    let (status, _) = f.core(json!({ "op": "unassign", "issue": issue })).await;
    assert_eq!(status, 200);
    assert_eq!(
        f.api_issue(f.project, &issue).await["assigned_to"],
        Value::Null
    );

    let (status, body) = f
        .core(json!({ "op": "priority-high", "issue": issue }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(f.api_issue(f.project, &issue).await["priority"], "high");
    // As the API does: with no release yet, plainly resolved.
    let (status, body) = f
        .core(json!({ "op": "resolve-in-next-release", "issue": issue }))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(f.api_issue(f.project, &issue).await["status"], "resolved");

    let (_, ignored) = f.core(json!({ "op": "ignore", "issue": issue })).await;
    assert_eq!(ignored["status"], "ignored");
    assert_eq!(ignored["substatus"], "archived_forever");
    let (_, reopened) = f.core(json!({ "op": "reopen", "issue": issue })).await;
    assert_eq!(reopened["status"], "unresolved");
}

#[actix_web::test]
async fn a_package_that_calls_issues_without_declaring_it_is_refused() {
    let db = TestDb::new().await;
    let ingest = TempDir::new().unwrap();
    let state = common::state(&db.pool, common::config_with_ingest_dir(ingest.path())).await;
    let undeclared = common::plugins::hello_rtp_with(|m| {
        m.replace(r#"core = ["issues:read", "issues:update"]"#, "")
    });

    let refused = state
        .plugins
        .install(&db.pool, undeclared, Source::Upload)
        .await
        .err()
        .expect("refused");
    assert!(
        refused.to_string().contains("capabilities.core"),
        "{refused}"
    );
    assert!(state.plugins.get("hello").is_none());
}

/// Uploads `rtp` as an owner, approving what it asks for or not.
async fn upload(f: &Fixture, rtp: Vec<u8>, approve: bool) -> (u16, Value) {
    let app = common::app_with(&f.state).await;
    let uri = if approve {
        "/api/settings/plugins?approve=true"
    } else {
        "/api/settings/plugins"
    };
    let req = actix_web::test::TestRequest::post()
        .uri(uri)
        .insert_header(("Authorization", format!("Bearer {}", f.token)))
        .insert_header(("Content-Type", "application/octet-stream"))
        .set_payload(rtp)
        .to_request();
    let resp = actix_web::test::call_service(&app, req).await;
    let status = resp.status().as_u16();
    let body = actix_web::test::read_body(resp).await;
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

#[actix_web::test]
async fn an_update_that_asks_for_more_waits_for_the_admins_approval() {
    // Installed reading issues, calling no host.
    let f = fixture_with(common::plugins::hello_rtp_with(|m| {
        m.replace(
            r#"core = ["issues:read", "issues:update"]"#,
            r#"core = ["issues:read"]"#,
        )
        .replace(r#"allowed_hosts = ["127.0.0.1"]"#, "")
    }))
    .await;
    let issue = f.issue(f.project, "cannot read cart").await;

    // The same plugin, now changing issues and calling a host.
    let (status, body) = upload(&f, hello_rtp(), false).await;
    assert_eq!(status, 409, "{body}");
    // What it asks for, as data the dashboard words in each language.
    let mut asked: Vec<(String, String)> = body["error"]["fields"]
        .as_array()
        .expect("the asks as fields")
        .iter()
        .filter(|f| f["field"] != "plugin.version")
        .map(|f| {
            assert_eq!(f["code"], "custom");
            (
                f["field"].as_str().unwrap().to_string(),
                f["message"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    asked.sort();
    assert_eq!(
        asked,
        [
            ("capabilities.allowed_hosts".into(), "127.0.0.1".into()),
            ("capabilities.core".into(), "issues:update".into()),
        ]
    );
    // Still the version approved: it cannot change the issue.
    let (status, _) = f.core(json!({ "op": "resolve", "issue": issue })).await;
    assert_eq!(status, 403);

    let (status, body) = upload(&f, hello_rtp(), true).await;
    assert_eq!(status, 201, "{body}");
    let (status, _) = f.core(json!({ "op": "resolve", "issue": issue })).await;
    assert_eq!(status, 200);

    // Asking for nothing new needs nothing.
    let (status, body) = upload(&f, hello_rtp(), false).await;
    assert_eq!(status, 201, "{body}");
}

#[actix_web::test]
async fn the_plugins_page_shows_what_it_may_do_on_rustraks_data() {
    let f = fixture().await;
    let summary = f.state.plugins.summary(&f.db.pool, "hello").await.unwrap();
    assert_eq!(summary.core, ["issues:read", "issues:update"]);
}

#[actix_web::test]
async fn an_events_tags_reach_the_plugin_as_text_whatever_the_sdk_sent() {
    let f = fixture().await;
    let issue = f
        .issue_from(f.project, |e| {
            let mut event = e.with_exception("TypeError", "cannot read cart").build();
            event["tags"] = json!([["build", 42], ["region", "eu"], ["canary", true]]);
            event
        })
        .await;

    let (status, event) = f
        .core(json!({ "op": "latest-event", "issue": issue }))
        .await;
    assert_eq!(status, 200, "{event}");
    assert_eq!(
        event["tags"],
        json!({ "build": "42", "region": "eu", "canary": "true" })
    );

    // Or as an object.
    let issue = f
        .issue_from(f.project, |e| {
            let mut event = e.with_exception("RangeError", "out of range").build();
            event["tags"] = json!({ "build": 7, "region": "us" });
            event
        })
        .await;
    let (_, event) = f
        .core(json!({ "op": "latest-event", "issue": issue }))
        .await;
    assert_eq!(event["tags"], json!({ "build": "7", "region": "us" }));
}

#[actix_web::test]
async fn on_its_route_the_plugin_lists_only_the_projects_the_person_sees() {
    let f = fixture().await;
    let (hidden, _) = common::create_ingest_project(&f.db.pool, "api").await;
    f.state
        .plugins
        .set_projects(&f.db.pool, "hello", false, Some(&[f.project, hidden]))
        .await
        .unwrap();
    let viewer = common::seed_user(&f.db.pool, "viewer@example.com", UserRole::Member).await;
    common::grant_project_role(&f.db.pool, f.project, viewer.id, "Viewer")
        .await
        .unwrap();
    let token = common::token_for(&f.db.pool, viewer.id).await;

    let (_, projects) = f
        .core_as(&token, f.project, json!({ "op": "projects" }))
        .await;
    assert_eq!(
        projects,
        json!([{ "id": f.project, "slug": "web", "name": "web" }])
    );
    let (status, _) = f
        .core_as(
            &token,
            f.project,
            json!({ "op": "project", "project": hidden }),
        )
        .await;
    assert_eq!(status, 404);

    // The owner sees both.
    let (_, projects) = f.core(json!({ "op": "projects" })).await;
    assert_eq!(projects.as_array().unwrap().len(), 2, "{projects}");
}

#[actix_web::test]
async fn a_list_without_a_sort_is_the_last_seen_first() {
    let f = fixture().await;
    let older = f.issue(f.project, "cannot read cart").await;
    let newer = f.issue(f.project, "cannot pay").await;
    // The older issue happens again.
    f.issue(f.project, "cannot read cart").await;

    let (status, page) = f.core(json!({ "op": "list", "filter": "all" })).await;
    assert_eq!(status, 200, "{page}");
    let ids: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [older.as_str(), newer.as_str()]);
}

#[actix_web::test]
async fn an_events_message_reaches_the_plugin_whichever_shape_the_sdk_sent() {
    let f = fixture().await;
    for (event, message) in [
        (
            json!({ "logentry": { "message": "cart is empty" } }),
            "cart is empty",
        ),
        (json!({ "logentry": "cart is late" }), "cart is late"),
        (
            json!({ "message": { "message": "cart is full" } }),
            "cart is full",
        ),
        (
            json!({ "message": { "formatted": "cart is gone" } }),
            "cart is gone",
        ),
    ] {
        let issue = f
            .issue_from(f.project, |e| {
                let mut built = e.build();
                built.as_object_mut().unwrap().remove("exception");
                for (k, v) in event.as_object().unwrap() {
                    built[k] = v.clone();
                }
                built
            })
            .await;
        let (status, got) = f
            .core(json!({ "op": "latest-event", "issue": issue }))
            .await;
        assert_eq!(status, 200, "{got}");
        assert_eq!(got["message"], message, "{event}");
    }
}

#[actix_web::test]
async fn an_update_of_a_plugin_that_did_not_start_still_waits_for_approval() {
    let f = fixture_with(common::plugins::hello_rtp_with(|m| {
        m.replace(
            r#"core = ["issues:read", "issues:update"]"#,
            r#"core = ["issues:read"]"#,
        )
    }))
    .await;
    // After a restart it does not start: its package is gone.
    let dir = f.state.config.plugins_dir.join("hello");
    for entry in std::fs::read_dir(dir.join("0.1.0")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rtp") {
            std::fs::remove_file(path).unwrap();
        }
    }
    let restarted = rustrak::plugins::host::PluginHost::new(
        f.state.config.plugins_dir.clone(),
        f.state.config.base_url(),
    );
    restarted.boot(&f.db.pool).await.unwrap();
    assert!(restarted.get("hello").is_none());

    let Err(err) = restarted
        .install_approving(&f.db.pool, hello_rtp(), Source::Upload, false)
        .await
    else {
        panic!("should wait for approval");
    };
    assert!(err.to_string().contains("issues:update"), "{err}");
}

#[actix_web::test]
async fn an_update_whose_host_setting_now_defaults_to_more_hosts_waits_for_approval() {
    let f = fixture().await;
    let (status, body) = upload(
        &f,
        common::plugins::hello_rtp_with(|m| {
            m.replace(
                "key = \"apiHosts\"\ntype = \"text\"\nscope = \"instance\"\nrequired = false",
                "key = \"apiHosts\"\ntype = \"text\"\nscope = \"instance\"\nrequired = false\ndefault = \"api.example.com\"",
            )
        }),
        false,
    )
    .await;
    assert_eq!(status, 409, "{body}");
    assert!(
        body["error"]["fields"]
            .as_array()
            .unwrap()
            .contains(&json!({ "field": "capabilities.allowed_hosts", "code": "custom", "message": "api.example.com" })),
        "{body}"
    );
}
