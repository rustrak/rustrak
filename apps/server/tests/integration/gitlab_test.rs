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

use tokio::sync::oneshot;

struct Pause {
    method: &'static str,
    path: &'static str,
    reached: oneshot::Sender<()>,
    resume: oneshot::Receiver<()>,
}

struct Reply {
    method: &'static str,
    path: &'static str,
    status: u16,
    body: Value,
}

struct FakeGitLab {
    replies: web::Data<Mutex<Vec<Reply>>>,
    pause: web::Data<Mutex<Option<Pause>>>,
    url: String,
    calls: Arc<Mutex<Vec<Call>>>,
}

impl FakeGitLab {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let calls = Arc::new(Mutex::new(Vec::new()));
        let pause = web::Data::new(Mutex::new(None));
        let replies = web::Data::new(Mutex::new(Vec::new()));
        let responses = replies.clone();
        let gate = pause.clone();
        let data = web::Data::from(calls.clone());
        let server = HttpServer::new(move || {
            App::new()
                .app_data(data.clone())
                .app_data(gate.clone())
                .app_data(responses.clone())
                .default_service(web::to(answer))
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run();
        actix_web::rt::spawn(server);
        FakeGitLab {
            url,
            calls,
            pause,
            replies,
        }
    }

    fn reply(&self, method: &'static str, path: &'static str, status: u16, body: Value) {
        self.replies.lock().unwrap().push(Reply {
            method,
            path,
            status,
            body,
        });
    }

    /// Hold exactly one response while a newer edit finishes.
    fn pause(
        &self,
        method: &'static str,
        path: &'static str,
    ) -> (oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (reached, wait) = oneshot::channel();
        let (release, resume) = oneshot::channel();
        *self.pause.lock().unwrap() = Some(Pause {
            method,
            path,
            reached,
            resume,
        });
        (wait, release)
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
    pause: web::Data<Mutex<Option<Pause>>>,
    replies: web::Data<Mutex<Vec<Reply>>>,
) -> HttpResponse {
    let method = req.method().to_string();
    let path = req.path().to_string();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    calls.lock().unwrap().push(Call {
        method: method.clone(),
        path: path.clone(),
        body: body.clone(),
    });

    let reply = {
        let mut replies = replies.lock().unwrap();
        replies
            .iter()
            .position(|r| r.method == method && r.path == path)
            .map(|i| replies.remove(i))
    };
    let gate = pause
        .lock()
        .unwrap()
        .take_if(|p| p.method == method && p.path == path);
    if let Some(gate) = gate {
        gate.reached.send(()).unwrap();
        gate.resume.await.unwrap();
    }
    assert_eq!(req.headers().get("private-token").unwrap(), "fixture");
    if let Some(reply) = reply {
        return HttpResponse::build(actix_web::http::StatusCode::from_u16(reply.status).unwrap())
            .json(reply.body);
    }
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
        ("GET", "/api/v4/projects/42/issues/11" | "/api/v4/projects/42/issues/12") => {
            let iid = if path.ends_with("/11") { 11 } else { 12 };
            ok(
                json!({"id":9000 + iid,"iid":iid,"project_id":42,"title":"Linked","state":"opened","updated_at":"2026-04-02T11:00:00Z","confidential":false}),
            )
        }
        ("PUT", "/api/v4/projects/42/issues/11")
        | ("POST", "/api/v4/projects/42/issues/11/notes") => {
            HttpResponse::Forbidden().body("private rejection details")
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

fn hook(event: &str, mut data: Value, id: &str) -> test::TestRequest {
    if event == "Issue Hook" && data["object_attributes"].get("updated_at").is_none() {
        data["object_attributes"]["updated_at"] = json!(Utc::now().to_rfc3339());
    }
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
        include_str!("../../migrations/sqlite/20270101000002_gitlab_opening_attempts.down.sql"),
        include_str!("../../migrations/sqlite/20270101000001_gitlab_field_revisions.down.sql"),
        include_str!("../../migrations/sqlite/20270101000000_gitlab.down.sql"),
        include_str!("../../migrations/sqlite/20270101000000_gitlab.up.sql"),
        include_str!("../../migrations/sqlite/20270101000001_gitlab_field_revisions.up.sql"),
        include_str!("../../migrations/sqlite/20270101000002_gitlab_opening_attempts.up.sql"),
    ];
    #[cfg(feature = "postgres")]
    let scripts = [
        include_str!("../../migrations/postgres/20270101000002_gitlab_opening_attempts.down.sql"),
        include_str!("../../migrations/postgres/20270101000001_gitlab_field_revisions.down.sql"),
        include_str!("../../migrations/postgres/20270101000000_gitlab.down.sql"),
        include_str!("../../migrations/postgres/20270101000000_gitlab.up.sql"),
        include_str!("../../migrations/postgres/20270101000001_gitlab_field_revisions.up.sql"),
        include_str!("../../migrations/postgres/20270101000002_gitlab_opening_attempts.up.sql"),
    ];
    let [attempts_down, fields_down, down, up, fields_up, attempts_up] = scripts;
    for script in [attempts_down, fields_down, down, up] {
        sqlx::raw_sql(script).execute(&db.pool).await.unwrap();
    }
    // A link left over from the previous schema has one known revision.
    let project = project(&db).await;
    let issue = issue(&db, project.id, "file.rs").await;
    sqlx::query(
        "INSERT INTO gitlab_links (binding,issue_id,repo_full_name,number,title,url,state,
         created_at,remote_updated_us) VALUES ('history',$1,'group/web',7,'Bug','url','open',$2,10)",
    )
    .bind(issue.id)
    .bind(Utc::now())
    .execute(&db.pool).await.unwrap();
    sqlx::raw_sql(fields_up).execute(&db.pool).await.unwrap();
    let versions: (i64, i64, i64) = sqlx::query_as(
        "SELECT title_updated_us,state_updated_us,assignee_updated_us FROM gitlab_links",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(versions, (10, 10, 10));
    sqlx::query("UPDATE gitlab_links SET state_updated_us=30,assignee_updated_us=20")
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::raw_sql(fields_down).execute(&db.pool).await.unwrap();
    let version: i64 = sqlx::query_scalar("SELECT remote_updated_us FROM gitlab_links")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(version, 30);
    sqlx::raw_sql(fields_up).execute(&db.pool).await.unwrap();
    sqlx::raw_sql(attempts_up).execute(&db.pool).await.unwrap();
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

#[actix_web::test]
async fn webhook_changes_reach_both_providers_without_echoing_the_same_number() {
    use super::github_test::{self as hub, FakeGitHub, alive_tasks, github_issue_event, webhook};
    let db = TestDb::new().await;
    let github = FakeGitHub::start().await;
    let gitlab = FakeGitLab::start().await;
    let project = project(&db).await;
    hub::connect(&db, &github, project.id).await;
    configure(&db, &gitlab, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "src/main.rs").await;
    hub::link_12(&db, issue.id).await;
    let user = crate::common::seed_user(
        &db.pool,
        "editor@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    sqlx::query("UPDATE users SET github_login='hub-dev', gitlab_login='dev' WHERE id=$1")
        .bind(user.id)
        .execute(&db.pool)
        .await
        .unwrap();
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let token = token(&db).await;
    let links = format!(
        "/api/projects/{}/issues/{}/gitlab/links",
        project.id, issue.id
    );
    request!(app, token, post, &links, json!({"reference":"12"}), 201);

    let lab_writes = || {
        gitlab
            .calls()
            .into_iter()
            .filter(|c| c.method == "PUT")
            .map(|c| c.body)
            .collect::<Vec<_>>()
    };
    // Check each delivery in isolation, including the absence of a write
    // to the originating issue. Wait for the background sync to finish.
    let deliver = async |hook: test::TestRequest, hub: Option<Value>, lab: Option<Value>| {
        let before = (github.issue_writes().len(), lab_writes().len());
        let tasks = alive_tasks();
        let response = test::call_service(&app, hook.to_request()).await;
        assert!(response.status().is_success());
        crate::common::eventually(|| async {
            (github.issue_writes().len() >= before.0 + hub.as_slice().len()
                && lab_writes().len() >= before.1 + lab.as_slice().len()
                && alive_tasks() <= tasks)
                .then_some(())
        })
        .await;
        assert_eq!(&github.issue_writes()[before.0..], hub.as_slice());
        assert_eq!(&lab_writes()[before.1..], lab.as_slice());
    };

    let lab_event = |action: &str| {
        json!({
            "object_kind":"issue", "project":{"id":42}, "user":{"id":20},
            "object_attributes":{"id":9012, "iid":12, "project_id":42, "action":action,
               "state":if action == "close" { "closed" } else { "opened" }, "confidential":false}
        })
    };
    let hub_event = |action| webhook("issues", &github_issue_event(action, "editor"), "whs");
    deliver(
        hook("Issue Hook", lab_event("close"), "close"),
        Some(json!({"state":"closed"})),
        None,
    )
    .await;
    deliver(
        hook("Issue Hook", lab_event("reopen"), "reopen"),
        Some(json!({"state":"open"})),
        None,
    )
    .await;
    deliver(
        hub_event("closed"),
        None,
        Some(json!({"state_event":"close"})),
    )
    .await;
    deliver(
        hub_event("reopened"),
        None,
        Some(json!({"state_event":"reopen"})),
    )
    .await;

    let mut assigned = github_issue_event("assigned", "editor");
    assigned["issue"]["assignees"] = json!([{"login":"hub-dev"},{"login":"another"}]);
    deliver(
        webhook("issues", &assigned, "whs"),
        None,
        Some(json!({"assignee_ids":[20]})),
    )
    .await;
    deliver(webhook("issues", &assigned, "whs"), None, None).await;
    let mut clear = github_issue_event("unassigned", "editor");
    clear["issue"]["assignees"] = json!([]);
    deliver(
        webhook("issues", &clear, "whs"),
        None,
        Some(json!({"assignee_ids":[]})),
    )
    .await;

    let mut change = lab_event("update");
    change["changes"] = json!({"assignees":{"current":[{"username":"dev"}]}});
    deliver(
        hook("Issue Hook", change.clone(), "assign"),
        Some(json!({"assignees":["hub-dev"]})),
        None,
    )
    .await;
    deliver(hook("Issue Hook", change.clone(), "again"), None, None).await;
    change["changes"]["assignees"]["current"] = json!([]);
    deliver(
        hook("Issue Hook", change, "clear"),
        Some(json!({"assignees":[]})),
        None,
    )
    .await;

    // An account without access to the local project must never carry
    // its assignment from one provider to the other.
    sqlx::query("UPDATE users SET role='member' WHERE id=$1")
        .bind(user.id)
        .execute(&db.pool)
        .await
        .unwrap();
    let mut denied = lab_event("update");
    denied["changes"] = json!({"assignees":{"current":[{"username":"dev"}]}});
    deliver(hook("Issue Hook", denied, "no-access"), None, None).await;
    assert_eq!(
        IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .assigned_to,
        None
    );
    deliver(webhook("issues", &assigned, "whs"), None, None).await;
    // GitHub's local assignment behavior is unchanged.
    assert_eq!(
        IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .assigned_to,
        Some(user.id)
    );
    let mut outsider = lab_event("close");
    outsider["user"]["id"] = json!(30);
    let req = hook("Issue Hook", outsider, "outsider").to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 403);
    assert!(
        !IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .is_resolved()
    );

    let commit =
        json!({"id":"a".repeat(40),"message":"Fixes WEB-1","timestamp":Utc::now().to_rfc3339()});
    let lab_push = json!({
        "object_kind":"push", "project":{"id":42}, "project_id":42, "user_id":20,
        "ref":"refs/heads/trunk", "commits":[commit], "total_commits_count":1
    });
    deliver(
        hook("Push Hook", lab_push, "push"),
        Some(json!({"state":"closed"})),
        Some(json!({"state_event":"close"})),
    )
    .await;
    deliver(
        hub_event("reopened"),
        None,
        Some(json!({"state_event":"reopen"})),
    )
    .await;
    let hub_push = json!({
        "repository":{"full_name":"acme/web","default_branch":"trunk"},
        "ref":"refs/heads/trunk","commits":[commit]
    });
    deliver(
        webhook("push", &hub_push, "whs"),
        Some(json!({"state":"closed"})),
        Some(json!({"state_event":"close"})),
    )
    .await;
    deliver(webhook("push", &hub_push, "whs"), None, None).await;

    // Neither the bot nor an external comment may produce a remote write.
    deliver(
        webhook(
            "issues",
            &github_issue_event("reopened", "rustrak-test[bot]"),
            "whs",
        ),
        None,
        None,
    )
    .await;
    let mut bot = lab_event("reopen");
    bot["user"]["id"] = json!(10);
    deliver(hook("Issue Hook", bot, "bot"), None, None).await;
    let mut comment = github_issue_event("created", "editor");
    comment["comment"] = json!({"body":"Hub note","user":{"login":"editor"}});
    deliver(webhook("issue_comment", &comment, "whs"), None, None).await;
    let note = json!({
        "object_kind":"note","project":{"id":42},"user":{"id":20},
        "issue":{"id":9012,"iid":12,"project_id":42,"confidential":false},
        "object_attributes":{"id":8,"noteable_type":"Issue","noteable_id":9012,"author_id":20,
            "project_id":42,"action":"create","note":"Lab note","system":false,"internal":false}
    });
    deliver(hook("Note Hook", note, "note"), None, None).await;
    assert_eq!(
        gitlab
            .calls()
            .iter()
            .filter(|c| c.method == "POST" && c.path.ends_with("/notes"))
            .count(),
        1
    );
}

#[actix_web::test]
async fn gitlab_write_rejection_does_not_stop_other_links() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "src/main.rs").await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let token = token(&db).await;
    let path = format!("/api/projects/{}/issues/{}", project.id, issue.id);
    for reference in ["11", "12"] {
        request!(
            app,
            token,
            post,
            &format!("{path}/gitlab/links"),
            json!({"reference":reference}),
            201
        );
    }
    request!(
        app,
        token,
        post,
        &format!("{path}/comments"),
        json!({"text":"Follow up"}),
        201
    );
    request!(app, token, patch, &path, json!({"status":"resolved"}), 200);
    crate::common::eventually(|| async {
        let calls = fake.calls();
        let notes = calls
            .iter()
            .filter(|c| c.method == "POST" && c.path.ends_with("/notes"))
            .count();
        let closed: i64 =
            sqlx::query_scalar("SELECT number FROM gitlab_links WHERE state='closed'")
                .fetch_optional(&db.pool)
                .await
                .unwrap()
                .unwrap_or_default();
        (notes == 4 && closed == 12).then_some(())
    })
    .await;
    let links = request!(app, token, get, &format!("{path}/gitlab"), json!({}), 200);
    assert_eq!(links["links"][0]["state"], "open");
    assert_eq!(links["links"][1]["state"], "closed");
}

#[actix_web::test]
async fn an_older_issue_delivery_cannot_win_a_slow_membership_check() {
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "file.rs").await;
    let admin = crate::common::seed_user(
        &db.pool,
        "owner@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    let token = crate::common::token_for(&db.pool, admin.id).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    request!(
        app,
        token,
        put,
        "/api/gitlab/me",
        json!({"login":"dev"}),
        200
    );
    let links = format!(
        "/api/projects/{}/issues/{}/gitlab/links",
        project.id, issue.id
    );
    request!(app, token, post, &links, json!({"reference":"7"}), 201);
    let old = json!({
        "object_kind":"issue","project":{"id":42},"user":{"id":20},
        "changes":{"title":{"current":"Older"},"assignees":{"current":[]}},
        "object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"close",
        "updated_at":"2026-04-02 11:00:00 UTC","title":"Older","state":"closed","confidential":false}
    });
    let mut new = old.clone();
    new["object_attributes"]["action"] = json!("reopen");
    new["object_attributes"]["state"] = json!("opened");
    new["object_attributes"]["title"] = json!("Newer");
    new["changes"]["title"]["current"] = json!("Newer");
    new["changes"]["updated_at"]["current"] = json!("2026-04-02T11:00:00.123Z");
    new["changes"]["assignees"]["current"] = json!([{"username":"dev"}]);
    let (wait, release) = fake.pause("GET", "/api/v4/projects/42/members/all/20");
    let (older, ()) = tokio::join!(
        test::call_service(&app, hook("Issue Hook", old, "old").to_request()),
        async {
            wait.await.unwrap();
            let newer = test::call_service(&app, hook("Issue Hook", new, "new").to_request()).await;
            assert_eq!(newer.status(), 204);
            release.send(()).unwrap();
        }
    );
    assert_eq!(older.status(), 204);
    let local = IssueService::get_by_id(&db.pool, issue.id).await.unwrap();
    assert!(!local.is_resolved());
    assert_eq!(local.assigned_to, Some(admin.id));
    let link: (String, String) = sqlx::query_as("SELECT title,state FROM gitlab_links")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(link, ("Newer".into(), "open".into()));
    let note = json!({
        "object_kind":"note","project":{"id":42},"user":{"id":20},
        "issue":{"id":9001,"iid":7,"project_id":42,"confidential":false},
        "object_attributes":{"id":5,"noteable_type":"Issue","noteable_id":9001,"author_id":20,
            "project_id":42,"action":"create","updated_at":"2026-04-01 10:00:00 UTC",
            "note":"Late comment","system":false,"internal":false}
    });
    let response = test::call_service(&app, hook("Note Hook", note, "note").to_request()).await;
    assert_eq!(response.status(), 204);
    let notes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM gitlab_notes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(notes, 1);
}

