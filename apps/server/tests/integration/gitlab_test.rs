//! End-to-end requests against a local, isolated GitLab v4 API.
use crate::common::TestDb;
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, test, web};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use rustrak::config::Config;
use rustrak::models::CreateProject;
use sha2::Sha256;

use rustrak::services::grouping::DenormalizedFields;
use rustrak::services::{AuthTokenService, IssueService, ProjectService};
use serde_json::{Value, json};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug)]
struct Call {
    method: String,
    path: String,
    body: Value,
}

struct FakeGitLab {
    url: String,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl FakeGitLab {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let data = web::Data::from(calls.clone());
        let server = HttpServer::new(move || {
            App::new()
                .app_data(data.clone())
                .default_service(web::to(answer))
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run();
        actix_web::rt::spawn(server);
        FakeGitLab { url, calls }
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// Waits for a call Rustrak makes in the background.
    async fn wait_for(&self, method: &str, path: &str) -> Call {
        crate::common::eventually(|| async {
            self.calls()
                .into_iter()
                .find(|c| c.method == method && c.path == path)
        })
        .await
    }
}

async fn answer(
    req: HttpRequest,
    body: web::Bytes,
    calls: web::Data<Mutex<Vec<Call>>>,
) -> HttpResponse {
    let method = req.method().to_string();
    let path = req.path().to_string();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    calls.lock().unwrap().push(Call {
        method: method.clone(),
        path: path.clone(),
        body: body.clone(),
    });

    assert_eq!(req.headers().get("private-token").unwrap(), "fixture");
    let repo = json!({"id":42,"path_with_namespace":"group/sub/web","default_branch":"trunk","visibility":"private"});
    let remote = json!({"id":9001,"iid":7,"project_id":42,"title":"Bug","state":"opened","confidential":false});
    let member = |id, username| {
        json!({
            "id": id, "username": username, "access_level": 30, "state": "active"
        })
    };
    let ok = |value: Value| HttpResponse::Ok().json(value);
    match (method.as_str(), path.as_str()) {
        ("GET", "/api/v4/user") => ok(json!({"id":10,"username":"bot","state":"active"})),
        ("GET", "/api/v4/projects/42") => ok(repo),
        ("GET", "/api/v4/projects/42/members/all/10") => ok(member(10, "bot")),
        ("GET", "/api/v4/projects/42/members/all/20") => ok(member(20, "dev")),
        ("GET", "/api/v4/projects/42/members/all") => ok(json!([member(20, "dev")])),
        ("GET", "/api/v4/projects/42/repository/files/docs%2FCODEOWNERS/raw") => {
            HttpResponse::Ok().body("*.rs @dev")
        }
        ("GET", "/api/v4/projects/42/issues/9") => {
            ok(json!({"iid":9,"project_id":42,"confidential":true}))
        }
        ("GET", "/api/v4/projects/42/issues/10") => HttpResponse::Found()
            .insert_header(("Location", "/api/v4/projects/42/issues/7"))
            .finish(),
        ("POST", "/api/v4/projects/42/issues")
            if body["title"]
                .as_str()
                .is_some_and(|s| s.starts_with("[lost]")) =>
        {
            HttpResponse::BadGateway().body("private server diagnostics")
        }
        ("GET", "/api/v4/projects/42/repository/compare") => ok(
            json!({"commits":[{"id":"a".repeat(40),"message":"Fixes WEB-1","committed_date":(Utc::now()-chrono::Duration::hours(1)).to_rfc3339()}]}),
        ),
        ("GET", path) if path.ends_with("/diff") => ok(json!([{"new_path":"src/main.rs"}])),
        ("GET", "/api/v4/projects/42/issues/7") | ("POST", "/api/v4/projects/42/issues") => {
            ok(remote)
        }
        ("GET", "/api/v4/projects/42/issues/8") => ok(
            json!({"id":9002,"iid":8,"project_id":42,"title":"Second","state":"opened","confidential":false}),
        ),
        ("GET", "/api/v4/projects/42/issues") => {
            let calls = calls.lock().unwrap();
            let created = calls.iter().find(|c| c.method == "POST" && c.path == path);
            let mut items = vec![];
            if let Some(call) = created {
                let mut item = remote;
                item["description"] = call.body["description"].clone();
                item["author"] = json!({"id":10});
                items.push(item);
            }
            ok(Value::Array(items))
        }
        ("POST" | "PUT", _) => ok(json!({})),
        _ => HttpResponse::NotFound().finish(),
    }
}
fn test_config() -> Config {
    Config {
        public_url: Some("https://rustrak.example.com".to_string()),
        ..crate::common::config()
    }
}

async fn token(db: &TestDb) -> String {
    AuthTokenService::create(&db.pool, rustrak::models::CreateAuthToken::default())
        .await
        .unwrap()
        .token
}

async fn project(db: &TestDb) -> rustrak::models::Project {
    ProjectService::create(
        &db.pool,
        CreateProject {
            name: "Web".to_string(),
            slug: Some("web".to_string()),
            platform: None,
        },
    )
    .await
    .unwrap()
}

async fn issue(db: &TestDb, project_id: i32, culprit_file: &str) -> rustrak::models::Issue {
    IssueService::create(
        &db.pool,
        project_id,
        Utc::now(),
        &DenormalizedFields {
            calculated_type: "TypeError".into(),
            calculated_value: "x is undefined".into(),
            transaction: "/login".into(),
            last_frame_filename: culprit_file.into(),
            last_frame_module: String::new(),
            last_frame_function: "query".into(),
            culprit: "query".into(),
            logger: String::new(),
            release: String::new(),
        },
        Some("error"),
        Some("javascript"),
    )
    .await
    .unwrap()
}

fn hook(event: &str, data: Value, id: &str) -> test::TestRequest {
    hook_at(event, data, id, Utc::now().timestamp())
}

fn hook_at(event: &str, data: Value, id: &str, now: i64) -> test::TestRequest {
    let body = data.to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(&[1; 32]).unwrap();
    mac.update(format!("{id}.{now}.{body}").as_bytes());
    test::TestRequest::post()
        .uri("/api/gitlab/webhook")
        .insert_header(("webhook-id", id.to_owned()))
        .insert_header(("webhook-timestamp", now.to_string()))
        .insert_header((
            "webhook-signature",
            format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes())),
        ))
        .insert_header(("X-Gitlab-Event", event.to_owned()))
        .set_payload(body)
}

fn setup(fake: &FakeGitLab) -> Value {
    json!({"web_url":fake.url,"access_token":"fixture","projects":[{"project_id":42,"signing_token":format!("whsec_{}",STANDARD.encode([1;32]))}]})
}

macro_rules! request {
    ($app:expr,$token:expr,$method:ident,$path:expr,$body:expr,$status:expr) => {{
        let req = test::TestRequest::$method()
            .uri($path)
            .insert_header(crate::common::bearer(&$token))
            .set_json($body)
            .to_request();
        let res = test::call_service(&$app, req).await;
        let status = res.status().as_u16();
        let body = test::read_body(res).await;
        assert_eq!(status, $status, "{body:?}");
        serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null)
    }};
}