#[actix_web::test]
async fn a_pending_link_catches_up_and_status_writes_wait_for_the_previous_response() {
    use rustrak::services::repository::mirror_status;
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "file.rs").await;
    let token = token(&db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let links = format!(
        "/api/projects/{}/issues/{}/gitlab/links",
        project.id, issue.id
    );
    let (wait, release) = fake.pause("GET", "/api/v4/projects/42/issues/7");
    tokio::join!(
        async { request!(app, token, post, &links, json!({"reference":"7"}), 201) },
        async {
            wait.await.unwrap();
            IssueService::resolve(&db.pool, issue.id).await.unwrap();
            release.send(()).unwrap();
        }
    );
    let cache = || async {
        sqlx::query_scalar::<_, String>("SELECT state FROM gitlab_links")
            .fetch_one(&db.pool)
            .await
            .unwrap()
    };
    crate::common::eventually(|| async { (cache().await == "closed").then_some(()) }).await;
    let (wait, release) = fake.pause("PUT", "/api/v4/projects/42/issues/7");
    IssueService::unresolve(&db.pool, issue.id).await.unwrap();
    let mirror = || mirror_status(db.pool.clone(), issue.id);
    let (first, ()) = tokio::join!(mirror(), async {
        wait.await.unwrap();
        let second = mirror();
        tokio::pin!(second);
        // A concurrent mirror must not PUT a second reopen while the
        // remote has applied the first but has not sent its response.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(150), &mut second)
                .await
                .is_err()
        );
        IssueService::resolve(&db.pool, issue.id).await.unwrap();
        release.send(()).unwrap();
        second.await.unwrap();
    });
    first.unwrap();
    assert_eq!(cache().await, "closed");
    IssueService::unresolve(&db.pool, issue.id).await.unwrap();
    mirror().await.unwrap();
    assert_eq!(cache().await, "open");
    let states: Vec<_> = fake
        .calls()
        .into_iter()
        .filter(|call| call.method == "PUT")
        .map(|call| call.body["state_event"].clone())
        .collect();
    assert_eq!(states, ["close", "reopen", "close", "reopen"]);
}

#[actix_web::test]
async fn manual_and_automatic_creation_follow_assignment_changes_during_the_post() {
    for automatic in [false, true] {
        let db = TestDb::new().await;
        let fake = FakeGitLab::start().await;
        let project = project(&db).await;
        configure(
            &db,
            &fake,
            project.id,
            json!({"gitlab_project_id":42,"auto_create_issues":automatic}),
        )
        .await;
        let issue = issue(&db, project.id, "file.rs").await;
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
            json!({"login":"dev"}),
            200
        );
        let (wait, release) = fake.pause("POST", "/api/v4/projects/42/issues");
        let id = issue.id;
        let path = format!("/api/projects/{}/issues/{id}/gitlab/issues", project.id);
        tokio::join!(
            async {
                if automatic {
                    rustrak::services::repository::auto_create(
                        db.pool.clone(),
                        project,
                        issue,
                        Some("error".into()),
                        None,
                        "https://rustrak.example.test".into(),
                    )
                    .await
                    .unwrap();
                } else {
                    request!(app, token, post, &path, json!({"assignee":""}), 201);
                }
            },
            async {
                wait.await.unwrap();
                IssueService::assign(&db.pool, id, Some(user.id), Some("user"))
                    .await
                    .unwrap();
                release.send(()).unwrap();
            }
        );
        let write = fake.wait_for("PUT", "/api/v4/projects/42/issues/7").await;
        assert_eq!(write.body, json!({"assignee_ids":[20]}));
    }
}