#[actix_web::test]
async fn signed_project_events_and_history() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let token = token(&db).await;
    let project = project(&db).await;
    let issue = issue(&db, project.id, "/app/main.rs").await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let path = format!("/api/projects/{}/gitlab", project.id);
    let code = format!("/api/projects/{}/issues/{}/gitlab", project.id, issue.id);
    let status = request!(app, token, put, "/api/gitlab", setup(&fake), 200);
    assert!(!status.to_string().contains("fixture"));
    assert!(!status.to_string().contains("whsec_"));
    request!(app, token, put, &path, json!({"gitlab_project_id":99}), 400);
    let repo = request!(
        app,
        token,
        put,
        &path,
        json!({"gitlab_project_id":42,"code_mappings":[{"stack_root":"/app/","source_root":"src/"}]}),
        200
    );
    assert_eq!(repo["repo_full_name"], "group/sub/web");
    request!(
        app,
        token,
        post,
        &format!("{path}/codeowners"),
        json!({}),
        200
    );
    assert_eq!(
        request!(app, token, get, &code, json!({}), 200)["owners"],
        json!(["@dev"])
    );
    for invalid in [
        "group/other#7",
        "9",
        &format!("{}/group/sub/web/-/merge_requests/7", fake.url),
    ] {
        request!(
            app,
            token,
            post,
            &format!("{code}/links"),
            json!({"reference":invalid}),
            400
        );
    }
    request!(
        app,
        token,
        post,
        &format!("{code}/links"),
        json!({"reference":"10"}),
        500
    );
    assert!(!fake.calls().iter().any(|c| c.path.ends_with("/issues/7")));
    let link = request!(
        app,
        token,
        post,
        &format!("{code}/links"),
        json!({"reference":"group/sub/web#7"}),
        201
    );
    assert_eq!(link["number"], 7);
    request!(
        app,
        token,
        post,
        &format!("{code}/links"),
        json!({"reference":"#7"}),
        409
    );
    request!(
        app,
        token,
        post,
        &format!("{code}/links"),
        json!({"reference":format!("{}/group/sub/web/-/issues/8",fake.url)}),
        201
    );
    let close = json!({"object_kind":"issue","project":{"id":42},"user":{"id":20},"object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"close","state":"closed","title":"Bug","confidential":false}});
    let bad = test::TestRequest::post()
        .uri("/api/gitlab/webhook")
        .set_json(&close)
        .to_request();
    assert_eq!(test::call_service(&app, bad).await.status(), 401);
    let res = test::call_service(
        &app,
        hook("Issue Hook", close.clone(), "delivery").to_request(),
    )
    .await;
    assert_eq!(res.status(), 204);
    assert!(
        IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .is_resolved()
    );
    assert_eq!(
        fake.wait_for("PUT", "/api/v4/projects/42/issues/8")
            .await
            .body["state_event"],
        "close"
    );
    let mut reopen = close.clone();
    reopen["object_attributes"]["state"] = json!("opened");
    reopen["object_attributes"]["action"] = json!("reopen");
    let res = test::call_service(&app, hook("Issue Hook", reopen, "reopen").to_request()).await;
    assert_eq!(res.status(), 204);
    test::call_service(
        &app,
        hook("Issue Hook", close.clone(), "delivery").to_request(),
    )
    .await;
    assert!(
        !IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .is_resolved()
    );
    request!(app, token, delete, "/api/gitlab", json!({}), 204);
    assert_eq!(
        request!(app, token, get, &code, json!({}), 200)["links"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        !test::call_service(&app, hook("Issue Hook", close, "new").to_request())
            .await
            .status()
            .is_success()
    );
}

async fn configure(db: &TestDb, fake: &FakeGitLab, id: i32, settings: Value) {
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let token = token(db).await;
    request!(app, token, put, "/api/gitlab", setup(fake), 200);
    request!(app, token, post, "/api/gitlab/test", json!({}), 204);
    request!(
        app,
        token,
        put,
        &format!("/api/projects/{id}/gitlab"),
        settings,
        200
    );
}

#[actix_web::test]
async fn drafts_and_mirrors_use_iids_and_never_execute_commands() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(
        &db,
        &fake,
        project.id,
        json!({
            "gitlab_project_id": 42,
            "issue_template": {"title_prefix":"[app] ", "labels":["app","bug"]}
        }),
    )
    .await;
    let user = crate::common::seed_user(
        &db.pool,
        "owner@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    let token = crate::common::token_for(&db.pool, user.id).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    request!(
        app,
        token,
        put,
        "/api/gitlab/me",
        json!({"login":"@dev"}),
        200
    );
    request!(
        app,
        token,
        put,
        "/api/gitlab/issue-template",
        json!({"title_prefix":"[base] ","labels":["bug"],"body_footer":"Footer"}),
        200
    );
    let issue = issue(&db, project.id, "file.rs").await;
    let url = format!("/api/projects/{}/issues/{}", project.id, issue.id);
    let draft = request!(
        app,
        token,
        get,
        &format!("{url}/gitlab/draft"),
        json!({}),
        200
    );
    assert!(draft["title"].as_str().unwrap().starts_with("[app] "));
    assert_eq!(draft["labels"], json!(["bug", "app"]));
    assert!(draft["body"].as_str().unwrap().ends_with("Footer"));
    assert_eq!(draft["assignees"], json!(["dev"]));
    let link = request!(
        app,
        token,
        post,
        &format!("{url}/gitlab/issues"),
        json!({"body":"Text\r\n /close","assignee":"dev","labels":[]}),
        201
    );
    assert_eq!(link["number"], 7);
    let created = fake.wait_for("POST", "/api/v4/projects/42/issues").await;
    assert_eq!(created.body["assignee_ids"], json!([20]));
    assert_eq!(created.body["labels"], "");
    assert_eq!(created.body["description"], "Text\n &#47;close");
    request!(
        app,
        token,
        post,
        &format!("{url}/comments"),
        json!({"text":"Checked\n/assign @dev"}),
        201
    );
    let note = fake
        .wait_for("POST", "/api/v4/projects/42/issues/7/notes")
        .await
        .body;
    let note = note["body"].as_str().unwrap();
    assert!(
        note.contains("@dev") && note.contains("&#47;assign") && !note.contains("example.test")
    );
    request!(app, token, patch, &url, json!({"assigned_to":user.id}), 200);
    let assignment = fake.wait_for("PUT", "/api/v4/projects/42/issues/7").await;
    assert_eq!(assignment.body["assignee_ids"], json!([20]));
    let event = json!({"object_kind":"issue","project":{"id":42},"user":{"id":20},"changes":{"assignees":{"current":[]}},"object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"update","state":"opened","title":"Updated","confidential":false}});
    assert_eq!(
        test::call_service(
            &app,
            hook("Issue Hook", event.clone(), "clear").to_request()
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .assigned_to,
        None
    );
    let mut assign = event;
    assign["changes"] = json!({"assignee_ids":{"current":[20]}});
    assign["assignees"] = json!([{"id":20, "username":"Dev"}]);
    let res = test::call_service(&app, hook("Issue Hook", assign, "assign").to_request()).await;
    assert_eq!(res.status(), 204);
    assert_eq!(
        IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .assigned_to,
        Some(user.id)
    );
    request!(app, token, patch, &url, json!({"status":"ignored"}), 200);
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| c.body["state_event"] == "close")
    );
    request!(
        app,
        token,
        put,
        &format!("/api/projects/{}/issues", project.id),
        json!({"ids":[issue.id],"status":"resolved"}),
        200
    );
    crate::common::eventually(|| async {
        fake.calls()
            .into_iter()
            .find(|c| c.body["state_event"] == "close")
    })
    .await;
    request!(app, token, patch, &url, json!({"status":"unresolved"}), 200);
    crate::common::eventually(|| async {
        fake.calls()
            .into_iter()
            .find(|c| c.body["state_event"] == "reopen")
    })
    .await;
    request!(
        app,
        token,
        delete,
        &format!("{url}/gitlab/links/{}", link["id"]),
        json!({}),
        204
    );
    assert!(!fake.calls().iter().any(|c| c.method == "DELETE"));
}

#[actix_web::test]
async fn notes_are_authenticated_public_new_and_once_only() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let token = token(&db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let issue = issue(&db, project.id, "file.rs").await;
    request!(
        app,
        token,
        post,
        &format!(
            "/api/projects/{}/issues/{}/gitlab/links",
            project.id, issue.id
        ),
        json!({"reference":"#7"}),
        201
    );
    let payload = json!({"object_kind":"note","project":{"id":42},"user":{"id":20},"issue":{"id":9001,"iid":7,"project_id":42,"confidential":false},"object_attributes":{"id":5,"noteable_type":"Issue","noteable_id":9001,"author_id":20,"project_id":42,"action":"create","note":"visible","system":false,"internal":false}});
    let stale = hook_at(
        "Note Hook",
        payload.clone(),
        "stale",
        Utc::now().timestamp() - 360,
    );
    assert_eq!(
        test::call_service(&app, stale.to_request()).await.status(),
        401
    );
    let bad = hook("Note Hook", payload.clone(), "tampered")
        .set_payload(payload.to_string().replace("visible", "tampered"))
        .to_request();
    assert_eq!(test::call_service(&app, bad).await.status(), 401);
    for (i, (path, value, expected)) in [
        ("/project/id", json!(99), 401),
        ("/issue/project_id", json!(99), 204),
        ("/user/id", json!(10), 204),
        ("/user/id", json!(30), 403),
        (
            "/object_attributes/noteable_type",
            json!("MergeRequest"),
            204,
        ),
        ("/object_attributes/internal", json!(true), 204),
        ("/object_attributes/system", json!(true), 204),
        ("/issue/confidential", json!(true), 204),
        ("/object_attributes/action", json!("update"), 204),
    ]
    .into_iter()
    .enumerate()
    {
        let mut event = payload.clone();
        *event.pointer_mut(path).unwrap() = value;
        event["object_attributes"]["note"] = json!("hidden");
        let response =
            test::call_service(&app, hook("Note Hook", event, &i.to_string()).to_request()).await;
        assert_eq!(response.status().as_u16(), expected);
    }
    // The issue embedded in a Note Hook can omit the visibility flag.
    let mut payload = payload;
    payload["issue"]
        .as_object_mut()
        .unwrap()
        .remove("confidential");
    for key in ["first", "first", "second"] {
        assert_eq!(
            test::call_service(&app, hook("Note Hook", payload.clone(), key).to_request())
                .await
                .status(),
            204
        );
    }
    let notes: Vec<String> =
        sqlx::query_scalar("SELECT data FROM issue_activity WHERE issue_id=$1 AND type='note'")
            .bind(issue.id)
            .fetch_all(&db.pool)
            .await
            .unwrap();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("visible"));
    assert!(
        request!(app, token, get, "/api/gitlab", json!({}), 200)["last_webhook_at"].is_string()
    );
}

#[actix_web::test]
async fn a_truncated_push_resolves_from_the_missing_commit_and_records_its_diff() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let token = token(&db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let issue = issue(&db, project.id, "src/main.rs").await;
    let commits:Vec<_>=(1..=20).map(|i|json!({"id":format!("{i:040x}"),"timestamp":(Utc::now()-chrono::Duration::days(i)).to_rfc3339(),"modified":["src/main.rs"]})).collect();
    let mut push = json!({"object_kind":"push","project":{"id":42},"project_id":42,"user_id":20,"before":"b".repeat(40),"after":"c".repeat(40),"ref":"refs/heads/dev","commits":commits,"total_commits_count":21});
    assert_eq!(
        test::call_service(&app, hook("Push Hook", push.clone(), "dev").to_request())
            .await
            .status(),
        204
    );
    assert!(
        !IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .is_resolved()
    );
    push["ref"] = json!("refs/heads/trunk");
    assert_eq!(
        test::call_service(
            &app,
            hook("Push Hook", push.clone(), "default").to_request()
        )
        .await
        .status(),
        204
    );
    assert!(
        IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .is_resolved()
    );
    let details = request!(
        app,
        token,
        get,
        &format!("/api/projects/{}/issues/{}/gitlab", project.id, issue.id),
        json!({}),
        200
    );
    assert_eq!(details["suspect_commits"].as_array().unwrap().len(), 3);
    assert_eq!(details["suspect_commits"][0]["sha"], "a".repeat(40));
    IssueService::set_status(&db.pool, issue.id, "unresolved", None)
        .await
        .unwrap();
    test::call_service(&app, hook("Push Hook", push, "redelivery").to_request()).await;
    assert!(
        !IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .is_resolved()
    );
}

#[actix_web::test]
async fn digest_replay_recovers_a_lost_response_without_another_post() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(
        &db,
        &fake,
        project.id,
        json!({
            "gitlab_project_id":42,
            "auto_create_issues":true,
            "auto_create_conditions":{"min_events":2, "environments":["test"], "min_level":"error"},
            "issue_template":{"title_prefix":"[lost] "}
        }),
    )
    .await;
    super::github_test::digest_id(
        &db,
        project.id,
        "test",
        &uuid::Uuid::new_v4().simple().to_string(),
    )
    .await;
    let event = uuid::Uuid::new_v4().simple().to_string();
    super::github_test::digest_id(&db, project.id, "test", &event).await;
    let sent = fake.wait_for("POST", "/api/v4/projects/42/issues").await;
    assert!(
        sent.body["description"]
            .as_str()
            .unwrap()
            .contains("TypeError")
    );
    super::github_test::digest_id(&db, project.id, "test", &event).await;
    crate::common::eventually(|| async {
        sqlx::query_scalar::<_, i64>("SELECT number FROM gitlab_links")
            .fetch_optional(&db.pool)
            .await
            .unwrap()
    })
    .await;
    assert_eq!(
        fake.calls()
            .iter()
            .filter(|c| c.method == "POST" && c.path.ends_with("/issues"))
            .count(),
        1
    );
}