fn issue_change(second: u8, action: &str, changes: Value) -> Value {
    json!({
        "object_kind":"issue","project":{"id":42},"user":{"id":20},"changes":changes,
        "object_attributes":{"id":9012,"iid":12,"project_id":42,"action":action,
            "updated_at":format!("2026-04-02T11:00:{second:02}Z"),
            "state":if action=="close" {"closed"} else {"opened"},
            "title":changes["title"]["current"].as_str().unwrap_or("Snapshot"),"confidential":false}
    })
}

#[actix_web::test]
async fn a_title_edit_cannot_swallow_a_pending_close_and_assignment() {
    use super::github_test::{self as hub, FakeGitHub};
    let db = TestDb::new().await;
    let github = FakeGitHub::start().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    hub::connect(&db, &github, project.id).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "file.rs").await;
    hub::link_12(&db, issue.id).await;
    let admin = crate::common::seed_user(
        &db.pool,
        "owner@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    sqlx::query("UPDATE users SET gitlab_login='dev', github_login='hub-dev' WHERE id=$1")
        .bind(admin.id)
        .execute(&db.pool)
        .await
        .unwrap();
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let token = token(&db).await;
    let path = format!(
        "/api/projects/{}/issues/{}/gitlab/links",
        project.id, issue.id
    );
    request!(app, token, post, &path, json!({"reference":"12"}), 201);
    let send = async |payload: Value, delivery: &str| {
        let req = hook("Issue Hook", payload, delivery).to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 204);
    };
    let link = async || {
        sqlx::query_as::<_, (String, String)>("SELECT title,state FROM gitlab_links")
            .fetch_one(&db.pool)
            .await
            .unwrap()
    };
    let close = issue_change(
        1,
        "close",
        json!({
            "title":{"current":"First"},"assignees":{"current":[{"username":"dev"}]}
        }),
    );
    let mut rename = issue_change(2, "update", json!({"title":{"current":"Second"}}));
    rename["object_attributes"]["state"] = json!("closed");
    let (wait, release) = fake.pause("GET", "/api/v4/projects/42/members/all/20");
    let ((), during) = tokio::join!(send(close.clone(), "close"), async {
        wait.await.unwrap();
        send(rename, "rename").await;
        let during = link().await;
        release.send(()).unwrap();
        during
    });
    let local = IssueService::get_by_id(&db.pool, issue.id).await.unwrap();
    assert_eq!(
        (local.is_resolved(), local.assigned_to),
        (true, Some(admin.id))
    );
    // A title edit carries a state snapshot, but only changes the title.
    assert_eq!(during, ("Second".into(), "open".into()));
    assert_eq!(link().await, ("Second".into(), "closed".into()));
    send(close.clone(), "close").await;
    send(close, "new-delivery-id").await;
    crate::common::eventually(|| async { (github.issue_writes().len() >= 2).then_some(()) }).await;
    let writes = github.issue_writes();
    assert_eq!(writes.len(), 2);
    assert!(writes.contains(&json!({"state":"closed"})));
    assert!(writes.contains(&json!({"assignees":["hub-dev"]})));
    assert!(!fake.calls().iter().any(|c| c.method == "PUT"));
}

#[actix_web::test]
async fn a_stale_field_does_not_block_other_changes_or_revive_an_old_assignee() {
    use rustrak::models::UserRole;
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "file.rs").await;
    let admin = crate::common::seed_user(&db.pool, "owner@example.test", UserRole::Admin).await;
    let member = crate::common::seed_user(&db.pool, "member@example.test", UserRole::Member).await;
    for (uid, login) in [(admin.id, "dev"), (member.id, "restricted")] {
        sqlx::query("UPDATE users SET gitlab_login=$1 WHERE id=$2")
            .bind(login)
            .bind(uid)
            .execute(&db.pool)
            .await
            .unwrap();
    }
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let token = token(&db).await;
    let path = format!(
        "/api/projects/{}/issues/{}/gitlab/links",
        project.id, issue.id
    );
    request!(app, token, post, &path, json!({"reference":"12"}), 201);
    let send = async |second: u8, action: &str, changes: Value| {
        let data = issue_change(second, action, changes);
        let req = hook("Issue Hook", data, &format!("event-{second}")).to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 204);
    };
    let snapshot = async || {
        let local = IssueService::get_by_id(&db.pool, issue.id).await.unwrap();
        let link: (String, String) = sqlx::query_as("SELECT title,state FROM gitlab_links")
            .fetch_one(&db.pool)
            .await
            .unwrap();
        (link.0, link.1, local.is_resolved(), local.assigned_to)
    };
    let all = json!({"title":{"current":"Changed"},"assignees":{"current":[{"username":"dev"}]}});
    // The REST snapshot at link time protects every field.
    send(0, "close", all.clone()).await;
    assert_eq!(
        snapshot().await,
        ("Linked".into(), "open".into(), false, None)
    );

    // A no-op reopen supersedes a close, but not its title or assignee.
    send(2, "reopen", json!({})).await;
    send(1, "close", all).await;
    assert_eq!(
        snapshot().await,
        ("Changed".into(), "open".into(), false, Some(admin.id))
    );

    send(4, "update", json!({"assignee_ids":{"current":[]}})).await;
    assert_eq!(snapshot().await.3, None);
    send(
        3,
        "update",
        json!({"assignees":{"current":[{"username":"dev"}]}}),
    )
    .await;
    assert_eq!(snapshot().await.3, None);

    // Start each case assigned. Neither the unmappable change nor a
    // delayed clear that predates it may remove the current assignee.
    for (second, changes) in [
        (6, json!({"assignees":{"current":[{"username":"unknown"}]}})),
        (
            8,
            json!({"assignees":{"current":[{"username":"restricted"}]}}),
        ),
        (10, json!({"assignee_ids":{"current":[99]}})),
    ] {
        IssueService::assign(&db.pool, issue.id, Some(admin.id), Some("user"))
            .await
            .unwrap();
        assert_eq!(snapshot().await.3, Some(admin.id));
        send(second, "update", changes).await;
        assert_eq!(snapshot().await.3, Some(admin.id));
        send(second - 1, "update", json!({"assignees":{"current":[]}})).await;
        assert_eq!(
            snapshot().await,
            ("Changed".into(), "open".into(), false, Some(admin.id))
        );
    }
    // A late edit can still update the title despite newer assignment hooks.
    send(
        11,
        "update",
        json!({"assignees":{"current":[{"username":"dev"}]}}),
    )
    .await;
    send(
        12,
        "update",
        json!({"assignees":{"current":[{"username":"unknown"}]}}),
    )
    .await;
    let late = issue_change(5, "update", json!({"title":{"current":"Late title"}}));
    let req = hook("Issue Hook", late, "late-title").to_request();
    assert_eq!(test::call_service(&app, req).await.status(), 204);
    assert_eq!(
        snapshot().await,
        ("Late title".into(), "open".into(), false, Some(admin.id))
    );
}