#[actix_web::test]
async fn plugin_uses_only_the_bound_repository() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "file.rs").await;
    let hello = super::github_test::HelloPlugin::install(&db, project.id).await;
    let repos = hello
        .call(project.id, json!({"op":"gitlab-repositories"}))
        .await;
    assert_eq!(repos, json!(["group/sub/web"]));
    let link = hello
        .call(project.id, json!({"op":"gitlab-issue","issue":issue.id}))
        .await;
    assert_eq!(link["number"], 7, "{link}");
    let note = hello
        .call(
            project.id,
            json!({"op":"gitlab-comment","issue":issue.id,"text":"Follow up"}),
        )
        .await;
    assert_eq!(note[0]["number"], 7);
    assert!(
        fake.wait_for("POST", "/api/v4/projects/42/issues/7/notes")
            .await
            .body["body"]
            .as_str()
            .unwrap()
            .contains("hello plugin")
    );
}

#[actix_web::test]
async fn gitlab_migration_round_trip() {
    let db = TestDb::new().await;
    #[cfg(feature = "sqlite")]
    let scripts = [
        include_str!("../../migrations/sqlite/20270101000000_gitlab.down.sql"),
        include_str!("../../migrations/sqlite/20270101000000_gitlab.up.sql"),
    ];
    #[cfg(feature = "postgres")]
    let scripts = [
        include_str!("../../migrations/postgres/20270101000000_gitlab.down.sql"),
        include_str!("../../migrations/postgres/20270101000000_gitlab.up.sql"),
    ];
    for script in scripts {
        sqlx::raw_sql(script).execute(&db.pool).await.unwrap();
    }
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM gitlab_repositories")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[actix_web::test]
async fn regression_reopens_the_existing_link_instead_of_opening_another() {
    use super::github_test::digest_id;
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(
        &db,
        &fake,
        project.id,
        json!({
            "gitlab_project_id":42,
            "auto_create_issues":true,
            "auto_create_conditions":{"min_events":2, "environments":["test"]}
        }),
    )
    .await;
    let event = || uuid::Uuid::new_v4().simple().to_string();
    digest_id(&db, project.id, "test", &event()).await;
    let id: uuid::Uuid = sqlx::query_scalar("SELECT id FROM issues")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let token = token(&db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    request!(
        app,
        token,
        post,
        &format!("/api/projects/{}/issues/{id}/gitlab/links", project.id),
        json!({"reference":"7"}),
        201
    );
    request!(
        app,
        token,
        patch,
        &format!("/api/projects/{}/issues/{id}", project.id),
        json!({"status":"resolved"}),
        200
    );
    crate::common::eventually(|| async {
        sqlx::query_scalar::<_, i64>("SELECT number FROM gitlab_links WHERE state='closed'")
            .fetch_optional(&db.pool)
            .await
            .unwrap()
    })
    .await;
    digest_id(&db, project.id, "test", &event()).await;
    crate::common::eventually(|| async {
        fake.calls()
            .into_iter()
            .find(|c| c.body["state_event"] == "reopen")
    })
    .await;
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| c.method == "POST" && c.path.ends_with("/issues"))
    );
}