#[actix_web::test]
async fn gitlab_put_revisions_order_state_and_assignment_without_advancing_other_fields() {
    use rustrak::services::repository::{mirror_assignee, mirror_status};
    const PATH: &str = "/api/v4/projects/42/issues/12";
    let db = TestDb::new().await;
    let fake = FakeGitLab::start().await;
    let project = project(&db).await;
    configure(&db, &fake, project.id, json!({"gitlab_project_id":42})).await;
    let issue = issue(&db, project.id, "file.rs").await;
    let admin = crate::common::seed_user(
        &db.pool,
        "owner@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    sqlx::query("UPDATE users SET gitlab_login='dev' WHERE id=$1")
        .bind(admin.id)
        .execute(&db.pool)
        .await
        .unwrap();
    let token = token(&db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let links = format!(
        "/api/projects/{}/issues/{}/gitlab/links",
        project.id, issue.id
    );
    request!(app, token, post, &links, json!({"reference":"12"}), 201);
    let versions = async || {
        sqlx::query_as::<_, (String, i64, i64, i64)>(
            "SELECT state, state_updated_us, assignee_updated_us, title_updated_us
             FROM gitlab_links",
        )
        .fetch_one(&db.pool)
        .await
        .unwrap()
    };
    let time = |s: i64| {
        chrono::DateTime::parse_from_rfc3339("2026-04-02T11:00:00Z")
            .unwrap()
            .timestamp_micros()
            + s * 1_000_000
    };
    let send = async |s, action: &str, changes: Value| {
        let req = hook(
            "Issue Hook",
            issue_change(s, action, changes),
            &format!("hook-{s}"),
        )
        .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 204);
    };
    let put = |second: u8| {
        fake.reply(
            "PUT",
            PATH,
            200,
            json!({"updated_at":format!("2026-04-02T11:00:{second:02}Z")}),
        )
    };
    let mirror = || mirror_status(db.pool.clone(), issue.id);
    IssueService::resolve(&db.pool, issue.id).await.unwrap();
    put(2);
    mirror().await.unwrap();
    IssueService::unresolve(&db.pool, issue.id).await.unwrap();
    put(3);
    mirror().await.unwrap();
    send(1, "close", json!({})).await;
    assert!(
        !IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .is_resolved()
    );
    assert_eq!(versions().await, ("open".into(), time(3), time(0), time(0)));

    // A late PUT must not move a newer reopen back to closed.
    IssueService::resolve(&db.pool, issue.id).await.unwrap();
    let (wait, release) = fake.pause("PUT", PATH);
    put(4);
    let (result, ()) = tokio::join!(mirror(), async {
        wait.await.unwrap();
        send(5, "reopen", json!({})).await;
        release.send(()).unwrap();
    });
    result.unwrap();
    assert_eq!(versions().await, ("open".into(), time(5), time(0), time(0)));
    assert_eq!(fake.calls().iter().filter(|c| c.method == "PUT").count(), 3);

    // A response without updated_at can refresh an unchanged cache but
    // cannot erase the known revision or overwrite an intervening webhook.
    IssueService::resolve(&db.pool, issue.id).await.unwrap();
    mirror().await.unwrap();
    assert_eq!(
        versions().await,
        ("closed".into(), time(5), time(0), time(0))
    );
    IssueService::unresolve(&db.pool, issue.id).await.unwrap();
    let (wait, release) = fake.pause("PUT", PATH);
    let (result, ()) = tokio::join!(mirror(), async {
        wait.await.unwrap();
        send(6, "close", json!({})).await;
        release.send(()).unwrap();
    });
    result.unwrap();
    assert_eq!(
        versions().await,
        ("closed".into(), time(6), time(0), time(0))
    );
    assert_eq!(fake.calls().iter().filter(|c| c.method == "PUT").count(), 5);

    IssueService::assign(&db.pool, issue.id, Some(admin.id), Some("user"))
        .await
        .unwrap();
    for s in [9, 7] {
        put(s);
        mirror_assignee(db.pool.clone(), issue.id).await.unwrap();
    }
    send(8, "update", json!({"assignees":{"current":[]}})).await;
    assert_eq!(
        IssueService::get_by_id(&db.pool, issue.id)
            .await
            .unwrap()
            .assigned_to,
        Some(admin.id)
    );
    assert_eq!(
        versions().await,
        ("closed".into(), time(6), time(9), time(0))
    );
}

const ISSUES: &str = "/api/v4/projects/42/issues";

struct AutoCreate {
    db: TestDb,
    fake: FakeGitLab,
    project: rustrak::models::Project,
    issue: rustrak::models::Issue,
}

impl AutoCreate {
    async fn new() -> Self {
        let db = TestDb::new().await;
        let fake = FakeGitLab::start().await;
        let project = project(&db).await;
        configure(
            &db,
            &fake,
            project.id,
            json!({"gitlab_project_id":42,"auto_create_issues":true}),
        )
        .await;
        let issue = issue(&db, project.id, "file.rs").await;
        Self {
            db,
            fake,
            project,
            issue,
        }
    }

    async fn run(&self) -> rustrak::error::AppResult<()> {
        rustrak::services::repository::auto_create(
            self.db.pool.clone(),
            self.project.clone(),
            self.issue.clone(),
            Some("error".into()),
            None,
            "https://rustrak.example.test".into(),
        )
        .await
    }

    async fn opening(&self) -> Option<(String, Option<i32>)> {
        sqlx::query_as("SELECT marker, post_attempts_left FROM gitlab_openings WHERE issue_id=$1")
            .bind(self.issue.id)
            .fetch_optional(&self.db.pool)
            .await
            .unwrap()
    }

    fn posts(&self) -> Vec<Value> {
        self.fake
            .calls()
            .into_iter()
            .filter(|c| c.method == "POST" && c.path == ISSUES)
            .map(|c| c.body)
            .collect()
    }

    async fn links(&self) -> Vec<i64> {
        sqlx::query_scalar("SELECT number FROM gitlab_links WHERE issue_id=$1")
            .bind(self.issue.id)
            .fetch_all(&self.db.pool)
            .await
            .unwrap()
    }
}

#[actix_web::test]
async fn an_interrupted_preparation_can_be_claimed_once_by_concurrent_replays() {
    let mut run = AutoCreate::new().await;
    let user = crate::common::seed_user(
        &run.db.pool,
        "owner@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    sqlx::query("UPDATE users SET gitlab_login='dev' WHERE id=$1")
        .bind(user.id)
        .execute(&run.db.pool)
        .await
        .unwrap();
    run.issue = IssueService::assign(&run.db.pool, run.issue.id, Some(user.id), Some("user"))
        .await
        .unwrap();
    // Drop the digest after reserving the marker but before dispatch.
    let (wait, release) = run.fake.pause("GET", "/api/v4/projects/42/members/all");
    tokio::select! {
        result=run.run()=>panic!("unexpected completion: {result:?}"),
        ready=wait=>ready.unwrap(),
    }
    release.send(()).unwrap();
    let (marker, left) = run.opening().await.unwrap();
    assert_eq!(left, Some(3));
    assert!(run.posts().is_empty());
    let (a, b) = tokio::join!(run.run(), run.run());
    a.unwrap();
    b.unwrap();
    run.run().await.unwrap();
    assert_eq!(run.links().await, [7]);
    let posts = run.posts();
    assert_eq!(posts.len(), 1);
    assert!(posts[0]["description"].as_str().unwrap().contains(&marker));
}

#[actix_web::test]
async fn an_interrupted_post_can_only_reconcile_the_original_marker() {
    let run = AutoCreate::new().await;
    let (wait, release) = run.fake.pause("POST", ISSUES);
    tokio::select! {
        result=run.run()=>panic!("unexpected completion: {result:?}"),
        ready=wait=>ready.unwrap(),
    }
    release.send(()).unwrap();
    let (marker, left) = run.opening().await.unwrap();
    assert_eq!(left, None);
    assert!(
        run.posts()[0]["description"]
            .as_str()
            .unwrap()
            .contains(&marker)
    );
    run.run().await.unwrap();
    assert_eq!(run.posts().len(), 1);
    assert_eq!(run.links().await, [7]);
}

#[actix_web::test]
async fn legacy_openings_only_reconcile_the_bound_projects_bot_issue() {
    let run = AutoCreate::new().await;
    #[cfg(feature = "sqlite")]
    let scripts = [
        include_str!("../../migrations/sqlite/20270101000002_gitlab_opening_attempts.down.sql"),
        include_str!("../../migrations/sqlite/20270101000002_gitlab_opening_attempts.up.sql"),
    ];
    #[cfg(feature = "postgres")]
    let scripts = [
        include_str!("../../migrations/postgres/20270101000002_gitlab_opening_attempts.down.sql"),
        include_str!("../../migrations/postgres/20270101000002_gitlab_opening_attempts.up.sql"),
    ];
    sqlx::raw_sql(scripts[0])
        .execute(&run.db.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO gitlab_openings(binding,issue_id,marker)
        SELECT binding,$1,'legacy' FROM gitlab_repositories WHERE project_id=$2",
    )
    .bind(run.issue.id)
    .bind(run.project.id)
    .execute(&run.db.pool)
    .await
    .unwrap();
    sqlx::raw_sql(scripts[1])
        .execute(&run.db.pool)
        .await
        .unwrap();
    assert_eq!(run.opening().await, Some(("legacy".into(), None)));
    let item = |project, bot, iid, marker: &str| {
        json!({
            "iid":iid,"project_id":project,"state":"opened","confidential":false,"author":{"id":bot},
            "description":format!("<!-- rustrak-{marker} -->")
        })
    };
    run.fake.reply(
        "GET",
        ISSUES,
        200,
        json!([
            item(43, 10, 1, "legacy"),
            item(42, 20, 2, "legacy"),
            item(42, 10, 3, "other"),
            item(42, 10, 4, "legacy")
        ]),
    );
    run.run().await.unwrap();
    assert_eq!(run.links().await, [4]);
    assert!(run.posts().is_empty());
}

#[actix_web::test]
async fn only_explicit_transient_rejections_retry_and_the_budget_is_bounded() {
    let run = AutoCreate::new().await;
    for (i, status) in [403, 422].into_iter().enumerate() {
        run.fake.reply("POST", ISSUES, status, json!({}));
        assert!(run.run().await.is_err());
        assert_eq!(run.posts().len(), i + 1);
        assert!(run.opening().await.is_none());
    }
    for status in [408, 429, 429] {
        run.fake.reply("POST", ISSUES, status, json!({}));
    }
    assert!(run.run().await.is_err());
    let posts = run.posts();
    assert_eq!(posts.len(), 5);
    assert_eq!(posts[2], posts[3]);
    assert_eq!(posts[3], posts[4]);
    assert!(run.opening().await.is_none());
    assert!(run.links().await.is_empty());
    run.fake.reply("POST", ISSUES, 429, json!({}));
    run.run().await.unwrap();
    assert_eq!(run.posts().len(), 7);
    assert_eq!(run.links().await, [7]);
}

#[actix_web::test]
async fn a_server_error_and_empty_search_never_authorize_a_second_post() {
    let run = AutoCreate::new().await;
    run.fake.reply("POST", ISSUES, 503, json!({}));
    run.fake.reply("GET", ISSUES, 503, json!({}));
    run.fake.reply("GET", ISSUES, 200, json!([]));
    assert!(run.run().await.is_err());
    assert!(run.links().await.is_empty());
    assert_eq!(run.opening().await.unwrap().1, None);
    // The original issue is now searchable.
    run.run().await.unwrap();
    assert_eq!(run.posts().len(), 1);
    assert_eq!(run.links().await, [7]);
}

#[actix_web::test]
async fn disconnect_cancels_an_opening_between_retries() {
    let run = AutoCreate::new().await;
    run.fake.reply("POST", ISSUES, 429, json!({}));
    // Stop polling the digest during disconnect. Authentication and cleanup
    // can take longer than the retry delay on a busy test runner.
    let digest = run.run();
    tokio::pin!(digest);
    tokio::select! {
        result = &mut digest => panic!("unexpected completion: {result:?}"),
        _ = crate::common::eventually(|| async {
            run.opening().await.filter(|(_, left)| *left == Some(2))
        }) => {}
    }
    let token = token(&run.db).await;
    let app = crate::common::app_with_config(&run.db.pool, test_config()).await;
    request!(app, token, delete, "/api/gitlab", json!({}), 204);
    assert!(digest.await.is_err());
    assert!(run.opening().await.is_none());
    assert_eq!(run.posts().len(), 1);
    assert!(run.links().await.is_empty());
}

#[actix_web::test]
async fn a_timed_out_post_searches_without_resending() {
    let run = AutoCreate::new().await;
    // Hold the response past the HTTP client's timeout. The fake API
    // already accepted the issue and can return it in search results.
    let (wait, release) = run.fake.pause("POST", ISSUES);
    let (result, reached) = tokio::join!(run.run(), wait);
    reached.unwrap();
    let _ = release.send(());
    result.unwrap();
    assert_eq!(run.posts().len(), 1);
    assert!(
        run.fake
            .calls()
            .iter()
            .any(|c| c.method == "GET" && c.path == ISSUES)
    );
    assert_eq!(run.links().await, [7]);
}
